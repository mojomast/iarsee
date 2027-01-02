use iarsee_workspaces::{
    AppReview, BundledTemplate, Launcher, Panel, Placement, Surface, Template, Theme, WindowBounds,
    Workspace, WorkspaceId, MAX_TEMPLATE_BYTES,
};
use std::{
    env,
    error::Error,
    ffi::OsStr,
    fs::{self, Metadata, OpenOptions},
    hint::black_box,
    io::{self, BufRead, Read, Seek, Write},
    path::Path,
    process::ExitCode,
    time::Instant,
};

const PRESETS: [(&str, BundledTemplate); 4] = [
    ("classic", BundledTemplate::Classic),
    ("friends", BundledTemplate::Friends),
    ("creative-studio", BundledTemplate::CreativeStudio),
    ("developer", BundledTemplate::Developer),
];

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn main() -> ExitCode {
    if let Err(error) = run() {
        eprintln!("{error}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn run() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    match args.as_slice() {
        [command, preset] if command == "export" || command == "demo" => {
            let &(name, builtin) = PRESETS
                .iter()
                .find(|(name, _)| preset == OsStr::new(name))
                .ok_or("choose classic, friends, creative-studio, or developer")?;
            if command == "demo" {
                return demo(builtin, io::stdin().lock(), io::stdout().lock());
            }
            let filename = format!("workspace-{name}.json");
            publish_template(Path::new("."), &filename, &builtin.template())?;
            println!("Exported {filename}");
        }
        [command, path] if command == "import" => {
            review_import(
                Path::new(path),
                io::stdin().lock(),
                io::stdout().lock(),
                io::stderr().lock(),
            )?;
        }
        [command] if command == "bench" => benchmark()?,
        _ => {
            return Err(
                "usage: workspace_cli <export|demo> <classic|friends|creative-studio|developer> \
                | import <file> | bench"
                    .into(),
            )
        }
    }
    Ok(())
}

fn publish_template(directory: &Path, filename: &str, template: &Template) -> Result<()> {
    let json = template.export_json()?;
    let mut staged = tempfile::NamedTempFile::new_in(directory)?;
    staged.write_all(&json)?;
    staged.as_file().sync_all()?;
    staged
        .persist_noclobber(directory.join(filename))
        .map_err(|failure| failure.error)?;
    Ok(())
}

fn regular_file(metadata: &Metadata) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::Error::other("reparse points are not template files"));
        }
    }
    if !metadata.is_file() {
        return Err(io::Error::other("template must be a regular file"));
    }
    Ok(())
}

fn load_template(path: &Path) -> Result<Template> {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        if let Some(Component::Prefix(prefix)) = path.components().next() {
            if !matches!(prefix.kind(), Prefix::Disk(_)) {
                return Err("template must use a local file path".into());
            }
        }
    }
    regular_file(&fs::symlink_metadata(path)?)?;

    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // A replacement between the metadata check and open cannot redirect
        // through a final symlink or block the open on a FIFO.
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }

    let file = options.open(path)?;
    let metadata = file.metadata()?;
    regular_file(&metadata)?;
    if metadata.len() > MAX_TEMPLATE_BYTES as u64 {
        return Err(iarsee_workspaces::Error::TemplateTooLarge.into());
    }

    // Cap the read even if the file grows after its size was checked.
    let mut json = Vec::new();
    file.take((MAX_TEMPLATE_BYTES + 1) as u64)
        .read_to_end(&mut json)?;
    Template::import_json(&json).map_err(|_| "invalid workspace template".into())
}

fn review_import(
    path: &Path,
    input: impl BufRead,
    mut output: impl Write,
    mut review: impl Write,
) -> Result<()> {
    let template = load_template(path)?;
    writeln!(review, "Review these workspace suggestions:")?;
    review.write_all(&template.export_json()?)?;
    writeln!(
        review,
        "\nPermission requests grant nothing. Personal preferences start at local defaults.\n\
         Type 'apply' and press Enter to create a new workspace identity:"
    )?;
    review.flush()?;

    let mut reply = Vec::new();
    input.take(16).read_until(b'\n', &mut reply)?;
    if !matches!(reply.as_slice(), b"apply\n" | b"apply\r\n") {
        return Err("import cancelled".into());
    }

    let launcher = Launcher::new(&template)?;
    writeln!(
        review,
        "Apps pending separate review. Stdout contains private host metadata."
    )?;
    serde_json::to_writer_pretty(&mut output, launcher.manifest())?;
    writeln!(output)?;
    Ok(())
}

