//! From the Studio crate: `cargo run --example assistant_preview`.
//! Inspect the fixed fixture first. Only after verifying its source and terms,
//! repeat with `-- --accept-offline-both-v1-cc0` for an in-memory edit.
use iarsee_studio::{
    assistant::{suggest, Offline},
    review,
    simulation::{Delivery, Permissions, Simulation},
    source_edit::source_json,
    Editor, Project,
};

const PROMPT: &str = "Make a poll and a counter for our meetup";
const ACCEPT: &str = "--accept-offline-both-v1-cc0";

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

fn walkthrough(accept: bool) -> Result<String, String> {
    let project = suggest(&Offline, PROMPT)?;
    let mut report = format!(
        "Offline simulation: {PROMPT}\n\
         No automatic file writes, publishing, network access or live authority.\n\n\
         1. Inspect the suggestion\n{}\n\n\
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
    if accept {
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
    Ok(report)
}

fn main() -> Result<(), String> {
    let mut args = std::env::args_os().skip(1);
    let accept = match (args.next(), args.next()) {
        (None, None) => false,
        (Some(flag), None) if flag == ACCEPT => true,
        _ => return Err(format!("usage: assistant_preview [{ACCEPT}]")),
    };
    print!("{}", walkthrough(accept)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_preview_is_repeatable_and_stops_before_reviewed_remix() {
        let report = walkthrough(false).unwrap();
        assert_eq!(report, walkthrough(false).unwrap());
        assert!(report.contains("Requested capabilities: none"));
        assert!(report.contains("No license accepted or remix created"));
        assert!(!report.contains("Edited local remix"));
    }

    #[test]
    fn synthetic_actions_leave_no_grants_or_source_changes() {
        let project = suggest(&Offline, PROMPT).unwrap();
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
        let mut project = suggest(&Offline, PROMPT).unwrap();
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
