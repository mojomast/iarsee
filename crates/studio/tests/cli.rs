use std::{
    fs,
    io::{Seek, Write},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

fn directory() -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("cli-tests");
    fs::create_dir_all(&root).unwrap();
    let dir = root.join(iarsee_studio::new_identity().unwrap());
    fs::create_dir(&dir).unwrap();
    dir
}

fn cli(dir: &Path, args: &[&str], input: &str) -> Output {
    // Some commands reject the project before reading any prompts. Prepare
    // all input before spawning so an early exit cannot race a pipe write.
    let path = dir.join(format!(".stdin-{}", iarsee_studio::new_identity().unwrap()));
    let mut script = fs::File::options()
        .create_new(true)
        .read(true)
        .write(true)
        .open(&path)
        .unwrap();
    script.write_all(input.as_bytes()).unwrap();
    script.rewind().unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_iarsee-studio"))
        .current_dir(dir)
        .args(args)
        .stdin(script)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output();
    fs::remove_file(path).unwrap();
    result.unwrap()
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
fn live_builder_walkthrough() {
    let dir = directory();
    let result = cli(
        &dir,
        &["build", "club.json"],
        "yes\nappearance\nReading club\n#334455\nremove poll\nadd text note\nBring a book\n\
         add counter seats\nSeats\nstep seats\n2\nadd poll day\nMeeting day?\nMon | Thu\n\
         move day 1\nundo\nstep seats\n101\nredo\nsave\nyes\n",
    );
    assert!(result.status.success(), "{result:?}");
    let text = output(&result);
    println!("{text}");
    let previews: Vec<_> = text
        .split("Live preview: ")
        .skip(1)
        .map(|s| s.split_once("Studio> ").unwrap().0)
        .collect();
    assert_eq!(previews.len(), 10);
    assert!(previews
        .iter()
        .all(|p| p.contains("Requested capabilities: none")));
    assert!(previews[0].contains("Community poll"));
    assert!(previews[1].starts_with("\"Reading club\" (#334455)"));
    assert!(!previews[2].contains("Poll [poll]"));
    assert!(previews[3].contains("3. Text [note] \"Bring a book\""));
    assert!(previews[4].contains("4. Counter [seats] \"Seats\" | 0 [step +1]"));
    assert!(previews[5].contains("0 [step +2]"));
    assert!(previews[6].contains("5. Poll [day] \"Meeting day?\""));
    assert!(previews[6].contains("( ) 2. \"Thu\" | 0 votes"));
    assert!(previews[7].contains("1. Poll [day]"));
    assert_eq!(previews[8], previews[6]);
    assert!(text.contains("Not changed: invalid counter step"));
    assert_eq!(previews[9], previews[7]);
    assert!(!text.contains("Local synthetic run:"));
    assert!(text.contains("Write new project club.json without overwriting?"));
    let bytes = fs::read(dir.join("club.json")).unwrap();
    let project = iarsee_studio::decode(&bytes).unwrap();
    assert_eq!(
        project.lineage[0],
        iarsee_studio::bundled_project().lineage[0]
    );
    assert_eq!(project.lineage[1].project, project.id);
    let view = iarsee_studio::Session::new(&project).unwrap().view();
    assert_eq!(view.controls[0].id, "day");
    assert_eq!(view.controls[0].value, "Mon: 0, Thu: 0");
    assert!(!String::from_utf8(bytes).unwrap().contains("Choose a topic"));
    assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
}

#[test]
fn build_requires_explicit_new_file_and_bounded_input() {
    let dir = directory();
    let args = ["build", "new.json"];
    let cancelled = cli(&dir, &args, "yes\nremove poll\nsave\nno\nquit\n");
    assert!(cancelled.status.success());
    assert!(output(&cancelled).contains("Save cancelled."));
    assert!(!cli(&dir, &args, "yes\nsave\n").status.success());
    let long = format!("yes\nlabel hello\n{}\nsave\nyes\n", "x".repeat(1025));
    let rejected = cli(&dir, &args, &long);
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("input line too long"));
    assert!(!cli(&dir, &["build", "../new.json"], "").status.success());
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    fs::write(dir.join("new.json"), b"original").unwrap();
    assert!(!cli(&dir, &args, "yes\nsave\nyes\n").status.success());
    assert_eq!(fs::read(dir.join("new.json")).unwrap(), b"original");
}

