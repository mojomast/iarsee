mod compare;

use iarsee_studio::{
    bundled_project, decode, export, new_identity, Action, Attribution, Control, Editor, Project,
    Session, MAX_PACKAGE_BYTES,
};
use std::{
    env,
    fs::{self, File},
    io::{self, BufRead, Read, Write},
    path::Path,
};

// Publish only complete, synced bytes. A same-directory hard link is atomic and
// refuses an existing destination; unsupported filesystems fail closed.
fn publish_with<F>(path: &Path, write: F) -> Result<(), String>
where
    F: FnOnce(&mut File) -> io::Result<()>,
{
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let mut created = None;
    for _ in 0..8 {
        let temp = parent.join(format!(".{}.tmp", new_identity()?));
        match File::options().write(true).create_new(true).open(&temp) {
            Ok(file) => {
                created = Some((temp, file));
                break;
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("could not create temporary package: {e}")),
        }
    }
    let (temp, mut file) = created.ok_or("could not allocate temporary package")?;
    let result = write(&mut file).and_then(|()| file.sync_all());
    drop(file);
    let result = result.and_then(|()| fs::hard_link(&temp, path));
    let cleanup = fs::remove_file(&temp);
    match (result, cleanup) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(e), Ok(())) => Err(format!("package was not published: {e}")),
        (Ok(()), Err(e)) => Err(format!(
            "package published, but temporary file cleanup failed: {e}"
        )),
        (Err(e), Err(cleanup)) => Err(format!(
            "package was not published: {e}; temporary file cleanup failed: {cleanup}"
        )),
    }
}

fn publish(path: &Path, data: &[u8]) -> Result<(), String> {
    publish_with(path, |file| file.write_all(data))
}

fn prompt(message: &str) -> Result<String, String> {
    print!("{message}");
    io::stdout().flush().map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    io::stdin()
        .lock()
        .take(1025)
        .read_until(b'\n', &mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.is_empty() {
        return Err("input ended; nothing further was saved".into());
    }
    if bytes.len() > 1024 {
        return Err("input line too long".into());
    }
    let line = String::from_utf8(bytes).map_err(|_| "input must be UTF-8")?;
    Ok(line.trim_end_matches(['\r', '\n']).to_string())
}

fn consent(message: &str) -> Result<bool, String> {
    Ok(prompt(message)? == "yes")
}

// The interactive journey deliberately accepts a filename, never a local path.
fn safe_filename(name: &str) -> Result<(), String> {
    if name.len() > 100
        || name.starts_with('.')
        || !name.ends_with(".json")
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err("use a simple .json filename in the current directory".into());
    }
    Ok(())
}

fn show_view(heading: &str, session: &Session) {
    let view = session.view();
    println!("{heading}: {:?} ({})", view.title, view.accent);
    for c in view.controls {
        print!("  [{}] {:?}", c.id, c.label);
        if !c.value.is_empty() {
            print!(" | {:?}", c.value);
        }
        println!();
    }
}

fn demo(project: &Project) -> Result<(), String> {
    let mut session = Session::new(project)?;
    for c in &project.controls {
        match c {
            Control::Counter { id, .. } => session.apply(Action::Increment {
                control: id.clone(),
            })?,
            Control::Poll { id, .. } => {
                for (participant, option) in [("alice", 0), ("bob", 1)] {
                    session.apply(Action::Vote {
                        control: id.clone(),
                        participant: participant.into(),
                        option,
                    })?;
                }
            }
            _ => {}
        }
    }
    show_view("Local synthetic run", &session);
    Ok(())
}

fn show_claim(a: &Attribution) {
    println!(
        "  {} r{} | author {:?} | license {:?} | source {:?}",
        a.project, a.revision, a.author, a.license, a.source
    );
}

// Static, with each untrusted label and option quoted separately. No Session.
fn inspect(project: &Project) {
    println!(
        "Project {:?} | {} r{} | schema {} | accent {}",
        project.title, project.id, project.revision, project.version, project.accent
    );
    if let Some(parent) = &project.parent {
        println!(
            "Immediate source: {} r{} (schema {})",
            parent.id, parent.revision, parent.schema_version
        );
    }
    println!("Attribution (unverified claims, oldest first):");
    for claim in &project.lineage {
        show_claim(claim);
    }
    println!("Static preview:");
    render_controls(project);
    println!("Inert data. No code, grants, network access or session state imported.");
    println!("Verify source and license terms independently before reuse.");
}

