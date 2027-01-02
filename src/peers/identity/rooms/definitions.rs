//! Device-owned definitions and an optional, inactive Studio edit history.
//! The caller checks the active saved device before dispatch and again on completion.
use super::*;
use iarsee_studio::Project;
use iarsee_workspaces::Template;

mod history;
#[path = "../../../ui/creator_storage/workspace_copy.rs"]
pub(crate) mod workspace_copy;
pub(crate) use history::{History, load_history, save_history};
use history::{Record, Transaction};

const INVALID: &str = "The protected definition could not be verified. No replacement was made.";
const WRONG_OWNER: &str = "This definition belongs to a different saved device.";
const CHANGED: &str = "The saved definition changed. Load it again before saving.";
const UNAVAILABLE: &str = "Definition storage is busy or its system vault is unavailable.";
const UNCERTAIN: &str = "The definition change may have completed. Load it again before retrying.";
const INVALID_INPUT: &str = "The definition is invalid, too large or for a different slot.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Studio,
    Workspace,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Definition {
    Studio(Project),
    Workspace(Template),
}

enum Request<'a> {
    Load,
    Save(u64, Option<&'a Definition>, Option<Definition>),
}

/// Blocking. An unused slot reads as (0, None), without provisioning a key.
pub(crate) fn load(owner: [u8; 32], kind: Kind) -> Result<(u64, Option<Definition>), String> {
    run(owner, kind, Request::Load)
}

/// Blocking. Pass the revision and exact definition returned by the reviewed load.
/// Clearing an existing slot keeps its owner and key and advances the revision.
pub(crate) fn save(
    owner: [u8; 32],
    kind: Kind,
    expected: u64,
    reviewed: Option<Definition>,
    value: Option<Definition>,
) -> Result<u64, String> {
    run(
        owner,
        kind,
        Request::Save(expected, reviewed.as_ref(), value),
    )
    .map(|(revision, _)| revision)
}

struct Slot {
    kind: Kind,
    profile: Profile,
    file: &'static str,
    pending: &'static str,
    tag: &'static [u8; 32],
    header: &'static [u8; 5],
}

impl Slot {
    fn new(directory: &Path, kind: Kind) -> Result<Self, String> {
        // A saved device already has a data directory. Never recreate a lost profile.
        if !fs::symlink_metadata(directory).is_ok_and(|m| m.is_dir()) {
            return Err(PROFILE_ERROR.into());
        }
        let mut profile = Profile::open(directory).map_err(|_| PROFILE_ERROR)?;
        Ok(match kind {
            Kind::Studio => {
                profile.service = "com.mojomast.iarsee.native-studio.v1";
                profile.account.push_str(".native-studio");
                #[cfg(target_os = "linux")]
                {
                    profile.label = "iarsee protected Studio definition";
                }
                Self {
                    kind,
                    profile,
                    file: "native-studio.sqlite3",
                    pending: "native-studio.pending.sqlite3",
                    tag: b"iarsee-native-studio-store-key-1",
                    header: b"IRSD\x01",
                }
            }
            Kind::Workspace => {
                profile.service = "com.mojomast.iarsee.native-workspace.v1";
                profile.account.push_str(".native-workspace");
                #[cfg(target_os = "linux")]
                {
                    profile.label = "iarsee protected workspace definition";
                }
                Self {
                    kind,
                    profile,
                    file: "native-workspace.sqlite3",
                    pending: "native-workspace.pending.sqlite3",
                    tag: b"iarsee-native-workspace-key-v001",
                    header: b"IRWD\x01",
                }
            }
        })
    }

    fn encode(
        &self,
        owner: &[u8; 32],
        value: Option<&Definition>,
    ) -> Result<Zeroizing<Vec<u8>>, String> {
        // The two exporters validate and bound the JSON at 32 KiB and 8 KiB respectively.
        let payload = Zeroizing::new(match (self.kind, value) {
            (_, None) => Vec::new(),
            (Kind::Studio, Some(Definition::Studio(p))) => {
                iarsee_studio::export(p).map_err(|_| INVALID_INPUT)?
            }
            (Kind::Workspace, Some(Definition::Workspace(t))) => {
                t.export_json().map_err(|_| INVALID_INPUT)?
            }
            _ => return Err(INVALID_INPUT.into()),
        });
        let mut record = Zeroizing::new(Vec::with_capacity(
            self.header.len() + owner.len() + 1 + payload.len(),
        ));
        record.extend_from_slice(self.header);
        record.extend_from_slice(owner);
        record.push(u8::from(value.is_some()));
        record.extend_from_slice(&payload);
        Ok(record)
    }

