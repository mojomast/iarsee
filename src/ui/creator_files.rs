//! Explicit, unencrypted, portable definitions. No room, account or plugin APIs.
use super::*;
use iarsee_studio::Project;
use iarsee_workspaces::{PixelBoard, SpritePixels, Template};
use std::{
    fs::{self, Metadata, OpenOptions},
    io::{Read, Write},
    path::Path,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Format {
    App,
    Workspace,
    Space,
    Sprite,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Document {
    App(Project),
    Workspace(Template),
    Sprite(SpritePixels),
}

type Result<T> = std::result::Result<T, &'static str>;

impl Format {
    fn for_path(self, path: &Path) -> Self {
        if self == Self::Workspace
            && path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case(Self::Space.extension()))
        {
            Self::Space
        } else {
            self
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Self::App => "iarsee-app",
            Self::Workspace => "iarsee-workspace",
            Self::Space => "iarspace",
            Self::Sprite => "iarsee-sprite",
        }
    }

    fn limit(self) -> usize {
        match self {
            Self::App => iarsee_studio::MAX_PACKAGE_BYTES,
            Self::Workspace => iarsee_workspaces::MAX_TEMPLATE_BYTES,
            Self::Space => iarsee_workspaces::space::MAX_BYTES,
            Self::Sprite => PixelBoard::MAX_SPRITE_BYTES,
        }
    }

    fn check_path(self, path: &Path) -> Result<()> {
        #[cfg(windows)]
        {
            use std::path::{Component, Prefix};
            if !matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)))
                || path.components().any(
                    |part| matches!(part,Component::Normal(s) if s.to_string_lossy().contains(':')),
                )
            {
                return Err("Select a local file on a drive.");
            }
        }
        if !path.is_absolute()
            || !path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case(self.extension()))
        {
            return Err(match self {
                Self::App => "Choose a .iarsee-app file.",
                Self::Workspace | Self::Space => "Choose a .iarsee-workspace or .iarspace file.",
                Self::Sprite => "Choose a .iarsee-sprite file.",
            });
        }
        Ok(())
    }

    fn decode(self, bytes: &[u8]) -> Result<Document> {
        match self {
            Self::App => iarsee_studio::decode(bytes)
                .map(Document::App)
                .map_err(|_| "Invalid app definition."),
            Self::Workspace => Template::import_json(bytes)
                .map(Document::Workspace)
                .map_err(|_| "Invalid workspace definition."),
            Self::Space => iarsee_workspaces::space::decode(bytes).map(Document::Workspace),
            Self::Sprite => PixelBoard::import_sprite_json(bytes)
                .map(Document::Sprite)
                .map_err(|_| "Invalid sprite."),
        }
    }

    fn regular(self, meta: Metadata) -> Result<()> {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes()
                & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
                != 0
            {
                return Err("Choose a regular file.");
            }
        }
        if !meta.is_file() || meta.len() > self.limit() as u64 {
            return Err("Choose a regular file within the size limit.");
        }
        Ok(())
    }

    fn read(self, path: &Path) -> Result<Document> {
        self.for_path(path).read_checked(path)
    }

    fn read_checked(self, path: &Path) -> Result<Document> {
        const ERROR: &str = "Could not read this definition.";
        self.check_path(path)?;
        self.regular(fs::symlink_metadata(path).map_err(|_| ERROR)?)?;
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.custom_flags(
                windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT,
            );
        }
        let file = options.open(path).map_err(|_| ERROR)?;
        self.regular(file.metadata().map_err(|_| ERROR)?)?;
        let mut bytes = Vec::new();
        file.take(self.limit() as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| ERROR)?;
        self.decode(&bytes)
    }
}

impl Document {
    fn format(&self) -> Format {
        match self {
            Self::App(_) => Format::App,
            Self::Workspace(_) => Format::Workspace,
            Self::Sprite(_) => Format::Sprite,
        }
    }