// Render the initial widget state directly from validated declarations. The
// schema has no external capabilities; a package cannot supply this notice.
fn render_controls(project: &Project) {
    println!("Requested capabilities: none (local controls only)");
    for (index, control) in project.controls.iter().enumerate() {
        print!("  {}. ", index + 1);
        match control {
            Control::Text { id, label } => println!("Text [{id}] {label:?}"),
            Control::Counter { id, label, step } => {
                println!("Counter [{id}] {label:?} | 0 [step +{step}]")
            }
            Control::Poll { id, label, options } => {
                println!("Poll [{id}] {label:?} | one choice per participant");
                for (index, option) in options.iter().enumerate() {
                    println!("     ( ) {}. {option:?} | 0 votes", index + 1);
                }
            }
        }
    }
}

fn live_preview(project: &Project) {
    println!(
        "Live preview: {:?} ({}) | contribution license: {:?}",
        project.title,
        project.accent,
        project.lineage.last().unwrap().license
    );
    render_controls(project);
}

fn starter() -> Result<Option<Editor>, String> {
    let source = bundled_project();
    println!("Bundled starter:");
    inspect(&source);
    if !consent("Have you reviewed and accepted these source/license claims for this local remix? Type yes: ")? {
        println!("Cancelled; no package exported.");
        return Ok(None);
    }
    Editor::remix(
        &source,
        "Local creator",
        "bundled:community-poll-v1",
        "CC0-1.0",
    )
    .map(Some)
}

fn edit_package(input: &str, name: &str) -> Result<(), String> {
    safe_filename(input)?;
    safe_filename(name)?;
    let source = read_package(input)?;
    inspect(&source);
    let editor = Editor::reviewed_remix(&source, "Local creator", |claim| {
        show_claim(claim);
        consent("Independently checked this source and accepted its terms for remix? Type yes: ")
    })?;
    edit(editor, name)
}

fn poll_options() -> Result<Vec<String>, String> {
    let input = prompt("Options (2-8 separated by |): ")?;
    Ok(input.split('|').map(|s| s.trim().to_string()).collect())
}

fn edit(mut editor: Editor, name: &str) -> Result<(), String> {
    println!(
        "New project id: {}; attribution author claim: Local creator.",
        editor.project().id
    );
    println!("Build: add text|counter|poll <id>, remove <id>, move <id> <position>");
    println!("Edit: appearance, label <id>, step <id>, title [id], options [id], license");
    println!("Review: undo, redo, inspect, preview, demo, save (new file: {name}), quit");
    println!("Saved fields are plain text. Keep private information out of the project.");
    live_preview(editor.project());
    loop {
        let line = prompt("Studio> ")?;
        let words: Vec<_> = line.split_whitespace().collect();
        let result = match words.as_slice() {
            ["inspect"] => {
                inspect(editor.project());
                continue;
            }
            ["undo"] => editor.undo(),
            ["redo"] => editor.redo(),
            ["add", "text", id] => editor.add_control(Control::Text {
                id: id.to_string(),
                label: prompt("Text: ")?,
            }),
            ["add", "counter", id] => editor.add_control(Control::Counter {
                id: id.to_string(),
                label: prompt("Counter label (initial step +1): ")?,
                step: 1,
            }),
            ["add", "poll", id] => editor.add_control(Control::Poll {
                id: id.to_string(),
                label: prompt("Poll title: ")?,
                options: poll_options()?,
            }),
            ["remove", id] => editor.remove_control(id),
            ["move", id, position] => match position.parse() {
                Ok(position) => editor.move_control(id, position),
                Err(_) => Err("expected a numbered position".into()),
            },
            ["appearance"] => {
                let title = prompt("Application title: ")?;
                let accent = prompt("Accent (#RRGGBB): ")?;
                editor.set_appearance(&title, &accent)
            }
            ["label", id] => editor.set_label(id, &prompt("Control label: ")?),
            ["step", id] => match prompt("Counter step (1-100): ")?.parse() {
                Ok(step) => editor.set_counter_step(id, step),
                Err(_) => Err("expected an integer".into()),
            },
            ["title"] | ["title", _] => {
                let title = prompt("Poll title: ")?;
                editor.set_poll_title(words.get(1).unwrap_or(&"poll"), &title)
            }
            ["options"] | ["options", _] => {
                editor.set_poll_options(words.get(1).unwrap_or(&"poll"), poll_options()?)
            }
            ["license"] => {
                println!("Only offer your own contribution under CC0 if you have the rights and understand the terms. This permits further remixing.");
                if prompt("Type CC0-1.0 to set the claim, anything else to cancel: ")? != "CC0-1.0"
                {
                    continue;
                }
                editor.offer_cc0();
                Ok(())
            }
            ["preview"] => {
                show_view("Clean isolated preview", &editor.preview()?);
                continue;
            }
            ["demo"] => {
                if consent("Run a fresh local demo with synthetic participants? Type yes: ")? {
                    demo(editor.project())?;
                } else {
                    println!("Demo cancelled.");
                }
                continue;
            }
            ["save"] | ["export"] => {
                inspect(editor.project());
                if consent(&format!(
                    "Write new project {name} without overwriting? Type yes: "
                ))? {
                    let data = export(editor.project())?;
                    publish(Path::new(name), &data)?;
                    println!("Saved {name}. History and simulation state were excluded.");
                    return Ok(());
                }
                println!("Save cancelled.");
                continue;
            }
            ["quit"] => {
                println!("Exited without exporting.");
                return Ok(());
            }
            _ => {
                println!("Unknown choice.");
                continue;
            }
        };
        match result {
            Ok(()) => live_preview(editor.project()),
            Err(e) => println!("Not changed: {e}"),
        }
    }
}

