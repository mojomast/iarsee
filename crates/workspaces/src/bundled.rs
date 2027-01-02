use crate::{Application, Layout, Panel, Resource, SharedSuggestions, Template, Theme, Widget};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BundledTemplate {
    Classic,
    Friends,
    CreativeStudio,
    Developer,
}

impl BundledTemplate {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Classic => "Classic",
            Self::Friends => "Friends",
            Self::CreativeStudio => "Creative Studio",
            Self::Developer => "Developer",
        }
    }

    pub fn template(self) -> Template {
        let mut shared = SharedSuggestions {
            layout: Layout {
                primary: vec![Panel::Chat],
                secondary: vec![Panel::Widget(Widget::ChannelList)],
            },
            theme: Theme::Classic,
            resources: vec![Resource::ChatHelp],
            permission_requests: Vec::new(),
        };
        match self {
            Self::Classic => shared
                .layout
                .secondary
                .push(Panel::Widget(Widget::MemberList)),
            Self::Friends => {
                shared.layout.secondary = vec![
                    Panel::Widget(Widget::MemberList),
                    Panel::Application(Application::Checklist),
                ];
                shared.resources.push(Resource::ChecklistHelp);
            }
            Self::CreativeStudio => {
                shared.theme = Theme::Studio;
                shared
                    .layout
                    .primary
                    .push(Panel::Application(Application::PixelBoard));
                shared.resources.push(Resource::PixelBoardHelp);
                shared
                    .layout
                    .secondary
                    .push(Panel::Application(Application::Checklist));
                shared.resources.push(Resource::ChecklistHelp);
            }
            Self::Developer => {
                shared.theme = Theme::Terminal;
                shared
                    .layout
                    .primary
                    .push(Panel::Application(Application::Checklist));
                shared.resources.push(Resource::ChecklistHelp);
            }
        }
        Template::new(shared).expect("bundled template must be valid")
    }
}
