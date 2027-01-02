//! Version 1 theme packs use `#RRGGBB` colors or `$token` references.
//! Tokens may name a color field or an entry in the optional `colors` object.
//! Inherited fields and colors are merged before references are resolved.

use serde_json::{Map, Value};
use std::{collections::BTreeMap, fs, path::Path};

#[derive(Clone, Debug)]
pub struct Theme {
    pub name: String,
    pub bg: u32,
    pub surface: u32,
    pub raised: u32,
    pub border: u32,
    pub text: u32,
    pub muted: u32,
    pub accent: u32,
    pub secondary: u32,
    pub danger: u32,
    pub warning: u32,
    pub nicks: Vec<u32>,
    pub font_size: f32,
    pub radius: f32,
    pub motion_ms: u64,
    pub artwork: Artwork,
    pub vermont_season: VermontSeason,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Artwork {
    #[default]
    Classic,
    Vermont,
    Ritz,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VermontSeason {
    #[default]
    Auto,
    Spring,
    Summer,
    Autumn,
    Winter,
}

pub const DEFAULT_NAME: &str = "Ritz";

const BUILTINS: &[&str] = &[
    include_str!("../themes/ritz.json"),
    include_str!("../themes/vermont.json"),
    include_str!("../themes/orbit.json"),
    include_str!("../themes/ember.json"),
    include_str!("../themes/aurora.json"),
    include_str!("../themes/graphite.json"),
    include_str!("../themes/paper.json"),
    include_str!("../themes/millennium.json"),
    include_str!("../themes/electric-dreams.json"),
    include_str!("../themes/personal-space.json"),
    include_str!("../themes/workbench.json"),
    include_str!("../themes/green-machine.json"),
    include_str!("../themes/candy.json"),
    include_str!("../themes/after-hours.json"),
    include_str!("../themes/treehouse.json"),
    include_str!("../themes/mainframe.json"),
    include_str!("../themes/arcade.json"),
];
const COLOR_FIELDS: &[&str] = &[
    "bg",
    "surface",
    "raised",
    "border",
    "text",
    "muted",
    "accent",
    "secondary",
    "danger",
    "warning",
];
type Pack = Map<String, Value>;

/// Coalesce file notifications without reading any theme files in the watcher.
pub fn watch() -> Option<(notify::RecommendedWatcher, std::sync::mpsc::Receiver<()>)> {
    use notify::Watcher;
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if let Ok(ev) = event
            && !ev.kind.is_access()
            && ev.paths.iter().any(|p| {
                p.extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("json"))
            })
        {
            let _ = tx.try_send(());
        }
    })
    .ok()?;
    let mut watched = false;
    for dir in crate::platform::theme_dirs() {
        if dir.is_dir()
            && watcher
                .watch(&dir, notify::RecursiveMode::NonRecursive)
                .is_ok()
        {
            watched = true;
        }
    }
    watched.then_some((watcher, rx))
}

fn parse_pack(source: &str, label: &str) -> Result<Pack, String> {
    let value: Value = serde_json::from_str(source).map_err(|e| format!("{label}: {e}"))?;
    let pack = value
        .as_object()
        .ok_or_else(|| format!("{label}: theme must be a JSON object"))?
        .clone();
    if pack.get("version").and_then(Value::as_u64) != Some(1) {
        return Err(format!("{label}: version must be 1"));
    }
    if pack
        .get("name")
        .and_then(Value::as_str)
        .is_none_or(|s| s.trim().is_empty())
    {
        return Err(format!("{label}: name must be a nonempty string"));
    }
    for key in pack.keys() {
        if !COLOR_FIELDS.contains(&key.as_str())
            && ![
                "version",
                "name",
                "extends",
                "colors",
                "nicks",
                "font_size",
                "radius",
                "motion_ms",
                "artwork",
                "vermont_season",
            ]
            .contains(&key.as_str())
        {
            return Err(format!("{label}: unknown field '{key}'"));
        }
    }
    if let Some(value) = pack.get("extends")
        && value.as_str().is_none_or(|s| s.trim().is_empty())
    {
        return Err(format!("{label}: extends must be a nonempty string"));
    }
    if let Some(value) = pack.get("colors") {
        let colors = value
            .as_object()
            .ok_or_else(|| format!("{label}: colors must be an object"))?;
        for (key, value) in colors {
            if key.is_empty() || !value.is_string() {
                return Err(format!(
                    "{label}: color token '{key}' must have a string value"
                ));
            }
        }
    }
    Ok(pack)
}

