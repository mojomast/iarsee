//! Serialize device, protected copy, layout, outbox and definition storage.
use super::outbox::OfflineReview;
use crate::{
    native::Service,
    peers::identity::{
        copies::{self, Content, Reply, Request, Slot},
        native_store, room_layout,
    },
};
use iarsee_delivery::Binding;
use iarsee_workspaces::PersonalLayout;
use tokio::{
    runtime::Handle,
    sync::oneshot::{self, Receiver, error::TryRecvError},
    task::AbortHandle,
};
use zeroize::Zeroizing;

#[derive(Clone, Copy)]
pub(super) enum Operation {
    Save,
    Restore,
    Copy([u8; 32], Slot),
    LoadLayout([u8; 32]),
    SaveLayout([u8; 32]),
    ClearLayout([u8; 32]),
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
    Layout(u64, Option<PersonalLayout>),
}

struct Pending {
    operation: Operation,
    result: Receiver<Result<Outcome, String>>,
    discarded: bool,
}

// Only Rooms requests deliver a result here. The other workers retain the
// same slot until they exit, even if their requesting view has gone away.
enum StorageJob {
    Rooms(Pending),
    CancelledOutbox(AbortHandle),
    Definition(AbortHandle),
}

pub(super) struct Identity {
    runtime: Handle,
    pending: Option<StorageJob>,
    saved_pin: Option<[u8; 32]>,
    layout_result: Option<(u64, Option<PersonalLayout>)>,
    pub(super) offline_review: OfflineReview,
    pub(super) recovery: Option<Recovery>,
}

impl Identity {
    pub(super) fn new(runtime: &Handle) -> Self {
        Self {
            runtime: runtime.clone(),
            pending: None,
            saved_pin: None,
            layout_result: None,
            offline_review: OfflineReview::default(),
            recovery: None,
        }
    }

    fn active_operation(&self) -> Option<Operation> {
        match self.pending.as_ref()? {
            StorageJob::Rooms(p) if !p.discarded => Some(p.operation),
            _ => None,
        }
    }

