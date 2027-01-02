//! Local browser and explicitly requested online marketplace.
mod search;

use super::*;
use crate::plugins::packages::{self, CatalogEntry, MAPLE_KEY, marketplace};
use std::{path::PathBuf, sync::Arc};

// A refreshed snapshot or a reopened review can reuse the very same index.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Selection {
    revision: u64,
    index: Option<usize>,
}

impl Selection {
    fn replace(&mut self, index: Option<usize>) {
        self.revision = self.revision.wrapping_add(1);
        self.index = index;
    }
}

pub(super) struct Catalog {
    folder: Entity<InputState>,
    query: Entity<InputState>,
    category: search::Category,
    key: Entity<InputState>,
    entries: Vec<CatalogEntry>,
    online_entries: Vec<marketplace::Entry>,
    online: bool,
    screenshot: Option<(Arc<RenderImage>, u32, u32)>,
    errors: Vec<String>,
    selection: Selection,
    status: String,
    busy: bool,
}

impl Catalog {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Iarsee>) -> Self {
        let folder =
            cx.new(|cx| InputState::new(window, cx).placeholder("Local catalog folder path"));
        folder.update(cx, |state, cx| {
            state.set_value(
                crate::platform::catalog_dir()
                    .to_string_lossy()
                    .into_owned(),
                window,
                cx,
            )
        });
        let query = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Name, ID, runtime, permission or fingerprint")
        });
        cx.subscribe(&query, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) && !this.catalog.online {
                this.catalog.selection.replace(None);
                cx.notify();
            }
        })
        .detach();
        let key = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Full independently verified public key")
        });
        Self {
            folder,
            query,
            category: search::Category::default(),
            key,
            entries: Vec::new(),
            online_entries: Vec::new(),
            online: false,
            screenshot: None,
            errors: Vec::new(),
            selection: Selection::default(),
            status: "Enter a local catalog folder and select Refresh.".into(),
            busy: false,
        }
    }

    fn selected_online(&self) -> Option<&marketplace::Entry> {
        self.online
            .then_some(self.selection.index)
            .flatten()
            .and_then(|index| self.online_entries.get(index))
    }

    fn visible_entry(&self, index: usize, cx: &Context<Iarsee>) -> Option<&CatalogEntry> {
        if self.online {
            self.online_entries.get(index).map(|entry| &entry.details)
        } else {
            search::visible_entry(
                &self.entries,
                index,
                &self.query.read(cx).value(),
                self.category,
            )
        }
    }

    fn selected_details(&self, cx: &Context<Iarsee>) -> Option<&CatalogEntry> {
        self.visible_entry(self.selection.index?, cx)
    }
}

impl Iarsee {
    fn catalog_action_current(&self, rendered: Selection) -> bool {
        self.overlay == Some(Overlay::Catalog)
            && self.ws.results.is_none()
            && !self.catalog.busy
            && self.catalog.selection == rendered
    }

    fn catalog_note(&self, text: impl Into<SharedString>) -> Div {
        div()
            .text_size(px(12.))
            .text_color(rgb(self.ws.theme.muted))
            .child(text.into())
    }

    fn catalog_field(&self, title: &'static str, input: &Entity<InputState>) -> Div {
        col().gap_1().child(tag(title, self.ws.theme.text)).child(
            row()
                .h(px(36.))
                .px_2()
                .border_1()
                .border_color(rgb(self.ws.theme.border))
                .bg(rgb(self.ws.theme.bg))
                .child(Input::new(input).appearance(false)),
        )
    }

