//! A setup can borrow a bundled starting view. Only the matching enum
//! survives review: no clipboard text, custom panels or permission requests.
use super::{Action, BundledTemplate, PRESETS, Stage};
use iarsee_workspaces::Template;

pub(super) fn export(preset: BundledTemplate) -> Result<String, &'static str> {
    let json = preset
        .template()
        .export_json()
        .map_err(|_| "Could not export this template.")?;
    String::from_utf8(json).map_err(|_| "Could not encode this template.")
}

pub(super) fn review(text: &str) -> Result<BundledTemplate, &'static str> {
    let template = Template::import_json(text.as_bytes())
        .map_err(|_| "Copy a valid workspace template (JSON, up to 8 KiB) and try again.")?;
    PRESETS
        .into_iter()
        .find(|preset| preset.template() == template)
        .ok_or("Only unchanged bundled templates are supported in LAN rooms.")
}

impl Stage {
    pub(super) fn finish_template(&mut self, action: Action, current: &mut BundledTemplate) {
        let Self::Template {
            joining,
            suggestion,
        } = self
        else {
            return;
        };
        match action {
            Action::Cancel => {}
            Action::UseTemplate(selected) if selected == *suggestion => *current = selected,
            _ => return,
        }
        *self = if *joining { Self::Join } else { Self::Create };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iarsee_workspaces::{Application, MAX_TEMPLATE_BYTES, Permission, PermissionRequest};

    #[test]
    fn desktop_accepts_only_complete_bundled_templates() {
        for preset in PRESETS {
            let text = export(preset).unwrap();
            assert_eq!(review(&text.replace('\n', "\r\n")), Ok(preset));
            assert_eq!(text.as_bytes(), preset.template().export_json().unwrap());
            assert!(review(&format!("{text}{text}")).is_err());
            assert!(review(&text.replacen('{', "{\"identity\":\"private\",", 1)).is_err());
            assert!(review(&format!("{text}{}", " ".repeat(MAX_TEMPLATE_BYTES))).is_err());
        }
        let mut custom = BundledTemplate::Friends.template().shared().clone();
        custom.permission_requests.push(PermissionRequest {
            application: Application::Checklist,
            permission: Permission::EditSharedContent,
        });
        let bytes = Template::new(custom).unwrap().export_json().unwrap();
        assert!(review(std::str::from_utf8(&bytes).unwrap()).is_err());
        let error = review("iarsee-room-v1.private-data").unwrap_err();
        assert!(!error.contains("private-data"));
    }

    #[test]
    fn review_needs_a_matching_choice_and_returns_to_the_original_setup() {
        for joining in [true, false] {
            let suggestion = BundledTemplate::CreativeStudio;
            let mut current = BundledTemplate::Developer;
            let mut stage = Stage::Template {
                joining,
                suggestion,
            };
            for action in [
                Action::ConfirmGuest,
                Action::ConfirmHost,
                Action::UseTemplate(BundledTemplate::Friends),
            ] {
                stage.finish_template(action, &mut current);
                assert!(matches!(stage, Stage::Template { .. }));
                assert_eq!(current, BundledTemplate::Developer);
            }
            stage.finish_template(Action::Cancel, &mut current);
            stage.finish_template(Action::UseTemplate(suggestion), &mut current);
            assert_eq!(current, BundledTemplate::Developer);
            assert!(matches!(
                (joining, stage),
                (true, Stage::Join) | (false, Stage::Create)
            ));
            let mut stage = Stage::Template {
                joining,
                suggestion,
            };
            stage.finish_template(Action::UseTemplate(suggestion), &mut current);
            assert_eq!(current, suggestion);
            assert!(matches!(
                (joining, stage),
                (true, Stage::Join) | (false, Stage::Create)
            ));
        }
    }
}
