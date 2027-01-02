//! Each review owns an immutable request. Closing the pane drops its task.
use super::*;
use provider::{Context as Selection, Endpoint};
use tokio::task::AbortHandle;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Models,
    Test,
    Generate,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    Open,
    Include(Selection),
    Review(Kind),
    Edit,
    Send,
    Apply,
}

struct Request {
    endpoint: Endpoint,
    kind: Kind,
    model: String,
    prompt: String,
    base: Project,
    selection: Selection,
    body: String,
}

enum Reply {
    Models(Vec<String>),
    Tested,
    Suggested(Box<Project>),
}

impl Request {
    async fn run(self) -> Result<Reply, String> {
        let endpoint = self.endpoint;
        let key = if endpoint.is_local() {
            None
        } else {
            let route = format!("{}/chat/completions", endpoint.as_str());
            Some(
                tokio::task::spawn_blocking(move || crate::peers::identity::provider::load(&route))
                    .await
                    .map_err(|_| "Credential lookup stopped.")??,
            )
        };
        let key = key.as_ref().map(|s| s.as_str());
        Ok(match self.kind {
            Kind::Models => Reply::Models(endpoint.models(key).await?),
            Kind::Test => {
                endpoint.test(&self.model, key).await?;
                Reply::Tested
            }
            Kind::Generate => Reply::Suggested(Box::new(
                endpoint
                    .generate_stream(
                        &self.model,
                        &self.prompt,
                        &self.base,
                        self.selection,
                        key,
                        |_, _| {},
                    )
                    .await?,
            )),
        })
    }
}

pub(super) struct Session {
    fields: [Entity<InputState>; 3],
    original: Project,
    selection: Selection,
    models: Option<(String, Vec<String>)>,
    candidate: Option<Project>,
    review: Option<Request>,
    running: Option<AbortHandle>,
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(handle) = self.running.take() {
            handle.abort();
        }
    }
}

impl Session {
    fn request(&self, kind: Kind, cx: &Context<Iarsee>) -> Result<Request, String> {
        let [address, id, instruction] = &self.fields;
        let endpoint = Endpoint::parse(&address.read(cx).value())?;
        let model = id.read(cx).value().to_string();
        let prompt = instruction.read(cx).value().to_string();
        let base = self.candidate.as_ref().unwrap_or(&self.original).clone();
        let selection = self.selection;
        let body = match kind {
            Kind::Models => String::new(),
            Kind::Test => endpoint.preview(
                &model,
                "Design a sample poll about fruit.",
                &bundled_project(),
                Selection::None,
            )?,
            Kind::Generate => endpoint.preview_stream(&model, &prompt, &base, selection)?,
        };
        Ok(Request {
            endpoint,
            kind,
            model,
            prompt,
            base,
            selection,
            body,
        })
    }
}

impl Studio {
    pub(in crate::ui) fn close_suggestions(&mut self) {
        self.credentials.clear();
        if matches!(self.pane, Pane::Credentials) {
            self.pane = Pane::Canvas;
        }
        if matches!(self.pane, Pane::Suggestions(_)) {
            self.pane = Pane::Canvas;
            self.status = Ok("Suggestions closed. A provider may finish requests already sent.");
        }
    }
}

