use super::AssignmentReview;
use gpui_kit::*;

fn bytes(label: &'static str, value: &[u8]) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .child(label)
        .children(value.chunks(12).map(|chunk| {
            div().child(
                chunk
                    .iter()
                    .map(|b| format!("{b:02X}"))
                    .collect::<Vec<_>>()
                    .join(" "),
            )
        }))
}

impl AssignmentReview {
    /// In group_setup, route Step::Assignments(review) here before the
    /// ordinary plan summary. Use the existing generation-bound buttons for
    /// both mouse and keyboard activation.
    pub fn panel(&self, body: Div, buttons: Div) -> Div {
        let plan = &self.plan;
        let verified = &self.verified;
        body.child("Review verified MLS assignments")
            .child(format!("Group: {}", plan.name.as_str()))
            .child(format!("Description: {}", plan.description.as_str()))
            .child(format!("Workspace: {} · {}", plan.workspace.name(), plan.privacy.label()))
            .child(bytes("GROUP ID", &verified.group))
            .child(bytes("ORDERING OPERATOR · DIRECT DEVICE", &verified.operator))
            .child("Check every device, identity, signing key and role against the independently verified records. Names alone cannot identify devices.")
            .children(verified.members.iter().enumerate().map(|(i, member)| {
                let position = if i == 0 { "You · Creator".to_owned() } else { format!("Participant {i}") };
                div().flex().flex_col().flex_none().gap_1()
                    .child(position)
                    .child(format!("Name: {}", member.name))
                    .child(format!("Role: {}", member.role.label()))
                    .child(bytes("DIRECT DEVICE", &member.direct))
                    .child(bytes("MLS IDENTITY · HEX", &member.identity))
                    .child(bytes("MLS SIGNING KEY", &member.signing_key))
            }))
            .child("This confirms the mapping only. Operator approval, peer acceptance, installation and recovery remain unconfirmed.")
            .child(buttons)
    }
}
