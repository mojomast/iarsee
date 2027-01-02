//! Registered beneath identity::definitions so the host keeps vault access private.
//! One atomic record: an inert template and exactly two presentation preferences.
use super::*;
use iarsee_workspaces::{PersonalPreferences, Theme};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Copy {
    pub template: Template,
    pub preferences: PersonalPreferences,
}

type Snapshot = (u64, Option<Copy>);

// Tag 3 is specific to the workspace slot. Older readers reject it instead
// of silently dropping preferences. Preserve the existing empty and default encodings.
fn encode(
    slot: &Slot,
    owner: &[u8; 32],
    value: Option<&Copy>,
) -> Result<Zeroizing<Vec<u8>>, String> {
    let Some(value) = value else {
        return slot.encode(owner, None);
    };
    let mut record = slot.encode(owner, Some(&Definition::Workspace(value.template.clone())))?;
    if value.preferences != PersonalPreferences::default() {
        let theme = match value.preferences.theme_override {
            None => 0,
            Some(Theme::Classic) => 1,
            Some(Theme::Studio) => 2,
            Some(Theme::Terminal) => 3,
        };
        let tag = slot.header.len() + owner.len();
        record[tag] = 3;
        record.splice(
            tag + 1..tag + 1,
            [theme, u8::from(value.preferences.compact)],
        );
    }
    Ok(record)
}

fn decode(slot: &Slot, owner: &[u8; 32], bytes: &[u8]) -> Result<Option<Copy>, String> {
    let body = bytes.strip_prefix(slot.header).ok_or(INVALID)?;
    let (saved, content) = body.split_at_checked(owner.len()).ok_or(INVALID)?;
    if saved != owner {
        return Err(WRONG_OWNER.into());
    }
    if let [3, theme, compact, payload @ ..] = content {
        let theme_override = match theme {
            0 => None,
            1 => Some(Theme::Classic),
            2 => Some(Theme::Studio),
            3 => Some(Theme::Terminal),
            _ => return Err(INVALID.into()),
        };
        if *compact > 1 || (*compact == 0 && theme_override.is_none()) {
            return Err(INVALID.into());
        }
        return Ok(Some(Copy {
            template: Template::import_json(payload).map_err(|_| INVALID)?,
            preferences: PersonalPreferences {
                theme_override,
                compact: *compact == 1,
            },
        }));
    }
    match slot.decode(owner, bytes)? {
        None => Ok(None),
        Some(Definition::Workspace(template)) => Ok(Some(Copy {
            template,
            preferences: Default::default(),
        })),
        _ => Err(INVALID.into()),
    }
}

pub(crate) fn run(
    owner: [u8; 32],
    write: Option<(Snapshot, Option<Copy>)>,
) -> Result<Snapshot, String> {
    let slot = Slot::new(&crate::platform::data_dir(), Kind::Workspace)?;
    vault::Native
        .with_profile(&slot.profile, || {
            operate(&slot, &vault::Native, owner, write)
        })
        .map_err(|_| UNAVAILABLE)?
}

fn operate(
    slot: &Slot,
    vault: &impl Vault,
    owner: [u8; 32],
    write: Option<(Snapshot, Option<Copy>)>,
) -> Result<Snapshot, String> {
    if slot.kind != Kind::Workspace {
        return Err(INVALID_INPUT.into());
    }
    let p = &slot.profile;
    let path = p.directory.join(slot.file);
    let staging = p.directory.join(slot.pending);
    let key = match vault.load(p) {
        Ok(entry) if &entry[32..] == slot.tag => Some(entry),
        Err(IdentityError::Missing) => None,
        Ok(_) | Err(IdentityError::Invalid) => return Err(INVALID.into()),
        Err(_) => return Err(UNAVAILABLE.into()),
    };
    let reserved = file_len(&staging)?;
    let (existing, current) = match (slot.checked_len()?, key, reserved) {
        (None, None, None | Some(0)) => (None, (0, None)),
        (Some(1..), Some(entry), None) => {
            let store = open_published(&path, &entry).map_err(|_| INVALID)?;
            let (revision, bytes) = store.read().map_err(|_| INVALID)?.ok_or(INVALID)?;
            let copy = decode(slot, &owner, &Zeroizing::new(bytes))?;
            (Some(store), (revision, copy))
        }
        _ => return Err(INVALID.into()),
    };
    let Some((reviewed, value)) = write else {
        return Ok(current);
    };
    if current != reviewed {
        return Err(CHANGED.into());
    }
    if current.0 == 0 && value.is_none() {
        return Ok(current);
    }
    let record = encode(slot, &owner, value.as_ref())?;
    let mut store = match existing {
        Some(store) => store,
        None => {
            let entry = tagged_entry(slot.tag)?;
            if reserved.is_some() {
                fs::remove_file(&staging).map_err(|_| UNCERTAIN)?;
            }
            File::create_new(&staging)
                .and_then(|f| f.sync_all())
                .map_err(|_| UNCERTAIN)?;
            sync_directory(&p.directory).map_err(|_| UNCERTAIN)?;
            vault.save_new(p, &entry).map_err(|_| UNCERTAIN)?;
            open_with_key(&staging, &entry).map_err(|_| UNCERTAIN)?
        }
    };
    let next = store
        .commit(current.0, &record)
        .map_err(|error| match error {
            iarsee_private_store::Error::Conflict { .. } => CHANGED,
            _ => UNCERTAIN,
        })?;
    drop(store);
    if current.0 == 0 {
        if slot.checked_len().map_err(|_| UNCERTAIN)?.is_some()
            || !matches!(file_len(&staging).map_err(|_| UNCERTAIN)?, Some(1..))
        {
            return Err(UNCERTAIN.into());
        }
        publish(&staging, &path).map_err(|_| UNCERTAIN)?;
        sync_directory(&p.directory).map_err(|_| UNCERTAIN)?;
    }
    Ok((next, value))
}

