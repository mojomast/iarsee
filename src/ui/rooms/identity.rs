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
        self.pending.as_ref().map(|pending| {
            if pending.discarded {
                "Finishing the previous device storage request…"
            } else {
                match pending.operation {
                    Operation::Save => "Saving your device identity…",
                    Operation::Restore => "Reading your saved device identity…",
                }
            }
        })
    }

    pub(super) fn start(&mut self, operation: Operation, service: &Service) -> Result<(), String> {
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
            // The worker can still be running. Keep the room idle until it exits.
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
        let result = match pending.result.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Closed) => Err("Device storage is unavailable.".into()),
        };
        let show_result = idle_home_visible && !pending.discarded;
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
