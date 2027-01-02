//! Serialize explicit device and protected copy operations off the UI thread.
use super::outbox::OfflineReview;
use crate::{
    native::Service,
    peers::identity::{
        copies::{self, Content, Reply, Request, Slot},
        native_store,
    },
};
use iarsee_delivery::Binding;
use tokio::{
    runtime::Handle,
    sync::oneshot::{self, Receiver, error::TryRecvError},
};
use zeroize::Zeroizing;

#[derive(Clone, Copy)]
pub(super) enum Operation {
    Save,
    Restore,
    Copy([u8; 32], Slot),
}

pub(super) enum Recovery {
    Review(Slot, Binding),
    Visible(Binding, Content, usize),
    ConfirmDelete(Binding, Content),
}

enum Outcome {
    Saved,
    Restore(Zeroizing<Vec<u8>>),
    Copy(Reply),
}

struct Pending {
    operation: Operation,
    result: Receiver<Result<Outcome, String>>,
    discarded: bool,
}

pub(super) struct Identity {
    runtime: Handle,
    pending: Option<Pending>,
    cancelled_outbox: Option<tokio::task::AbortHandle>,
    saved_pin: Option<[u8; 32]>,
    pub(super) offline_review: OfflineReview,
    pub(super) recovery: Option<Recovery>,
}

impl Identity {
    pub(super) fn new(runtime: &Handle) -> Self {
        Self {
            runtime: runtime.clone(),
            pending: None,
            cancelled_outbox: None,
            saved_pin: None,
            offline_review: OfflineReview::default(),
            recovery: None,
        }
    }

