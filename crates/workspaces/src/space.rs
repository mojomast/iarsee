//! Unsigned, unencrypted `.iarspace` files for local review only.
//! The envelope carries the v1 template JSON verbatim, so the existing reader
//! bounds and validates the payload before any workspace is created.

use crate::Template;
use serde::{Deserialize, Serialize};

/// Maximum size of the complete file, including JSON escaping.
pub const MAX_BYTES: usize = 16_384;
const KIND: &str = "iarspace";
const VERSION: u32 = 1;
const TOO_LARGE: &str = "Workspace package exceeds 16 KiB.";
const INVALID: &str = "Invalid or unsupported workspace package.";
const INVALID_TEMPLATE: &str = "Invalid workspace template or template exceeds 8 KiB.";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Package {
    kind: String,
    version: u32,
    template_json: String,
}

/// Export only shared suggestions. Permission requests remain undecided.
pub fn encode(template: &Template) -> Result<Vec<u8>, &'static str> {
    let payload = template.export_json().map_err(|_| INVALID_TEMPLATE)?;
    let package = Package {
        kind: KIND.into(),
        version: VERSION,
        template_json: String::from_utf8(payload).map_err(|_| INVALID_TEMPLATE)?,
    };
    let bytes = serde_json::to_vec(&package).map_err(|_| INVALID)?;
    if bytes.len() > MAX_BYTES {
        return Err(TOO_LARGE);
    }
    Ok(bytes)
}

/// Return an inert template for explicit review. No publisher is authenticated.
pub fn decode(bytes: &[u8]) -> Result<Template, &'static str> {
    if bytes.len() > MAX_BYTES {
        return Err(TOO_LARGE);
    }
    // Serde also accepts positional arrays for structs. Require named fields.
    let json = std::str::from_utf8(bytes).map_err(|_| INVALID)?;
    if !json.trim_start().starts_with('{') {
        return Err(INVALID);
    }
    let package: Package = serde_json::from_str(json).map_err(|_| INVALID)?;
    if package.kind != KIND || package.version != VERSION {
        return Err(INVALID);
    }
    if !package.template_json.trim_start().starts_with('{') {
        return Err(INVALID_TEMPLATE);
    }
    Template::import_json(package.template_json.as_bytes()).map_err(|_| INVALID_TEMPLATE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Application, BundledTemplate, Permission, PermissionRequest, MAX_TEMPLATE_BYTES};
    use serde_json::json;

    fn requested() -> Template {
        let mut shared = BundledTemplate::CreativeStudio.template().shared().clone();
        shared.permission_requests.push(PermissionRequest {
            application: Application::PixelBoard,
            permission: Permission::EditSharedContent,
        });
        Template::new(shared).unwrap()
    }

    fn wrap(payload: &str) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "kind": "iarspace", "version": 1, "template_json": payload
        }))
        .unwrap()
    }

    #[test]
    fn preserves_the_original_v1_export_and_requests() {
        for template in [
            BundledTemplate::Classic.template(),
            BundledTemplate::Friends.template(),
            BundledTemplate::Developer.template(),
            requested(),
        ] {
            let legacy = template.export_json().unwrap();
            let bytes = encode(&template).unwrap();
            let package: Package = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(package.template_json.as_bytes(), legacy.as_slice());
            assert_eq!(decode(&bytes).unwrap(), template);
            assert_eq!(encode(&decode(&bytes).unwrap()).unwrap(), bytes);
            assert!(decode(&legacy).is_err());
            assert!(Template::import_json(&bytes).is_err());
        }
    }

    #[test]
    fn enforces_both_byte_limits_independently() {
        let template = requested();
        let mut bytes = encode(&template).unwrap();
        bytes.resize(MAX_BYTES, b' ');
        assert_eq!(decode(&bytes).unwrap(), template);
        bytes.push(b' ');
        assert_eq!(decode(&bytes), Err(TOO_LARGE));

        let mut payload = template.export_json().unwrap();
        payload.resize(MAX_TEMPLATE_BYTES, b' ');
        let mut text = String::from_utf8(payload).unwrap();
        assert_eq!(decode(&wrap(&text)).unwrap(), template);
        text.push(' ');
        let oversized = wrap(&text);
        assert!(oversized.len() < MAX_BYTES);
        assert_eq!(decode(&oversized), Err(INVALID_TEMPLATE));
    }

    #[test]
    fn rejects_wrong_kind_schema_shape_and_extra_authority() {
        let bytes = encode(&requested()).unwrap();
        let package: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        for (key, value) in [
            ("kind", json!("iarapp")),
            ("version", json!(2)),
            ("version", json!("1")),
            ("template_json", json!({})),
            ("grants", json!([])),
            ("publisher", json!("trusted")),
            ("path", json!("other")),
            ("code", json!("script")),
            ("dependencies", json!([])),
        ] {
            let mut changed = package.clone();
            changed[key] = value;
            assert_eq!(decode(&serde_json::to_vec(&changed).unwrap()), Err(INVALID));
        }
        let positional = json!(["iarspace", 1, package["template_json"]]);
        assert!(decode(&serde_json::to_vec(&positional).unwrap()).is_err());
        let text = String::from_utf8(bytes).unwrap();
        let duplicate = text.replacen('{', r#"{"version":1,"#, 1);
        assert!(decode(duplicate.as_bytes()).is_err());
        assert!(decode(format!("{text}{{}}").as_bytes()).is_err());
        assert!(decode(&[0xff]).is_err());
    }

    #[test]
    fn rejects_invalid_inner_templates_without_echoing_input() {
        let original = serde_json::to_value(requested()).unwrap();
        for (pointer, value) in [
            ("/version", json!(2)),
            ("/shared/layout/primary", json!(["chat", "chat"])),
            ("/shared/resources", json!(["external-file"])),
            ("/shared/theme", json!("unsupported")),
        ] {
            let mut changed = original.clone();
            *changed.pointer_mut(pointer).unwrap() = value;
            assert_eq!(decode(&wrap(&changed.to_string())), Err(INVALID_TEMPLATE));
        }
        let mut changed = original;
        changed["shared"]["grants"] = json!(["private-marker"]);
        assert_eq!(decode(&wrap(&changed.to_string())), Err(INVALID_TEMPLATE));
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn a_separately_accepted_copy_starts_pending() {
        use crate::{AppReview, Launcher};

        let mut source = Launcher::new(&requested()).unwrap();
        source
            .review(Application::PixelBoard, AppReview::Enabled)
            .unwrap();
        let bytes = encode(&source.manifest().template()).unwrap();
        let reviewed = decode(&bytes).unwrap();
        let copy = Launcher::new(&reviewed).unwrap();
        assert_ne!(source.manifest().id(), copy.manifest().id());
        let reviews: Vec<_> = copy.entries().filter_map(|entry| entry.review).collect();
        assert_eq!(reviews, [AppReview::Pending; 2]);
    }
}
