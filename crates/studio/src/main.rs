use iarsee_studio::{bundled_project, decode, export, Action, Editor, Session, MAX_PACKAGE_BYTES};
use std::{
    env,
    fs::File,
    io::{Read, Write},
};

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
        [command, path] if command == "remix" => {
            let source = bundled_project();
            let mut editor = Editor::remix(
                &source,
                "my-poll",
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
            File::options()
                .write(true)
                .create_new(true)
                .open(path)
                .map_err(|e| e.to_string())?
                .write_all(&data)
                .map_err(|e| e.to_string())?;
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
            let mut session = Session::new(&project)?;
            for c in &project.controls {
                match c {
                    iarsee_studio::Control::Counter { id, .. } => {
                        session.apply(Action::Increment {
                            control: id.clone(),
                        })?
                    }
                    iarsee_studio::Control::Poll { id, .. } => {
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
        }
        _ => {
            return Err("usage: iarsee-studio remix <new-file> | review <file> | run <file>".into())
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