    fn publish(&self, path: &Path) -> Result<()> {
        const ERROR: &str = "Export failed. Choose a new file in a writable folder.";
        let format = self.format().for_path(path);
        format.check_path(path)?;
        let bytes = match self {
            Self::App(project) => iarsee_studio::export(project).map_err(|_| ERROR)?,
            Self::Workspace(template) if format == Format::Space => {
                iarsee_workspaces::space::encode(template)?
            }
            Self::Workspace(template) => template.export_json().map_err(|_| ERROR)?,
            Self::Sprite(pixels) => PixelBoard::export_sprite_json(pixels).map_err(|_| ERROR)?,
        };
        let mut staging =
            tempfile::NamedTempFile::new_in(path.parent().ok_or(ERROR)?).map_err(|_| ERROR)?;
        staging.write_all(&bytes).map_err(|_| ERROR)?;
        staging.as_file().sync_all().map_err(|_| ERROR)?;
        staging.persist_noclobber(path).map_err(|_| ERROR)?;
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Files {
    status: Option<&'static str>,
    request: Option<std::sync::Arc<()>>,
}

impl Iarsee {
    pub(super) fn file_pending(&self) -> bool {
        self.creator_files.request.is_some()
    }

    fn file_view(&self) -> Option<(Format, Option<Document>)> {
        match self.overlay? {
            Overlay::AppStudio if self.app_studio.on_canvas() => Some((
                Format::App,
                self.app_studio
                    .current_project()
                    .cloned()
                    .map(Document::App),
            )),
            Overlay::Workspaces if !self.workspace_manager.reviewing() => Some((
                Format::Workspace,
                Some(Document::Workspace(
                    self.workspace_manager.selected_template(),
                )),
            )),
            Overlay::Pixels => Some((
                Format::Sprite,
                Some(Document::Sprite(self.sprite_editor.pixels())),
            )),
            _ => None,
        }
    }

    pub(super) fn creator_panel(
        &mut self,
        panel: Overlay,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        if self.creator_storage.blocking() {
            return self.definition_controls(cx);
        }
        let body = match panel {
            Overlay::AppStudio => self.app_studio_panel(window, cx).into_any_element(),
            Overlay::Workspaces => self.workspace_manager_panel(window, cx).into_any_element(),
            Overlay::Pixels => self.sprite_editor_panel(window, cx).into_any_element(),
            _ => return col(),
        };
        col()
            .gap_2()
            .when_some(self.creator_storage.notice(), |p, s| {
                p.child(self.panel_note(s.to_string()))
            })
            .when_some(self.creator_files.status, |p, s| {
                p.child(self.panel_note(s))
            })
            .child(body)
            .when(
                self.file_view().is_some() && self.creator_files.request.is_none(),
                |p| p.child(self.definition_controls(cx)),
            )
    }

    pub(super) fn file_footer(&self, cx: &Context<Self>) -> Div {
        if self.creator_storage.blocking() {
            return self.panel_note("Protected storage · local device only");
        }
        let Some((_, document)) = self.file_view() else {
            return self.panel_note("Finish the current step to use files.");
        };
        if self.creator_files.request.is_some() {
            return self.panel_note("Waiting for file operation…");
        }
        row()
            .gap_1()
            .flex_wrap()
            .child(self.panel_action("Open file…", Choice::DefinitionFile(false), false, cx))
            .when(document.is_some(), |r| {
                r.child(self.panel_action(
                    if self.overlay == Some(Overlay::Workspaces) {
                        "Export template (unencrypted)…"
                    } else {
                        "Export unencrypted…"
                    },
                    Choice::DefinitionFile(true),
                    false,
                    cx,
                ))
            })
            .when(self.overlay == Some(Overlay::Workspaces), |r| {
                r.child(self.panel_action(
                    "Export package (unencrypted)…",
                    Choice::ExportSpace,
                    false,
                    cx,
                ))
                .child(self.panel_action(
                    "Sprite Editor",
                    Choice::Open(Overlay::Pixels),
                    false,
                    cx,
                ))
            })
            .when(self.overlay != Some(Overlay::Workspaces), |r| {
                r.child(self.panel_action(
                    "Workspaces",
                    Choice::Open(Overlay::Workspaces),
                    false,
                    cx,
                ))
            })
    }

    pub(super) fn pick_definition(
        &mut self,
        saving: bool,
        package: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.creator_storage.blocking() {
            return;
        }
        let Some((format, snapshot)) = self.file_view() else {
            return;
        };
        if package && (!saving || format != Format::Workspace) {
            return;
        }
        let destination = if package { Format::Space } else { format };
        if self.creator_files.request.is_some() || (saving && snapshot.is_none()) {
            return;
        }
        let token = std::sync::Arc::new(());
        let generation = self.workspace_manager.generation();
        let studio = self.app_studio.click_token.clone();
        self.creator_files.request = Some(token.clone());
        self.creator_files.status = None;
        let export = saving.then(|| snapshot.clone()).flatten();
        let open = export.is_none().then(|| {
            cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("Review".into()),
            })
        });
        let save = export.is_some().then(|| {
            cx.prompt_for_new_path(
                Path::new("."),
                Some(&format!("untitled.{}", destination.extension())),
            )
        });
        cx.spawn_in(window, async move |weak, cx| {
            let path = if let Some(prompt) = open {
                prompt
                    .await
                    .ok()
                    .and_then(|r| r.ok())
                    .flatten()
                    .and_then(|mut paths| (paths.len() == 1).then(|| paths.remove(0)))
            } else if let Some(prompt) = save {
                prompt.await.ok().and_then(|r| r.ok()).flatten()
            } else {
                None
            };
            let active = |this: &Self| {
                this.creator_files
                    .request
                    .as_ref()
                    .is_some_and(|request| std::sync::Arc::ptr_eq(request, &token))
            };
            let selection_changed = |this: &Self| match format {
                Format::Workspace | Format::Space => {
                    !std::sync::Arc::ptr_eq(&generation, &this.workspace_manager.generation())
                }
                Format::App => !std::rc::Rc::ptr_eq(&studio, &this.app_studio.click_token),
                Format::Sprite => false,
            };
            let mut approved = false;
            Self::update_host(&weak, cx, |this, _, cx| {
                if !active(this) {
                    return;
                }
                if path.is_none()
                    || selection_changed(this)
                    || this.file_view() != Some((format, snapshot.clone()))
                {
                    this.creator_files = Files::default();
                    cx.notify();
                } else {
                    approved = true;
                }
            });
            let Some(path) = path.filter(|_| approved) else {
                return;
            };
            let result = cx
                .background_executor()
                .spawn(async move {
                    match export {
                        Some(document) => destination
                            .check_path(&path)
                            .and_then(|()| document.publish(&path))
                            .map(|()| None),
                        None => format.read(&path).map(Some),
                    }
                })
                .await;
            Self::update_host(&weak, cx, |this, window, cx| {
                if !active(this) {
                    return;
                }
                this.creator_files.request = None;
                let status = match result {
                    Err(message) => message,
                    Ok(None) => "Exported the selected snapshot as unencrypted JSON.",
                    Ok(Some(_))
                        if selection_changed(this)
                            || this.file_view() != Some((format, snapshot)) =>
                    {
                        "Selection changed. Open the file again to review it."
                    }
                    Ok(Some(Document::App(project))) => {
                        match this.app_studio.review_file(project) {
                            Ok(()) => {
                                window.focus(&this.panel_focus, cx);
                                "File loaded for review. No permissions granted."
                            }
                            Err(_) => {
                                "Cannot review this project. Formatted JSON must fit in 32 KiB."
                            }
                        }
                    }
                    Ok(Some(Document::Workspace(template))) => {
                        this.workspace_manager.review_file(template);
                        window.focus(&this.panel_focus, cx);
                        ""
                    }
                    Ok(Some(Document::Sprite(pixels))) => {
                        this.sprite_editor.load(pixels);
                        "Opened local pixels. Undo restores the previous canvas."
                    }
                };
                this.creator_files.status = (!status.is_empty()).then_some(status);
                this.dialog_scroll.set_offset(point(px(0.), px(0.)));
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{Document, Format, fs};

    #[test]
    fn portable_files_round_trip_and_never_overwrite() {
        let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        for doc in [
            Document::App(iarsee_studio::bundled_project()),
            Document::Workspace(iarsee_workspaces::BundledTemplate::CreativeStudio.template()),
            Document::Sprite([[7; 16]; 16]),
        ] {
            let kind = doc.format();
            let path = dir.path().join("test").with_extension(kind.extension());
            doc.publish(&path).unwrap();
            assert!(doc.publish(&path).is_err());
            assert!(kind.read(&path).unwrap() == doc);
            assert!(kind.read(&path.with_extension("exe")).is_err());
            fs::write(&path, vec![0; kind.limit() + 1]).unwrap();
            assert!(kind.read(&path).is_err());
        }
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
    }

    #[test]
    fn workspace_picker_keeps_formats_distinct_and_never_overwrites_packages() {
        let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let doc =
            Document::Workspace(iarsee_workspaces::BundledTemplate::CreativeStudio.template());
        let package = dir.path().join("layout.IARSPACE");
        let legacy = package.with_extension("iarsee-workspace");
        doc.publish(&package).unwrap();
        assert!(doc.publish(&package).is_err());
        assert!(Format::Workspace.read(&package).unwrap() == doc);
        assert!(Format::App.read(&package).is_err());
        fs::rename(&package, &legacy).unwrap();
        assert!(Format::Workspace.read(&legacy).is_err());
        fs::remove_file(&legacy).unwrap();
        doc.publish(&legacy).unwrap();
        fs::rename(&legacy, &package).unwrap();
        assert!(Format::Workspace.read(&package).is_err());
        fs::write(&package, vec![0; Format::Space.limit() + 1]).unwrap();
        assert!(Format::Workspace.read(&package).is_err());
    }

    #[test]
    fn unknown_private_fields_cannot_be_imported_or_echoed() {
        for kind in [
            Format::App,
            Format::Workspace,
            Format::Space,
            Format::Sprite,
        ] {
            let error = kind.decode(br#"{"private":"secret"}"#).err().unwrap();
            assert!(!error.contains("secret"));
        }
    }
}
