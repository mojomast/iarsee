//! Explicit, local persistence for a LAN room device identity.
use crate::{native::Service, peers::identity::native_store};
use tokio::{
    runtime::Handle,
    sync::oneshot::{self, Receiver, error::TryRecvError},
};
use zeroize::Zeroizing;

#[derive(Clone, Copy)]
pub(super) enum Operation {
    Save,
    Restore,
}

enum Outcome {
    Saved,
    Restore(Zeroizing<Vec<u8>>),
}

struct Pending {
    operation: Operation,
    result: Receiver<Result<Outcome, String>>,
    discarded: bool,
}

pub(super) struct Identity {
    runtime: Handle,
    pending: Option<Pending>,
}

impl Identity {
    pub(super) fn new(runtime: &Handle) -> Self {
        Self {
            runtime: runtime.clone(),
            pending: None,
        }
    }

    pub(super) fn busy(&self) -> Option<&'static str> {
        let pending = self.pending.as_ref().filter(|p| !p.discarded)?;
        Some(match pending.operation {
            Operation::Save => {
                "Saving identity… If you stop waiting or close Rooms, the save may still complete."
            }
            Operation::Restore => {
                "Reading saved identity… Stop waiting or close Rooms to keep your current device and ignore the result."
            }
        })
    }

    pub(super) fn background_notice(&self) -> Option<&'static str> {
        let pending = self.pending.as_ref().filter(|p| p.discarded)?;
        Some(match pending.operation {
            Operation::Save => {
                "The save may still complete. You can create or join with the current device."
            }
            Operation::Restore => {
                "The pending restore will be ignored. You can create or join with the current device."
            }
        })
    }

    pub(super) fn start(&mut self, operation: Operation, service: &Service) -> Result<(), String> {
        // Stopping the wait releases setup, but the OS call still owns the only vault slot.
        if self.pending.is_some() {
            return Err(
                "Wait for the previous storage request to finish before saving or restoring."
                    .into(),
            );
        }
        let (send, result) = oneshot::channel::<Result<Outcome, String>>();
        match operation {
            Operation::Save => {
                let bytes = service.save_device()?;
                self.runtime.spawn_blocking(move || {
                    let saved = (|| {
                        let mut store = native_store(true)?;
                        // Revision zero commits only to an empty store, including
                        // when another process tries to save at the same time.
                        store.commit(0, bytes.as_slice()).map_err(|_| {
                            "Could not save a new identity. A saved identity is never overwritten."
                                .to_owned()
                        })?;
                        Ok(Outcome::Saved)
                    })();
                    drop(bytes);
                    let _ = send.send(saved);
                });
            }
            Operation::Restore => {
                self.runtime.spawn_blocking(move || {
                    let restored = (|| {
                        let store = native_store(false)?;
                        let entry = store
                            .read()
                            .map_err(|_| "Could not read the saved room identity.".to_owned())?;
                        let Some((_, bytes)) = entry else {
                            return Err("No saved room identity was found.".into());
                        };
                        Ok(Outcome::Restore(Zeroizing::new(bytes)))
                    })();
                    let _ = send.send(restored);
                });
            }
        }
        self.pending = Some(Pending {
            operation,
            result,
            discarded: false,
        });
        Ok(())
    }

    pub(super) fn discard_result(&mut self) {
        if let Some(pending) = &mut self.pending {
            pending.discarded = true;
        }
    }

    pub(super) fn poll(
        &mut self,
        service: &mut Service,
        status: &mut Option<String>,
        idle_home_visible: bool,
    ) -> bool {
        let Some(pending) = &mut self.pending else {
            return false;
        };
        // Once the requesting view is gone, reopening it cannot revive a restore.
        pending.discarded |= !idle_home_visible;
        let result = match pending.result.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Closed) => Err("Device storage is unavailable.".into()),
        };
        let show_result = !pending.discarded;
        self.pending = None;
        if show_result {
            *status = Some(match result {
                Ok(Outcome::Saved) => {
                    "Device identity saved. Restore it manually after restarting.".into()
                }
                Ok(Outcome::Restore(bytes)) => match service.restore_device(bytes.as_slice()) {
                    Ok(()) => "Saved device identity restored.".into(),
                    Err(error) => format!("{error} Your current device was kept."),
                },
                Err(error) => format!("{error} Your current device was kept."),
            });
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn waiting(operation: Operation) -> (Identity, oneshot::Sender<Result<Outcome, String>>) {
        let (send, result) = oneshot::channel();
        let mut identity = Identity::new(&Handle::current());
        identity.pending = Some(Pending {
            operation,
            result,
            discarded: false,
        });
        (identity, send)
    }

    #[tokio::test]
    async fn stopping_the_wait_releases_setup_but_keeps_one_vault_slot() {
        let (mut identity, send) = waiting(Operation::Save);
        let mut service = Service::new(&Handle::current());
        assert!(identity.busy().unwrap().contains("may still complete"));
        identity.discard_result();
        assert!(identity.busy().is_none());
        assert!(
            identity
                .background_notice()
                .unwrap()
                .contains("may still complete")
        );
        assert!(identity.start(Operation::Restore, &service).is_err());

        let mut status = Some("Room setup".into());
        assert!(send.send(Ok(Outcome::Saved)).is_ok());
        assert!(identity.poll(&mut service, &mut status, true));
        assert_eq!(status.as_deref(), Some("Room setup"));
        assert!(identity.pending.is_none());
    }

    #[tokio::test]
    async fn only_a_continuously_visible_uncancelled_restore_changes_the_device() {
        let runtime = Handle::current();
        let saved = Service::new(&runtime);
        for (cancel, hide) in [(true, false), (false, true), (false, false)] {
            let (mut identity, send) = waiting(Operation::Restore);
            let mut service = Service::new(&runtime);
            let original = service.fingerprint();
            let mut status = None;
            if cancel {
                identity.discard_result();
            }
            assert!(!identity.poll(&mut service, &mut status, !hide));
            assert!(
                send.send(Ok(Outcome::Restore(saved.save_device().unwrap())))
                    .is_ok()
            );
            assert!(identity.poll(&mut service, &mut status, true));
            if cancel || hide {
                assert_eq!(service.fingerprint(), original);
                assert!(status.is_none());
            } else {
                assert_eq!(service.fingerprint(), saved.fingerprint());
                assert!(status.is_some());
            }
        }
    }
}
