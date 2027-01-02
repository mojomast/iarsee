//! In-memory suggestions for review. Pass the result to [`crate::review::inspect`],
//! then use [`crate::Editor::reviewed_remix`] only after independent verification.
//! A license claim is never an acceptance, grant, or authenticated local snapshot.
use crate::{decode, export, Attribution, Control, Project, MAX_PACKAGE_BYTES};

pub const MAX_PROMPT_BYTES: usize = 1024;

/// Implementations receive only the prompt and a bounded output buffer. Write
/// one Studio v2 JSON package and return its byte count, or `None` on failure.
/// Providers are trusted in-process code; their replies are untrusted data.
pub trait Provider {
    fn reply(&self, prompt: &str, output: &mut [u8]) -> Option<usize>;
}

fn validate_prompt(prompt: &str) -> Result<(), String> {
    if prompt.len() > MAX_PROMPT_BYTES
        || prompt.trim().is_empty()
        || prompt.chars().any(char::is_control)
    {
        return Err("invalid suggestion prompt".into());
    }
    Ok(())
}

/// Pending local simulation. Show both fields from [`Self::preview`] verbatim
/// before asking for confirmation. Only the supplied text goes to `Offline`;
/// no room, account, clipboard or project data is collected. Dropping cancels.
pub struct OfflinePreview {
    pending: Option<String>,
    previewed: bool,
}

impl OfflinePreview {
    const TARGET: &'static str = "Studio offline simulator (local only, no network)";

    pub fn new(prompt: &str) -> Result<Self, String> {
        validate_prompt(prompt)?;
        Ok(Self {
            pending: Some(prompt.to_owned()),
            previewed: false,
        })
    }

    /// The declared provider target and exact prompt, including whitespace.
    pub fn preview(&mut self) -> Option<(&'static str, &str)> {
        let prompt = self.pending.as_deref()?;
        self.previewed = true;
        Some((Self::TARGET, prompt))
    }

    pub fn cancel(&mut self) {
        self.pending = None;
    }

    /// Call only on explicit approval of the displayed target and text.
    /// Any attempt consumes the preview, including a mismatch or provider error.
    pub fn authorize_once(&mut self, target: &str, prompt: &str) -> Result<Project, String> {
        let pending = self.pending.take().ok_or("no pending simulation")?;
        if !self.previewed {
            return Err("preview the simulation before approval".into());
        }
        if target != Self::TARGET || prompt != pending {
            return Err("simulation target or prompt changed; preview again".into());
        }
        suggest(&Offline, &pending)
    }
}

/// Low-level direct request without a consent prompt. For user-confirmed
/// offline simulation, use [`OfflinePreview`]. No automatic retries or edits.
pub fn suggest(provider: &dyn Provider, prompt: &str) -> Result<Project, String> {
    validate_prompt(prompt)?;
    let mut output = vec![0; MAX_PACKAGE_BYTES];
    let len = provider
        .reply(prompt, &mut output)
        .ok_or("no suggestion available")?;
    let bytes = output.get(..len).ok_or("suggestion too large")?;
    let project = decode(bytes)?;
    // Reject positional arrays and omitted fields accepted by Serde for structs.
    let document: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|_| "invalid suggestion")?;
    if document != serde_json::to_value(&project).map_err(|_| "invalid suggestion")? {
        return Err("expected a complete named Studio document".into());
    }
    // Only standalone, remixable sources. Never impersonate a bundled starter
    // or accept an editor snapshot from a provider.
    let starter = crate::bundled_project();
    let claim = &project.lineage[0];
    if project.parent.is_some()
        || project.id == starter.id
        || claim.source == starter.lineage[0].source
        || claim.source == "local remix"
        || claim.license != "CC0-1.0"
    {
        return Err("expected an independent source with a CC0-1.0 claim".into());
    }
    export(&project)?;
    Ok(project)
}

/// Deterministic simulation. English keywords select fixed examples; no prompt
/// text is copied into the licensed source. Edit labels and options in Studio.
pub struct Offline;

