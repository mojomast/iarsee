//! Local directory only. The coordinator supplies a dedicated private store
//! and live authority; neither an IRC connection nor a profile implies a role.
use super::*;
use iarsee_private_store::Store;
use iarsee_room_core::{
    MemberId, RoomId,
    community::{Access, ChannelGrant, Directory, Edit, HostMembership, MAX_NAME_BYTES, Role},
    printable,
};
use std::sync::{Arc, RwLock};
use zeroize::Zeroizing;

const LOCKED: &str = "Current community access is unavailable. Refresh membership to continue.";
const FAILED: &str = "Could not verify the private directory. Reopen it before making changes.";
const CHANGED: &str = "The directory changed. Reload and review the current names.";
const DENIED: &str = "This change is unavailable. Check your permissions and directory limits.";

/// Publish a fresh Arc on every verified policy change, None immediately on
/// revocation or uncertain freshness. Never republish an expired Arc. Notify
/// the window and invalidate the manager when replacing the policy.
pub(super) struct Policy {
    pub actor: MemberId,
    pub membership: HostMembership,
    pub grants: Vec<ChannelGrant>,
}

impl Policy {
    fn access(&self) -> Access<'_> {
        Access {
            actor: self.actor,
            host: Some(self.membership),
            grants: &self.grants,
        }
    }
}

pub(super) type Authority = Arc<RwLock<Option<Arc<Policy>>>>;

#[derive(Clone)]
struct Session {
    authority: Authority,
    open: Arc<dyn Fn() -> Result<Store, String> + Send + Sync>,
}

struct Loaded {
    revision: u64,
    directory: Option<Directory>,
    policy: Arc<Policy>,
}

#[derive(Clone, Copy)]
enum Action {
    Load,
    Search,
    Create,
    Rename,
    Add(RoomId),
    RenameChannel(RoomId),
    Review(RoomId),
    Remove(RoomId),
    Cancel,
}

impl Session {
    fn current(&self) -> Option<Arc<Policy>> {
        self.authority.try_read().ok()?.as_ref().cloned()
    }

    // Blocking worker only. Read the authenticated record again, check the
    // exact policy under a read lease and hold it through compare-and-swap.
    fn run(
        &self,
        policy: Arc<Policy>,
        expected: u64,
        action: Action,
        text: String,
    ) -> Result<Loaded, &'static str> {
        let mut store = (self.open)().map_err(|_| FAILED)?;
        let record = store
            .read()
            .map_err(|_| FAILED)?
            .map(|(revision, bytes)| (revision, Zeroizing::new(bytes)));
        let lease = self.authority.read().map_err(|_| LOCKED)?;
        if !lease.as_ref().is_some_and(|p| Arc::ptr_eq(p, &policy)) {
            return Err(LOCKED);
        }
        let access = policy.access();
        let (mut revision, mut directory) = match record {
            Some((revision, bytes)) => (
                revision,
                Some(Directory::restore_authenticated(&access, &bytes).map_err(|_| FAILED)?),
            ),
            None => {
                Directory::authorize_creation(&access).map_err(|_| LOCKED)?;
                (0, None)
            }
        };
        if !matches!(action, Action::Load) {
            if revision != expected {
                return Err(CHANGED);
            }
            match action {
                Action::Create if directory.is_none() => {
                    directory = Some(Directory::create(&access, &text).map_err(|_| DENIED)?);
                }
                _ => {
                    let dir = directory.as_mut().ok_or(CHANGED)?;
                    match action {
                        Action::Rename => dir.rename(&access, &text),
                        Action::Add(id) => dir.edit(&access, id, Edit::Add(&text)),
                        Action::RenameChannel(id) => dir.edit(&access, id, Edit::Rename(&text)),
                        Action::Remove(id) => dir.edit(&access, id, Edit::Remove),
                        _ => return Err(DENIED),
                    }
                    .map_err(|_| DENIED)?;
                }
            }
            let bytes = Zeroizing::new(directory.as_ref().ok_or(DENIED)?.private_snapshot());
            revision = store
                .commit(expected, &bytes)
                .map_err(|error| match error {
                    iarsee_private_store::Error::Conflict { .. } => CHANGED,
                    _ => "The save may have completed. Reopen the directory to check.",
                })?;
        }
        Ok(Loaded {
            revision,
            directory,
            policy,
        })
    }
}

#[derive(Default)]
pub(super) struct Manager {
    session: Option<Session>,
    loaded: Option<Loaded>,
    epoch: Arc<()>,
    input: Option<Entity<InputState>>,
    query: Option<String>,
    review: Option<RoomId>,
    status: &'static str,
    busy: bool,
}

impl Manager {
    pub(super) fn new() -> Self {
        Self::default()
    }

    /// Supply a dedicated, already provisioned store opener for this actor
    /// and community. Never share the rooms or personal layout snapshot.
    pub(super) fn bind(
        &mut self,
        authority: Authority,
        open: impl Fn() -> Result<Store, String> + Send + Sync + 'static,
    ) {
        *self = Self {
            session: Some(Session {
                authority,
                open: Arc::new(open),
            }),
            ..Self::default()
        };
    }

    /// Call on overlay dismissal, including keyboard navigation. On sign-out
    /// also revoke authority and drop the whole manager.
    pub(super) fn invalidate(&mut self) {
        *self = Self {
            session: self.session.take(),
            ..Self::default()
        };
    }

    fn current(&self) -> Option<Arc<Policy>> {
        self.session.as_ref()?.current()
    }
}

