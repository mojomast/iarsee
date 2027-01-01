use iarsee_studio::{
    bundled_project, decode, export, new_identity, Action, Control, Editor, Project, Session,
    MAX_PACKAGE_BYTES,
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
    println!("Local synthetic run: {:#?}", session.view());
    Ok(())
}

fn interactive_studio(name: &str) -> Result<(), String> {
    safe_filename(name)?;
    let source = bundled_project();
    println!("Only the bundled starter is editable; imported packages cannot be remixed.");
    println!("Bundled editable source (declarative data): {source:#?}");
    println!("Source and license are claims in the bundled data, not proof of provenance or publisher trust. Verify license terms before reuse.");
    if !consent("Have you reviewed and accepted these source/license claims for this local remix? Type yes: ")? {
        println!("Cancelled; no package exported.");
        return Ok(());
    }
    let mut editor = Editor::remix(
        &source,
        "Local creator",
        "bundled:community-poll-v1",
        "CC0-1.0",
    )?;
    println!(
        "New project id: {}; attribution author claim: Local creator.",
        editor.project().id
    );
    loop {
        match prompt("Choose title, options, preview, demo, export, or quit: ")?.as_str() {
            "title" => {
                let title = prompt("Poll title: ")?;
                match editor.set_poll_title("poll", &title) {
                    Ok(()) => println!("Poll title updated."),
                    Err(e) => println!("Not changed: {e}"),
                }
            }
            "options" => {
                println!("Enter 2-8 options separated by | (no | inside an option).");
                let input = prompt("Options: ")?;
                let options = input.split('|').map(|s| s.trim().to_string()).collect();
                match editor.set_poll_options("poll", options) {
                    Ok(()) => println!("Poll options updated."),
                    Err(e) => println!("Not changed: {e}"),
                }
            }
            "preview" => println!("Clean isolated preview: {:#?}", editor.preview()?.view()),
            "demo" => {
                if consent("Run a fresh local demo with synthetic participants? Type yes: ")? {
                    demo(editor.project())?;
                } else {
                    println!("Demo cancelled.");
                }
            }
            "export" => {
                if consent("Export inert data as a new file in the current directory? Type yes: ")?
                {
                    let data = export(editor.project())?;
                    publish(Path::new(name), &data)?;
                    println!("Inert package exported. Preview and demo state were not included.");
                    return Ok(());
                }
                println!("Export cancelled.");
            }
            "quit" => {
                println!("Exited without exporting.");
                return Ok(());
            }
            _ => println!("Unknown choice."),
        }
    }
}

fn interactive_receive(name: &str) -> Result<(), String> {
    safe_filename(name)?;
    let project = read_package(name)?;
    println!("Validated inert package; all source, author, license, and attribution fields are unverified claims:");
    println!("{project:#?}");
    println!("Review claims and license terms independently. No publisher trust, grants, paths, or state are imported.");
    if consent("Run a clean local synthetic session? Type yes: ")? {
        demo(&project)?;
    } else {
        println!("No session run.");
    }
    Ok(())
}

fn read_package(path: &str) -> Result<iarsee_studio::Project, String> {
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
        [command, name] if command == "studio" => interactive_studio(name)?,
        [command, name] if command == "receive" => interactive_receive(name)?,
        [command, path] if command == "remix" => {
            let source = bundled_project();
            println!("Only the bundled starter is editable; imported packages cannot be remixed.");
            println!("Bundled source and license claims (unverified): {source:#?}");
            if !consent("Have you reviewed and accepted these source/license claims? Type yes: ")? {
                println!("Cancelled; no package exported.");
                return Ok(());
            }
            let mut editor = Editor::remix(
                &source,
                "Local creator",
                "bundled:community-poll-v1",
                "CC0-1.0",
            )?;
            editor.set_appearance("Our community poll", "#7744AA")?;
            editor.set_counter_step("counter", 2)?;
            editor.set_poll_options("poll", vec!["Music".into(), "Books".into()])?;
            let mut preview = editor.preview()?;
            preview.apply(Action::Vote {
                control: "poll".into(),
                participant: "alice".into(),
                option: 0,
            })?;
            println!("Isolated preview: {:#?}", preview.view());
            let data = export(editor.project())?;
            publish(Path::new(path), &data)?;
            println!("Exported inert package to {path}");
        }
        [command, path] if command == "review" => {
            let project = read_package(path)?;
            println!("Validated inert package; attribution is unverified:");
            println!("{project:#?}");
            println!("No code, permissions, paths, or network access are imported. Run explicitly with: iarsee-studio run <package>");
        }
        [command, path] if command == "run" => {
            let project = read_package(path)?;
            demo(&project)?;
        }
        _ => {
            return Err("usage: iarsee-studio studio <new-filename.json> | receive <filename.json> | remix <new-file> | review <file> | run <file>".into())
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
