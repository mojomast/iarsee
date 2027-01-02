//! One-way snapshots of shared suggestions. Decoding grants no permissions
//! and leaves workspace creation and activation to the recipient.
use iarsee_room_core::{AppId, InstanceId, Operation};
use iarsee_workspaces::Template;
use sha2::{Digest, Sha256};

// A new template schema needs its own wire identity.
const _: () = assert!(iarsee_workspaces::VERSION == 1);
const MAX_DATA: usize = 2048;
const INVALID: &str = "Invalid workspace template.";
const TOO_LARGE: &str = "Workspace template exceeds the 2048-byte room limit.";

fn app_id() -> AppId {
    AppId(Sha256::digest(b"iarsee.workspace.v1").into())
}

fn instance_id(data: &[u8]) -> InstanceId {
    let mut id = [0; 16];
    id.copy_from_slice(&Sha256::digest(data)[..16]);
    InstanceId(id)
}

pub(crate) fn encode(template: &Template) -> Result<Operation, String> {
    let data = template.export_json().map_err(|_| INVALID)?;
    if data.len() > MAX_DATA {
        return Err(TOO_LARGE.into());
    }
    Ok(Operation {
        app: app_id(),
        instance: instance_id(&data),
        data,
    })
}

/// Route even malformed workspace operations here for rejection.
pub(crate) fn handles(op: &Operation) -> bool {
    op.app == app_id()
}

pub(crate) fn decode(op: Operation) -> Result<Template, String> {
    if !handles(&op) {
        return Err(INVALID.into());
    }
    if op.data.len() > MAX_DATA {
        return Err(TOO_LARGE.into());
    }
    let template = Template::import_json(&op.data).map_err(|_| INVALID)?;
    let canonical = encode(&template)?;
    if op.data != canonical.data || op.instance != canonical.instance {
        return Err(INVALID.into());
    }
    Ok(template)
}

#[cfg(test)]
mod tests {
    use super::*;
    use iarsee_workspaces::{Application, BundledTemplate, Permission, PermissionRequest};

    #[test]
    fn round_trip_preserves_only_the_portable_template_including_requests() {
        let mut shared = BundledTemplate::CreativeStudio.template().shared().clone();
        shared.permission_requests.push(PermissionRequest {
            application: Application::PixelBoard,
            permission: Permission::EditSharedContent,
        });
        let template = Template::new(shared).unwrap();
        let bytes = template.export_json().unwrap();
        let op = encode(&template).unwrap();
        assert!(handles(&op));
        assert_eq!(op.app.0[..], Sha256::digest(b"iarsee.workspace.v1")[..]);
        assert_eq!(op.instance.0[..], Sha256::digest(&bytes)[..16]);
        assert_eq!(op.data, bytes);
        assert_eq!(decode(op).unwrap(), template);
    }

    #[test]
    fn rejects_wrong_app_or_instance() {
        let mut op = encode(&BundledTemplate::Friends.template()).unwrap();
        let mut other = op.clone();
        other.app.0[0] ^= 1;
        assert!(!handles(&other));
        assert!(decode(other).is_err());
        op.instance.0[15] ^= 1;
        assert!(handles(&op));
        assert!(decode(op).is_err());
    }

    fn with_matching_hash(data: Vec<u8>) -> Operation {
        Operation {
            app: app_id(),
            instance: instance_id(&data),
            data,
        }
    }

    #[test]
    fn rejects_malformed_private_future_and_noncanonical_data() {
        let bytes = BundledTemplate::Classic.template().export_json().unwrap();
        let json = String::from_utf8(bytes).unwrap();
        for data in [
            vec![],
            vec![0xff],
            json.replacen('{', r#"{"grants":true,"#, 1).into_bytes(),
            json.replace(r#""version": 1"#, r#""version": 2"#)
                .into_bytes(),
            format!("{json}\n").into_bytes(),
        ] {
            assert_eq!(decode(with_matching_hash(data)).unwrap_err(), INVALID);
        }
    }

    #[test]
    fn enforces_room_limit_before_parsing() {
        let mut data = BundledTemplate::Classic.template().export_json().unwrap();
        data.resize(2048, b' ');
        // Valid JSON at the limit still has to be canonical.
        assert!(Template::import_json(&data).is_ok());
        assert_eq!(
            decode(with_matching_hash(data.clone())).unwrap_err(),
            INVALID
        );
        data.push(b' ');
        assert_eq!(decode(with_matching_hash(data)).unwrap_err(), TOO_LARGE);
    }
}
