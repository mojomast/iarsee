//! Local editors for the selected workspace. Widget consent and totals live
//! only in the editor, outside the launcher and its exportable state.
mod host;
mod widget;

use super::*;
use iarsee_workspaces::{
    AppReview, Application, Checklist, Launcher, Panel, PixelBoard, Revision, Surface, WorkspaceId,
};
use std::sync::Arc;

const COLORS: [u32; PixelBoard::PALETTE_SIZE as usize] = [
    0xf4f1e8, 0x242530, 0x686a78, 0xb8bdc8, 0x883c5c, 0xdf5252, 0xee8a42, 0xf2cc59, 0x2e694e,
    0x57aa58, 0x86c89b, 0x26627a, 0x4b97d5, 0x564ca2, 0xab69c3, 0xe99fbb,
];
type Grid = [[u8; PixelBoard::SIDE]; PixelBoard::SIDE];

#[derive(Clone, Copy, PartialEq, Eq)]
struct Target {
    id: WorkspaceId,
    revision: Revision,
    app: Application,
}

impl Target {
    fn enabled(launcher: &Launcher, app: Application) -> Option<Self> {
        let allowed = launcher.entries().any(|entry| {
            entry.panel == Panel::Application(app) && entry.review == Some(AppReview::Enabled)
        });
        allowed.then(|| Self {
            id: launcher.manifest().id(),
            revision: launcher.manifest().revision(),
            app,
        })
    }

    fn access(self, launcher: &mut Launcher) -> Option<Surface<'_>> {
        if Self::enabled(launcher, self.app) != Some(self) {
            return None;
        }
        launcher.launch(Panel::Application(self.app)).ok()
    }
}

#[derive(Clone)]
struct Item {
    identity: Arc<()>,
    slot: usize,
    label: String,
    done: bool,
}

impl Item {
    fn read_all(list: &Checklist, previous: &[Self]) -> Vec<Self> {
        (0..Checklist::SLOTS)
            .filter_map(|slot| {
                let (label, done) = list.item(slot)?;
                // Retain unaffected rows only from the immediately preceding snapshot.
                if let Some(row) = previous
                    .iter()
                    .find(|row| row.slot == slot && row.label == label && row.done == done)
                {
                    return Some(row.clone());
                }
                Some(Self {
                    identity: Arc::new(()),
                    slot,
                    label: label.to_owned(),
                    done,
                })
            })
            .collect()
    }

    fn change(&self, list: &mut Checklist, current: &[Self], remove: bool) -> bool {
        // A replacement can have exactly the same slot, label and checked state.
        if !current
            .iter()
            .any(|row| Arc::ptr_eq(&row.identity, &self.identity))
            || list.item(self.slot) != Some((self.label.as_str(), self.done))
        {
            return false;
        }
        let (label, checked) = if remove {
            ("", false)
        } else {
            (self.label.as_str(), !self.done)
        };
        list.set_item(self.slot, label, checked).is_some()
    }
}

fn add_item(list: &mut Checklist, text: &str) -> Result<(), &'static str> {
    let label = text.trim();
    if label.is_empty() || label.len() > Checklist::LABEL_BYTES || label.contains(char::is_control)
    {
        return Err("Enter one line of text, up to 64 UTF-8 bytes.");
    }
    let slot = (0..Checklist::SLOTS)
        .find(|&i| list.item(i).is_none())
        .ok_or("All 32 slots are full. Remove an item first.")?;
    list.set_item(slot, label, false)
        .ok_or("Could not add that item.")
}

// Rendering uses &self; refresh the visible snapshot only through guarded launcher access.
enum Editor {
    List {
        draft: Entity<InputState>,
        items: Vec<Item>,
        warning: Option<&'static str>,
    },
    Board {
        pixels: Grid,
        brush: u8,
    },
}

enum Control {
    Show,
    Hide,
    Add,
    Toggle(Item),
    Remove(Item),
    Widget(widget::Action),
    Brush(u8),
    Paint(usize, usize),
}

#[derive(Default)]
pub(super) struct Apps {
    session: Arc<()>,
    widget: widget::Widget,
    expanded: Option<(Target, Editor)>,
    drafts: HashMap<WorkspaceId, (Revision, Entity<InputState>)>,
}