fn interactive_receive(name: &str) -> Result<(), String> {
    let project = read_package(name)?;
    inspect(&project);
    if consent("Reviewed this project and ready for a clean local synthetic session? Type yes: ")? {
        demo(&project)?;
    } else {
        println!("No session run.");
    }
    Ok(())
}

fn read_package(path: &str) -> Result<Project, String> {
    if !fs::symlink_metadata(path)
        .map_err(|e| e.to_string())?
        .is_file()
    {
        return Err("expected a regular project file".into());
    }
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(|e| e.to_string())?
        .take((MAX_PACKAGE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    decode(&bytes)
}
fn run() -> Result<(), String> {
    let args: Vec<_> = env::args().skip(1).collect();
    match args.as_slice() {
        [command, name] if command == "build" || command == "studio" => {
            safe_filename(name)?;
            if let Some(editor) = starter()? {
                edit(editor, name)?;
            }
        }
        [command, input, name] if command == "edit" => edit_package(input, name)?,
        [command] if command == "inspect" => inspect(&bundled_project()),
        [command, name] if command == "inspect" => {
            safe_filename(name)?;
            inspect(&read_package(name)?);
        }
        [command, before, after] if command == "compare" => {
            safe_filename(before)?;
            safe_filename(after)?;
            let old = read_package(before).map_err(|e| format!("{before}: {e}"))?;
            let new = read_package(after).map_err(|e| format!("{after}: {e}"))?;
            println!("Static comparison: {before} -> {after}");
            compare::report(&old, &new);
        }
        [command, name] if command == "receive" => {
            safe_filename(name)?;
            interactive_receive(name)?;
        }
        [command, path] if command == "remix" => {
            let Some(mut editor) = starter()? else {
                return Ok(());
            };
            editor.set_appearance("Our community poll", "#7744AA")?;
            editor.set_counter_step("counter", 2)?;
            editor.set_poll_options("poll", vec!["Music".into(), "Books".into()])?;
            let mut preview = editor.preview()?;
            preview.apply(Action::Vote {
                control: "poll".into(),
                participant: "alice".into(),
                option: 0,
            })?;
            show_view("Isolated preview", &preview);
            let data = export(editor.project())?;
            publish(Path::new(path), &data)?;
            println!("Exported inert package to {path}");
        }
        [command, path] if command == "review" => inspect(&read_package(path)?),
        [command, path] if command == "run" => interactive_receive(path)?,
        _ => {
            return Err("usage: iarsee-studio inspect [file.json] | compare <before.json> <after.json> | build <new.json> | studio <new.json> | edit <source.json> <new.json> | receive <file.json> | remix <new-file> | review <file> | run <file>".into())
        }
    }
    Ok(())
}
fn main() {
    if let Err(e) = run() {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publication_failure_never_exposes_partial_destination() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("cli-tests");
        fs::create_dir_all(&dir).unwrap();
        let dir = dir.join(new_identity().unwrap());
        fs::create_dir(&dir).unwrap();
        let dest = dir.join("package.json");
        let error = publish_with(&dest, |file| {
            file.write_all(b"partial")?;
            Err(io::Error::other("injected failure"))
        });
        assert!(error.is_err());
        assert!(!dest.exists());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        fs::write(&dest, b"original").unwrap();
        assert!(publish(&dest, b"replacement").is_err());
        assert_eq!(fs::read(&dest).unwrap(), b"original");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    }
}