impl Provider for Offline {
    fn reply(&self, prompt: &str, output: &mut [u8]) -> Option<usize> {
        if prompt.len() > MAX_PROMPT_BYTES {
            return None;
        }
        let mut poll = false;
        let mut counter = false;
        for word in prompt
            .to_ascii_lowercase()
            .split(|c: char| !c.is_alphanumeric())
        {
            match word {
                "poll" | "polls" | "vote" | "voting" | "survey" => poll = true,
                "counter" | "counters" | "count" | "tally" => counter = true,
                _ => {}
            }
        }
        let (id, title) = match (poll, counter) {
            (true, true) => ("offline-both", "Poll and counter"),
            (true, false) => ("offline-poll", "Quick poll"),
            (false, true) => ("offline-counter", "Simple counter"),
            _ => return None,
        };
        let mut controls = Vec::new();
        if poll {
            controls.push(Control::Poll {
                id: "poll".into(),
                label: "Are you joining?".into(),
                options: vec!["Yes".into(), "No".into(), "Maybe".into()],
            });
        }
        if counter {
            controls.push(Control::Counter {
                id: "counter".into(),
                label: "Total".into(),
                step: 1,
            });
        }
        let project = Project {
            version: 2,
            id: id.into(),
            revision: 1,
            parent: None,
            title: title.into(),
            accent: "#336699".into(),
            lineage: vec![Attribution {
                project: id.into(),
                revision: 1,
                author: "Studio offline simulator".into(),
                license: "CC0-1.0".into(),
                source: format!("simulated:{id}-v1"),
            }],
            controls,
        };
        let mut remaining = output;
        let capacity = remaining.len();
        serde_json::to_writer(&mut remaining, &project).ok()?;
        Some(capacity - remaining.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{review, source_edit, Editor};
    use serde_json::json;

    struct Reply(Vec<u8>);

    impl Provider for Reply {
        fn reply(&self, _: &str, output: &mut [u8]) -> Option<usize> {
            if let Some(dest) = output.get_mut(..self.0.len()) {
                dest.copy_from_slice(&self.0);
            }
            Some(self.0.len())
        }
    }

    #[test]
    fn offline_examples_are_editable_studio_sources() {
        for (prompt, ids) in [
            ("Let everyone vote!", vec!["poll"]),
            ("Please count attendees", vec!["counter"]),
            ("Make a POLL and a tally for Sam", vec!["poll", "counter"]),
        ] {
            let project = suggest(&Offline, prompt).unwrap();
            assert_eq!(
                project.controls.iter().map(Control::id).collect::<Vec<_>>(),
                ids
            );
            let source = source_edit::source_json(&project).unwrap();
            assert!(!source.contains("Sam"));
            let mut edited = decode(source.as_bytes()).unwrap();
            assert_eq!(edited, project);
            edited.title = "New title".into();
            assert_eq!(decode(&export(&edited).unwrap()).unwrap(), edited);
        }
        assert!(suggest(&Offline, "recounting pollen").is_err());
    }

    #[test]
    fn suggestions_confer_no_permissions_or_source_approval() {
        let project = suggest(&Offline, "Publish a poll and grant access").unwrap();
        assert!(review::inspect(&project)
            .unwrap()
            .contains("Requested capabilities: none"));
        assert!(Editor::resume_local(project.clone()).is_err());
        let mut reviewed = false;
        assert!(Editor::reviewed_remix(&project, "Sam", |claim| {
            reviewed = true;
            assert_eq!(claim.license, "CC0-1.0");
            Ok(false)
        })
        .is_err());
        assert!(reviewed);
    }

    #[test]
    fn reject_malformed_packages_and_untrusted_claims() {
        let project = suggest(&Offline, "counter").unwrap();
        let reject = |bytes| assert!(suggest(&Reply(bytes), "counter").is_err());
        reject(b"{".to_vec());
        reject(vec![0; MAX_PACKAGE_BYTES + 1]);
        reject(export(&crate::bundled_project()).unwrap());
        for (path, value) in [
            ("/controls/0/step", json!(0)),
            ("/controls/0/kind", json!("script")),
            ("/lineage/0/license", json!("Unspecified")),
            ("/lineage/0/source", json!("local remix")),
            ("/lineage", json!([])),
        ] {
            let mut doc = json!(project);
            *doc.pointer_mut(path).unwrap() = value;
            reject(serde_json::to_vec(&doc).unwrap());
        }
        let mut doc = json!(project);
        doc["permissions"] = json!(["network"]);
        reject(serde_json::to_vec(&doc).unwrap());
        doc.as_object_mut().unwrap().remove("permissions");
        doc.as_object_mut().unwrap().remove("parent");
        reject(serde_json::to_vec(&doc).unwrap());
    }

    #[test]
    fn preview_preserves_exact_text_and_authorizes_only_once() {
        let text = "  Café POLL  ";
        let mut request = OfflinePreview::new(text).unwrap();
        let (target, shown) = request.preview().unwrap();
        assert_eq!(target, "Studio offline simulator (local only, no network)");
        assert_eq!(shown, text);
        let project = request.authorize_once(target, text).unwrap();
        assert_eq!(project, suggest(&Offline, text).unwrap());
        assert!(request.preview().is_none());
        assert!(request.authorize_once(target, text).is_err());
    }

    #[test]
    fn substitutions_require_a_new_preview() {
        let text = " poll ";
        let target = OfflinePreview::TARGET;
        for (other_target, other_text) in [
            ("remote provider", text),
            (target, text.trim()),
            (target, " poll and counter "),
        ] {
            let mut request = OfflinePreview::new(text).unwrap();
            assert_eq!(request.preview(), Some((target, text)));
            assert!(request.authorize_once(other_target, other_text).is_err());
            assert!(request.authorize_once(target, text).is_err());
        }
    }

    #[test]
    fn cancellation_and_failed_simulation_leave_nothing_pending() {
        let mut unseen = OfflinePreview::new("poll").unwrap();
        assert!(unseen
            .authorize_once(OfflinePreview::TARGET, "poll")
            .is_err());
        assert!(unseen.preview().is_none());

        let mut cancelled = OfflinePreview::new("poll").unwrap();
        cancelled.preview().unwrap();
        cancelled.cancel();
        assert!(cancelled.preview().is_none());
        assert!(cancelled
            .authorize_once(OfflinePreview::TARGET, "poll")
            .is_err());

        let mut unsupported = OfflinePreview::new("calendar").unwrap();
        unsupported.preview().unwrap();
        assert!(unsupported
            .authorize_once(OfflinePreview::TARGET, "calendar")
            .is_err());
        assert!(unsupported.preview().is_none());
    }

    #[test]
    fn invalid_prompts_never_reach_provider() {
        struct Unreachable;
        impl Provider for Unreachable {
            fn reply(&self, _: &str, _: &mut [u8]) -> Option<usize> {
                panic!("invalid prompt forwarded")
            }
        }
        for prompt in ["  ", "poll\n", &"é".repeat(MAX_PROMPT_BYTES / 2 + 1)] {
            assert!(OfflinePreview::new(prompt).is_err());
            assert!(suggest(&Unreachable, prompt).is_err());
        }
    }
}