    pub(super) fn busy(&self) -> Option<&'static str> {
        Some(match self.active_operation()? {
            Operation::Copy(..) => {
                "Opening protected storage… Closing this view ignores the result. A save or deletion may still finish."
            }
            Operation::LoadLayout(_) => {
                "Reading your saved room layout… Stop waiting or close Rooms to ignore the result."
            }
            Operation::SaveLayout(_) => {
                "Saving your room layout… If you stop waiting or close Rooms, the save may still complete."
            }
            Operation::ClearLayout(_) => {
                "Clearing your saved room layout… If you stop waiting or close Rooms, the layout may still be cleared."
            }
            Operation::Save => {
                "Saving identity… If you stop waiting or close Rooms, the save may still complete."
            }
            Operation::Restore => {
                "Reading saved identity… Stop waiting or close Rooms to keep your current device and ignore the result."
            }
        })
    }

    pub(super) fn track_cancelled_outbox(&mut self, task: AbortHandle) {
        debug_assert!(self.pending.is_none());
        self.pending = Some(StorageJob::CancelledOutbox(task));
    }

    pub(super) fn reserve_definition_job(&mut self, job: AbortHandle) -> Result<(), String> {
        // The creator can receive its result before the next Rooms poll.
        // Leave Rooms results and outbox cleanup to their regular poll.
        if matches!(&self.pending, Some(StorageJob::Definition(task)) if task.is_finished()) {
            self.pending = None;
        }
        if self.pending.is_some() {
            return Err("Wait for the previous storage request to finish.".into());
        }
        self.pending = Some(StorageJob::Definition(job));
        Ok(())
    }

    pub(super) fn background_notice(&self) -> Option<&'static str> {
        let pending = match self.pending.as_ref()? {
            StorageJob::Definition(_) => return Some("Working with protected definition storage…"),
            StorageJob::CancelledOutbox(_) => {
                return Some(
                    "Waiting for the previous outbox operation to finish. Its result will be ignored.",
                );
            }
            StorageJob::Rooms(p) if p.discarded => p,
            StorageJob::Rooms(_) => return None,
        };
        Some(match pending.operation {
            Operation::Copy(..) => {
                "The storage request is still running. Its result will be ignored."
            }
            Operation::LoadLayout(_) => "The pending layout read will be ignored.",
            Operation::SaveLayout(_) | Operation::ClearLayout(_) => {
                "The layout change may still complete. Read the saved layout again to check it."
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
        self.layout_result = None;
        self.offline_review.forget();
        // Stopping the wait releases setup, but the OS call still owns the only vault slot.
        if self.pending.is_some() {
            return Err(
                "Wait for the previous storage request to finish before saving or restoring."
                    .into(),
            );
        }
        let (send, result) = oneshot::channel::<Result<Outcome, String>>();
        match operation {
            Operation::Copy(..) => return Err("A protected copy request is required.".into()),
            Operation::LoadLayout(_) | Operation::SaveLayout(_) | Operation::ClearLayout(_) => {
                return Err("A room layout request is required.".into());
            }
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
        self.pending = Some(StorageJob::Rooms(Pending {
            operation,
            result,
            discarded: false,
        }));
        Ok(())
    }

    pub(super) fn saved_owner(&self, service: &Service) -> Option<[u8; 32]> {
        self.saved_pin
            .filter(|&pin| service.device_pin() == Some(pin))
    }

    pub(super) fn saved(&self, service: &Service) -> bool {
        self.saved_owner(service).is_some()
    }

    pub(super) fn active_copy(&self) -> Option<Slot> {
        match self.active_operation()? {
            Operation::Copy(_, slot) => Some(slot),
            _ => None,
        }
    }

    pub(super) fn copy(&mut self, service: &Service, request: Request) -> Result<(), String> {
        self.layout_result = None;
        if !self.saved(service) || matches!(&request, Request::Delete(..)) {
            self.offline_review.forget();
        }
        let pin = self
            .saved_owner(service)
            .ok_or("Save or restore this device in LAN Rooms before using protected copies.")?;
        let slot = request.slot();
        self.storage_job(Operation::Copy(pin, slot), move || {
            copies::run(pin, request).map(Outcome::Copy)
        })
    }

    fn storage_job(
        &mut self,
        operation: Operation,
        work: impl FnOnce() -> Result<Outcome, String> + Send + 'static,
    ) -> Result<(), String> {
        if self.pending.is_some() {
            return Err("Wait for the previous storage request to finish.".into());
        }
        let (send, result) = oneshot::channel();
        self.runtime.spawn_blocking(move || {
            let _ = send.send(work());
        });
        self.pending = Some(StorageJob::Rooms(Pending {
            operation,
            result,
            discarded: false,
        }));
        Ok(())
    }

    fn layout_pin(&mut self, service: &Service) -> Result<[u8; 32], String> {
        self.layout_result = None;
        self.saved_owner(service).ok_or_else(|| {
            self.offline_review.forget();
            "Save or restore this device in LAN Rooms before using saved layouts.".into()
        })
    }

    pub(super) fn load_layout(&mut self, service: &Service) -> Result<(), String> {
        let pin = self.layout_pin(service)?;
        self.storage_job(Operation::LoadLayout(pin), || {
            room_layout::load().map(|(revision, layout)| Outcome::Layout(revision, layout))
        })
    }

    pub(super) fn save_layout(
        &mut self,
        service: &Service,
        expected: u64,
        layout: Option<PersonalLayout>,
    ) -> Result<(), String> {
        let pin = self.layout_pin(service)?;
        let operation = if layout.is_some() {
            Operation::SaveLayout(pin)
        } else {
            Operation::ClearLayout(pin)
        };
        self.storage_job(operation, move || {
            room_layout::save(expected, layout).map(|revision| Outcome::Layout(revision, layout))
        })
    }

    // Rooms takes a successful result immediately after poll and decides how to use it.
    pub(super) fn take_layout(&mut self) -> Option<(u64, Option<PersonalLayout>)> {
        self.layout_result.take()
    }

    pub(super) fn discard_result(&mut self) {
        self.layout_result = None;
        self.recovery = None;
        if let Some(StorageJob::Rooms(pending)) = &mut self.pending {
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
        let saved = self.saved(service);
        if !saved || !requesting_view_visible {
            self.layout_result = None;
        }
        if !saved {
            self.offline_review.forget();
        }
        let pending = match &mut self.pending {
            Some(StorageJob::Rooms(pending)) => pending,
            Some(StorageJob::CancelledOutbox(task) | StorageJob::Definition(task)) => {
                if !task.is_finished() {
                    return false;
                }
                self.pending = None;
                return true;
            }
            None => return false,
        };
        // Reopening the view or switching back to the old pin cannot revive a result.
        pending.discarded |= !requesting_view_visible;
        let operation = pending.operation;
        if let Operation::Copy(pin, _)
        | Operation::LoadLayout(pin)
        | Operation::SaveLayout(pin)
        | Operation::ClearLayout(pin) = operation
        {
            pending.discarded |= !saved || self.saved_pin != Some(pin);
        }
        let result = match pending.result.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Closed) => Err("Device storage is unavailable.".into()),
        };
        let show_result = !pending.discarded;
        self.pending = None;
        if !show_result || result.is_err() {
            self.layout_result = None;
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
                        "Saved the draft as it was when you chose Save. Later edits are only in the composer and will be lost on Leave.".into()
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
                Ok(Outcome::Layout(revision, layout)) => {
                    self.layout_result = Some((revision, layout));
                    match (operation, layout.is_some()) {
                        (Operation::LoadLayout(_), true) => "Saved room layout loaded.",
                        (Operation::LoadLayout(_), false) => "No saved room layout was found.",
                        (_, true) => "Room layout saved locally.",
                        (_, false) => "Saved room layout cleared.",
                    }
                    .into()
                }
                Err(error) => match operation {
                    Operation::LoadLayout(_) => {
                        format!("Could not read the saved room layout. {error}")
                    }
                    Operation::SaveLayout(_) => format!(
                        "Could not confirm the layout save. {error} Read the layout again before retrying."
                    ),
                    Operation::ClearLayout(_) => format!(
                        "Could not confirm the layout was cleared. {error} Read the layout again before retrying."
                    ),
                    _ => error,
                },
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
        identity.pending = Some(StorageJob::Rooms(Pending {
            operation,
            result,
            discarded: false,
        }));
        (identity, send)
    }

    #[tokio::test]
    async fn definition_worker_holds_the_slot_until_exit_even_outside_rooms() {
        let runtime = Handle::current();
        let mut service = Service::new(&runtime);
        let owner = service.device_pin().unwrap();
        let mut identity = Identity::new(&runtime);
        assert_eq!(identity.saved_owner(&service), None);
        identity.saved_pin = Some(owner);
        assert_eq!(identity.saved_owner(&Service::new(&runtime)), None);

        let (started, ready) = oneshot::channel();
        let (finish, wait) = oneshot::channel::<()>();
        let worker = tokio::task::spawn_blocking(move || {
            started.send(()).unwrap();
            wait.blocking_recv()
        });
        identity
            .reserve_definition_job(worker.abort_handle())
            .unwrap();
        ready.await.unwrap();
        // Aborting a running blocking task cannot release its storage slot.
        worker.abort();
        identity.discard_result();
        let mut status = Some("Other view".into());
        assert!(!identity.poll(&mut service, &mut status, false));
        assert_eq!(identity.saved_owner(&service), Some(owner));
        assert!(identity.busy().is_none());
        assert!(identity.background_notice().unwrap().contains("definition"));
        assert!(
            identity
                .reserve_definition_job(worker.abort_handle())
                .is_err()
        );
        assert!(
            identity
                .storage_job(Operation::LoadLayout(owner), || unreachable!())
                .is_err()
        );
        finish.send(()).unwrap();
        worker.await.unwrap().unwrap();
        assert!(identity.poll(&mut service, &mut status, false));
        assert!(identity.background_notice().is_none());
        assert_eq!(status.as_deref(), Some("Other view"));
        assert!(!identity.poll(&mut service, &mut status, true));
    }

    #[tokio::test]
    async fn completed_definition_can_be_replaced_before_the_next_rooms_poll() {
        let mut identity = Identity::new(&Handle::current());
        let read = tokio::task::spawn_blocking(|| ());
        identity
            .reserve_definition_job(read.abort_handle())
            .unwrap();
        read.await.unwrap();

        let write = tokio::spawn(std::future::pending::<()>());
        identity
            .reserve_definition_job(write.abort_handle())
            .unwrap();
        assert!(
            identity
                .reserve_definition_job(write.abort_handle())
                .is_err()
        );
        write.abort();
        assert!(write.await.unwrap_err().is_cancelled());
    }

    #[tokio::test]
    async fn definition_reservation_never_replaces_running_or_cancelled_storage() {
        let (mut identity, result) = waiting(Operation::Restore);
        let mut service = Service::new(&Handle::current());
        let worker = tokio::spawn(std::future::pending::<()>());
        assert!(
            identity
                .reserve_definition_job(worker.abort_handle())
                .is_err()
        );
        identity.discard_result();
        assert!(
            identity
                .reserve_definition_job(worker.abort_handle())
                .is_err()
        );
        drop(result);
        assert!(
            identity
                .reserve_definition_job(worker.abort_handle())
                .is_err()
        );
        assert!(identity.poll(&mut service, &mut None, false));

        let outbox = tokio::spawn(std::future::pending::<()>());
        identity.track_cancelled_outbox(outbox.abort_handle());
        assert!(
            identity
                .reserve_definition_job(worker.abort_handle())
                .is_err()
        );
        outbox.abort();
        assert!(outbox.await.unwrap_err().is_cancelled());
        assert!(identity.poll(&mut service, &mut None, false));
        identity
            .reserve_definition_job(worker.abort_handle())
            .unwrap();
        worker.abort();
        assert!(worker.await.unwrap_err().is_cancelled());
        assert!(identity.poll(&mut service, &mut None, false));
        assert!(identity.pending.is_none());
    }

    #[tokio::test]
    async fn layout_results_are_explicit_and_taken_once_including_empty_layouts() {
        let mut service = Service::new(&Handle::current());
        let pin = service.device_pin().unwrap();
        let layout = Some(PersonalLayout::default());
        for (operation, revision, value, notice) in [
            (Operation::LoadLayout(pin), 0, None, "No saved"),
            (Operation::LoadLayout(pin), 7, layout, "loaded"),
            (Operation::SaveLayout(pin), 8, layout, "saved locally"),
            (Operation::ClearLayout(pin), 9, None, "cleared"),
        ] {
            let (mut identity, tx) = waiting(operation);
            identity.saved_pin = Some(pin);
            assert!(identity.busy().is_some());
            assert!(identity.active_copy().is_none());
            assert!(tx.send(Ok(Outcome::Layout(revision, value))).is_ok());
            assert!(identity.take_layout().is_none());
            let mut status = None;
            assert!(identity.poll(&mut service, &mut status, true));
            assert!(status.unwrap().contains(notice));
            assert_eq!(identity.take_layout(), Some((revision, value)));
            assert!(identity.take_layout().is_none());
            assert!(identity.recovery.is_none());
            assert!(identity.saved(&service));
        }
    }

    #[tokio::test]
    async fn cancelled_or_hidden_layout_writes_hold_the_slot_and_ignore_late_success() {
        let mut service = Service::new(&Handle::current());
        let pin = service.device_pin().unwrap();
        for (cancel, visible) in [(true, true), (false, false)] {
            let (mut identity, tx) = waiting(Operation::SaveLayout(pin));
            identity.saved_pin = Some(pin);
            let mut status = Some("Another view".into());
            assert!(identity.load_layout(&service).is_err());
            if cancel {
                identity.discard_result();
            }
            assert!(!identity.poll(&mut service, &mut status, visible));
            assert!(identity.busy().is_none());
            assert!(
                identity
                    .background_notice()
                    .unwrap()
                    .contains("may still complete")
            );
            assert!(identity.load_layout(&service).is_err());
            assert!(identity.save_layout(&service, 2, None).is_err());
            assert!(
                identity
                    .copy(&service, Request::Inspect(Slot::Chat))
                    .is_err()
            );
            assert!(identity.start(Operation::Restore, &service).is_err());
            assert!(
                tx.send(Ok(Outcome::Layout(3, Some(PersonalLayout::default()))))
                    .is_ok()
            );
            assert!(identity.poll(&mut service, &mut status, true));
            assert!(identity.background_notice().is_none());
            assert!(identity.take_layout().is_none());
            assert_eq!(status.as_deref(), Some("Another view"));
        }
    }

    #[tokio::test]
    async fn layout_requests_require_the_same_saved_device_through_completion() {
        let runtime = Handle::current();
        let mut original = Service::new(&runtime);
        let mut replacement = Service::new(&runtime);
        let mut fresh = Identity::new(&runtime);
        assert!(fresh.load_layout(&original).is_err());
        assert!(
            fresh
                .save_layout(&original, 0, Some(PersonalLayout::default()))
                .is_err()
        );
        assert!(fresh.pending.is_none());

        let pin = original.device_pin().unwrap();
        for saved_pin in [Some(pin), replacement.device_pin()] {
            let (mut identity, tx) = waiting(Operation::LoadLayout(pin));
            identity.saved_pin = saved_pin;
            let mut status = None;
            assert!(!identity.poll(&mut replacement, &mut status, true));
            identity.saved_pin = Some(pin);
            assert!(
                tx.send(Ok(Outcome::Layout(5, Some(PersonalLayout::default()))))
                    .is_ok()
            );
            assert!(identity.poll(&mut original, &mut status, true));
            assert!(identity.take_layout().is_none());
            assert!(status.is_none());
        }
    }

    #[tokio::test]
    async fn discard_and_failed_layout_writes_leave_no_result() {
        let mut service = Service::new(&Handle::current());
        let pin = service.device_pin().unwrap();
        let (mut identity, tx) = waiting(Operation::LoadLayout(pin));
        identity.saved_pin = Some(pin);
        assert!(tx.send(Ok(Outcome::Layout(3, None))).is_ok());
        assert!(identity.poll(&mut service, &mut None, true));
        identity.discard_result();
        assert!(identity.take_layout().is_none());

        let (mut identity, tx) = waiting(Operation::ClearLayout(pin));
        identity.saved_pin = Some(pin);
        let mut status = None;
        assert!(tx.send(Err("Revision changed.".into())).is_ok());
        assert!(identity.poll(&mut service, &mut status, true));
        assert!(status.unwrap().contains("Revision changed."));
        assert!(identity.take_layout().is_none());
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
        assert!(identity.load_layout(&service).is_err());
        assert!(identity.save_layout(&service, 0, None).is_err());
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
