//! Local directory only. The coordinator supplies a dedicated private store
//! and live authority; neither an IRC connection nor a profile implies a role.
use super::*;
use iarsee_private_store::Store;
use iarsee_room_core::{
    MemberId,
    community::{Directory, MAX_NAME_BYTES, Role},
    printable,
};
use std::sync::Arc;
use zeroize::Zeroizing;

// The desktop still starts without a live groups::bridge::Host. Enable this
// together with the authenticated group worker's startup and teardown hooks.
// Until then there is no production constructor for a bound Session.
#[cfg(test)]
pub(super) mod authority;
mod flow;
#[cfg(test)]
mod tests;
use flow::{Action, ButtonKey, CHANGED, FAILED, LOCKED, Loaded, Review, Slot, button_key};
use flow::{Authority, Policy};
use std::sync::atomic::{AtomicBool, Ordering};

type Open = Arc<dyn Fn() -> Result<Store, String> + Send + Sync>;

/// Sole owner of the UI endpoint. A pending job cannot extend its lifetime.
pub(super) struct Session(Work);

impl Drop for Session {
    fn drop(&mut self) {
        self.0.closed.store(true, Ordering::Release);
        // Never wait on private storage from GPUI. A job already holding a
        // lease may finish; no queued open or late publication may reuse it.
        if let Ok(mut slot) = self.0.authority.try_write() {
            *slot = None;
        }
    }
}

/// Both callbacks are dedicated to `actor` and run on a blocking worker.
/// Provisioning holds an authority read lease; never update the roster or
/// UI from that callback.
#[derive(Clone)]
struct Work {
    actor: MemberId,
    authority: Authority,
    closed: Arc<AtomicBool>,
    /// Existing-only authenticated store. Never create on restore or edit.
    open: Open,
    /// Explicit first setup only. Refuse foreign or interrupted stores.
    provision: Option<Open>,
}

struct SessionStore {
    store: Store,
    closed: Arc<AtomicBool>,
}

impl Slot for SessionStore {
    type Bytes = Zeroizing<Vec<u8>>;

    fn read(&self) -> Result<Option<(u64, Self::Bytes)>, &'static str> {
        if self.closed.load(Ordering::Acquire) {
            return Err(LOCKED);
        }
        Ok(self
            .store
            .read()
            .map_err(|_| FAILED)?
            .map(|(revision, bytes)| (revision, Zeroizing::new(bytes))))
    }

    fn save(&mut self, expected: u64, directory: &Directory) -> Result<u64, &'static str> {
        let bytes = Zeroizing::new(directory.private_snapshot());
        if self.closed.load(Ordering::Acquire) {
            return Err(LOCKED);
        }
        self.store
            .commit(expected, &bytes)
            .map_err(|error| match error {
                iarsee_private_store::Error::Conflict { .. } => CHANGED,
                _ => "The save may have completed. Reopen the directory to check.",
            })
    }
}

impl Work {
    fn current(&self) -> Option<Arc<Policy>> {
        if self.closed.load(Ordering::Acquire) {
            return None;
        }
        self.authority
            .try_read()
            .ok()?
            .as_ref()
            .filter(|p| p.permits_open(self.actor))
            .cloned()
    }

    fn run(&self, review: Review) -> Result<Loaded, &'static str> {
        let open = |callback: &Open| {
            if self.closed.load(Ordering::Acquire) {
                return Err(LOCKED);
            }
            Ok(SessionStore {
                store: callback().map_err(|_| FAILED)?,
                closed: self.closed.clone(),
            })
        };
        review.run(
            self.actor,
            &self.authority,
            || open(&self.open),
            || open(self.provision.as_ref().ok_or(LOCKED)?),
        )
    }
}

#[derive(Default)]
pub(super) struct Manager {
    session: Option<Session>,
    loaded: Option<Loaded>,
    epoch: Arc<()>,
    input: Option<Entity<InputState>>,
    query: Option<String>,
    review: Option<Review>,
    displayed: Option<Arc<Policy>>,
    status: &'static str,
    busy: bool,
}

impl Manager {
    /// Leave unbound while no independent authority is available.
    pub(super) fn new(session: Option<Session>) -> Self {
        Self {
            session,
            ..Self::default()
        }
    }

    /// Overlay dismissal or identity teardown ends the binding. Reopening
    /// requires another independently authenticated group session.
    pub(super) fn invalidate(&mut self) {
        *self = Self::default();
    }

    fn reset_view(&mut self) {
        *self = Self::new(self.session.take());
    }

