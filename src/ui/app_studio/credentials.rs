//! Disposable editors. Review owns the exact operation; button callbacks
//! capture only its action and the Studio click token, never the key.
use super::*;
use crate::peers::identity::provider;
use zeroize::Zeroizing;

const ROUTE: &str = "/v1/chat/completions";
const MAX_URL: usize = 8 + 253 + ROUTE.len();
const MAX_KEY: usize = 4096;

fn valid_endpoint(text: &str) -> bool {
    if text.len() > MAX_URL || !text.is_ascii() {
        return false;
    }
    let Ok(url) = url::Url::parse(text) else {
        return false;
    };
    let Some(host) = url.domain() else {
        return false;
    };
    text == format!("https://{host}{ROUTE}")
        && host.contains('.')
        && host.split('.').all(|part| {
            (1..=63).contains(&part.len())
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

enum Change {
    Save(Zeroizing<String>),
    Remove,
}

#[derive(Default)]
enum Step {
    #[default]
    Closed,
    Endpoint(Entity<InputState>),
    Key(String, Entity<InputState>),
    Review(String, Change),
    Working,
    Finished,
}

#[derive(Default)]
pub(in crate::ui) struct Settings {
    step: Step,
    // Exiting cannot cancel a confirmed vault operation. Block another
    // submission until it finishes, even across a close and reopen.
    job: Option<Rc<()>>,
}

impl Settings {
    pub(super) fn busy(&self) -> bool {
        self.job.is_some()
    }

    pub(in crate::ui) fn clear(&mut self) {
        self.step = Step::Closed;
    }

    fn editor(&self) -> Option<&Entity<InputState>> {
        match &self.step {
            Step::Endpoint(field) | Step::Key(_, field) => Some(field),
            _ => None,
        }
    }

    fn finish(&mut self, job: &Rc<()>) -> bool {
        if !self
            .job
            .as_ref()
            .is_some_and(|current| Rc::ptr_eq(current, job))
        {
            return false;
        }
        self.job = None;
        if matches!(self.step, Step::Working) {
            self.step = Step::Finished;
        }
        true
    }
}

#[derive(Clone, Copy)]
enum Action {
    EnterKey,
    ReviewRemoval,
    ReviewSave,
    Confirm,
    Reset,
}

impl Iarsee {
    pub(super) fn begin_credentials(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.studio_active() || !self.app_studio.on_canvas() {
            return;
        }
        self.app_studio.pane = Pane::Credentials;
        self.app_studio.click_token = Rc::new(());
        self.app_studio.credentials.clear();
        if self.app_studio.credentials.job.is_some() {
            self.app_studio.status = Ok("Waiting for the previous vault operation.");
            window.focus(&self.panel_focus, cx);
        } else {
            self.credential_editor(None, window, cx);
        }
        self.dialog_scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    fn credential_editor(
        &mut self,
        endpoint: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let masked = endpoint.is_some();
        let input = cx.new(|cx| InputState::new(window, cx).masked(masked));
        cx.subscribe_in(&input, window, move |this, field, event, window, cx| {
            if !matches!(event, InputEvent::Change)
                || !matches!(this.app_studio.pane, Pane::Credentials)
                || !this
                    .app_studio
                    .credentials
                    .editor()
                    .is_some_and(|e| e.entity_id() == field.entity_id())
            {
                return;
            }
            this.app_studio.click_token = Rc::new(());
            let limit = if masked { MAX_KEY } else { MAX_URL };
            if field.read(cx).value().len() > limit {
                field.update(cx, |state, cx| {
                    *state = InputState::new(window, cx).masked(masked)
                });
                this.app_studio.status = Err(format!("Field cleared. Use at most {limit} bytes."));
            } else {
                this.app_studio.status = Ok("Review the change before confirming.");
            }
            cx.notify();
        })
        .detach();
        self.app_studio.credentials.step = match endpoint {
            Some(endpoint) => Step::Key(endpoint, input.clone()),
            None => Step::Endpoint(input.clone()),
        };
        self.app_studio.status = Ok("Provider credentials · This device and profile only.");
        input.update(cx, |field, cx| field.focus(window, cx));
    }

    fn credential_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let studio = &mut self.app_studio;
        if studio.credentials.job.is_some() {
            return;
        }
        match (action, &studio.credentials.step) {
            (Action::Reset, _) => self.credential_editor(None, window, cx),
            (Action::EnterKey | Action::ReviewRemoval, Step::Endpoint(field)) => {
                let value = field.read(cx).value();
                if !valid_endpoint(&value) {
                    studio.status = Err(
                        "Use a lowercase DNS host, no port and the exact path shown below.".into(),
                    );
                    return;
                }
                let endpoint = value.to_string();
                if matches!(action, Action::EnterKey) {
                    self.credential_editor(Some(endpoint), window, cx);
                } else {
                    studio.credentials.step = Step::Review(endpoint, Change::Remove);
                    studio.status = Ok("Review removal · No key has been read.");
                    window.focus(&self.panel_focus, cx);
                }
            }
            (Action::ReviewSave, Step::Key(endpoint, field)) => {
                let value = field.read(cx).value();
                let key = ((1..=MAX_KEY).contains(&value.len())
                    && value.bytes().all(|b| b.is_ascii_graphic()))
                .then(|| Zeroizing::new(value.to_string()));
                // Discard the entire widget including its undo history, even
                // when validation fails. No editable field survives review.
                field.update(cx, |state, cx| {
                    *state = InputState::new(window, cx).masked(true)
                });
                let Some(key) = key else {
                    studio.status = Err(
                        "Key cleared. Use 1–4096 visible ASCII characters without spaces.".into(),
                    );
                    return;
                };
                studio.credentials.step = Step::Review(endpoint.clone(), Change::Save(key));
                studio.status = Ok("Review save · The key stays hidden.");
                window.focus(&self.panel_focus, cx);
            }
            (Action::Confirm, Step::Review(..)) => {
                let Step::Review(endpoint, change) =
                    std::mem::replace(&mut studio.credentials.step, Step::Working)
                else {
                    return;
                };
                let job = Rc::new(());
                studio.credentials.job = Some(job.clone());
                studio.status = Ok("Updating the device vault…");
                window.focus(&self.panel_focus, cx);
                let worker = self.runtime.spawn_blocking(move || match change {
                    Change::Save(key) => provider::save(&endpoint, key)
                        .map(|()| "Provider key saved on this device."),
                    Change::Remove => provider::remove(&endpoint)
                        .map(|()| "Provider key removed from this device."),
                });
                cx.spawn_in(window, async move |weak, cx| {
                    let result = worker.await.unwrap_or_else(|_| {
                        Err("Vault operation stopped. The outcome is unknown.".into())
                    });
                    Self::update_host(&weak, cx, |this, _, cx| {
                        if !this.app_studio.credentials.finish(&job)
                            || !this.studio_active()
                            || !matches!(this.app_studio.pane, Pane::Credentials)
                        {
                            return;
                        }
                        if matches!(this.app_studio.credentials.step, Step::Finished) {
                            this.app_studio.status = result;
                        } else if matches!(this.app_studio.credentials.step, Step::Closed) {
                            this.app_studio.status = Ok(
                                "Previous operation finished. Start a new review to make changes.",
                            );
                        } else {
                            return;
                        }
                        this.app_studio.click_token = Rc::new(());
                        cx.notify();
                    });
                })
                .detach();
            }
            _ => {}
        }
    }
}

impl Panel<'_> {
    fn credential_button(
        &self,
        label: &'static str,
        action: Action,
        cx: &Context<Iarsee>,
    ) -> Stateful<Div> {
        let token = self.ui.app_studio.click_token.clone();
        let activate = move |this: &mut Iarsee, window: &mut Window, cx: &mut Context<Iarsee>| {
            if this.menu.is_some()
                || this.ws.results.is_some()
                || !matches!(this.app_studio.pane, Pane::Credentials)
                || !this.take_studio_click(&token)
            {
                return;
            }
            this.credential_action(action, window, cx);
            this.dialog_scroll.set_offset(point(px(0.), px(0.)));
            cx.notify();
        };
        let keyboard = activate.clone();
        let t = &self.ui.ws.theme;
        let focus = t.accent;
        let hover = t.border;
        row()
            .id(label)
            .cursor_pointer()
            .tab_index(0)
            .tab_stop(true)
            .px_2()
            .min_h(px(27.))
            .border_1()
            .border_color(rgb(t.border))
            .bg(rgb(t.raised))
            .hover(move |s| s.bg(rgb(hover)))
            .focus(move |s| s.border_color(rgb(focus)))
            .child(label)
            .capture_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                let key = &event.keystroke;
                let m = &key.modifiers;
                let key = edit::button_key(
                    key.key.as_str(),
                    m.control || m.alt || m.platform || m.shift,
                    event.is_held,
                );
                if key != edit::ButtonKey::Pass {
                    window.prevent_default();
                    cx.stop_propagation();
                    if key == edit::ButtonKey::Activate {
                        keyboard(this, window, cx);
                    }
                }
            }))
            .on_click(cx.listener(move |this, _, window, cx| activate(this, window, cx)))
    }

    pub(super) fn credentials(&self, cx: &Context<Iarsee>) -> Div {
        let settings = &self.ui.app_studio.credentials;
        let button = |label, action| self.credential_button(label, action, cx);
        let back = || self.button("Back", 0, Op::Back);
        let mut pane = col()
            .gap_2()
            .child(tag("PROVIDER CREDENTIALS", self.ui.ws.theme.accent))
            .child(self.ui.panel_note(
                "Local storage only. No request is sent and saved keys are never displayed.",
            ));
        if settings.job.is_some() {
            return pane
                .child("A confirmed change continues if you leave.")
                .child(back());
        }
        if let Step::Key(endpoint, _) | Step::Review(endpoint, _) = &settings.step {
            // Show every byte, including long DNS suffixes, without ellipsis.
            pane = pane.child("Exact endpoint").child(
                col().p_2().bg(rgb(self.ui.ws.theme.bg)).children(
                    endpoint
                        .as_bytes()
                        .chunks(32)
                        .map(|line| div().child(String::from_utf8_lossy(line).into_owned())),
                ),
            );
        }
        match &settings.step {
            Step::Endpoint(input) => pane
                .child(self.ui.panel_field("HTTPS endpoint", None, input))
                .child("https://api.example.org/v1/chat/completions")
                .child(tools().child(button("Enter new key", Action::EnterKey))
                    .child(button("Review removal", Action::ReviewRemoval)).child(back())),
            Step::Key(_, input) => pane
                .child(self.ui.panel_field("New provider key", Some("Masked"), input))
                .child(self.ui.panel_note("1–4096 visible ASCII characters without spaces. Remove an existing key before saving another."))
                .child(tools().child(button("Review save", Action::ReviewSave))
                    .child(button("Discard and start over", Action::Reset)).child(back())),
            Step::Review(_, change) => {
                let (message, label) = match change {
                    Change::Save(_) => ("Save the new key for this endpoint in this profile? Existing keys cannot be replaced.", "Confirm save"),
                    Change::Remove => ("Remove this endpoint’s key from this profile? Future use will require a new key. This cannot be undone.", "Confirm removal"),
                };
                pane.child(message).child(tools().child(button("Cancel review", Action::Reset))
                    .child(button(label, Action::Confirm)).child(back()))
            }
            _ => pane.child(tools().child(button("Start again", Action::Reset)).child(back())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Change, ROUTE, Rc, Settings, Step, valid_endpoint};

    #[test]
    fn only_exact_provider_routes_reach_review() {
        assert!(valid_endpoint(
            "https://api.example.org/v1/chat/completions"
        ));
        for host in [
            "API.example.org",
            "@api.example.org",
            "api.example.org:443",
            "127.0.0.1",
            "api.example.org/r/..",
            "api.example.org?next=",
        ] {
            assert!(!valid_endpoint(&format!("https://{host}{ROUTE}")));
        }
    }

    #[test]
    fn leaving_discards_review_and_detaches_only_the_result_of_confirmed_work() {
        let mut settings = Settings {
            step: Step::Review(
                "https://api.example.org/v1/chat/completions".into(),
                Change::Remove,
            ),
            ..Default::default()
        };
        settings.clear();
        assert!(matches!(settings.step, Step::Closed));
        let job = Rc::new(());
        settings.job = Some(job.clone());
        settings.step = Step::Working;
        settings.clear();
        assert!(!settings.finish(&Rc::new(())));
        assert!(settings.job.is_some());
        assert!(settings.finish(&job));
        assert!(settings.job.is_none());
        assert!(matches!(settings.step, Step::Closed));
    }
}