#[cfg(test)]
mod tests {
    use super::super::super::tests::TestDirectory;
    use super::*;
    use crate::peers::identity::tests::FakeVault;
    use iarsee_workspaces::BundledTemplate;

    #[test]
    fn first_save_and_invalid_preferences_are_fail_closed() {
        let dir = TestDirectory::new();
        let vault = FakeVault::default();
        let owner = [7; 32];
        let slot = Slot::new(&dir.profile().directory, Kind::Workspace).unwrap();
        let copy = Copy {
            template: BundledTemplate::CreativeStudio.template(),
            preferences: PersonalPreferences {
                theme_override: None,
                compact: true,
            },
        };
        let first = operate(&slot, &vault, owner, None).unwrap();
        assert_eq!(first, (0, None));
        assert!(matches!(
            vault.load(&slot.profile),
            Err(IdentityError::Missing)
        ));
        operate(&slot, &vault, owner, Some((first, Some(copy.clone())))).unwrap();
        assert_eq!(
            operate(&slot, &vault, owner, None).unwrap(),
            (1, Some(copy.clone()))
        );
        let mut record = encode(&slot, &owner, Some(&copy)).unwrap();
        let flags = slot.header.len() + owner.len() + 1;
        assert!(Template::import_json(&record).is_err());
        assert!(slot.decode(&owner, &record).is_err());
        for invalid in [[4, 1], [1, 2], [0, 0]] {
            record[flags..flags + 2].copy_from_slice(&invalid);
            assert_eq!(decode(&slot, &owner, &record).unwrap_err(), INVALID);
        }
    }

    #[test]
    fn legacy_then_private_view_reopens_and_compares_preferences_before_clear() {
        let dir = TestDirectory::new();
        let vault = FakeVault::default();
        let owner = [5; 32];
        let reopen = || Slot::new(&dir.profile().directory, Kind::Workspace).unwrap();
        let mut copy = Copy {
            template: BundledTemplate::Friends.template(),
            preferences: Default::default(),
        };
        reopen()
            .operate(
                &vault,
                owner,
                Request::Save(0, None, Some(Definition::Workspace(copy.template.clone()))),
            )
            .unwrap();
        let legacy = operate(&reopen(), &vault, owner, None).unwrap();
        assert_eq!(legacy, (1, Some(copy.clone())));
        copy.preferences = PersonalPreferences {
            theme_override: Some(Theme::Terminal),
            compact: true,
        };
        let saved = operate(
            &reopen(),
            &vault,
            owner,
            Some((legacy.clone(), Some(copy.clone()))),
        )
        .unwrap();
        assert_eq!(saved, (2, Some(copy)));
        assert_eq!(operate(&reopen(), &vault, owner, None).unwrap(), saved);
        assert_eq!(
            operate(&reopen(), &vault, [6; 32], None).unwrap_err(),
            WRONG_OWNER
        );
        assert_eq!(
            operate(&reopen(), &vault, owner, Some(((2, legacy.1), None))).unwrap_err(),
            CHANGED
        );
        assert_eq!(
            operate(&reopen(), &vault, owner, Some((saved, None))).unwrap(),
            (3, None)
        );
        assert_eq!(
            reopen().operate(&vault, owner, Request::Load).unwrap(),
            (3, None)
        );
    }
}
