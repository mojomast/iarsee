use iarsee_workspaces::{BundledTemplate, Template, Workspace, WorkspaceId};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    for (index, preset) in [
        BundledTemplate::Classic,
        BundledTemplate::Friends,
        BundledTemplate::CreativeStudio,
        BundledTemplate::Developer,
    ]
    .into_iter()
    .enumerate()
    {
        let json = preset.template().export_json()?;
        let imported = Template::import_json(&json)?;
        let mut workspace = Workspace::create(WorkspaceId::new([index as u8 + 1; 16])?, &imported);
        if let Some(board) = workspace.pixel_board_mut() {
            board.paint(2, 3, 9).unwrap();
            assert_eq!(board.pixel(2, 3), Some(9));
        }
        if let Some(checklist) = workspace.checklist_mut() {
            checklist.set_item(0, "Review changes", true).unwrap();
            assert_eq!(checklist.item(0), Some(("Review changes", true)));
        }
        assert_eq!(workspace.manifest().template().export_json()?, json);
        println!("{}: {}", preset.name(), String::from_utf8(json)?);
    }
    Ok(())
}