    fn decode(&self, owner: &[u8; 32], bytes: &[u8]) -> Result<Option<Definition>, String> {
        let body = bytes.strip_prefix(self.header).ok_or(INVALID)?;
        let (stored_owner, content) = body.split_at_checked(owner.len()).ok_or(INVALID)?;
        if stored_owner != owner {
            return Err(WRONG_OWNER.into());
        }
        match content {
            [0] => Ok(None),
            [1, payload @ ..] => Ok(Some(match self.kind {
                Kind::Studio => {
                    Definition::Studio(iarsee_studio::decode(payload).map_err(|_| INVALID)?)
                }
                Kind::Workspace => {
                    Definition::Workspace(Template::import_json(payload).map_err(|_| INVALID)?)
                }
            })),
            _ => Err(INVALID.into()),
        }
    }

    fn checked_len(&self) -> Result<Option<u64>, String> {
        let directory = &self.profile.directory;
        if has_sidecars(directory, self.file)? || has_sidecars(directory, self.pending)? {
            return Err(INVALID.into());
        }
        file_len(&directory.join(self.file))
    }

    // The profile lock spans key lookup, verification of the previous owner and
    // definition, compare-and-commit, and first publication.
    fn operate(
        &self,
        vault: &impl Vault,
        owner: [u8; 32],
        request: Request<'_>,
    ) -> Result<(u64, Option<Definition>), String> {
        self.transaction(vault, owner, Transaction::Definition(request))
            .map(|(revision, record)| (revision, record.definition))
    }

    fn transaction(
        &self,
        vault: &impl Vault,
        owner: [u8; 32],
        request: Transaction<'_>,
    ) -> Result<(u64, Record), String> {
        let p = &self.profile;
        let directory = &p.directory;
        let path = directory.join(self.file);
        let staging = directory.join(self.pending);
        let key = match vault.load(p) {
            Ok(entry) if &entry[32..] == self.tag => Some(entry),
            Err(IdentityError::Missing) => None,
            Ok(_) | Err(IdentityError::Invalid) => return Err(INVALID.into()),
            Err(_) => return Err(UNAVAILABLE.into()),
        };
        let reserved = file_len(&staging)?;
        let (existing, revision, current) = match (self.checked_len()?, key, reserved) {
            // Only an empty reservation without a key can retry a denied first save.
            (None, None, None | Some(0)) => (None, 0, Record::default()),
            (Some(1..), Some(entry), None) => {
                let store = open_published(&path, &entry).map_err(|_| INVALID)?;
                let (revision, bytes) = store.read().map_err(|_| INVALID)?.ok_or(INVALID)?;
                let value = self.decode_record(&owner, &Zeroizing::new(bytes))?;
                (Some(store), revision, value)
            }
            _ => return Err(INVALID.into()),
        };
        let mut current = current;
        if !current.apply(self.kind, revision, request)? {
            return Ok((revision, current));
        }
        if revision == 0 && current == Record::default() {
            return Ok((0, current));
        }
        let record = self.encode_record(&owner, &current)?;
        let mut store = match existing {
            Some(store) => store,
            None => {
                let entry = tagged_entry(self.tag)?;
                if reserved.is_some() {
                    fs::remove_file(&staging).map_err(|_| UNCERTAIN)?;
                }
                File::create_new(&staging)
                    .and_then(|file| file.sync_all())
                    .map_err(|_| UNCERTAIN)?;
                sync_directory(directory).map_err(|_| UNCERTAIN)?;
                vault.save_new(p, &entry).map_err(|_| UNCERTAIN)?;
                open_with_key(&staging, &entry).map_err(|_| UNCERTAIN)?
            }
        };
        let next = store
            .commit(revision, &record)
            .map_err(|error| match error {
                iarsee_private_store::Error::Conflict { .. } => CHANGED,
                _ => UNCERTAIN,
            })?;
        drop(store);
        if revision == 0 {
            if self.checked_len().map_err(|_| UNCERTAIN)?.is_some()
                || !matches!(file_len(&staging).map_err(|_| UNCERTAIN)?, Some(1..))
            {
                return Err(UNCERTAIN.into());
            }
            publish(&staging, &path).map_err(|_| UNCERTAIN)?;
            sync_directory(directory).map_err(|_| UNCERTAIN)?;
        }
        Ok((next, current))
    }
}