fn key(name: &str) -> String {
    name.to_lowercase()
}

fn builtin_packs() -> BTreeMap<String, Pack> {
    BUILTINS
        .iter()
        .map(|source| {
            let pack = parse_pack(source, "embedded theme").expect("embedded theme must be valid");
            (key(pack["name"].as_str().unwrap()), pack)
        })
        .collect()
}

fn load_dir_packs(dir: &Path, packs: &mut BTreeMap<String, Pack>) -> Result<(), String> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("{}: {e}", dir.display())),
    };
    let mut paths = entries
        .map(|e| e.map(|e| e.path()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    paths.sort();
    let mut disk_names = BTreeMap::new();
    for path in paths {
        if !path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("json"))
        {
            continue;
        }
        let label = path.display().to_string();
        let source = fs::read_to_string(&path).map_err(|e| format!("{label}: {e}"))?;
        let pack = parse_pack(&source, &label)?;
        let name = key(pack["name"].as_str().unwrap());
        if let Some(previous) = disk_names.insert(name.clone(), label.clone()) {
            return Err(format!(
                "{label}: duplicate theme name also used by {previous}"
            ));
        }
        packs.insert(name, pack);
    }
    Ok(())
}

fn packs_from_dirs() -> Result<BTreeMap<String, Pack>, String> {
    let mut packs = builtin_packs();
    for dir in crate::platform::theme_dirs().iter().rev() {
        load_dir_packs(dir, &mut packs)?;
    }
    Ok(packs)
}

fn merge(base: &mut Pack, overlay: &Pack) {
    for (key, value) in overlay {
        if key == "colors" {
            if let Some(colors) = value.as_object() {
                let target = base
                    .entry(key.clone())
                    .or_insert_with(|| Value::Object(Map::new()));
                if let Some(target) = target.as_object_mut() {
                    target.extend(colors.clone());
                }
            }
        } else {
            base.insert(key.clone(), value.clone());
        }
    }
}

fn inherited(
    name: &str,
    packs: &BTreeMap<String, Pack>,
    stack: &mut Vec<String>,
) -> Result<Pack, String> {
    let id = key(name);
    if stack.contains(&id) || stack.len() >= 64 {
        return Err(format!(
            "theme inheritance cycle or depth limit: {} -> {name}",
            stack.join(" -> ")
        ));
    }
    let pack = packs
        .get(&id)
        .ok_or_else(|| format!("theme '{name}' not found"))?;
    stack.push(id);
    let mut result = if let Some(parent) = pack.get("extends").and_then(Value::as_str) {
        inherited(parent, packs, stack)?
    } else {
        Pack::new()
    };
    stack.pop();
    merge(&mut result, pack);
    Ok(result)
}

fn color(value: &Value, pack: &Pack, stack: &mut Vec<String>) -> Result<u32, String> {
    let s = value
        .as_str()
        .ok_or_else(|| "color must be a #RRGGBB string or $reference".to_string())?;
    if let Some(reference) = s.strip_prefix('$') {
        if stack.iter().any(|item| item == reference) || stack.len() >= 64 {
            return Err(format!(
                "color reference cycle or depth limit: {} -> {reference}",
                stack.join(" -> ")
            ));
        }
        let target = pack
            .get("colors")
            .and_then(Value::as_object)
            .and_then(|m| m.get(reference))
            .or_else(|| {
                if COLOR_FIELDS.contains(&reference) {
                    pack.get(reference)
                } else {
                    None
                }
            })
            .ok_or_else(|| format!("unknown color reference '${reference}'"))?;
        stack.push(reference.to_string());
        let result = color(target, pack, stack);
        stack.pop();
        return result;
    }
    if s.len() != 7 || !s.starts_with('#') || !s.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit) {
        return Err(format!(
            "invalid color '{s}'; expected #RRGGBB or $reference"
        ));
    }
    u32::from_str_radix(&s[1..], 16).map_err(|e| format!("invalid color '{s}': {e}"))
}