#[test]
fn offline_remix_walkthrough() {
    let creator = directory();
    let recipient = directory();
    let start = cli(
        &creator,
        &["studio", "first.json"],
        "yes\nappearance\nBook club\n#336633\nlabel hello\nWelcome!\nstep counter\n3\n\
         title\nNext meeting?\noptions\nThursday | Sunday\nlicense\nCC0-1.0\nexport\nyes\n",
    );
    assert!(start.status.success(), "{start:?}");
    let original = fs::read(creator.join("first.json")).unwrap();
    let source = iarsee_studio::decode(&original).unwrap();
    fs::write(recipient.join("first.json"), &original).unwrap();
    let inspect = cli(&recipient, &["inspect", "first.json"], "");
    let text = output(&inspect);
    println!("{text}");
    assert!(inspect.status.success());
    for detail in [
        "Book club",
        "#336633",
        "Welcome!",
        "step +3",
        "Next meeting?",
        "2. \"Sunday\"",
        "Immediate source: community-poll r1 (schema 2)",
    ] {
        assert!(text.contains(detail));
    }
    assert!(!text.contains("Local synthetic run:"));
    let edit = ["edit", "first.json", "second.json"];
    for refusal in ["no\n", "yes\nno\n", "yes\n"] {
        let declined = cli(&recipient, &edit, refusal);
        assert!(!declined.status.success());
        assert!(!output(&declined).contains("New project id:"));
        assert!(!recipient.join("second.json").exists());
    }
    let remix = cli(
        &recipient,
        &edit,
        "yes\nyes\noptions poll\nFriday | Saturday\npreview\ndemo\nyes\nexport\nyes\n",
    );
    assert!(remix.status.success(), "{remix:?}");
    println!("{}", output(&remix));
    assert_eq!(fs::read(recipient.join("first.json")).unwrap(), original);
    let bytes = fs::read(recipient.join("second.json")).unwrap();
    let child = iarsee_studio::decode(&bytes).unwrap();
    assert_ne!(child.id, source.id);
    assert_eq!(child.parent.as_ref().unwrap().id, source.id);
    assert_eq!(child.lineage[..2], source.lineage);
    assert_eq!(child.lineage[2].license, "Unspecified");
    assert_eq!(
        iarsee_studio::Session::new(&child).unwrap().view().controls[2].value,
        "Friday: 0, Saturday: 0"
    );
    fs::write(creator.join("second.json"), bytes).unwrap();
    for command in ["run", "receive"] {
        let declined = cli(&creator, &[command, "second.json"], "no\n");
        assert!(declined.status.success());
        assert!(output(&declined).contains("unverified claims"));
        assert!(!output(&declined).contains("Local synthetic run:"));
    }
    let accepted = cli(&creator, &["receive", "second.json"], "yes\n");
    println!("{}", output(&accepted));
    assert!(accepted.status.success());
    assert!(output(&accepted).contains("Friday: 1, Saturday: 1"));
}