impl Apps {
    pub(super) fn new(_window: &mut Window, _cx: &mut Context<Iarsee>) -> Self {
        Self::default()
    }

    fn set_editor(&mut self, editor: Option<(Target, Editor)>) {
        self.widget.clear();
        self.session = Arc::new(());
        self.expanded = editor;
    }

    pub(super) fn reconcile(&mut self, launcher: &Launcher) {
        if self
            .expanded
            .as_ref()
            .is_some_and(|(target, _)| target.id != launcher.manifest().id())
        {
            self.widget.clear();
        }
        if let Some((target, _)) = &self.expanded
            && target.id == launcher.manifest().id()
            && Target::enabled(launcher, target.app) != Some(*target)
        {
            // Revocation closes this editor, but keeps same-revision drafts.
            self.set_editor(None);
        }
    }

    fn show(
        &mut self,
        target: Target,
        surface: Surface<'_>,
        window: &mut Window,
        cx: &mut Context<Iarsee>,
    ) {
        let editor = match surface {
            Surface::Checklist(list) => {
                // Separate entities also isolate editing history and selection between copies.
                let draft = match self.drafts.get(&target.id) {
                    Some((revision, field)) if *revision == target.revision => field.clone(),
                    _ => {
                        let field =
                            cx.new(|cx| InputState::new(window, cx).placeholder("New item"));
                        self.drafts
                            .insert(target.id, (target.revision, field.clone()));
                        field
                    }
                };
                Editor::List {
                    draft,
                    items: Item::read_all(list, &[]),
                    warning: None,
                }
            }
            Surface::PixelBoard(board) => Editor::Board {
                pixels: std::array::from_fn(|y| {
                    std::array::from_fn(|x| board.pixel(x, y).unwrap_or_default())
                }),
                brush: 1,
            },
            _ => return,
        };
        self.set_editor(Some((target, editor)));
    }

    fn update(
        &mut self,
        launcher: &mut Launcher,
        target: Target,
        control: &Control,
        window: &mut Window,
        cx: &mut Context<Iarsee>,
    ) {
        let Some(surface) = target.access(launcher) else {
            return;
        };
        if matches!(control, Control::Show) {
            self.show(target, surface, window, cx);
            return;
        }
        let Some((active, editor)) = &mut self.expanded else {
            return;
        };
        if *active != target {
            return;
        }
        if matches!(control, Control::Hide) {
            self.set_editor(None);
            return;
        }
        match (surface, editor) {
            (
                Surface::Checklist(list),
                Editor::List {
                    draft,
                    items,
                    warning,
                },
            ) => {
                match control {
                    Control::Add => {
                        if let Err(message) = add_item(list, &draft.read(cx).value()) {
                            *warning = Some(message);
                            return;
                        }
                        draft.update(cx, |state, cx| {
                            state.set_value("", window, cx);
                            state.focus(window, cx);
                        });
                    }
                    Control::Toggle(item) | Control::Remove(item) => {
                        if !item.change(list, items, matches!(control, Control::Remove(_))) {
                            return;
                        }
                    }
                    _ => return,
                }
                *warning = None;
                // A slot may be reused, even with the very same label.
                self.widget.clear();
                *items = Item::read_all(list, items);
            }
            (Surface::PixelBoard(board), Editor::Board { pixels, brush }) => match *control {
                Control::Brush(color) if color < PixelBoard::PALETTE_SIZE => *brush = color,
                Control::Paint(x, y) if board.paint(x, y, *brush).is_some() => {
                    pixels[y][x] = *brush;
                }
                _ => {}
            },
            _ => {}
        }
    }
}