    fn refresh(&mut self) -> Option<Arc<Policy>> {
        let next = self.session.as_ref().and_then(|s| s.0.current());
        if self
            .displayed
            .as_ref()
            .is_some_and(|old| !next.as_ref().is_some_and(|new| Arc::ptr_eq(old, new)))
        {
            self.reset_view();
        }
        self.displayed = next.clone();
        next
    }
}

impl Iarsee {
    fn community_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let m = &mut self.community;
        let (Some(session), Some(policy)) =
            (m.session.as_ref().map(|s| s.0.clone()), m.displayed.clone())
        else {
            return;
        };
        m.epoch = Arc::new(());
        m.status = "";
        if action == Action::Cancel {
            m.review = None;
            return;
        }
        if action != Action::Confirm {
            if m.review.is_some() || (action == Action::Create && session.provision.is_none()) {
                return;
            }
            let value = m
                .input
                .as_ref()
                .map(|i| i.read(cx).value())
                .unwrap_or_default();
            if action == Action::Search {
                if value.is_empty() {
                    m.query = None;
                } else if printable(&value, MAX_NAME_BYTES) {
                    m.query = Some(value.to_string());
                } else {
                    m.status = "Use one line of text, up to 80 UTF-8 bytes.";
                }
                return;
            }
            match Review::prepare(policy, m.loaded.as_ref(), action, &value) {
                Ok(review) => m.review = Some(review),
                Err(reason) => m.status = reason,
            }
            return;
        }
        let Some(review) = m.review.take() else {
            return;
        };
        let restoring = review.action == Action::Load;
        m.reset_view();
        m.displayed = Some(policy);
        m.busy = true;
        let epoch = m.epoch.clone();
        let task = cx
            .background_executor()
            .spawn(async move { session.run(review) });
        cx.spawn_in(window, async move |weak, cx| {
            let result = task.await;
            Self::update_host(&weak, cx, |this, _, cx| {
                let m = &mut this.community;
                if !Arc::ptr_eq(&epoch, &m.epoch) {
                    return;
                }
                let current = m.refresh();
                if !Arc::ptr_eq(&epoch, &m.epoch) {
                    cx.notify();
                    return;
                }
                m.busy = false;
                match result {
                    Ok(loaded) if current.is_some_and(|p| Arc::ptr_eq(&p, &loaded.policy)) => {
                        m.loaded = Some(loaded);
                        m.status = if restoring {
                            "Restored with current permissions."
                        } else {
                            "Saved privately."
                        };
                    }
                    Ok(_) => m.status = LOCKED,
                    Err(reason) => m.status = reason,
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn community_button(
        &self,
        id: impl Into<ElementId>,
        label: &'static str,
        action: Action,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let t = &self.ws.theme;
        let hover = t.border;
        let (focus, focus_text) = (t.accent, t.bg);
        let epoch = self.community.epoch.clone();
        let activate = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            if this.overlay != Some(Overlay::Community)
                || this.creator_storage.blocking()
                || this.file_pending()
                || this.menu.is_some()
                || this.ws.results.is_some()
                || this.community.busy
                || !Arc::ptr_eq(&epoch, &this.community.epoch)
            {
                return;
            }
            window.focus(&this.panel_focus, cx);
            if this.community.refresh().is_some() && Arc::ptr_eq(&epoch, &this.community.epoch) {
                this.community_action(action, window, cx);
            }
            cx.notify();
        };
        let keyboard = activate.clone();
        row()
            .id(id)
            .tab_index(0)
            .tab_stop(true)
            .focus(move |s| s.bg(rgb(focus)).text_color(rgb(focus_text)))
            .cursor_pointer()
            .px_2()
            .py_1()
            .rounded(px(2.))
            .bg(rgb(t.raised))
            .hover(move |s| s.bg(rgb(hover)))
            .text_size(px(12.))
            .text_color(rgb(t.text))
            .child(label)
            .capture_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                let key = &event.keystroke;
                let m = &key.modifiers;
                let decision = button_key(
                    key.key.as_str(),
                    m.control || m.alt || m.platform || m.shift,
                    event.is_held,
                );
                if decision == ButtonKey::Pass {
                    return;
                }
                window.prevent_default();
                cx.stop_propagation();
                if decision == ButtonKey::Activate {
                    keyboard(this, window, cx);
                }
            }))
            .on_click(cx.listener(move |this, _, window, cx| activate(this, window, cx)))
    }

    pub(super) fn community_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let mut panel = col().flex_none().gap_2().child(self.panel_note(
            "Private directory on this device. Editing a listing does not change room access.",
        ));
        let Some(policy) = self.community.refresh() else {
            return panel.child(self.panel_note(LOCKED));
        };
        if self.community.busy {
            return panel.child(self.panel_note("Checking private storage…"));
        }
        let role = match policy.membership.role {
            Role::Owner => "Owner",
            Role::Moderator => "Moderator",
            Role::Member => "Member",
        };
        panel = panel
            .child(tag(
                format!(
                    "{role} · Policy generation {}",
                    policy.membership.generation
                ),
                self.ws.theme.accent,
            ))
            .child(self.panel_note(
                "Tab moves between controls. Enter or Space activates a focused button.",
            ));
        if let Some(review) = &self.community.review {
            let label = match review.action {
                Action::Load => "Confirm restore",
                Action::Create => "Confirm setup",
                Action::Remove(_) => "Confirm removal",
                _ => "Confirm change",
            };
            let id = policy.actor.0.0;
            let channel = match review.action {
                Action::Add(id) | Action::RenameChannel(id) | Action::Remove(id) => {
                    Some(self.panel_note(format!("Channel ID: {:032x}", u128::from_be_bytes(id.0))))
                }
                _ => None,
            };
            return panel
                .child(self.panel_note(format!("Community ID: {:032x}", u128::from_be_bytes(id))))
                .children(channel)
                .child(self.panel_note(review.summary.clone()))
                .child(
                    row()
                        .gap_2()
                        .flex_wrap()
                        .child(self.community_button(
                            "community-cancel",
                            "Cancel",
                            Action::Cancel,
                            cx,
                        ))
                        .child(self.community_button(
                            "community-confirm",
                            label,
                            Action::Confirm,
                            cx,
                        )),
                );
        }
        if !self.community.status.is_empty() {
            panel = panel.child(self.panel_note(self.community.status));
        }
        panel = panel.child(self.community_button(
            "community-load",
            "Review restore…",
            Action::Load,
            cx,
        ));
        let access = policy.access();
        if self.community.loaded.is_none()
            && (!self
                .community
                .session
                .as_ref()
                .is_some_and(|s| s.0.provision.is_some())
                || Directory::authorize_creation(&access).is_err())
        {
            return panel;
        }
        let input = self
            .community
            .input
            .get_or_insert_with(|| {
                cx.new(|cx| InputState::new(window, cx).placeholder("Search or enter a new name"))
            })
            .clone();
        let Some(loaded) = &self.community.loaded else {
            return panel
                .child(self.panel_field("New community name", Some("Up to 80 UTF-8 bytes"), &input))
                .child(self.community_button(
                    "community-create",
                    "Review setup…",
                    Action::Create,
                    cx,
                ));
        };
        let dir = &loaded.directory;
        let Ok(name) = dir.name(&access) else {
            return panel.child(self.panel_note(LOCKED));
        };
        let Ok(channels) = dir.channels(&access, self.community.query.as_deref()) else {
            return panel.child(self.panel_note(LOCKED));
        };
        panel = panel.child(tag(name.to_owned(), self.ws.theme.accent));
        let owner = policy.membership.role == Role::Owner;
        let mut tools = row().flex_wrap().gap_2().child(self.community_button(
            "community-search",
            "Search",
            Action::Search,
            cx,
        ));
        if owner
            && policy
                .grant(access.actor.0)
                .is_some_and(|g| g.capabilities.rename)
        {
            tools = tools.child(self.community_button(
                "community-rename",
                "Rename community",
                Action::Rename,
                cx,
            ));
        }
        if let Some(g) = access
            .grants
            .iter()
            .find(|g| dir.can_add(&access, g.channel))
        {
            tools = tools.child(self.community_button(
                "community-add",
                "Add channel",
                Action::Add(g.channel),
                cx,
            ));
        }
        panel = panel.child(self.panel_input(&input)).child(tools)
            .child(self.panel_note("Clear the field and search to show all visible channels. Names use up to 80 UTF-8 bytes."));
        if channels.is_empty() {
            return panel.child(self.panel_note("No visible channels match."));
        }
        for (i, channel) in channels.iter().enumerate() {
            let Some(g) = policy.grant(channel.id) else {
                continue;
            };
            let mut line = row()
                .gap_2()
                .flex_wrap()
                .child(self.panel_note(channel.name.clone()));
            if policy.membership.role != Role::Member && g.capabilities.rename {
                line = line.child(self.community_button(
                    ("channel-rename", i),
                    "Rename",
                    Action::RenameChannel(channel.id),
                    cx,
                ));
            }
            if owner && g.capabilities.remove {
                line = line.child(self.community_button(
                    ("channel-remove", i),
                    "Remove…",
                    Action::Remove(channel.id),
                    cx,
                ));
            }
            panel = panel.child(line);
        }
        panel
    }
}