#[test]
fn compare_before_remix_is_static_and_tracks_controls_by_id() {
    let dir = directory();
    let before = iarsee_studio::export(&iarsee_studio::bundled_project()).unwrap();
    fs::write(dir.join("before.json"), &before).unwrap();
    let edit = cli(
        &dir,
        &["edit", "before.json", "after.json"],
        "yes\nappearance\nClub\n#334455\nremove hello\nadd text note\nMeet here\n\
         move poll 1\ntitle\nWhich day?\noptions\nMon | Thu | Fri\nstep counter\n3\nsave\nyes\n",
    );
    assert!(edit.status.success(), "{edit:?}");
    let after = fs::read(dir.join("after.json")).unwrap();
    let child = iarsee_studio::decode(&after).unwrap();
    let result = cli(&dir, &["compare", "before.json", "after.json"], "");
    assert!(result.status.success(), "{result:?}");
    let text = output(&result);
    for detail in [
        "Static comparison: before.json -> after.json",
        "Provenance: unverified claims",
        "No execution, grants or remix approval",
        &format!("Project: community-poll r1 -> {} r1", child.id),
        "Immediate source: none -> community-poll r1 (schema 2)",
        "- title: \"Community poll\"",
        "+ title: \"Club\"",
        "+ accent: \"#334455\"",
        "[poll] position 3 -> 1",
        "[poll] changed",
        "+ label: \"Which day?\"",
        "- option 1: \"Art\"",
        "+ option 3: \"Fri\"",
        "[counter] changed",
        "- step: 1",
        "+ step: 3",
        "[note] added at 3",
        "[hello] removed from 1",
        &format!("[{}] added at 2", child.id),
        "+ license: \"Unspecified\"",
    ] {
        assert!(text.contains(detail), "missing {detail} in {text}");
    }
    assert!(!text.contains("Local synthetic run:"));
    assert!(!text.contains("Type yes"));
    assert!(!text.contains("Cheers")); // unchanged label
    assert_eq!(fs::read(dir.join("before.json")).unwrap(), before);
    assert_eq!(fs::read(dir.join("after.json")).unwrap(), after);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
    let blocked = cli(&dir, &["edit", "after.json", "next.json"], "");
    assert!(String::from_utf8_lossy(&blocked.stderr).contains("requires CC0"));
}

#[test]
fn compare_ignores_formatting_but_reports_replaced_controls_and_altered_claims() {
    let dir = directory();
    let mut project = iarsee_studio::bundled_project();
    let args = ["compare", "a.json", "b.json"];
    fs::write(dir.join("a.json"), iarsee_studio::export(&project).unwrap()).unwrap();
    fs::write(dir.join("b.json"), serde_json::to_vec(&project).unwrap()).unwrap();
    let equal = cli(&dir, &args, "");
    assert!(equal.status.success());
    assert!(output(&equal).contains("No project changes."));
    assert!(output(&equal).contains("unverified claims"));

    project.controls[2] = iarsee_studio::Control::Counter {
        id: "poll".into(),
        label: "Votes".into(),
        step: 2,
    };
    project.revision = 2;
    let claim = &mut project.lineage[0];
    claim.revision = 2;
    claim.author = "A \"quote\"\u{202e}".into();
    claim.license = "Other".into();
    claim.source = "local".into();
    fs::write(dir.join("b.json"), iarsee_studio::export(&project).unwrap()).unwrap();
    let changed = cli(&dir, &args, "");
    assert!(changed.status.success());
    let text = output(&changed);
    for detail in [
        "- kind: \"Poll\"",
        "+ kind: \"Counter\"",
        "- option 2: \"Science\"",
        "[community-poll] changed",
        "+ revision: 2",
        r#"+ author: "A \"quote\"\u{202e}""#,
        "- license: \"CC0-1.0\"",
        "+ license: \"Other\"",
        "+ source: \"local\"",
    ] {
        assert!(text.contains(detail), "missing {detail} in {text}");
    }
    assert!(!text.contains('\u{202e}'));
}