impl Iarsee {
    fn community_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let m = &mut self.community;
        let (Some(session), Some(policy)) = (m.session.clone(), m.current()) else {
            m.invalidate();
            return;
        };
        m.epoch = Arc::new(());
        let mut text = String::new();
        let mut revision = 0;
        if !matches!(action, Action::Load) {
            let Some(loaded) = m
                .loaded
                .as_ref()
                .filter(|l| Arc::ptr_eq(&l.policy, &policy))
            else {
                m.invalidate();
                return;
            };
            revision = loaded.revision;
            match action {
                Action::Review(id) => {
                    m.review = Some(id);
                    return;
                }
                Action::Cancel => {
                    m.review = None;
                    return;
                }
                Action::Remove(id) if m.review == Some(id) => {}
                Action::Remove(_) => return,
                _ => {
                    let Some(input) = &m.input else { return };
                    let value = input.read(cx).value();
                    if value.is_empty() && matches!(action, Action::Search) {
                        m.query = None;
                        m.status = "";
                        return;
                    }
                    if !printable(&value, MAX_NAME_BYTES) {
                        m.status = "Use one line of text, up to 80 UTF-8 bytes.";
                        return;
                    }
                    text = value.to_string();
                    if matches!(action, Action::Search) {
                        m.query = Some(text);
                        m.status = "";
                        return;
                    }
                }
            }
        }
        m.invalidate();
        m.busy = true;
        let epoch = m.epoch.clone();
        let task = cx
            .background_executor()
            .spawn(async move { session.run(policy, revision, action, text) });
        cx.spawn_in(window, async move |weak, cx| {
            let result = task.await;
            Self::update_host(&weak, cx, |this, _, cx| {
                let m = &mut this.community;
                if !Arc::ptr_eq(&epoch, &m.epoch) {
                    return;
                }
                m.busy = false;
                match result {
                    Ok(loaded) if m.current().is_some_and(|p| Arc::ptr_eq(&p, &loaded.policy)) => {
                        m.loaded = Some(loaded);
                        m.status = if matches!(action, Action::Load) {
                            ""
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
        let epoch = self.community.epoch.clone();
        row()
            .id(id)
            .cursor_pointer()
            .px_2()
            .py_1()
            .rounded(px(2.))
            .bg(rgb(t.raised))
            .hover(move |s| s.bg(rgb(hover)))
            .text_size(px(12.))
            .text_color(rgb(t.text))
            .child(label)
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.overlay != Some(Overlay::Community)
                    || this.creator_storage.blocking()
                    || this.ws.results.is_some()
                    || this.community.busy
                    || !Arc::ptr_eq(&epoch, &this.community.epoch)
                {
                    return;
                }
                window.focus(&this.panel_focus, cx);
                this.community_action(action, window, cx);
                cx.notify();
            }))
    }

    pub(super) fn community_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let mut panel = col().flex_none().gap_2().child(self.panel_note(
            "Private directory on this device. Editing a listing does not change room access.",
        ));
        if self.community.busy {
            return panel.child(self.panel_note("Checking private storage…"));
        }
        let Some(policy) = self.community.current() else {
            self.community.invalidate();
            return panel.child(self.panel_note(LOCKED));
        };
        if self
            .community
            .loaded
            .as_ref()
            .is_some_and(|l| !Arc::ptr_eq(&l.policy, &policy))
        {
            self.community.invalidate();
        }
        if !self.community.status.is_empty() {
            panel = panel.child(self.panel_note(self.community.status));
        }
        panel =
            panel.child(self.community_button("community-load", "Open / reload", Action::Load, cx));
        let Some(loaded) = &self.community.loaded else {
            return panel;
        };
        let input = self
            .community
            .input
            .get_or_insert_with(|| {
                cx.new(|cx| InputState::new(window, cx).placeholder("Search or enter a new name"))
            })
            .clone();
        let Some(dir) = &loaded.directory else {
            return panel
                .child(self.panel_input(&input))
                .child(self.community_button(
                    "community-create",
                    "Create community",
                    Action::Create,
                    cx,
                ));
        };
        let access = policy.access();
        let Ok(name) = dir.name(&access) else {
            return panel.child(self.panel_note(LOCKED));
        };
        let Ok(channels) = dir.channels(&access, self.community.query.as_deref()) else {
            return panel.child(self.panel_note(LOCKED));
        };
        panel = panel.child(tag(name.to_owned(), self.ws.theme.accent));
        if let Some(id) = self.community.review {
            if let Some(channel) = channels.iter().find(|c| c.id == id) {
                panel = panel
                    .child(self.panel_note(format!(
                        "Remove “{}” from the directory permanently?",
                        channel.name
                    )))
                    .child(self.community_button(
                        "community-remove",
                        "Confirm removal",
                        Action::Remove(id),
                        cx,
                    ));
            }
            return panel.child(self.community_button(
                "community-cancel",
                "Cancel",
                Action::Cancel,
                cx,
            ));
        }
        let owner = policy.membership.role == Role::Owner;
        let mut tools = row().flex_wrap().gap_2().child(self.community_button(
            "community-search",
            "Search",
            Action::Search,
            cx,
        ));
        if owner
            && access
                .grants
                .iter()
                .any(|g| g.channel == access.actor.0 && g.capabilities.rename)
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
            let Some(g) = access.grants.iter().find(|g| g.channel == channel.id) else {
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
                    Action::Review(channel.id),
                    cx,
                ));
            }
            panel = panel.child(line);
        }
        panel
    }
}