fn demo(builtin: BundledTemplate, mut input: impl BufRead, mut out: impl Write) -> Result<()> {
    let template = builtin.template();
    let mut local = Launcher::new(&template)?;
    writeln!(
        out,
        "{} · suggested theme {:?}",
        builtin.name(),
        local.effective_theme()
    )?;
    for entry in local.entries().collect::<Vec<_>>() {
        writeln!(out, "{:?}: {:?}", entry.panel, entry.placement)?;
        let Panel::Application(app) = entry.panel else {
            continue;
        };
        writeln!(
            out,
            "Type 'enable' for a local {app:?} sample edit, or Enter to decline. No shared access."
        )?;
        out.flush()?;
        let mut reply = Vec::new();
        input.by_ref().take(32).read_until(b'\n', &mut reply)?;
        if !reply.is_empty() && !reply.ends_with(b"\n") {
            return Err("incomplete or oversized app decision".into());
        }
        if !matches!(reply.as_slice(), b"enable\n" | b"enable\r\n") {
            local.review(app, AppReview::Declined)?;
            writeln!(out, "Skipped {app:?}")?;
            continue;
        }
        local.review(app, AppReview::Enabled)?;
        match local.launch(entry.panel)? {
            Surface::PixelBoard(board) => board.paint(2, 3, 9).ok_or("invalid pixel")?,
            Surface::Checklist(list) => list
                .set_item(0, "Review sample", true)
                .ok_or("invalid task")?,
            _ => unreachable!(),
        }
        writeln!(out, "Edited {app:?} locally")?;
    }
    local.preferences_mut().compact = true;
    local.preferences_mut().theme_override = Some(Theme::Terminal);
    local.place(Panel::Chat, Placement::Secondary(0))?;
    local.place(
        Panel::Chat,
        Placement::Detached(WindowBounds {
            x: 20,
            y: 20,
            width: 720,
            height: 480,
        }),
    )?;
    writeln!(
        out,
        "Moved and detached Chat; local theme {:?}",
        local.effective_theme()
    )?;

    // Ephemeral demo only. A persistent host obtains this key from its OS vault.
    let mut key = zeroize::Zeroizing::new([0; 32]);
    getrandom::fill(&mut *key)?;
    let mut file = tempfile::tempfile_in(".")?;
    file.write_all(&local.seal(&key)?)?;
    file.rewind()?;
    let mut bytes = Vec::new();
    file.take((iarsee_workspaces::SEALED_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    let mut restored = Launcher::open(&key, &bytes)?;
    restored.place(Panel::Chat, Placement::Primary(0))?;
    writeln!(
        out,
        "Restored protected sample and docked Chat. Apps need fresh review."
    )?;
    let copy = restored.duplicate()?;
    let imported = Launcher::import_json(&restored.export_json()?)?;
    if copy.manifest().id() == imported.manifest().id()
        || local.manifest().id() == imported.manifest().id()
        || copy.export_json()? != template.export_json()?
    {
        return Err("workspace round trip failed".into());
    }
    writeln!(
        out,
        "Duplicated and imported with fresh identities and default personal settings."
    )?;
    Ok(())
}

fn benchmark() -> Result<()> {
    const ITERATIONS: u32 = 10_000;
    let id = WorkspaceId::new([1; 16])?;
    for (_, builtin) in PRESETS {
        let json = builtin.template().export_json()?;
        let start = Instant::now();
        for _ in 0..ITERATIONS {
            let template = Template::import_json(black_box(&json))?;
            black_box(Workspace::create(black_box(id), &template));
        }
        let average = start.elapsed().as_secs_f64() * 1_000_000.0 / f64::from(ITERATIONS);
        println!(
            "{}: {average:.2} µs/load ({ITERATIONS} iterations, {} bytes, in-memory JSON)",
            builtin.name(),
            json.len()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use iarsee_workspaces::WorkspaceManifest;
    use tempfile::TempDir;

    #[test]
    fn demo_requires_a_separate_complete_decision_for_each_tool() {
        let mut output = Vec::new();
        demo(
            BundledTemplate::CreativeStudio,
            b"enable\r\n\n".as_slice(),
            &mut output,
        )
        .unwrap();
        let text = String::from_utf8(output).unwrap();
        assert!(text.contains("Edited PixelBoard locally"));
        assert!(text.contains("Skipped Checklist"));
        assert!(text.contains("Restored protected sample"));
        assert!(!text.contains("Review sample"));
        assert!(demo(BundledTemplate::Friends, b"enable".as_slice(), io::sink()).is_err());
    }

    fn fixture() -> (TempDir, &'static str, Template) {
        (
            tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap(),
            "workspace-classic.json",
            BundledTemplate::Classic.template(),
        )
    }

    #[test]
    fn export_round_trips_and_preserves_an_existing_destination() {
        let (dir, filename, classic) = fixture();
        let path = dir.path().join(filename);
        publish_template(dir.path(), filename, &classic).unwrap();
        let original = fs::read(&path).unwrap();
        assert_eq!(load_template(&path).unwrap(), classic);
        assert!(
            publish_template(dir.path(), filename, &BundledTemplate::Developer.template()).is_err()
        );
        assert_eq!(fs::read(path).unwrap(), original);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn review_requires_explicit_approval_and_creates_fresh_identities() {
        let (dir, filename, template) = fixture();
        let path = dir.path().join(filename);
        publish_template(dir.path(), filename, &template).unwrap();
        for answer in [b"\n".as_slice(), b"apply", b"apply now\n"] {
            let mut output = Vec::new();
            let mut review = Vec::new();
            assert!(review_import(&path, answer, &mut output, &mut review).is_err());
            assert!(output.is_empty());
            assert!(String::from_utf8(review).unwrap().contains("Review"));
        }

        let mut previous_id = None;
        for answer in [b"apply\n".as_slice(), b"apply\r\n"] {
            let mut output = Vec::new();
            review_import(&path, answer, &mut output, io::sink()).unwrap();
            let manifest: WorkspaceManifest = serde_json::from_slice(&output).unwrap();
            assert_eq!(manifest.revision().get(), 1);
            assert_eq!(manifest.template(), template);
            assert_ne!(Some(manifest.id()), previous_id);
            previous_id = Some(manifest.id());
        }
        assert_eq!(load_template(&path).unwrap(), template);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn rejects_directories_invalid_json_and_oversize_files() {
        let (dir, filename, template) = fixture();
        let path = dir.path().join(filename);
        assert!(load_template(dir.path()).is_err());
        fs::write(&path, b"{}").unwrap();
        assert!(load_template(&path).is_err());

        let mut json = template.export_json().unwrap();
        json.resize(MAX_TEMPLATE_BYTES, b' ');
        fs::write(&path, &json).unwrap();
        assert_eq!(load_template(&path).unwrap(), template);
        json.push(b' ');
        fs::write(&path, &json).unwrap();
        assert!(matches!(
            load_template(&path)
                .unwrap_err()
                .downcast_ref::<iarsee_workspaces::Error>(),
            Some(iarsee_workspaces::Error::TemplateTooLarge)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinks_and_fifos() {
        let (dir, filename, template) = fixture();
        let path = dir.path().join(filename);
        let target = dir.path().join("target.json");
        fs::write(&target, template.export_json().unwrap()).unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        assert!(load_template(&path).is_err());
        assert!(publish_template(dir.path(), filename, &template).is_err());
        assert_eq!(fs::read(&target).unwrap(), template.export_json().unwrap());

        let fifo = dir.path().join("fifo");
        let status = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap();
        assert!(status.success());
        assert!(load_template(&fifo).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn rejects_device_namespaces_and_reserved_devices() {
        for path in [r"\\.\NUL", r"NUL"] {
            assert!(load_template(Path::new(path)).is_err());
        }
    }
}
