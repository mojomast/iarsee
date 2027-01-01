use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
};

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn directory() -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("cli-tests");
    fs::create_dir_all(&root).unwrap();
    let dir = root.join(format!(
        "{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&dir).unwrap();
    dir
}

fn cli(dir: &Path, args: &[&str], input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_iarsee-studio"))
        .current_dir(dir)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn output(o: &Output) -> String {
    String::from_utf8(o.stdout.clone()).unwrap()
}

#[test]
fn edit_preview_demo_export_and_recipient_review() {
    let creator = directory();
    let recipient = directory();
    let result = cli(&creator, &["studio", "poll.json"], "yes\ntitle\nFavourite animal?\noptions\nCats | Dogs\npreview\ndemo\nyes\npreview\nexport\nyes\n");
    assert!(result.status.success(), "{result:?}");
    let text = output(&result);
    assert!(text.contains("Favourite animal?"));
    assert!(text.contains("Cats: 0, Dogs: 0"));
    assert!(text.contains("Cats: 1, Dogs: 1"));
    assert_eq!(text.matches("Cats: 0, Dogs: 0").count(), 2);
    let bytes = fs::read(creator.join("poll.json")).unwrap();
    let project = iarsee_studio::decode(&bytes).unwrap();
    assert_eq!(
        project.lineage[0],
        iarsee_studio::bundled_project().lineage[0]
    );
    assert_eq!(project.lineage[1].license, "Unspecified");
    assert_eq!(project.lineage[1].project, project.id);
    let parent = project.parent.as_ref().unwrap();
    assert_eq!(parent.id, "community-poll");
    assert_eq!(parent.revision, 1);
    assert_eq!(parent.schema_version, 2);
    fs::write(recipient.join("poll.json"), bytes).unwrap();
    let review = cli(&recipient, &["receive", "poll.json"], "no\n");
    assert!(review.status.success());
    let text = output(&review);
    assert!(text.contains("unverified claims"));
    assert!(text.contains("Favourite animal?"));
    assert!(text.contains("No session run."));
    assert!(!text.contains("Local synthetic run:"));
    let run = cli(&recipient, &["receive", "poll.json"], "yes\n");
    assert!(run.status.success());
    assert!(output(&run).contains("Cats: 1, Dogs: 1"));
}

#[test]
fn consent_validation_no_overwrite_and_filename_scope() {
    let dir = directory();
    assert!(cli(&dir, &["studio", "poll.json"], "no\n").status.success());
    assert!(!dir.join("poll.json").exists());
    let result = cli(
        &dir,
        &["studio", "poll.json"],
        "yes\noptions\nOnly one\npreview\ndemo\nno\nexport\nno\nquit\n",
    );
    let text = output(&result);
    assert!(result.status.success());
    assert!(text.contains("Not changed: invalid poll options"));
    assert!(text.contains("Art: 0, Science: 0"));
    assert!(text.contains("Demo cancelled."));
    assert!(!dir.join("poll.json").exists());
    fs::write(dir.join("poll.json"), b"existing").unwrap();
    let overwrite = cli(&dir, &["studio", "poll.json"], "yes\nexport\nyes\n");
    assert!(!overwrite.status.success());
    assert_eq!(fs::read(dir.join("poll.json")).unwrap(), b"existing");
    assert!(!cli(&dir, &["studio", "../outside.json"], "")
        .status
        .success());
    assert!(!cli(&dir, &["receive", "../outside.json"], "")
        .status
        .success());
    assert!(!cli(&dir, &["studio", "other.json"], "").status.success());
    assert!(!dir.join("other.json").exists());
}

#[test]
fn recipient_rejects_invalid_package_before_consent() {
    let dir = directory();
    fs::write(dir.join("bad.json"), br#"{"version":1,"script":"bad"}"#).unwrap();
    let result = cli(&dir, &["receive", "bad.json"], "yes\n");
    assert!(!result.status.success());
    assert!(!output(&result).contains("Local synthetic run:"));
}

#[test]
fn identities_are_distinct_across_interactive_and_scripted_remixes() {
    let dir = directory();
    assert!(cli(&dir, &["studio", "one.json"], "yes\nexport\nyes\n")
        .status
        .success());
    assert!(cli(&dir, &["studio", "two.json"], "yes\nexport\nyes\n")
        .status
        .success());
    assert!(cli(&dir, &["remix", "three.json"], "no\n").status.success());
    assert!(!dir.join("three.json").exists());
    assert!(cli(&dir, &["remix", "three.json"], "yes\n")
        .status
        .success());
    let ids: Vec<_> = ["one.json", "two.json", "three.json"]
        .iter()
        .map(|name| {
            iarsee_studio::decode(&fs::read(dir.join(name)).unwrap())
                .unwrap()
                .id
        })
        .collect();
    assert!(ids
        .iter()
        .all(|id| id.starts_with("remix-") && id.len() == 38));
    assert_ne!(ids[0], ids[1]);
    assert_ne!(ids[1], ids[2]);
    assert_ne!(ids[0], ids[2]);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 3);
}