fn run(
    owner: [u8; 32],
    kind: Kind,
    request: Request<'_>,
) -> Result<(u64, Option<Definition>), String> {
    let slot = Slot::new(&crate::platform::data_dir(), kind)?;
    vault::Native
        .with_profile(&slot.profile, || {
            slot.operate(&vault::Native, owner, request)
        })
        .map_err(|_| UNAVAILABLE)?
}

// Use the production record format and transaction with a disposable vault target.
// Move the profile into its final location before the cleanup guard borrows it.
#[cfg(all(test, any(windows, target_os = "macos", target_os = "linux")))]
pub(super) struct Probe(Slot);

#[cfg(all(test, any(windows, target_os = "macos", target_os = "linux")))]
impl Probe {
    pub(super) const CHANGED: &str = self::CHANGED;
    pub(super) const WRONG_OWNER: &str = self::WRONG_OWNER;

    pub(super) fn new(profile: Profile, kind: Kind) -> Self {
        assert_eq!(profile.service, "com.mojomast.iarsee.test.outbox.v1");
        let mut expected = Profile::open(&profile.directory).unwrap().account;
        expected.push_str(match kind {
            Kind::Studio => ".probe-studio",
            Kind::Workspace => ".probe-workspace",
        });
        assert_eq!(profile.account, expected);
        let mut slot = Slot::new(&profile.directory, kind).unwrap();
        slot.profile = profile;
        Self(slot)
    }

    pub(super) fn profile(&self) -> &Profile {
        &self.0.profile
    }

    pub(super) fn load(
        &self,
        vault: &impl Vault,
        owner: [u8; 32],
    ) -> Result<(u64, Option<Definition>), String> {
        self.0.operate(vault, owner, Request::Load)
    }