    pub(super) fn busy(&self) -> Option<&'static str> {
        let pending = self.pending.as_ref().filter(|p| !p.discarded)?;
        Some(match pending.operation {
            Operation::Copy(..) => {
                "Opening protected storage… Closing this view ignores the result. A save or deletion may still finish."
            }
            Operation::Save => {
                "Saving identity… If you stop waiting or close Rooms, the save may still complete."
            }
            Operation::Restore => {
                "Reading saved identity… Stop waiting or close Rooms to keep your current device and ignore the result."
            }
        })
    }

    pub(super) fn track_cancelled_outbox(&mut self, task: tokio::task::AbortHandle) {
        self.cancelled_outbox = Some(task);
    }

    pub(super) fn background_notice(&self) -> Option<&'static str> {
        if self.cancelled_outbox.is_some() {
            return Some(
                "Waiting for the previous outbox operation to finish. Its result will be ignored.",
            );
        }
        let pending = self.pending.as_ref().filter(|p| p.discarded)?;
        Some(match pending.operation {
            Operation::Copy(..) => {
                "The storage request is still running. Its result will be ignored."
            }
            Operation::Save => {
                "The save may still complete. You can create or join with the current device."
            }
            Operation::Restore => {
                "The pending restore will be ignored. You can create or join with the current device."
            }
        })
    }

    pub(super) fn start(&mut self, operation: Operation, service: &Service) -> Result<(), String> {
        self.offline_review.forget();
        // Stopping the wait releases setup, but the OS call still owns the only vault slot.
        if self.pending.is_some() || self.cancelled_outbox.is_some() {
            return Err(
                "Wait for the previous storage request to finish before saving or restoring."
                    .into(),
            );
        }
        let (send, result) = oneshot::channel::<Result<Outcome, String>>();
        match operation {
            Operation::Copy(..) => return Err("A protected copy request is required.".into()),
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

    pub(super) fn saved(&self, service: &Service) -> bool {
        self.saved_pin.is_some() && self.saved_pin == service.device_pin()
    }

    pub(super) fn active_copy(&self) -> Option<Slot> {
        match self.pending.as_ref().filter(|p| !p.discarded)?.operation {
            Operation::Copy(_, slot) => Some(slot),
            _ => None,
        }
    }

    pub(super) fn copy(&mut self, service: &Service, request: Request) -> Result<(), String> {
        if !self.saved(service) || matches!(&request, Request::Delete(..)) {
            self.offline_review.forget();
        }
        let pin = self
            .saved_pin
            .filter(|_| self.saved(service))
            .ok_or("Save or restore this device in LAN Rooms before using protected copies.")?;
        if self.pending.is_some() || self.cancelled_outbox.is_some() {
            return Err("Wait for the previous storage request to finish.".into());
        }
        let slot = request.slot();
        let (send, result) = oneshot::channel();
        self.runtime.spawn_blocking(move || {
            let _ = send.send(copies::run(pin, request).map(Outcome::Copy));
        });
        self.pending = Some(Pending {
            operation: Operation::Copy(pin, slot),
            result,
            discarded: false,
        });
        Ok(())
    }

    pub(super) fn discard_result(&mut self) {
        self.recovery = None;
        if let Some(pending) = &mut self.pending {
            self.offline_review.forget();
            pending.discarded = true;
        }
    }

    pub(super) fn poll(
        &mut self,
        service: &mut Service,
        status: &mut Option<String>,
        requesting_view_visible: bool,
    ) -> bool {
        if !self.saved(service) {
            self.offline_review.forget();
        }
        if let Some(task) = &self.cancelled_outbox {
            if !task.is_finished() {
                return false;
            }
            self.cancelled_outbox = None;
            return true;
        }
        let Some(pending) = &mut self.pending else {
            return false;
        };
        // Once the requesting view is gone, reopening it cannot revive a restore.
        pending.discarded |= !requesting_view_visible;
        if let Operation::Copy(pin, _) = pending.operation {
            pending.discarded |= service.device_pin() != Some(pin);
        }
        let result = match pending.result.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Closed) => Err("Device storage is unavailable.".into()),
        };
        let show_result = !pending.discarded;
        self.pending = None;
        if !show_result || result.is_err() {
            self.offline_review.forget();
        }
        if show_result {
            *status = Some(match result {
                Ok(Outcome::Saved) => {
                    self.saved_pin = service.device_pin();
                    "Device identity saved. Restore it manually after restarting.".into()
                }
                Ok(Outcome::Restore(bytes)) => match service.restore_device(bytes.as_slice()) {
                    Ok(()) => {
                        self.saved_pin = service.device_pin();
                        "Saved device identity restored.".into()
                    }
                    Err(error) => format!("{error} Your current device was kept."),
                },
                Ok(Outcome::Copy(reply)) => match reply {
                    Reply::Saved(Slot::Draft) => {
                        "Draft copy saved locally. Sending or leaving will keep this copy.".into()
                    }
                    Reply::Saved(Slot::Chat) => {
                        "Chat copy saved locally. Later messages and receipts won’t change it."
                            .into()
                    }
                    Reply::Review(slot, binding) => {
                        self.recovery = Some(Recovery::Review(slot, binding));
                        "Review the original devices before showing this copy.".into()
                    }
                    Reply::Visible(binding, content) => {
                        self.recovery = Some(Recovery::Visible(binding, content, 0));
                        "Offline · Read only".into()
                    }
                    Reply::Deleted => {
                        self.recovery = None;
                        "Saved copy and its vault key deleted.".into()
                    }
                },
                Err(error) => error,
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
    async fn a_failed_copy_or_device_replacement_retires_the_offline_comparison() {
        let runtime = Handle::current();
        let mut service = Service::new(&runtime);
        let pin = service.device_pin().unwrap();
        let binding = Binding {
            room: [1; 32],
            local_pin: pin,
            peer_pin: [2; 32],
        };
        let (mut identity, tx) = waiting(Operation::Copy(pin, Slot::Chat));
        identity.saved_pin = Some(pin);
        identity.offline_review = OfflineReview::Remembered(binding);
        assert!(tx.send(Err("storage unavailable".into())).is_ok());
        assert!(identity.poll(&mut service, &mut None, true));
        assert!(identity.offline_review.remembered().is_none());

        identity.offline_review = OfflineReview::Remembered(binding);
        service = Service::new(&runtime);
        identity.poll(&mut service, &mut None, true);
        assert!(identity.offline_review.remembered().is_none());
    }

    #[tokio::test]
    async fn cancelled_outbox_holds_vault_slot_until_worker_exits() {
        let mut identity = Identity::new(&Handle::current());
        let mut service = Service::new(&Handle::current());
        identity.saved_pin = service.device_pin();
        let (finish, wait) = tokio::sync::oneshot::channel::<()>();
        let worker = tokio::task::spawn_blocking(move || wait.blocking_recv());
        identity.track_cancelled_outbox(worker.abort_handle());
        assert!(identity.start(Operation::Restore, &service).is_err());
        assert!(
            identity
                .copy(&service, Request::Inspect(Slot::Draft))
                .is_err()
        );
        assert!(!identity.poll(&mut service, &mut None, true));
        finish.send(()).unwrap();
        worker.await.unwrap().unwrap();
        assert!(identity.poll(&mut service, &mut None, false));
        assert!(identity.background_notice().is_none());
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
    async fn recovery_requires_saved_device_and_drops_late_plaintext() {
        let runtime = Handle::current();
        for slot in [Slot::Draft, Slot::Chat] {
            for (hide, cancel, switch) in [
                (true, false, false),
                (false, true, false),
                (false, false, true),
                (false, false, false),
            ] {
                let mut service = Service::new(&runtime);
                let pin = service.device_pin().unwrap();
                let mut fresh = Identity::new(&runtime);
                assert!(fresh.copy(&service, Request::Inspect(slot)).is_err());
                assert!(fresh.pending.is_none());
                let (mut identity, send) = waiting(Operation::Copy(pin, slot));
                identity.saved_pin = Some(pin);
                let mut status = None;
                if cancel {
                    identity.discard_result();
                }
                if switch {
                    service = Service::new(&runtime);
                }
                assert!(!identity.poll(&mut service, &mut status, !hide));
                let binding = Binding {
                    room: [1; 32],
                    local_pin: pin,
                    peer_pin: [2; 32],
                };
                let text = Zeroizing::new("local only".to_owned());
                let content = match slot {
                    Slot::Draft => Content::Draft(text),
                    Slot::Chat => Content::Chat(vec![iarsee_delivery::transcript::Line {
                        source: iarsee_delivery::transcript::Source::Peer,
                        text,
                    }]),
                };
                assert!(
                    send.send(Ok(Outcome::Copy(Reply::Visible(binding, content))))
                        .is_ok()
                );
                assert!(identity.poll(&mut service, &mut status, true));
                assert_eq!(identity.recovery.is_some(), !(hide || cancel || switch));
                assert_eq!(status.is_some(), identity.recovery.is_some());
                assert!(service.session_binding().is_none());
                identity.discard_result();
                assert!(identity.recovery.is_none());
            }
        }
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
                assert!(!identity.saved(&service));
                assert_eq!(service.fingerprint(), original);
                assert!(status.is_none());
            } else {
                assert!(identity.saved(&service));
                assert_eq!(service.fingerprint(), saved.fingerprint());
                assert!(status.is_some());
            }
        }
    }
}
