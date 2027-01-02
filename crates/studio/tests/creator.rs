use iarsee_studio::{
    bundled_project, decode, export, review,
    simulation::{Delivery::*, Diagnostics, Participant, Permissions, Simulation},
    source_edit::{apply_source, source_json},
    Control, Editor, SourceVersion,
};

fn assert_fresh(run: &Simulation, tally: &str) {
    assert_eq!(run.diagnostics(), Diagnostics::default());
    assert!(run
        .participants()
        .iter()
        .all(|p| *p == Participant::default()));
    let view = run.view();
    assert_eq!(view.controls[0].id, "venue");
    assert_eq!(view.controls[0].value, tally);
    assert_eq!(view.controls[1].id, "counter");
    assert_eq!(view.controls[1].value, "0");
}

#[test]
fn portable_poll_preserves_the_reviewed_snapshot_and_isolates_each_run() -> Result<(), String> {
    let starter = bundled_project();
    let mut seller = Editor::remix(&starter, "Seller", "bundled:community-poll-v1", "CC0-1.0")?;
    seller.set_appearance("Club picnic", "#387551")?;
    seller.remove_control("hello")?;
    seller.remove_control("poll")?;
    seller.add_control(Control::Poll {
        id: "venue".into(),
        label: "Where should we meet?".into(),
        options: vec!["Park".into(), "Beach".into()],
    })?;
    seller.move_control("venue", 1)?;
    let base = source_json(seller.project())?;
    apply_source(&mut seller, &base, &base.replace("Beach", "Lake"))?;

    let draft = export(seller.project())?;
    assert!(review::inspect_package(&draft)?.contains("Remix blocked"));
    assert!(Editor::reviewed_remix(&decode(&draft)?, "Recipient", |_| Ok(true)).is_err());
    seller.offer_cc0();
    let offered = seller.project().clone();
    let mut preview = Simulation::new(&offered)?;
    preview.connect(0)?;
    preview.set_permissions(0, Permissions::ALL)?;
    preview.vote(0, "venue", 1, Immediate)?;
    preview.increment(0, "counter", Delayed)?;
    let package = export(preview.project())?;

    // Later edits can reuse the ID and revision. Receive only the exported bytes.
    seller.set_poll_title("venue", "Next year's venue?")?;
    let later = export(seller.project())?;
    assert!(review::compare_packages(&package, &later)?.contains("same project ID and revision"));
    let report = review::inspect_package(&package)?;
    assert_eq!(report, review::inspect(&offered)?);
    assert!(report.contains("Where should we meet?"));
    assert!(!report.contains("Remix blocked"));
    let received = decode(&package)?;
    assert_eq!(received, offered);
    let mut run = Simulation::new(&received)?;
    assert_eq!(run.view().title, "Club picnic");
    assert_eq!(run.view().accent, "#387551");
    assert_fresh(&run, "Park: 0, Lake: 0");
    for slot in 0..2 {
        run.connect(slot)?;
        run.set_permissions(slot, Permissions::ALL)?;
    }

    // Slot 0's earlier submission arrives last. Slot 1 keeps its applied vote
    // but loses both queued copies when its permissions are revoked.
    run.vote(0, "venue", 0, Delayed)?;
    run.vote(0, "venue", 1, Immediate)?;
    run.vote(1, "venue", 1, Immediate)?;
    run.vote(1, "venue", 0, DelayedDuplicate)?;
    run.revoke(1)?;
    assert!(run.vote(1, "venue", 0, Immediate).is_err());
    run.increment(0, "counter", Duplicate)?;
    assert_eq!(run.view().controls[0].value, "Park: 0, Lake: 2");
    assert_eq!(run.flush()?, 1);
    assert_eq!(run.view().controls[0].value, "Park: 1, Lake: 1");
    assert_eq!(run.view().controls[1].value, "1");
    assert_eq!(run.diagnostics().discarded, 2);
    assert_eq!(run.diagnostics().duplicates, 1);
    run.vote(0, "venue", 1, Delayed)?;
    assert_eq!(export(run.project())?, package);

    let mut reviewed = Vec::new();
    let mut remix = Editor::reviewed_remix(run.project(), "Recipient", |claim| {
        reviewed.push(claim.clone());
        Ok(claim.license == "CC0-1.0")
    })?;
    assert_eq!(reviewed, offered.lineage);
    assert_eq!(reviewed[0], starter.lineage[0]);
    assert_eq!(reviewed[1].author, "Seller");
    remix.set_poll_options("venue", vec!["Garden".into(), "Lake".into()])?;
    let returned = export(remix.project())?;
    let child = decode(&returned)?;
    assert_ne!(child.id, offered.id);
    assert_eq!(
        child.parent,
        Some(SourceVersion {
            id: offered.id.clone(),
            revision: offered.revision,
            schema_version: offered.version,
        })
    );
    let (contribution, inherited) = child.lineage.split_last().unwrap();
    assert_eq!(inherited, reviewed);
    assert_eq!(contribution.author, "Recipient");
    assert_eq!(contribution.license, "Unspecified");
    let mut fresh = Simulation::new(&child)?;
    assert_fresh(&fresh, "Garden: 0, Lake: 0");
    fresh.connect(0)?;
    fresh.set_permissions(0, Permissions::ALL)?;
    fresh.vote(0, "venue", 0, Immediate)?;

    // Both older runs still own their original project and outstanding work.
    assert_eq!(run.project(), &offered);
    assert_eq!(run.flush()?, 1);
    assert_eq!(run.view().controls[0].value, "Park: 0, Lake: 2");
    assert_eq!(preview.flush()?, 1);
    assert_eq!(preview.view().controls[0].value, "Park: 0, Lake: 1");
    assert_eq!(fresh.view().controls[0].value, "Garden: 1, Lake: 0");
    assert_eq!(export(preview.project())?, package);
    assert_eq!(export(fresh.project())?, returned);
    Ok(())
}