    pub(super) fn save(
        &self,
        vault: &impl Vault,
        owner: [u8; 32],
        expected: u64,
        reviewed: Option<&Definition>,
        value: Option<Definition>,
    ) -> Result<(u64, Option<Definition>), String> {
        self.0
            .operate(vault, owner, Request::Save(expected, reviewed, value))
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::TestDirectory;
    use super::*;
    use crate::peers::identity::tests::FakeVault;
    use Request::{Load, Save};
    use iarsee_workspaces::{Application, BundledTemplate, Permission, PermissionRequest};

    const OWNER: [u8; 32] = [17; 32];
    const OTHER: [u8; 32] = [23; 32];

    fn edited_project() -> Definition {
        let mut editor = iarsee_studio::Editor::remix(
            &iarsee_studio::bundled_project(),
            "Local author",
            "bundled:community-poll-v1",
            "CC0-1.0",
        )
        .unwrap();
        editor.set_appearance("Saved poll", "#001122").unwrap();
        Definition::Studio(editor.project().clone())
    }

    fn workspace() -> Definition {
        let mut shared = BundledTemplate::Friends.template().shared().clone();
        shared.permission_requests.push(PermissionRequest {
            application: Application::Checklist,
            permission: Permission::EditSharedContent,
        });
        Definition::Workspace(Template::new(shared).unwrap())
    }

    #[test]
    fn separate_slots_reopen_only_the_edited_project_and_template() {
        let dir = TestDirectory::new();
        let device = dir.profile();
        let vault = FakeVault::default();
        let studio = Slot::new(&device.directory, Kind::Studio).unwrap();
        let workspace_slot = Slot::new(&device.directory, Kind::Workspace).unwrap();
        assert_ne!(studio.profile.service, workspace_slot.profile.service);
        assert_ne!(studio.profile.account, workspace_slot.profile.account);
        let project = Some(edited_project());
        let template = Some(workspace());
        studio
            .operate(&vault, OWNER, Save(0, None, project.clone()))
            .unwrap();
        workspace_slot
            .operate(&vault, OWNER, Save(0, None, template.clone()))
            .unwrap();
        let first = vault.load(&studio.profile).unwrap();
        let second = vault.load(&workspace_slot.profile).unwrap();
        assert!(first[..32] != second[..32] && first[32..] != second[32..]);
        assert!(matches!(vault.load(&device), Err(IdentityError::Missing)));
        let reopen = |kind| {
            Slot::new(&device.directory, kind)
                .unwrap()
                .operate(&vault, OWNER, Load)
                .unwrap()
        };
        assert_eq!(reopen(Kind::Studio), (1, project.clone()));
        studio
            .operate(&vault, OWNER, Save(1, project.as_ref(), None))
            .unwrap();
        assert_eq!(reopen(Kind::Workspace), (1, template));
        assert_eq!(reopen(Kind::Studio), (2, None));
        assert!(*first == *vault.load(&studio.profile).unwrap());
    }

    #[test]
    fn alice_and_bob_exchange_definitions_but_keep_independent_saved_profiles() {
        use iarsee_studio::{Action, Editor, bundled_project, decode, export, review};
        use iarsee_workspaces::{
            AppReview, Checklist, LaunchError, Launcher, Panel, Surface, Theme, WorkspaceRecipe,
        };

        fn open_empty_checklist(launcher: &mut Launcher) -> &mut Checklist {
            let panel = Panel::Application(Application::Checklist);
            assert!(!launcher.preferences().compact);
            assert!(matches!(
                launcher.launch(panel),
                Err(LaunchError::ReviewRequired)
            ));
            launcher
                .review(Application::Checklist, AppReview::Enabled)
                .unwrap();
            let Surface::Checklist(list) = launcher.launch(panel).unwrap() else {
                panic!("expected checklist")
            };
            assert_eq!(list.item(0), None);
            list
        }

        fn fresh_preview(editor: &Editor) -> iarsee_studio::Session {
            let preview = editor.preview().unwrap();
            let view = preview.view();
            let counter = view.controls.iter().find(|c| c.id == "counter").unwrap();
            assert_eq!(counter.value, "0");
            preview
        }

        // Exercise both live models before saving just their inert definitions.
        fn save_local(
            dir: &TestDirectory,
            vault: &FakeVault,
            owner: [u8; 32],
            editor: Editor,
            mut launcher: Launcher,
            private_item: &str,
        ) -> (Project, Template, iarsee_workspaces::WorkspaceId) {
            let mut preview = fresh_preview(&editor);
            let initial = preview.view();
            preview
                .apply(Action::Increment {
                    control: "counter".into(),
                })
                .unwrap();
            assert_ne!(preview.view(), initial);
            open_empty_checklist(&mut launcher)
                .set_item(0, private_item, true)
                .unwrap();
            launcher.preferences_mut().compact = true;
            let template = launcher.manifest().template();
            assert_eq!(
                launcher.export_json().unwrap(),
                template.export_json().unwrap()
            );
            for (kind, value) in [
                (Kind::Studio, Definition::Studio(editor.project().clone())),
                (Kind::Workspace, Definition::Workspace(template.clone())),
            ] {
                let slot = Slot::new(&dir.profile().directory, kind).unwrap();
                assert_eq!(slot.operate(vault, owner, Load).unwrap(), (0, None));
                slot.operate(vault, owner, Save(0, None, Some(value)))
                    .unwrap();
            }
            (editor.project().clone(), template, launcher.manifest().id())
        }

        let alice = TestDirectory::new();
        let bob = TestDirectory::new();
        let alice_vault = FakeVault::default();
        let bob_vault = FakeVault::default();
        let alice_slot = |kind| Slot::new(&alice.profile().directory, kind).unwrap();
        let bob_slot = |kind| Slot::new(&bob.profile().directory, kind).unwrap();

        let mut draft = Editor::remix(
            &bundled_project(),
            "Alice",
            "bundled:community-poll-v1",
            "CC0-1.0",
        )
        .unwrap();
        draft.set_appearance("Friday poll", "#223344").unwrap();
        let Definition::Workspace(friends) = workspace() else {
            unreachable!()
        };
        let (original, suggestions, alice_id) = save_local(
            &alice,
            &alice_vault,
            OWNER,
            draft,
            Launcher::new(&friends).unwrap(),
            "Alice private task",
        );

        // Alice offers CC0 on the outgoing copy only.
        let load_alice = |kind| alice_slot(kind).operate(&alice_vault, OWNER, Load).unwrap();
        let (1, Some(Definition::Studio(saved))) = load_alice(Kind::Studio) else {
            panic!("missing Alice's project")
        };
        let (1, Some(Definition::Workspace(template))) = load_alice(Kind::Workspace) else {
            panic!("missing Alice's template")
        };
        assert!(Editor::reviewed_remix(&saved, "Bob", |_| Ok(true)).is_err());
        let mut outgoing = Editor::resume_local(saved).unwrap();
        outgoing.offer_cc0();
        let package = export(outgoing.project()).unwrap();
        let template_json = template.export_json().unwrap();
        assert!(Template::import_json(&package).is_err());
        assert!(decode(&template_json).is_err());

        assert_eq!(
            review::inspect_package(&package).unwrap(),
            review::inspect(outgoing.project()).unwrap()
        );
        let source = decode(&package).unwrap();
        assert!(Editor::reviewed_remix(&source, "Bob", |a| Ok(a.author != "Alice")).is_err());
        let mut reviewed = Vec::new();
        let mut remix = Editor::reviewed_remix(&source, "Bob", |claim| {
            reviewed.push(claim.clone());
            Ok(claim.license == "CC0-1.0")
        })
        .unwrap();
        assert_eq!(reviewed, outgoing.project().lineage);
        assert_eq!(reviewed.last().unwrap().author, "Alice");
        assert_ne!(remix.project().id, original.id);
        assert_eq!(remix.project().parent.as_ref().unwrap().id, original.id);
        assert_eq!(remix.project().lineage.last().unwrap().author, "Bob");
        remix.set_appearance("Saturday poll", "#445566").unwrap();

        let mut recipe = WorkspaceRecipe::import_json(&template_json).unwrap();
        assert_eq!(recipe.preview(), friends.shared());
        assert!(recipe.set_theme(Theme::Terminal).unwrap());
        let (fork, customized, bob_id) = save_local(
            &bob,
            &bob_vault,
            OTHER,
            remix,
            recipe.duplicate().unwrap(),
            "Bob private task",
        );
        assert_ne!(alice_id, bob_id);
        assert_eq!(
            customized.shared().permission_requests,
            friends.shared().permission_requests
        );

        // Recreate every slot from disk with only its own vault surviving restart.
        for (kind, alice_value, bob_value) in [
            (
                Kind::Studio,
                Definition::Studio(original),
                Definition::Studio(fork),
            ),
            (
                Kind::Workspace,
                Definition::Workspace(suggestions),
                Definition::Workspace(customized),
            ),
        ] {
            let a = alice_slot(kind);
            let b = bob_slot(kind);
            assert_eq!(
                a.operate(&alice_vault, OTHER, Load).unwrap_err(),
                WRONG_OWNER
            );
            assert_eq!(b.operate(&bob_vault, OWNER, Load).unwrap_err(), WRONG_OWNER);
            assert_eq!(a.operate(&bob_vault, OWNER, Load).unwrap_err(), INVALID);
            assert_eq!(b.operate(&alice_vault, OTHER, Load).unwrap_err(), INVALID);
            let (revision, reviewed) = load_alice(kind);
            assert_eq!(revision, 1);
            assert_eq!(reviewed, Some(alice_value));
            let before = b.operate(&bob_vault, OTHER, Load).unwrap();
            assert_eq!(before, (1, Some(bob_value)));
            a.operate(&alice_vault, OWNER, Save(revision, reviewed.as_ref(), None))
                .unwrap();
            assert_eq!(load_alice(kind), (2, None));
            let after = bob_slot(kind).operate(&bob_vault, OTHER, Load).unwrap();
            assert_eq!(after, before);
            match after.1.unwrap() {
                Definition::Studio(project) => {
                    fresh_preview(&Editor::resume_local(project).unwrap());
                }
                Definition::Workspace(template) => {
                    let mut fresh = Launcher::new(&template).unwrap();
                    assert_ne!(fresh.manifest().id(), bob_id);
                    open_empty_checklist(&mut fresh);
                }
            }
        }
    }

    #[test]
    fn interrupted_first_publication_preserves_committed_staging_and_blocks_reuse() {
        let dir = TestDirectory::new();
        let vault = FakeVault::default();
        let slot = Slot::new(&dir.profile().directory, Kind::Studio).unwrap();
        let entry = tagged_entry(slot.tag).unwrap();
        vault.save_new(&slot.profile, &entry).unwrap();
        let staging = slot.profile.directory.join(slot.pending);
        let value = edited_project();
        let record = slot.encode(&OWNER, Some(&value)).unwrap();
        // Stop after the SQLite commit, before publish renames the file.
        open_with_key(&staging, &entry)
            .unwrap()
            .commit(0, &record)
            .unwrap();
        let bytes = fs::read(&staging).unwrap();
        assert!(!bytes.is_empty());
        let reopened = Slot::new(&dir.profile().directory, Kind::Studio).unwrap();
        let missing = FakeVault::default();
        for keys in [&vault, &missing] {
            for request in [
                Load,
                Save(0, None, Some(edited_project())),
                Save(1, Some(&value), None),
            ] {
                assert_eq!(reopened.operate(keys, OWNER, request).unwrap_err(), INVALID);
            }
        }
        assert!(fs::read(staging).unwrap() == bytes);
        assert!(!reopened.profile.directory.join(reopened.file).exists());
        assert!(*vault.load(&reopened.profile).unwrap() == *entry);
        assert!(matches!(
            missing.load(&reopened.profile),
            Err(IdentityError::Missing)
        ));
    }

    #[test]
    fn changed_owner_cannot_read_replace_or_clear_even_after_clear() {
        let dir = TestDirectory::new();
        let vault = FakeVault::default();
        for (kind, value) in [
            (Kind::Studio, edited_project()),
            (Kind::Workspace, workspace()),
        ] {
            let slot = Slot::new(&dir.profile().directory, kind).unwrap();
            for (revision, reviewed, saved) in
                [(1, None, Some(value.clone())), (2, Some(&value), None)]
            {
                slot.operate(&vault, OWNER, Save(revision - 1, reviewed, saved.clone()))
                    .unwrap();
                for request in [
                    Load,
                    Save(revision, saved.as_ref(), Some(value.clone())),
                    Save(revision, saved.as_ref(), None),
                ] {
                    assert_eq!(
                        slot.operate(&vault, OTHER, request).unwrap_err(),
                        WRONG_OWNER
                    );
                }
                assert_eq!(
                    slot.operate(&vault, OWNER, Load).unwrap(),
                    (revision, saved)
                );
            }
        }
    }

    #[test]
    fn stale_first_save_replacement_and_clear_require_a_new_review() {
        let dir = TestDirectory::new();
        let vault = FakeVault::default();
        let slot = Slot::new(&dir.profile().directory, Kind::Workspace).unwrap();
        let run = |request| slot.operate(&vault, OWNER, request);
        let initial = Some(workspace());
        let later = Some(Definition::Workspace(BundledTemplate::Developer.template()));
        assert_eq!(run(Load).unwrap(), (0, None));
        assert_eq!(run(Save(0, None, None)).unwrap(), (0, None));
        assert_eq!(run(Save(1, None, initial.clone())).unwrap_err(), CHANGED);
        assert!(matches!(
            vault.load(&slot.profile),
            Err(IdentityError::Missing)
        ));
        assert!(
            fs::read_dir(&slot.profile.directory)
                .unwrap()
                .next()
                .is_none()
        );
        for (expected, reviewed, value) in [
            (0, None, initial.as_ref()),
            (1, initial.as_ref(), later.as_ref()),
            (2, later.as_ref(), None),
        ] {
            run(Save(expected, reviewed, value.cloned())).unwrap();
            for stale in [initial.clone(), None] {
                assert_eq!(run(Save(expected, value, stale)).unwrap_err(), CHANGED);
            }
            assert_eq!(run(Load).unwrap(), (expected + 1, value.cloned()));
        }
        assert_eq!(run(Save(3, None, initial.clone())).unwrap(), (4, initial));
    }

    #[test]
    fn same_revision_with_different_reviewed_content_blocks_replace_and_clear() {
        let dir = TestDirectory::new();
        let vault = FakeVault::default();
        let project = edited_project();
        let Definition::Studio(mut changed) = project.clone() else {
            unreachable!()
        };
        changed.title = "Different poll".into();
        for (kind, saved, different) in [
            (Kind::Studio, project, Definition::Studio(changed)),
            (
                Kind::Workspace,
                workspace(),
                Definition::Workspace(BundledTemplate::Friends.template()),
            ),
        ] {
            let slot = Slot::new(&dir.profile().directory, kind).unwrap();
            let run = |request| slot.operate(&vault, OWNER, request);
            assert_eq!(run(Save(0, Some(&different), None)).unwrap_err(), CHANGED);
            run(Save(0, None, Some(saved.clone()))).unwrap();
            let path = slot.profile.directory.join(slot.file);
            let before = fs::read(&path).unwrap();
            for reviewed in [Some(&different), None] {
                for candidate in [Some(different.clone()), None] {
                    assert_eq!(run(Save(1, reviewed, candidate)).unwrap_err(), CHANGED);
                }
            }
            assert!(fs::read(path).unwrap() == before);
            assert_eq!(run(Load).unwrap(), (1, Some(saved.clone())));
            assert_eq!(run(Save(1, Some(&saved), None)).unwrap(), (2, None));
            assert_eq!(
                run(Save(2, Some(&saved), Some(different.clone()))).unwrap_err(),
                CHANGED
            );
            assert_eq!(run(Load).unwrap(), (2, None));
        }
    }

    #[test]
    fn invalid_or_mismatched_definitions_never_provision_a_key() {
        let dir = TestDirectory::new();
        let vault = FakeVault::default();
        let mut invalid = iarsee_studio::bundled_project();
        invalid.title.clear();
        for (kind, value) in [
            (Kind::Studio, Definition::Studio(invalid)),
            (Kind::Studio, workspace()),
            (Kind::Workspace, edited_project()),
        ] {
            let slot = Slot::new(&dir.profile().directory, kind).unwrap();
            assert_eq!(
                slot.operate(&vault, OWNER, Save(0, None, Some(value)))
                    .unwrap_err(),
                INVALID_INPUT
            );
            assert!(matches!(
                vault.load(&slot.profile),
                Err(IdentityError::Missing)
            ));
        }
        assert!(
            fs::read_dir(dir.profile().directory)
                .unwrap()
                .next()
                .is_none()
        );
    }

    #[test]
    fn malformed_or_oversized_authenticated_content_blocks_replacement() {
        for (kind, value, limit) in [
            (
                Kind::Studio,
                edited_project(),
                iarsee_studio::MAX_PACKAGE_BYTES,
            ),
            (
                Kind::Workspace,
                workspace(),
                iarsee_workspaces::MAX_TEMPLATE_BYTES,
            ),
        ] {
            let dir = TestDirectory::new();
            let slot = Slot::new(&dir.profile().directory, kind).unwrap();
            let vault = FakeVault::default();
            let entry = tagged_entry(slot.tag).unwrap();
            vault.save_new(&slot.profile, &entry).unwrap();
            let path = slot.profile.directory.join(slot.file);
            let mut record = slot.encode(&OWNER, Some(&value)).unwrap();
            record.extend(std::iter::repeat_n(b' ', limit));
            open_with_key(&path, &entry)
                .unwrap()
                .commit(0, &record)
                .unwrap();
            let bytes = fs::read(&path).unwrap();
            for request in [Load, Save(1, None, None), Save(1, None, Some(value))] {
                assert_eq!(slot.operate(&vault, OWNER, request).unwrap_err(), INVALID);
            }
            assert!(fs::read(path).unwrap() == bytes);
            let mut empty = slot.encode(&OWNER, None).unwrap();
            empty.push(0);
            assert!(slot.decode(&OWNER, &empty).is_err());
        }
    }

    #[test]
    fn missing_wrong_or_unavailable_key_preserves_the_original_snapshot() {
        let dir = TestDirectory::new();
        let slot = Slot::new(&dir.profile().directory, Kind::Studio).unwrap();
        let vault = FakeVault::default();
        let saved = Some(edited_project());
        slot.operate(&vault, OWNER, Save(0, None, saved.clone()))
            .unwrap();
        let blocked = |other: &FakeVault| {
            for request in [
                Load,
                Save(0, None, saved.clone()),
                Save(1, saved.as_ref(), saved.clone()),
                Save(1, saved.as_ref(), None),
            ] {
                assert!(slot.operate(other, OWNER, request).is_err());
            }
        };
        for tag in [None, Some(KEY_TAG), Some(slot.tag)] {
            let other = FakeVault::default();
            if let Some(tag) = tag {
                other
                    .save_new(&slot.profile, &tagged_entry(tag).unwrap())
                    .unwrap();
            }
            blocked(&other);
        }
        vault.set_unavailable(true);
        blocked(&vault);
        vault.set_unavailable(false);
        assert_eq!(slot.operate(&vault, OWNER, Load).unwrap(), (1, saved));
    }
}