    pub(super) fn open_catalog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Retain the displayed review, but retire callbacks from the closed panel.
        self.catalog.selection.replace(self.catalog.selection.index);
        if !self.catalog.online && !self.catalog.folder.read(cx).value().trim().is_empty() {
            self.refresh_catalog(window, cx);
        }
    }

    fn refresh_catalog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.catalog.busy {
            return;
        }
        self.catalog.online = false;
        let folder = self.catalog.folder.read(cx).value().trim().to_owned();
        self.catalog.selection.replace(None);
        self.catalog.screenshot = None;
        self.catalog.entries.clear();
        self.catalog.errors.clear();
        if folder.is_empty() {
            self.catalog.status = "Enter a local catalog folder and select Refresh.".into();
            cx.notify();
            return;
        }
        self.catalog.busy = true;
        self.catalog.status = "Scanning local packages…".into();
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { packages::catalog(&PathBuf::from(folder)) });
        cx.spawn_in(window, async move |weak, cx| {
            let result = task.await;
            Self::update_host(&weak, cx, |this, _, cx| {
                this.catalog.busy = false;
                match result {
                    Ok((entries, errors)) => {
                        this.catalog.entries = entries;
                        this.catalog.errors = errors;
                        this.catalog.status = if this.catalog.entries.is_empty() {
                            "No signed packages found. Put signed package folders inside this local folder, then refresh.".into()
                        } else { "Select a package to inspect it. Publisher claims are not trusted.".into() };
                    }
                    Err(error) => this.catalog.status = format!("Cannot scan catalog: {error}. Create the local folder or enter an existing one, then refresh."),
                }
                cx.notify();
            });
        }).detach();
    }

    fn check_marketplace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.catalog.busy {
            return;
        }
        self.catalog.online = true;
        self.catalog.selection.replace(None);
        self.catalog.screenshot = None;
        self.catalog.online_entries.clear();
        self.catalog.errors.clear();
        self.catalog.busy = true;
        self.catalog.status = "Checking the official Ritz marketplace…".into();
        cx.notify();
        let task = self.runtime.spawn(marketplace::check());
        cx.spawn_in(window, async move |weak, cx| {
            let result = task
                .await
                .unwrap_or_else(|_| Err("Marketplace check stopped.".into()));
            Self::update_host(&weak, cx, |this, _, cx| {
                this.catalog.busy = false;
                this.catalog.status = match result {
                    Ok((entries, errors)) => {
                        let empty = entries.is_empty();
                        this.catalog.online_entries = entries;
                        this.catalog.errors = errors;
                        if empty {
                            "No reviewable releases found.".into()
                        } else {
                            "Select a release to review its version, publisher and permissions."
                                .into()
                        }
                    }
                    Err(error) => format!("Cannot check the marketplace: {error}"),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn preview_marketplace(
        &mut self,
        rendered: Selection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.catalog_action_current(rendered) {
            return;
        }
        let Some(entry) = self.catalog.selected_online().cloned() else {
            return;
        };
        self.catalog.busy = true;
        self.catalog.status = "Loading the marketplace screenshot…".into();
        cx.notify();
        let task = self.runtime.spawn(marketplace::screenshot(entry));
        cx.spawn_in(window, async move |weak, cx| {
            let result = task
                .await
                .unwrap_or_else(|_| Err("Screenshot request stopped.".into()));
            Self::update_host(&weak, cx, |this, _, cx| {
                this.catalog.busy = false;
                match result {
                    Ok(mut pixels) => {
                        let (width, height) = pixels.dimensions();
                        for pixel in pixels.pixels_mut() {
                            pixel.0.swap(0, 2);
                        }
                        let image = Arc::new(RenderImage::new([image::Frame::new(pixels)]));
                        this.catalog.screenshot = Some((image, width, height));
                        this.catalog.status.clear();
                    }
                    Err(error) => this.catalog.status = format!("Cannot load screenshot: {error}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn install_catalog(
        &mut self,
        rendered: Selection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.catalog_action_current(rendered) {
            return;
        }
        let online = self.catalog.selected_online().cloned();
        if online.as_ref().is_some_and(|entry| !entry.can_install) {
            return;
        }
        let Some(entry) = self.catalog.selected_details(cx).cloned() else {
            return;
        };
        let key = if let Some(key) = online.as_ref().and_then(|entry| entry.trusted_key.clone()) {
            key
        } else if entry.id == "maple" && entry.publisher == MAPLE_KEY {
            MAPLE_KEY.to_owned()
        } else {
            self.catalog.key.read(cx).value().trim().to_owned()
        };
        if key.is_empty() {
            self.catalog.status =
                "Enter the complete publisher key obtained independently of this catalog.".into();
            cx.notify();
            return;
        }
        // Stop active apps and expire grants before changing any files.
        self.docked = None;
        self.ws.plugins.command("reload");
        self.catalog.busy = true;
        self.catalog.status = if online.is_some() {
            "Downloading, verifying and installing…".into()
        } else {
            "Verifying and installing…".into()
        };
        cx.notify();
        let runtime = self.runtime.clone();
        let task = cx.background_executor().spawn(async move {
            match online {
                Some(entry) => runtime
                    .spawn(marketplace::install(entry, key))
                    .await
                    .unwrap_or_else(|_| Err("Marketplace install stopped.".into())),
                None => packages::install_reviewed(&entry, &key),
            }
        });
        cx.spawn_in(window, async move |weak, cx| {
            let result = task.await;
            Self::update_host(&weak, cx, |this, _, cx| {
                this.catalog.busy = false;
                this.docked = None;
                this.ws.plugins.command("reload");
                this.catalog.selection.replace(None);
                this.catalog.screenshot = None;
                this.catalog.entries.clear();
                this.catalog.online_entries.clear();
                this.catalog.errors.clear();
                let refresh = if this.catalog.online { "Check releases" } else { "Refresh" };
                this.catalog.status = match result {
                    Ok(message) => format!("{message}. Grants expired; review and enable separately. Select {refresh} to see the installed state."),
                    Err(error) => format!("Install failed: {error}. Grants expired; select {refresh} before retrying."),
                };
                cx.notify();
            });
        }).detach();
    }

    pub(super) fn catalog_panel(&self, cx: &Context<Self>) -> Div {
        let t = &self.ws.theme;
        let button = |id: &'static str, label: &'static str| {
            row()
                .id(id)
                .cursor_pointer()
                .px_3()
                .py_1()
                .bg(rgb(t.raised))
                .border_1()
                .border_color(rgb(t.border))
                .hover(move |s| s.border_color(rgb(t.accent)))
                .child(label)
        };
        let rendered = self.catalog.selection;
        let online = self.catalog.selected_online();
        if let Some(entry) = self.catalog.selected_details(cx) {
            let sample = entry.id == "maple" && entry.publisher == MAPLE_KEY;
            let pinned = online.is_some_and(|entry| entry.trusted_key.is_some()) && !sample;
            let can_install = online.is_none_or(|entry| entry.can_install);
            return col().flex_none().gap_2()
                .child(row().gap_2()
                    .child(self.icon(Glyph::Puzzle,18.,t.accent))
                    .child(self.display(entry.title.clone(), t.text, 16.))
                    .child(div().flex_1())
                    .child(tag(entry.installed.clone(),t.secondary)))
                .child(col().flex_none().gap_1().p_2().bg(rgb(t.bg)).border_l_2().border_color(rgb(t.accent))
                    .child(tag(format!("{}  /  {}",entry.id,entry.runtime),t.accent))
                    .child(self.catalog_note(entry.version.clone()))
                    .child(self.catalog_note(format!("Publisher · {}",entry.fingerprint)))
                    .child(self.catalog_note(entry.publisher.clone()))
                    .child(tag("Requested permissions", t.text))
                    .children(if entry.permissions.is_empty() { vec![self.catalog_note("None declared.")] } else {
                        entry.permissions.iter().map(|p| self.catalog_note(p.clone())).collect()
                    }))
                .when(sample,|s|s.child(tag("Signed demo · matches the Maple key built into iarsee",t.accent)))
                .when(pinned, |s| s.child(tag("Matches the installed publisher pin", t.accent)))
                .when(can_install && !sample && !pinned,|s|s.child(self.catalog_field("Paste the full key verified independently of this catalog", &self.catalog.key)))
                .when_some(self.catalog.screenshot.as_ref(), |s, (image, width, height)| {
                    s.child(self.catalog_note("Marketplace screenshot"))
                        .child(img(image.clone()).w(px(*width as f32)).h(px(*height as f32)))
                })
                .child(self.catalog_note("Installing stops running apps and expires grants. Review access again in Plugins."))
                .when(!self.catalog.status.is_empty(),|s|s.child(self.catalog_note(self.catalog.status.clone()).text_color(rgb(t.warning))))
                .child(row().gap_2()
                    .when(!self.catalog.busy, |s| s
                        .child(button("catalog-back","Back").on_click(cx.listener(move |this,_,w,cx| {
                            if !this.catalog_action_current(rendered) {
                                return;
                            }
                            if this.catalog.online {
                                this.catalog.selection.replace(None);
                                this.catalog.screenshot = None;
                                this.catalog.status = "Select a release to review it.".into();
                                cx.notify();
                            } else {
                                this.refresh_catalog(w,cx);
                            }
                        })))
                        .when(online.is_some_and(|entry| entry.has_screenshot()) && self.catalog.screenshot.is_none(), |s| {
                            s.child(button("marketplace-screenshot", "Load screenshot")
                                .on_click(cx.listener(move |this, _, w, cx| this.preview_marketplace(rendered,w,cx))))
                        })
                        .when(can_install,|s|s.child(button("catalog-install", if online.is_some() { "Download & install" } else { "Install / update" })
                            .bg(rgb(t.accent)).text_color(rgb(t.bg))
                            .on_click(cx.listener(move |this,_,w,cx|this.install_catalog(rendered,w,cx)))))));
        }
        let mut panel =
            col()
                .flex_none()
                .gap_2()
                .when(!self.catalog.online, |s| s.child(
                    row()
                        .gap_2()
                        .child(div().flex_1().child(
                            self.catalog_field("Local catalog folder", &self.catalog.folder),
                        ))
                        .child(button("catalog-refresh", "Refresh").mt_4().on_click(
                            cx.listener(move |this, _, window, cx| {
                                if this.catalog_action_current(rendered) {
                                    this.refresh_catalog(window, cx);
                                }
                            }),
                        )),
                ))
                .child(self.catalog_note("Browse online contacts the official Ritz catalog on raw.githubusercontent.com only when requested."))
                .when(!self.catalog.busy, |s| s.child(row().gap_2()
                    .when(self.catalog.online, |r| r.child(button("catalog-local", "Local browser").on_click(
                        cx.listener(move |this, _, w, cx| {
                            if this.catalog_action_current(rendered) {
                                this.refresh_catalog(w, cx);
                            }
                        }),
                    )))
                    .child(button("catalog-online", if self.catalog.online { "Check releases" } else { "Browse online" }).on_click(
                        cx.listener(move |this, _, w, cx| {
                            if this.catalog_action_current(rendered) {
                                this.check_marketplace(w, cx);
                            }
                        }),
                    ))))
                .child(self.catalog_note(self.catalog.status.clone()));
        for error in &self.catalog.errors {
            panel = panel.child(
                self.catalog_note(format!("Skipped: {error}"))
                    .text_color(rgb(t.warning)),
            );
        }
        let browsing_online = self.catalog.online;
        let entries: Vec<_> = if browsing_online {
            self.catalog
                .online_entries
                .iter()
                .map(|entry| &entry.details)
                .enumerate()
                .collect()
        } else {
            let mut filters = row().flex_none().flex_wrap().gap_1();
            for (category, label) in search::Category::OPTIONS {
                filters = filters.child(
                    button(label, label)
                        .when(self.catalog.category == category, |s| {
                            s.bg(rgb(t.accent)).text_color(rgb(t.bg))
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.catalog.online || this.catalog.selection != rendered {
                                return;
                            }
                            this.catalog.selection.replace(None);
                            this.catalog.category = category;
                            cx.notify();
                        })),
                );
            }
            panel = panel
                .child(self.catalog_field("Search local packages", &self.catalog.query))
                .child(filters);
            let local = &self.catalog.entries;
            match search::local_indices(
                local,
                &self.catalog.query.read(cx).value(),
                self.catalog.category,
            ) {
                Ok(indices) => {
                    if indices.is_empty() && !local.is_empty() {
                        panel =
                            panel.child(self.catalog_note(
                                "No local matches. Try another search or select All.",
                            ));
                    }
                    indices.into_iter().map(|i| (i, &local[i])).collect()
                }
                Err(message) => {
                    panel = panel.child(self.catalog_note(message).text_color(rgb(t.warning)));
                    Vec::new()
                }
            }
        };
        for (index, entry) in entries {
            panel = panel.child(
                row()
                    .id(("catalog-entry", index))
                    .cursor_pointer()
                    .p_3()
                    .gap_3()
                    .border_1()
                    .border_color(rgb(t.border))
                    .hover(move |s| s.border_color(rgb(t.accent)))
                    .bg(rgb(t.bg))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if !this.catalog_action_current(rendered)
                            || this.catalog.online != browsing_online
                            || this.catalog.visible_entry(index, cx).is_none()
                        {
                            return;
                        }
                        this.catalog
                            .key
                            .update(cx, |s, cx| s.set_value("", window, cx));
                        this.catalog.status.clear();
                        this.catalog.screenshot = None;
                        this.catalog.selection.replace(Some(index));
                        cx.notify();
                    }))
                    .child(self.icon(Glyph::Puzzle, 20., t.accent))
                    .child(col().flex_1().gap_1().child(entry.title.clone()).child(
                        self.catalog_note(format!(
                            "{} · {} · {}",
                            entry.id, entry.version, entry.installed
                        )),
                    ))
                    .child(tag(entry.runtime.clone(), t.secondary))
                    .child(self.icon(Glyph::ChevronRight, 14., t.muted)),
            );
        }
        panel.child(self.catalog_note(
            "Use a key from a trusted source. Installing a package never enables it.",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::Selection;

    #[test]
    fn replacing_the_list_retires_row_callbacks_even_without_a_selection() {
        let mut current = Selection::default();
        let rendered = current;
        current.replace(None);
        assert_ne!(current, rendered);
        assert_eq!(current.index, None);
    }

    #[test]
    fn old_review_cannot_target_another_entry_or_a_reused_index() {
        let mut current = Selection::default();
        current.replace(Some(4));
        let review = current;
        current.replace(None);
        assert_ne!(current, review);
        current.replace(Some(2));
        assert_ne!(current, review);
        current.replace(Some(4));
        assert_eq!(current.index, review.index);
        assert_ne!(current, review);
    }
}