impl Iarsee {
    fn workspace_app_control(
        &self,
        target: Target,
        id: impl Into<ElementId>,
        control: Control,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let generation = self.workspace_manager.generation();
        let session = self.workspace_apps.session.clone();
        let widget_epoch = self.workspace_apps.widget.epoch.clone();
        row()
            .id(id)
            .cursor_pointer()
            .flex_none()
            .on_click(cx.listener(move |this, _, window, cx| {
                if !this.workspace_action_current(&generation)
                    || !Arc::ptr_eq(&session, &this.workspace_apps.session)
                {
                    return;
                }
                let Some(launcher) = this.workspace_manager.selected_launcher_mut() else {
                    return;
                };
                if let Control::Widget(action) = &control {
                    let apps = &mut this.workspace_apps;
                    let Some((active, Editor::List { items, .. })) = &apps.expanded else {
                        return;
                    };
                    if *active != target {
                        return;
                    }
                    apps.widget.update(
                        action,
                        &widget_epoch,
                        &generation,
                        launcher,
                        host::Selection {
                            target,
                            session: &apps.session,
                            rows: items,
                            slots: 0,
                        },
                    );
                    cx.notify();
                    return;
                }
                if matches!(control, Control::Show | Control::Hide) {
                    window.focus(&this.panel_focus, cx);
                }
                this.workspace_apps
                    .update(launcher, target, &control, window, cx);
                cx.notify();
            }))
    }

    fn workspace_app_button(
        &self,
        target: Target,
        id: impl Into<ElementId>,
        label: &'static str,
        control: Control,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let t = &self.ws.theme;
        let accent = t.accent;
        self.workspace_app_control(target, id, control, cx)
            .min_h(px(24.))
            .px_2()
            .py_1()
            .rounded(px(2.))
            .bg(rgb(t.raised))
            .border_1()
            .border_color(rgb(t.border))
            .hover(move |s| s.border_color(rgb(accent)))
            .child(tag(label, t.text))
    }

    pub(super) fn workspace_apps_panel(&self, cx: &Context<Self>) -> Div {
        let Some(launcher) = self.workspace_manager.selected_launcher() else {
            return div();
        };
        let (compact, accent) = self.workspace_view();
        let mut controls = row().flex_wrap().gap_1().child(tag("OFFLINE", accent));
        let mut content = None;
        let mut available = false;
        for entry in launcher.entries() {
            let Panel::Application(app) = entry.panel else {
                continue;
            };
            let (show, hide) = match app {
                Application::Checklist => ("Open Checklist", "Hide Checklist"),
                Application::PixelBoard => ("Open Pixel Board", "Hide Pixel Board"),
            };
            let Some(target) = Target::enabled(launcher, app) else {
                continue;
            };
            available = true;
            let current = self
                .workspace_apps
                .expanded
                .as_ref()
                .filter(|(active, _)| *active == target);
            let (label, control) = if let Some((_, editor)) = current {
                content = Some(match editor {
                    Editor::List {
                        draft,
                        items,
                        warning,
                    } => self.local_checklist(target, draft, items, *warning, cx),
                    Editor::Board { pixels, brush } => {
                        self.local_pixel_board(target, pixels, *brush, cx)
                    }
                });
                (hide, Control::Hide)
            } else {
                (show, Control::Show)
            };
            controls = controls.child(self.workspace_app_button(target, show, label, control, cx));
        }
        if !available {
            return div();
        }
        col()
            .flex_none()
            .gap_1()
            .child(controls)
            .children(content)
            .when(!compact, |s| s.p_2().gap_2())
            .border_l_2()
            .border_color(rgb(accent))
    }