#[test]
fn compare_exposes_a_license_only_change_and_rejects_terminal_controls() {
    let dir = directory();
    let mut project = iarsee_studio::bundled_project();
    fs::write(dir.join("a.json"), iarsee_studio::export(&project).unwrap()).unwrap();
    let mut compare_license = |license: &str| {
        project.lineage[0].license = license.into();
        fs::write(dir.join("b.json"), serde_json::to_vec(&project).unwrap()).unwrap();
        cli(&dir, &["compare", "a.json", "b.json"], "")
    };

    let changed = compare_license("CC0-1.0\u{200b}");
    assert!(changed.status.success());
    let text = output(&changed);
    assert!(!text.contains("No project changes."));
    assert!(text.contains("Controls: unchanged"));
    assert!(text.contains(r#"- license: "CC0-1.0""#));
    assert!(text.contains(r#"+ license: "CC0-1.0\u{200b}""#));
    assert!(!text.contains('\u{200b}'));

    let invalid = compare_license("CC0-1.0\x1b[2K");
    assert!(!invalid.status.success());
    assert!(invalid.stdout.is_empty());
    assert_eq!(invalid.stderr, b"b.json: invalid attribution\n");
}

#[test]
fn compare_bounds_output_even_for_disjoint_full_projects() {
    let dir = directory();
    for prefix in ["a", "b"] {
        let mut project = iarsee_studio::bundled_project();
        let text = prefix.repeat(160);
        project.id = format!("{prefix}16");
        project.title = text.clone();
        project.accent = format!("#{}", prefix.repeat(6));
        project.parent = Some(iarsee_studio::SourceVersion {
            id: format!("{prefix}15"),
            revision: 1,
            schema_version: 2,
        });
        project.lineage = (1..=16)
            .map(|i| iarsee_studio::Attribution {
                project: format!("{prefix}{i}"),
                revision: 1,
                author: text.clone(),
                license: text.clone(),
                source: text.clone(),
            })
            .collect();
        project.controls = (1..=12)
            .map(|i| iarsee_studio::Control::Poll {
                id: format!("{prefix}_poll{i}"),
                label: text.clone(),
                options: (1..=8).map(|j| format!("{j}{}", &text[1..])).collect(),
            })
            .collect();
        let bytes = serde_json::to_vec(&project).unwrap();
        fs::write(dir.join(format!("{prefix}.json")), bytes).unwrap();
    }
    let result = cli(&dir, &["compare", "a.json", "b.json"], "");
    assert!(result.status.success(), "{result:?}");
    let text = output(&result);
    // 11 header/metadata lines, up to 11 per control and 5 per claim per file.
    assert!(text.lines().count() <= 11 + 2 * (12 * 11 + 16 * 5));
    assert!(text.lines().all(|line| line.len() <= 200));
    assert_eq!(text.matches("option 8:").count(), 24);
    assert!(text.contains("[a16] removed from 16"));
    assert!(text.contains("[b16] added at 16"));
    assert!(text.contains(&format!("+ license: {:?}", "b".repeat(160))));
}

#[test]
fn compare_rejects_either_bad_input_without_partial_output() {
    let dir = directory();
    let project = iarsee_studio::bundled_project();
    fs::write(
        dir.join("ok.json"),
        iarsee_studio::export(&project).unwrap(),
    )
    .unwrap();
    fs::create_dir(dir.join("dir.json")).unwrap();
    fs::write(
        dir.join("big.json"),
        vec![b' '; iarsee_studio::MAX_PACKAGE_BYTES + 1],
    )
    .unwrap();
    let mut bad = serde_json::to_value(project).unwrap();
    bad["lineage"][0]["revision"] = 9.into();
    fs::write(dir.join("bad.json"), bad.to_string()).unwrap();
    bad["lineage"][0]["revision"] = 1.into();
    bad["grants\u{1b}"] = "run".into();
    fs::write(dir.join("unknown.json"), bad.to_string()).unwrap();
    for (name, error) in [
        ("../ok.json", "simple .json filename"),
        ("dir.json", "regular project file"),
        ("big.json", "package too large"),
        ("bad.json", "attribution does not match"),
        ("unknown.json", "invalid project"),
    ] {
        for args in [["compare", name, "ok.json"], ["compare", "ok.json", name]] {
            let result = cli(&dir, &args, "");
            assert!(!result.status.success(), "{args:?}");
            assert!(result.stdout.is_empty());
            assert!(String::from_utf8_lossy(&result.stderr).contains(error));
            assert!(!result.stderr.contains(&0x1b));
        }
    }
}

#[test]
fn duplicate_walkthrough_preserves_source_and_requires_fresh_review() {
    let creator = directory();
    let built = cli(
        &creator,
        &["build", "schedule.json"],
        "yes\nremove poll\nadd poll slot\nStart time?\nEarly | Late\n\
         license\nCC0-1.0\nsave\nyes\n",
    );
    assert!(built.status.success(), "{built:?}");
    let original = fs::read(creator.join("schedule.json")).unwrap();
    let source = iarsee_studio::decode(&original).unwrap();
    let review = cli(&creator, &["inspect", "schedule.json"], "");
    assert!(review.status.success());
    assert!(output(&review).contains("Poll [slot] \"Start time?\""));
    assert!(!output(&review).contains("Local synthetic run:"));

    // A creator can accidentally enter the original name as the destination.
    let duplicate = |name| {
        cli(
            &creator,
            &["edit", "schedule.json", name],
            "yes\nyes\nsave\nyes\n",
        )
    };
    let conflict = duplicate("schedule.json");
    assert!(!conflict.status.success());
    assert!(String::from_utf8_lossy(&conflict.stderr).contains("package was not published"));
    assert_eq!(fs::read(creator.join("schedule.json")).unwrap(), original);
    assert_eq!(fs::read_dir(&creator).unwrap().count(), 1);

    let saved = duplicate("copy.json");
    assert!(saved.status.success(), "{saved:?}");
    let bytes = fs::read(creator.join("copy.json")).unwrap();
    let copy = iarsee_studio::decode(&bytes).unwrap();
    assert_ne!(copy.id, source.id);
    assert_eq!(copy.parent.as_ref().unwrap().id, source.id);
    assert_eq!(copy.lineage[..source.lineage.len()], source.lineage);
    assert_eq!(copy.lineage.last().unwrap().license, "Unspecified");
    assert_eq!(copy.controls, source.controls);
    assert_eq!(copy.title, source.title);
    assert_eq!(copy.accent, source.accent);

    let recipient = directory();
    fs::write(recipient.join("copy.json"), &bytes).unwrap();
    let args = ["receive", "copy.json"];
    let approved = cli(&recipient, &args, "yes\n");
    assert!(approved.status.success());
    assert!(output(&approved).contains("Early: 1, Late: 1"));
    let interrupted = cli(&recipient, &args, "");
    assert!(!interrupted.status.success());
    let text = output(&interrupted);
    assert!(text.contains(&format!("Immediate source: {} r1", source.id)));
    assert!(text.contains("Reviewed this project"));
    assert!(!text.contains("Local synthetic run:"));
    assert_eq!(fs::read(recipient.join("copy.json")).unwrap(), bytes);
    assert_eq!(fs::read_dir(recipient).unwrap().count(), 1);
}

#[test]
fn edit_requires_explicit_license_and_rejects_executable_fields() {
    let dir = directory();
    let start = cli(
        &dir,
        &["studio", "source.json"],
        "yes\nlicense\nyes\nexport\nyes\n",
    );
    assert!(start.status.success());
    let args = ["edit", "source.json", "copy.json"];
    let blocked = cli(&dir, &args, "yes\nyes\nexport\nyes\n");
    assert!(!blocked.status.success());
    assert!(String::from_utf8_lossy(&blocked.stderr).contains("requires CC0"));
    let mut invalid = serde_json::to_value(iarsee_studio::bundled_project()).unwrap();
    invalid["controls"][0]["script\u{1b}"] = "run".into();
    fs::write(dir.join("source.json"), invalid.to_string()).unwrap();
    for command in [
        &args[..],
        &["inspect", "source.json"],
        &["run", "source.json"],
    ] {
        let result = cli(&dir, command, "yes\n");
        assert!(!result.status.success());
        assert!(result.stdout.is_empty());
        assert!(!result.stderr.contains(&0x1b));
    }
    assert!(!dir.join("copy.json").exists());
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