impl Iarsee {
    pub(super) fn suggestion(
        &mut self,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<&'static str, String> {
        let studio = &mut self.app_studio;
        if action == Action::Open {
            if studio.credentials.busy() {
                return Err(
                    "Wait for the provider key change to finish before reviewing a request.".into(),
                );
            }
            let original = studio
                .draft()
                .ok_or("Open an editable remix first.")?
                .clone();
            let fields = [
                "Provider base, e.g. http://127.0.0.1:11434/v1",
                "Model ID",
                "Describe the changes you want",
            ]
            .map(|label| cx.new(|cx| InputState::new(window, cx).placeholder(label)));
            studio.pane = Pane::Suggestions(Box::new(Session {
                fields,
                original,
                selection: Selection::None,
                models: None,
                candidate: None,
                review: None,
                running: None,
            }));
            return Ok("No connection yet. Review each request before sending.");
        }
        let Pane::Suggestions(session) = &mut studio.pane else {
            return Err("Reopen suggestions.".into());
        };
        let Some(Document::Draft(editor)) = &mut studio.document else {
            return Err("Open a remix first.".into());
        };
        if editor.project() != &session.original || session.running.is_some() {
            return Err("Close suggestions and review the current draft.".into());
        }
        match action {
            Action::Open => unreachable!(),
            Action::Edit => session.review = None,
            Action::Include(selection) => {
                session.review = None;
                session.selection = selection;
            }
            Action::Review(kind) => {
                session.review = Some(session.request(kind, cx)?);
                return Ok("Check the destination and outgoing data.");
            }
            Action::Apply => {
                let candidate = session
                    .candidate
                    .as_ref()
                    .ok_or("Generate a preview first.")?;
                if session.review.is_some() {
                    return Err("Finish reviewing the request first.".into());
                }
                let changed = apply_source_changed(
                    editor,
                    &source_json(&session.original)?,
                    &source_json(candidate)?,
                )?;
                studio.pane = Pane::Canvas;
                if changed {
                    studio.session = None;
                    self.simulation_lab = Default::default();
                }
                return Ok("Draft reviewed. Run locally to test it.");
            }
            Action::Send => {
                let request = session.review.take().ok_or("Review this request first.")?;
                let address = request.endpoint.as_str().to_owned();
                let task = self.runtime.spawn(request.run());
                session.running = Some(task.abort_handle());
                let token = studio.click_token.clone();
                cx.spawn_in(window, async move |weak, cx| {
                    let result = task
                        .await
                        .unwrap_or_else(|_| Err("Provider task stopped.".into()));
                    Self::update_host(&weak, cx, |this, _, cx| {
                        let studio = &mut this.app_studio;
                        if !Rc::ptr_eq(&studio.click_token, &token) {
                            return;
                        }
                        let Pane::Suggestions(session) = &mut studio.pane else {
                            return;
                        };
                        session.running = None;
                        studio.click_token = Rc::new(());
                        studio.status = match result {
                            Ok(Reply::Models(ids)) => {
                                session.models = Some((address, ids));
                                Ok("Choose a listed model ID or enter one manually.")
                            }
                            Ok(Reply::Tested) => Ok("The model returned a valid sample layout."),
                            Ok(Reply::Suggested(project)) => {
                                session.candidate = Some(*project);
                                Ok("Preview only. Review the changes or request another iteration.")
                            }
                            Err(error) => Err(error),
                        };
                        cx.notify();
                    });
                })
                .detach();
                return Ok("Contacting the reviewed provider…");
            }
        }
        Ok("Review again before sending.")
    }
}

impl Panel<'_> {
    pub(super) fn suggestions(&self, s: &Session) -> Div {
        let button = |label, action| self.button(label, 0, Op::Suggest(action));
        let mut pane = col().gap_2().child(self.button("Cancel and close", 0, Op::Back))
            .child(self.ui.panel_note("Servers may log or forward data, including on loopback. Requests can incur charges. Cancel stops waiting and cannot recall sent data."));
        if s.running.is_some() {
            return pane;
        }
        if let Some(r) = &s.review {
            let path = if r.kind == Kind::Models {
                "models"
            } else {
                "chat/completions"
            };
            let method = if r.kind == Kind::Models {
                "GET"
            } else {
                "POST"
            };
            return pane
                .child(format!("{method} {}/{path}", r.endpoint.as_str()))
                .child(if r.endpoint.is_local() {
                    "Loopback · no credential"
                } else {
                    "HTTPS · sends the saved provider key"
                })
                .child(Label::new(r.body.clone()).selectable(true))
                .child(
                    tools()
                        .child(button("Keep editing", Action::Edit))
                        .child(button("Send once", Action::Send)),
                );
        }
        pane = pane
            .child("Provider base · /v1")
            .child(Input::new(&s.fields[0]).small())
            .child(button(
                "Review model discovery",
                Action::Review(Kind::Models),
            ));
        if let Some((address, ids)) = &s.models {
            pane = pane.child(
                Label::new(format!("Models from {address}: {}", ids.join(", "))).selectable(true),
            );
        }
        pane = pane
            .child("Model ID")
            .child(Input::new(&s.fields[1]).small())
            .child(button("Review sample test", Action::Review(Kind::Test)))
            .child("Instruction · 1,024 bytes maximum")
            .child(Input::new(&s.fields[2]).small())
            .child(format!(
                "Extra context: {:?}. The layout always includes the control count.",
                s.selection
            ))
            .child(
                tools()
                    .child(button("None", Action::Include(Selection::None)))
                    .child(button("Appearance", Action::Include(Selection::Appearance)))
                    .child(button("Controls", Action::Include(Selection::Controls)))
                    .child(button("Both", Action::Include(Selection::All))),
            )
            .child(button(
                "Review suggestion request",
                Action::Review(Kind::Generate),
            ));
        if let Some(candidate) = &s.candidate {
            pane = pane
                .child("Latest suggestion · further requests use this preview")
                .child(self.differences(&s.original, candidate))
                .child(self.preview(candidate, false, None))
                .child(button("Apply to local draft", Action::Apply));
        }
        pane
    }
}