    fn local_checklist(
        &self,
        target: Target,
        draft: &Entity<InputState>,
        items: &[Item],
        warning: Option<&'static str>,
        cx: &Context<Self>,
    ) -> Div {
        let t = &self.ws.theme;
        let selected = self
            .workspace_apps
            .widget
            .slots(&self.workspace_manager.generation());
        let mut rows = col()
            .id("workspace-items")
            .max_h(px(156.))
            .overflow_y_scroll()
            .gap_1()
            .p_1()
            .bg(rgb(t.bg));
        for item in items {
            let included = selected & (1u32 << item.slot) != 0;
            rows = rows.child(
                row()
                    .flex_none()
                    .flex_wrap()
                    .gap_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(tag(
                                format!(
                                    "#{} · {}",
                                    item.slot + 1,
                                    if item.done { "Done" } else { "Open" }
                                ),
                                t.secondary,
                            ))
                            .child(div().text_size(px(12.)).child(item.label.clone())),
                    )
                    .child(
                        self.workspace_app_button(
                            target,
                            ("workspace-widget-slot", item.slot),
                            if included {
                                "Exclude"
                            } else {
                                "Select for totals"
                            },
                            Control::Widget(widget::Action::Select(
                                item.slot,
                                item.identity.clone(),
                            )),
                            cx,
                        )
                        .when(included, |button| button.border_color(rgb(t.accent))),
                    )
                    .child(self.workspace_app_button(
                        target,
                        ("workspace-toggle", item.slot),
                        if item.done { "Reopen" } else { "Mark done" },
                        Control::Toggle(item.clone()),
                        cx,
                    ))
                    .child(self.workspace_app_button(
                        target,
                        ("workspace-remove", item.slot),
                        "Remove",
                        Control::Remove(item.clone()),
                        cx,
                    )),
            );
        }
        col()
            .flex_none()
            .gap_1()
            .child(
                row()
                    .gap_1()
                    .child(self.panel_input(draft).flex_1().min_w_0())
                    .child(self.workspace_app_button(
                        target,
                        "workspace-add",
                        "Add item",
                        Control::Add,
                        cx,
                    )),
            )
            .child(self.panel_note(format!(
                "{} / {} items · {} bytes per label · local to this copy",
                items.len(),
                Checklist::SLOTS,
                Checklist::LABEL_BYTES
            )))
            .children(warning.map(|text| tag(text, t.warning)))
            .when(!items.is_empty(), |panel| panel.child(rows))
            .child(self.task_widget_panel(target, cx))
    }

    fn local_pixel_board(
        &self,
        target: Target,
        pixels: &Grid,
        brush: u8,
        cx: &Context<Self>,
    ) -> Div {
        let t = &self.ws.theme;
        let (compact, hover) = self.workspace_view();
        let palette = col()
            .flex_none()
            .gap_1()
            .child(tag("Palette", t.text))
            .children(
                COLORS
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .enumerate()
                    .map(|(y, colors)| {
                        row()
                            .gap_1()
                            .children(colors.iter().enumerate().map(|(x, &color)| {
                                let i = y * 4 + x;
                                self.workspace_app_control(
                                    target,
                                    ("workspace-brush", i),
                                    Control::Brush(i as u8),
                                    cx,
                                )
                                .size(px(21.))
                                .p(px(2.))
                                .border_1()
                                .border_color(rgb(t.border))
                                .bg(rgb(if usize::from(brush) == i {
                                    t.accent
                                } else {
                                    t.bg
                                }))
                                .hover(move |s| s.border_color(rgb(hover)))
                                .child(div().size_full().bg(rgb(color)))
                            }))
                    }),
            );
        let grid = col()
            .flex_none()
            .gap(px(1.))
            .p_1()
            .bg(rgb(t.border))
            .children(pixels.iter().enumerate().map(|(y, line)| {
                row()
                    .gap(px(1.))
                    .children(line.iter().enumerate().map(|(x, &color)| {
                        self.workspace_app_control(
                            target,
                            ("workspace-pixel", y * PixelBoard::SIDE + x),
                            Control::Paint(x, y),
                            cx,
                        )
                        .size(px(if compact { 9. } else { 11. }))
                        .bg(rgb(COLORS
                            .get(usize::from(color))
                            .copied()
                            .unwrap_or(COLORS[0])))
                        .hover(move |s| s.border_1().border_color(rgb(hover)))
                    }))
            }));
        col()
            .flex_none()
            .gap_1()
            .child(self.panel_note("Choose a color, then click a pixel. The first swatch erases."))
            .child(
                row()
                    .items_start()
                    .flex_wrap()
                    .gap_3()
                    .child(palette)
                    .child(grid),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AppReview, Application, Apps, Arc, Checklist, Editor, Item, Launcher, PixelBoard, Surface,
        Target, add_item,
    };
    use iarsee_workspaces::{BundledTemplate, Template, Theme as SuggestedTheme};

    #[test]
    fn access_checks_the_app_decision_copy_and_revision_on_every_click() {
        let mut launcher = Launcher::new(&BundledTemplate::CreativeStudio.template()).unwrap();
        let app = Application::PixelBoard;
        assert!(Target::enabled(&launcher, app).is_none());
        launcher.review(app, AppReview::Enabled).unwrap();
        assert!(Target::enabled(&launcher, Application::Checklist).is_none());
        let target = Target::enabled(&launcher, app).unwrap();
        let Some(Surface::PixelBoard(board)) = target.access(&mut launcher) else {
            panic!()
        };
        board.paint(2, 3, 7).unwrap();

        let mut other = launcher.duplicate().unwrap();
        other.review(app, AppReview::Enabled).unwrap();
        assert!(target.access(&mut other).is_none());
        for decision in [AppReview::Declined, AppReview::Pending] {
            launcher.review(app, decision).unwrap();
            assert!(target.access(&mut launcher).is_none());
        }
        let mut draft = launcher.manifest().shared().clone();
        draft.theme = SuggestedTheme::Terminal;
        launcher
            .update_shared(&Template::new(draft).unwrap())
            .unwrap();
        launcher.review(app, AppReview::Enabled).unwrap();
        assert!(target.access(&mut launcher).is_none());
        let current = Target::enabled(&launcher, app).unwrap();
        let Some(Surface::PixelBoard(board)) = current.access(&mut launcher) else {
            panic!()
        };
        assert_eq!(board.pixel(2, 3), Some(7));
    }

    #[test]
    fn same_revision_reapproval_requires_a_fresh_open() {
        let mut launcher = Launcher::new(&BundledTemplate::CreativeStudio.template()).unwrap();
        let mut apps = Apps::default();
        let app = Application::PixelBoard;
        launcher.review(app, AppReview::Enabled).unwrap();
        let target = Target::enabled(&launcher, app).unwrap();
        for decision in [AppReview::Declined, AppReview::Pending] {
            apps.set_editor(Some((
                target,
                Editor::Board {
                    pixels: [[0; PixelBoard::SIDE]; PixelBoard::SIDE],
                    brush: 1,
                },
            )));
            let session = apps.session.clone();
            launcher.review(Application::Checklist, decision).unwrap();
            apps.reconcile(&launcher);
            assert!(apps.expanded.is_some());
            assert!(Arc::ptr_eq(&session, &apps.session));

            launcher.review(app, decision).unwrap();
            apps.reconcile(&launcher);
            assert!(apps.expanded.is_none());
            assert!(!Arc::ptr_eq(&session, &apps.session));
            launcher.review(app, AppReview::Enabled).unwrap();
            apps.reconcile(&launcher);
            assert!(Target::enabled(&launcher, app) == Some(target));
            assert!(apps.expanded.is_none());
        }
    }

    #[test]
    fn stale_actions_cannot_change_an_identical_replacement() {
        let mut list = Checklist::default();
        add_item(&mut list, "Repeat").unwrap();
        add_item(&mut list, "Keep").unwrap();
        let original = Item::read_all(&list, &[]);
        let queued = original[0].clone();
        assert!(queued.change(&mut list, &original, true));
        let removed = Item::read_all(&list, &original);
        add_item(&mut list, "Repeat").unwrap();
        let replacement = Item::read_all(&list, &removed);
        for remove in [false, true] {
            assert!(!queued.change(&mut list, &replacement, remove));
            assert_eq!(list.item(0), Some(("Repeat", false)));
        }
        assert!(replacement[0].change(&mut list, &replacement, false));
        assert_eq!(list.item(0), Some(("Repeat", true)));
        let toggled = Item::read_all(&list, &replacement);
        assert!(original[1].change(&mut list, &toggled, false));
        assert_eq!(list.item(1), Some(("Keep", true)));
    }

    #[test]
    fn checklist_bounds_and_stale_slot_actions() {
        let mut list = Checklist::default();
        for invalid in ["  ", "a\nb", &"é".repeat(33)] {
            assert!(add_item(&mut list, invalid).is_err());
        }
        add_item(&mut list, "  First  ").unwrap();
        let old = Item::read_all(&list, &[]);
        assert!(old[0].change(&mut list, &old, false));
        assert_eq!(list.item(0), Some(("First", true)));
        let checked = Item::read_all(&list, &old);
        assert!(checked[0].change(&mut list, &checked, true));
        assert!(list.item(0).is_none());
        for _ in 0..Checklist::SLOTS {
            add_item(&mut list, &"é".repeat(32)).unwrap();
        }
        let full = Item::read_all(&list, &[]);
        assert!(!old[0].change(&mut list, &full, true));
        assert!(add_item(&mut list, "Overflow").is_err());
        assert_eq!(Item::read_all(&list, &full).len(), Checklist::SLOTS);
    }
}
