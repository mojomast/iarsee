//! From the Studio crate: `cargo run --example assistant_preview`.
//! The default script simulates one approval. Use `-- --cancel` to stop at preview.
//! Inspect the fixed fixture first. Only after verifying its source and terms,
//! repeat with `-- --accept-offline-both-v1-cc0` for an in-memory edit.
use iarsee_studio::{
    assistant::OfflinePreview,
    review,
    simulation::{Delivery, Permissions, Simulation},
    source_edit::source_json,
    Editor, Project,
};

const PROMPT: &str = "Make a poll and a counter for our meetup";
const ACCEPT: &str = "--accept-offline-both-v1-cc0";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scenario {
    Cancel,
    ApproveOnce,
    ApproveOnceAndRemix,
}

fn preview_fixture(
    scenario: Scenario,
    mut show: impl FnMut(&str),
) -> Result<Option<Project>, String> {
    let mut request = OfflinePreview::new(PROMPT)?;
    let (target, text) = request.preview().ok_or("missing offline preview")?;
    show(&format!(
        "Offline simulation: {text}\nProvider target: {target}\n\
         Only the displayed prompt is used. No private context is added.\n\
         No automatic file writes, publishing, network access or live authority.\n"
    ));
    // This noninteractive fixture scripts the decision. A UI must wait for the user.
    if scenario == Scenario::Cancel {
        request.cancel();
        show("Simulated user cancelled. No project generated.\n");
        return Ok(None);
    }
    let approved_text = text.to_owned();
    show(
        "Simulated user approval: run this exact prompt once. No license accepted by this step.\n",
    );
    request.authorize_once(target, &approved_text).map(Some)
}

fn simulate(project: &Project) -> Result<Simulation, String> {
    let mut run = Simulation::new(project)?;
    for slot in 0..2 {
        run.connect(slot)?;
        // Both synthetic guests may vote. Only the first may count.
        run.set_permissions(
            slot,
            Permissions {
                vote: true,
                increment: slot == 0,
            },
        )?;
        run.vote(slot, "poll", slot, Delivery::Immediate)?;
    }
    run.increment(0, "counter", Delivery::Immediate)?;
    for slot in 0..2 {
        run.revoke(slot)?;
    }
    Ok(run)
}

fn edit_reviewed_fixture(project: &Project) -> Result<Editor, String> {
    let mut editor = Editor::reviewed_remix(project, "Preview author", |claim| {
        Ok(claim.project == "offline-both"
            && claim.revision == 1
            && claim.author == "Studio offline simulator"
            && claim.source == "simulated:offline-both-v1"
            && claim.license == "CC0-1.0")
    })?;
    editor.set_poll_title("poll", "Will you attend the meetup?")?;
    editor.set_label("counter", "Guests checked in")?;
    Ok(editor)
}

fn walkthrough(scenario: Scenario, mut show: impl FnMut(&str)) -> Result<(), String> {
    let Some(project) = preview_fixture(scenario, &mut show)? else {
        return Ok(());
    };
    let mut report = format!(
        "\n1. Inspect the suggestion\n{}\n\n\
         Editable Studio JSON (original suggestion):\n{}\n",
        review::inspect(&project)?,
        source_json(&project)?
    );
    let run = simulate(&project)?;
    report.push_str(
        "\n2. Try two synthetic guests\n\
         Guest 1 voted Yes and counted once. Guest 2 voted No.\n\
         Simulation-only permissions have been revoked.\n",
    );
    for control in run.view().controls {
        report.push_str(&format!("{}: {}\n", control.label, control.value));
    }
    if scenario == Scenario::ApproveOnceAndRemix {
        let editor = edit_reviewed_fixture(&project)?;
        let view = editor.preview()?.view();
        report
            .push_str("\n3. Edited local remix (unsaved, new contribution license: Unspecified)\n");
        for control in view.controls {
            report.push_str(&format!("{}: {}\n", control.label, control.value));
        }
    } else {
        report.push_str(&format!(
            "\n3. No license accepted or remix created. After independently verifying the\n\
             source and accepting CC0-1.0 for this fixture, try the in-memory edit:\n\
             cargo run --example assistant_preview -- {ACCEPT}\n"
        ));
    }
    show(&report);
    Ok(())
}

fn main() -> Result<(), String> {
    let mut args = std::env::args_os().skip(1);
    let scenario = match (args.next(), args.next()) {
        (None, None) => Scenario::ApproveOnce,
        (Some(flag), None) if flag == "--cancel" => Scenario::Cancel,
        (Some(flag), None) if flag == ACCEPT => Scenario::ApproveOnceAndRemix,
        _ => return Err(format!("usage: assistant_preview [--cancel | {ACCEPT}]")),
    };
    walkthrough(scenario, |text| print!("{text}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn transcript(scenario: Scenario) -> String {
        let mut output = String::new();
        walkthrough(scenario, |text| output.push_str(text)).unwrap();
        output
    }

    fn approved_fixture() -> Project {
        preview_fixture(Scenario::ApproveOnce, |_| {})
            .unwrap()
            .unwrap()
    }

    #[test]
    fn cancellation_stops_after_displaying_the_target_and_prompt() {
        let report = transcript(Scenario::Cancel);
        assert!(report.contains(PROMPT));
        assert!(report.contains("Provider target: Studio offline simulator"));
        assert!(report.ends_with("Simulated user cancelled. No project generated.\n"));
        assert!(!report.contains("Simulated user approval"));
        assert!(!report.contains("Inspect the suggestion"));
    }

    #[test]
    fn default_preview_is_repeatable_and_stops_before_reviewed_remix() {
        let report = transcript(Scenario::ApproveOnce);
        assert_eq!(report, transcript(Scenario::ApproveOnce));
        let approval = report.find("Simulated user approval").unwrap();
        assert!(report.find(PROMPT).unwrap() < approval);
        assert!(
            report
                .find("Provider target: Studio offline simulator")
                .unwrap()
                < approval
        );
        assert!(approval < report.find("Inspect the suggestion").unwrap());
        assert!(report.contains("Requested capabilities: none"));
        assert!(report.contains("No license accepted or remix created"));
        assert!(!report.contains("Edited local remix"));
    }

    #[test]
    fn synthetic_actions_leave_no_grants_or_source_changes() {
        let project = approved_fixture();
        let run = simulate(&project).unwrap();
        assert_eq!(run.project(), &project);
        assert_eq!(run.diagnostics().applied, 3);
        let view = run.view();
        assert_eq!(view.controls[0].value, "Yes: 1, No: 1, Maybe: 0");
        assert_eq!(view.controls[1].value, "1");
        assert!(run
            .participants()
            .iter()
            .all(|p| p.permissions == Permissions::NONE));
    }

    #[test]
    fn explicit_remix_is_undoable_and_preserves_the_source_claim() {
        let mut project = approved_fixture();
        let mut editor = edit_reviewed_fixture(&project).unwrap();
        assert_eq!(editor.project().lineage[0], project.lineage[0]);
        assert_eq!(editor.project().lineage[1].license, "Unspecified");
        assert_eq!(editor.project().controls[1].label(), "Guests checked in");
        editor.undo().unwrap();
        editor.undo().unwrap();
        assert_eq!(editor.project().controls, project.controls);
        project.lineage[0].source = "unreviewed".into();
        assert!(edit_reviewed_fixture(&project).is_err());
    }
}