fn resolve(pack: &Pack) -> Result<Theme, String> {
    let get_color = |field: &str| -> Result<u32, String> {
        let value = pack
            .get(field)
            .ok_or_else(|| format!("missing required field '{field}'"))?;
        color(value, pack, &mut vec![field.to_string()]).map_err(|e| format!("{field}: {e}"))
    };
    let number = |field: &str, min: f64, max: f64| -> Result<f32, String> {
        let n = pack
            .get(field)
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite() && *n >= min && *n <= max)
            .ok_or_else(|| format!("{field} must be a number between {min} and {max}"))?;
        Ok(n as f32)
    };
    let nicks = pack
        .get("nicks")
        .and_then(Value::as_array)
        .filter(|n| !n.is_empty() && n.len() <= 256)
        .ok_or_else(|| "nicks must be an array of 1 to 256 colors".to_string())?
        .iter()
        .enumerate()
        .map(|(i, value)| {
            color(value, pack, &mut Vec::new()).map_err(|e| format!("nicks[{i}]: {e}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    // Validate even unused tokens so a typo is not silently accepted.
    if let Some(colors) = pack.get("colors").and_then(Value::as_object) {
        for (name, value) in colors {
            color(value, pack, &mut vec![name.clone()])
                .map_err(|e| format!("colors.{name}: {e}"))?;
        }
    }
    let artwork = match pack.get("artwork").map(Value::as_str) {
        None | Some(Some("classic")) => Artwork::Classic,
        Some(Some("vermont")) => Artwork::Vermont,
        Some(Some("ritz")) => Artwork::Ritz,
        _ => return Err("artwork must be 'classic', 'vermont' or 'ritz'".into()),
    };
    let vermont_season = match pack.get("vermont_season").map(Value::as_str) {
        None | Some(Some("auto")) => VermontSeason::Auto,
        Some(Some("spring")) => VermontSeason::Spring,
        Some(Some("summer")) => VermontSeason::Summer,
        Some(Some("autumn")) => VermontSeason::Autumn,
        Some(Some("winter")) => VermontSeason::Winter,
        _ => {
            return Err(
                "vermont_season must be 'auto', 'spring', 'summer', 'autumn' or 'winter'".into(),
            );
        }
    };
    Ok(Theme {
        name: pack
            .get("name")
            .and_then(Value::as_str)
            .ok_or("missing name")?
            .to_string(),
        bg: get_color("bg")?,
        surface: get_color("surface")?,
        raised: get_color("raised")?,
        border: get_color("border")?,
        text: get_color("text")?,
        muted: get_color("muted")?,
        accent: get_color("accent")?,
        secondary: get_color("secondary")?,
        danger: get_color("danger")?,
        warning: get_color("warning")?,
        nicks,
        font_size: number("font_size", 8.0, 48.0)?,
        radius: number("radius", 0.0, 32.0)?,
        motion_ms: pack
            .get("motion_ms")
            .and_then(Value::as_u64)
            .filter(|n| *n <= 10_000)
            .ok_or("motion_ms must be an integer between 0 and 10000")?,
        artwork,
        vermont_season,
    })
}

/// List embedded and local pack names. An unreadable or malformed local directory
/// leaves the embedded names available; `load` reports the detailed error.
pub fn names() -> Vec<String> {
    let packs = packs_from_dirs().unwrap_or_else(|_| builtin_packs());
    let mut result: Vec<_> = packs
        .values()
        .filter_map(|p| p.get("name")?.as_str().map(str::to_owned))
        .collect();
    result.sort_by_key(|name| key(name));
    result
}

/// Load by case-insensitive declared name. Local packs replace embedded names.
pub fn load(name: &str) -> Result<Theme, String> {
    load_with_overrides(name, None)
}

/// Apply optional JSON object overrides after inheritance and before resolving
/// references. Overrides accept the same fields as a pack except metadata.
pub fn load_with_overrides(name: &str, overrides: Option<&str>) -> Result<Theme, String> {
    let packs = packs_from_dirs()?;
    let mut pack = inherited(name, &packs, &mut Vec::new())?;
    if let Some(source) = overrides {
        let value: Value = serde_json::from_str(source).map_err(|e| format!("overrides: {e}"))?;
        let overlay = value.as_object().ok_or("overrides must be a JSON object")?;
        if overlay
            .keys()
            .any(|k| ["name", "version", "extends"].contains(&k.as_str()))
        {
            return Err("overrides cannot change name, version or extends".into());
        }
        let mut checked = overlay.clone();
        checked.insert("name".into(), Value::String("overrides".into()));
        checked.insert("version".into(), Value::from(1));
        parse_pack(&Value::Object(checked).to_string(), "overrides")?;
        merge(&mut pack, overlay);
    }
    resolve(&pack).map_err(|e| format!("theme '{name}': {e}"))
}

impl Default for Theme {
    fn default() -> Self {
        let packs = builtin_packs();
        resolve(&inherited(DEFAULT_NAME, &packs, &mut Vec::new()).expect("default theme exists"))
            .expect("default theme is valid")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtins_resolve_and_default_is_ritz() {
        let packs = builtin_packs();
        assert_eq!(packs.len(), 17);
        for name in packs.keys() {
            resolve(&inherited(name, &packs, &mut Vec::new()).unwrap()).unwrap();
        }
        let default = Theme::default();
        assert_eq!(default.name, "Ritz");
        assert_eq!(default.artwork, Artwork::Ritz);
        assert_eq!(default.vermont_season, VermontSeason::Auto);
    }

    #[test]
    fn artwork_fields_inherit_and_legacy_packs_keep_their_artwork() {
        let mut packs = builtin_packs();
        let vermont = resolve(&inherited("Vermont", &packs, &mut Vec::new()).unwrap()).unwrap();
        assert_eq!(vermont.artwork, Artwork::Vermont);
        let orbit = resolve(&inherited("Orbit", &packs, &mut Vec::new()).unwrap()).unwrap();
        assert_eq!(orbit.artwork, Artwork::Classic);
        assert_eq!(orbit.bg, 0x0b0f19);
        assert_eq!(orbit.accent, 0x53ebc2);
        let child = parse_pack(
            r#"{"version":1,"name":"January","extends":"Vermont","vermont_season":"winter"}"#,
            "test",
        )
        .unwrap();
        packs.insert("january".into(), child);
        let mut pack = inherited("January", &packs, &mut Vec::new()).unwrap();
        let winter = resolve(&pack).unwrap();
        assert_eq!(winter.artwork, Artwork::Vermont);
        assert_eq!(winter.vermont_season, VermontSeason::Winter);
        pack.insert("vermont_season".into(), Value::Bool(true));
        assert!(resolve(&pack).is_err());
    }

    #[test]
    fn inheritance_and_references_use_overrides() {
        let mut packs = builtin_packs();
        let child = parse_pack(r##"{"version":1,"name":"Child","extends":"oRbIt","colors":{"mint":"$accent"},"text":"$mint","accent":"#123456"}"##, "test").unwrap();
        packs.insert("child".into(), child);
        let result = resolve(&inherited("CHILD", &packs, &mut Vec::new()).unwrap()).unwrap();
        assert_eq!(result.text, 0x123456);
    }

    #[test]
    fn detects_cycles_and_invalid_values() {
        let mut packs = builtin_packs();
        let pack = parse_pack(r#"{"version":1,"name":"A","extends":"A"}"#, "test").unwrap();
        packs.insert("a".into(), pack);
        assert!(
            inherited("a", &packs, &mut Vec::new())
                .unwrap_err()
                .contains("cycle")
        );
        let mut pack = inherited("orbit", &packs, &mut Vec::new()).unwrap();
        pack.insert("accent".into(), Value::String("$text".into()));
        pack.insert("text".into(), Value::String("$accent".into()));
        assert!(resolve(&pack).unwrap_err().contains("cycle"));
        pack.insert("text".into(), Value::String("#xyzxyz".into()));
        assert!(resolve(&pack).is_err());
        assert!(parse_pack(r#"{"version":2,"name":"x"}"#, "test").is_err());
    }
}
