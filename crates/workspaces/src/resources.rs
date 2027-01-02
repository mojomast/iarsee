//! Read-only inventory for the bundled desktop. Template validation rejects
//! unknown versions, unknown components and requests for absent apps up front.

use crate::{Application, Panel, Permission, Resource, Theme, Widget, VERSION};

// Versions of the desktop's built-in shared apps (SDK package IDs ending
// in /1). Template v1 names apps by enum and carries no package versions.
fn live_app(app: Application) -> &'static str {
    match app {
        Application::PixelBoard => "Pixel Board v1",
        Application::Checklist => "Checklist v1",
    }
}

/// Preview a validated template against the bundled desktop, without applying it.
/// Fixed labels and unique v1 references bound the output to 11 printable lines.
pub fn inspect(template: &crate::Template) -> Vec<String> {
    let shared = template.shared();
    let theme = match shared.theme {
        Theme::Classic => "Classic",
        Theme::Studio => "Studio",
        Theme::Terminal => "Terminal",
    };
    let mut lines = vec![
        format!("Template v{VERSION}: no missing or unsupported references on this desktop."),
        format!("Theme: {theme} (suggestion only)"),
    ];

    let mut has_apps = false;
    for (region, panels) in [
        ("Primary", &shared.layout.primary),
        ("Secondary", &shared.layout.secondary),
    ] {
        for &panel in panels {
            let (name, status) = match panel {
                Panel::Chat => ("Chat", "built in"),
                Panel::Widget(widget) => {
                    let name = match widget {
                        Widget::ChannelList => "Channel list",
                        Widget::MemberList => "Member list",
                    };
                    (name, "widget suggestion only")
                }
                Panel::Application(app) => {
                    has_apps = true;
                    (
                        live_app(app),
                        "optional built-in app, live sharing available",
                    )
                }
            };
            lines.push(format!("{region}: {name} ({status})"));
        }
    }

    // Help topics can be included independently of the corresponding panels.
    let topics = shared
        .resources
        .iter()
        .map(|topic| match topic {
            Resource::ChatHelp => "Chat",
            Resource::PixelBoardHelp => "Pixel Board",
            Resource::ChecklistHelp => "Checklist",
        })
        .collect::<Vec<_>>();
    lines.push(if topics.is_empty() {
        "Bundled help: none".into()
    } else {
        format!("Bundled help: {}", topics.join(", "))
    });
    lines.push(if has_apps {
        "Apps stay off until enabled. Live sharing needs both people's approval.".into()
    } else {
        "Optional apps: none".into()
    });
    if shared.permission_requests.is_empty() {
        lines.push("Permissions requested: none".into());
    }
    for request in &shared.permission_requests {
        let app = live_app(request.application);
        let action = match request.permission {
            Permission::EditSharedContent => "edit shared content",
        };
        lines.push(format!(
            "{app} requests permission to {action}. Nothing granted."
        ));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BundledTemplate, PermissionRequest, Template};

    #[test]
    fn bundled_previews_follow_the_actual_layout() {
        use BundledTemplate::*;
        for (preset, theme, apps) in [
            (Classic, "Classic", 0),
            (Friends, "Classic", 1),
            (CreativeStudio, "Studio", 2),
            (Developer, "Terminal", 1),
        ] {
            let bytes = preset.template().export_json().unwrap();
            let template = Template::import_json(&bytes).unwrap();
            let lines = inspect(&template);
            assert!(lines[0].starts_with("Template v1:"));
            assert_eq!(lines[1], format!("Theme: {theme} (suggestion only)"));
            assert_eq!(lines[2], "Primary: Chat (built in)");
            assert_eq!(
                lines
                    .iter()
                    .filter(|s| s.contains("live sharing available"))
                    .count(),
                apps
            );
            assert!(lines.last().unwrap().ends_with("requested: none"));
            assert_eq!(template.export_json().unwrap(), bytes);
        }
    }

    #[test]
    fn full_inventory_keeps_both_requests_and_stays_printable() {
        let mut draft = BundledTemplate::CreativeStudio.template().shared().clone();
        draft
            .layout
            .secondary
            .push(Panel::Widget(Widget::MemberList));
        for application in [Application::Checklist, Application::PixelBoard] {
            draft.permission_requests.push(PermissionRequest {
                application,
                permission: Permission::EditSharedContent,
            });
        }
        let lines = inspect(&Template::new(draft).unwrap());
        assert_eq!(lines.len(), 11);
        assert!(lines
            .iter()
            .all(|line| line.len() <= 80 && line.bytes().all(|b| (b' '..=b'~').contains(&b))));
        assert!(lines[3].starts_with("Primary: Pixel Board v1"));
        assert_eq!(lines[4], "Secondary: Channel list (widget suggestion only)");
        assert!(lines[5].starts_with("Secondary: Checklist v1"));
        assert_eq!(lines[6], "Secondary: Member list (widget suggestion only)");
        assert_eq!(lines[7], "Bundled help: Chat, Pixel Board, Checklist");
        assert!(lines[8].contains("stay off"));
        for (line, app) in lines[9..].iter().zip(["Checklist", "Pixel Board"]) {
            assert!(line.starts_with(app));
            assert!(line.ends_with("edit shared content. Nothing granted."));
        }
    }

    #[test]
    fn help_alone_does_not_add_an_app_or_make_it_a_permission_target() {
        let mut draft = BundledTemplate::Classic.template().shared().clone();
        draft.resources = vec![Resource::ChecklistHelp];
        let lines = inspect(&Template::new(draft.clone()).unwrap());
        assert!(lines.iter().any(|s| s == "Bundled help: Checklist"));
        assert!(lines.iter().any(|s| s == "Optional apps: none"));
        draft.permission_requests.push(PermissionRequest {
            application: Application::Checklist,
            permission: Permission::EditSharedContent,
        });
        assert!(Template::new(draft).is_err());
    }

    #[test]
    fn unsupported_versions_and_topics_are_rejected_before_preview() {
        let mut value = serde_json::to_value(BundledTemplate::Classic.template()).unwrap();
        value["version"] = (VERSION + 1).into();
        assert!(Template::import_json(&serde_json::to_vec(&value).unwrap()).is_err());
        value["version"] = VERSION.into();
        value["shared"]["resources"][0] = "unknown_help".into();
        assert!(Template::import_json(&serde_json::to_vec(&value).unwrap()).is_err());
    }
}
