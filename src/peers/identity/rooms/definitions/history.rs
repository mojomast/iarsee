//! One independent recovery copy in the existing encrypted Studio slot.
//! No device credentials, invitations, grants, phase or runnable content.
use super::*;
pub(crate) use iarsee_native::studio::History;
use iarsee_studio::live::Edit;
#[cfg(test)]
use iarsee_studio::live::Live;
use sha2::{Digest, Sha256};

#[derive(Default, Debug, PartialEq, Eq)]
pub(super) struct Record {
    pub(super) definition: Option<Definition>,
    history: Option<History>,
}

pub(super) enum Transaction<'a> {
    Definition(Request<'a>),
    ReadHistory,
    WriteHistory(u64, Option<&'a History>, Option<History>),
}

impl Record {
    pub(super) fn apply(
        &mut self,
        kind: Kind,
        revision: u64,
        request: Transaction<'_>,
    ) -> Result<bool, String> {
        match request {
            Transaction::Definition(Request::Load) => return Ok(false),
            Transaction::Definition(Request::Save(expected, reviewed, value)) => {
                if revision != expected || self.definition.as_ref() != reviewed {
                    return Err(CHANGED.into());
                }
                self.definition = value;
            }
            _ if kind != Kind::Studio => return Err(INVALID_INPUT.into()),
            Transaction::ReadHistory => return Ok(false),
            Transaction::WriteHistory(expected, reviewed, value) => {
                if revision != expected || self.history.as_ref() != reviewed {
                    return Err(CHANGED.into());
                }
                self.history = value;
            }
        }
        Ok(true)
    }
}

// Tag 2 wraps the original definition record, so legacy saves still decode,
// and an older reader refuses to overwrite a record containing history.
impl Slot {
    pub(super) fn encode_record(
        &self,
        owner: &[u8; 32],
        value: &Record,
    ) -> Result<Zeroizing<Vec<u8>>, String> {
        let definition = self.encode(owner, value.definition.as_ref())?;
        let Some(h) = &value.history else {
            return Ok(definition);
        };
        if self.kind != Kind::Studio {
            return Err(INVALID_INPUT.into());
        }
        h.review(*owner).map_err(|_| INVALID_INPUT)?;
        let project = Zeroizing::new(iarsee_studio::export(&h.project).map_err(|_| INVALID_INPUT)?);
        let mut bytes = Zeroizing::new(Vec::with_capacity(definition.len() + project.len() + 512));
        bytes.extend_from_slice(self.header);
        bytes.extend_from_slice(owner);
        bytes.push(2);
        bytes.extend_from_slice(&h.peer_pin);
        bytes.extend_from_slice(&h.room);
        bytes.extend_from_slice(&h.instance);
        bytes.extend_from_slice(&h.digest);
        bytes.push(h.local_actor as u8);
        for edits in &h.edits {
            bytes.push(edits.len() as u8);
            for edit in edits {
                // Already bounded by Live against the project's control and option counts.
                match edit {
                    Edit::Increment { control } => bytes.extend([0, *control as u8]),
                    Edit::Vote { control, option } => {
                        bytes.extend([1, *control as u8, *option as u8])
                    }
                }
            }
        }
        bytes.extend_from_slice(&(project.len() as u32).to_be_bytes());
        bytes.extend_from_slice(&project);
        bytes.extend_from_slice(&definition);
        Ok(bytes)
    }

    pub(super) fn decode_record(&self, owner: &[u8; 32], bytes: &[u8]) -> Result<Record, String> {
        fn take<const N: usize>(bytes: &mut &[u8]) -> Result<[u8; N], String> {
            let (head, rest) = bytes.split_first_chunk::<N>().ok_or(INVALID)?;
            *bytes = rest;
            Ok(*head)
        }
        let mut input = bytes.strip_prefix(self.header).ok_or(INVALID)?;
        if take::<32>(&mut input)? != *owner {
            return Err(WRONG_OWNER.into());
        }
        if self.kind != Kind::Studio || take::<1>(&mut input)? != [2] {
            return Ok(Record {
                definition: self.decode(owner, bytes)?,
                history: None,
            });
        }
        let peer_pin = take(&mut input)?;
        let room = take(&mut input)?;
        let instance = take(&mut input)?;
        let digest = take(&mut input)?;
        let [actor] = take(&mut input)?;
        let mut edits = [Vec::new(), Vec::new()];
        for list in &mut edits {
            let [n] = take(&mut input)?;
            if n > 50 {
                return Err(INVALID.into());
            }
            for _ in 0..n {
                let [kind, index] = take(&mut input)?;
                let control = usize::from(index);
                list.push(match kind {
                    0 => Edit::Increment { control },
                    1 => Edit::Vote {
                        control,
                        option: usize::from(take::<1>(&mut input)?[0]),
                    },
                    _ => return Err(INVALID.into()),
                });
            }
        }
        let len = u32::from_be_bytes(take(&mut input)?) as usize;
        let (package, definition) = input.split_at_checked(len).ok_or(INVALID)?;
        if <[u8; 32]>::from(Sha256::digest(package)) != digest {
            return Err(INVALID.into());
        }
        let project = iarsee_studio::decode(package).map_err(|_| INVALID)?;
        let history = History {
            local_pin: *owner,
            peer_pin,
            room,
            instance,
            digest,
            local_actor: actor.into(),
            edits,
            project,
        };
        history.review(*owner).map_err(|_| INVALID)?;
        Ok(Record {
            definition: self.decode(owner, definition)?,
            history: Some(history),
        })
    }
}

fn run_history(
    owner: [u8; 32],
    request: Transaction<'_>,
) -> Result<(u64, Option<History>), String> {
    let slot = Slot::new(&crate::platform::data_dir(), Kind::Studio)?;
    vault::Native
        .with_profile(&slot.profile, || {
            slot.transaction(&vault::Native, owner, request)
        })
        .map_err(|_| UNAVAILABLE)?
        .map(|(revision, record)| (revision, record.history))
}

pub(crate) fn load_history(owner: [u8; 32]) -> Result<(u64, Option<History>), String> {
    run_history(owner, Transaction::ReadHistory)
}

pub(crate) fn save_history(
    owner: [u8; 32],
    revision: u64,
    reviewed: Option<&History>,
    value: Option<History>,
) -> Result<u64, String> {
    run_history(owner, Transaction::WriteHistory(revision, reviewed, value))
        .map(|(revision, _)| revision)
}

#[cfg(test)]
mod tests {
    use super::super::super::tests::TestDirectory;
    use super::*;
    use crate::peers::identity::tests::FakeVault;
    use Transaction::{ReadHistory, WriteHistory};

    const OWNER: [u8; 32] = [5; 32];

    fn interrupted() -> History {
        let project = iarsee_studio::bundled_project();
        History {
            local_pin: OWNER,
            peer_pin: [9; 32],
            room: [10; 32],
            instance: [11; 16],
            digest: Sha256::digest(iarsee_studio::export(&project).unwrap()).into(),
            project,
            local_actor: 1,
            edits: [
                vec![
                    Edit::Increment { control: 1 },
                    Edit::Vote {
                        control: 2,
                        option: 1,
                    },
                ],
                vec![
                    Edit::Vote {
                        control: 2,
                        option: 1,
                    },
                    Edit::Vote {
                        control: 2,
                        option: 0,
                    },
                ],
            ],
        }
    }

    #[tokio::test]
    async fn only_the_restored_device_can_stage_the_reopened_encrypted_history() {
        use iarsee_native::Service;
        let rt = tokio::runtime::Handle::current();
        let original = Service::new(&rt);
        let owner = original.device_pin().unwrap();
        let credentials = original.save_device().unwrap();
        let peer = Service::new(&rt);
        let h = History {
            local_pin: owner,
            peer_pin: peer.device_pin().unwrap(),
            ..interrupted()
        };
        let dir = TestDirectory::new();
        let vault = FakeVault::default();
        let slot = Slot::new(&dir.profile().directory, Kind::Studio).unwrap();
        slot.transaction(&vault, owner, WriteHistory(0, None, Some(h)))
            .unwrap();
        drop(slot);
        drop(original);
        let slot = Slot::new(&dir.profile().directory, Kind::Studio).unwrap();
        let mut restored = Service::new(&rt);
        let (revision, review) = slot.transaction(&vault, owner, ReadHistory).unwrap();
        let reviewed = review.history.unwrap();
        assert!(
            restored
                .stage_studio_history(&reviewed, reviewed.clone())
                .is_err()
        );
        restored.restore_device(&credentials).unwrap();
        let (again, current) = slot.transaction(&vault, owner, ReadHistory).unwrap();
        assert_eq!(again, revision);
        restored
            .stage_studio_history(&reviewed, current.history.unwrap())
            .unwrap();
        assert_eq!(restored.studio_history(), Some(reviewed));
        restored.review_retry_card(&peer.card().unwrap()).unwrap();
        assert!(restored.session_binding().is_none());
        assert!(restored.poll().is_none());
    }

    #[test]
    fn independent_restarts_preserve_superseded_votes_and_separate_drafts() {
        let a = interrupted();
        let b = History {
            local_pin: a.peer_pin,
            peer_pin: OWNER,
            local_actor: 0,
            ..a.clone()
        };
        for h in [a, b] {
            let dir = TestDirectory::new();
            let vault = FakeVault::default();
            let slot = Slot::new(&dir.profile().directory, Kind::Studio).unwrap();
            let owner = h.local_pin;
            let mut draft = h.project.clone();
            draft.title = "Unshared draft".into();
            let draft = Definition::Studio(draft);
            slot.operate(&vault, owner, Request::Save(0, None, Some(draft.clone())))
                .unwrap();
            slot.transaction(&vault, owner, WriteHistory(1, None, Some(h.clone())))
                .unwrap();
            let reopened = Slot::new(&dir.profile().directory, Kind::Studio).unwrap();
            let (revision, record) = reopened.transaction(&vault, owner, ReadHistory).unwrap();
            assert_eq!(revision, 2);
            assert_eq!(record.history.as_ref(), Some(&h));
            assert_eq!(record.definition.as_ref(), Some(&draft));
            assert_eq!(
                record.history.unwrap().review(owner).unwrap(),
                h.review(owner).unwrap()
            );
            assert!(
                reopened
                    .transaction(&vault, h.peer_pin, ReadHistory)
                    .is_err()
            );
            reopened
                .operate(&vault, owner, Request::Save(2, Some(&draft), None))
                .unwrap();
            assert_eq!(
                reopened
                    .transaction(&vault, owner, WriteHistory(2, Some(&h), None))
                    .unwrap_err(),
                CHANGED
            );
            let mut stale = h.clone();
            stale.edits[1].remove(0); // identical final vote, different private history
            assert_eq!(
                reopened
                    .transaction(&vault, owner, WriteHistory(3, Some(&stale), None))
                    .unwrap_err(),
                CHANGED
            );
            assert_eq!(
                reopened
                    .transaction(&vault, owner, WriteHistory(3, Some(&h), None))
                    .unwrap(),
                (4, Record::default())
            );
        }
    }

    #[test]
    fn returned_remix_starts_empty_and_keeps_the_prior_history_independent() {
        let dir = TestDirectory::new();
        let slot = Slot::new(&dir.profile().directory, Kind::Studio).unwrap();
        let vault = FakeVault::default();
        let h = interrupted();
        slot.transaction(&vault, OWNER, WriteHistory(0, None, Some(h.clone())))
            .unwrap();
        let (_, saved) = slot.transaction(&vault, OWNER, ReadHistory).unwrap();
        let source = saved.history.unwrap().project;
        let mut remix = iarsee_studio::Editor::reviewed_remix(&source, "Local creator", |claim| {
            Ok(claim == &h.project.lineage[0])
        })
        .unwrap();
        remix.set_appearance("Reply poll", "#112233").unwrap();
        let draft = Definition::Studio(remix.project().clone());
        slot.operate(&vault, OWNER, Request::Save(1, None, Some(draft.clone())))
            .unwrap();
        slot.transaction(&vault, OWNER, WriteHistory(2, Some(&h), None))
            .unwrap();
        let reopened = Slot::new(&dir.profile().directory, Kind::Studio).unwrap();
        let (_, record) = reopened.transaction(&vault, OWNER, ReadHistory).unwrap();
        assert!(record.history.is_none());
        assert_eq!(record.definition, Some(draft));
        let Definition::Studio(project) = record.definition.unwrap() else {
            panic!()
        };
        let offer = iarsee_studio::export(&project).unwrap();
        let received = iarsee_studio::decode(&offer).unwrap();
        assert_ne!(received.id, source.id);
        assert_eq!(received.parent.unwrap().id, source.id);
        let fresh = Live::new(&project).unwrap();
        assert_eq!(fresh.progress(), [0, 0]);
        assert_eq!(fresh.view().controls[1].value, "0");
        assert_eq!(h.review(OWNER).unwrap().controls[1].value, "1");
    }

    #[test]
    fn absent_or_unavailable_credentials_never_replace_a_checkpoint() {
        let dir = TestDirectory::new();
        let slot = Slot::new(&dir.profile().directory, Kind::Studio).unwrap();
        let vault = FakeVault::default();
        let h = interrupted();
        slot.transaction(&vault, OWNER, WriteHistory(0, None, Some(h.clone())))
            .unwrap();
        let bytes = fs::read(slot.profile.directory.join(slot.file)).unwrap();
        let missing = FakeVault::default();
        vault.set_unavailable(true);
        for keys in [&missing, &vault] {
            for request in [
                ReadHistory,
                WriteHistory(0, None, Some(h.clone())),
                WriteHistory(1, Some(&h), None),
            ] {
                assert!(slot.transaction(keys, OWNER, request).is_err());
            }
        }
        assert!(matches!(
            missing.load(&slot.profile),
            Err(IdentityError::Missing)
        ));
        assert!(fs::read(slot.profile.directory.join(slot.file)).unwrap() == bytes);
        vault.set_unavailable(false);
        assert_eq!(
            slot.transaction(&vault, OWNER, ReadHistory)
                .unwrap()
                .1
                .history,
            Some(h)
        );
    }

    #[test]
    fn interrupted_publication_never_becomes_a_fresh_empty_slot() {
        let dir = TestDirectory::new();
        let slot = Slot::new(&dir.profile().directory, Kind::Studio).unwrap();
        let vault = FakeVault::default();
        let entry = tagged_entry(slot.tag).unwrap();
        vault.save_new(&slot.profile, &entry).unwrap();
        let staging = slot.profile.directory.join(slot.pending);
        let record = Record {
            definition: None,
            history: Some(interrupted()),
        };
        let encoded = slot.encode_record(&OWNER, &record).unwrap();
        open_with_key(&staging, &entry)
            .unwrap()
            .commit(0, &encoded)
            .unwrap();
        let before = fs::read(&staging).unwrap();
        for request in [ReadHistory, WriteHistory(0, None, Some(interrupted()))] {
            assert_eq!(
                slot.transaction(&vault, OWNER, request).unwrap_err(),
                INVALID
            );
        }
        assert!(fs::read(staging).unwrap() == before);
        assert!(!slot.profile.directory.join(slot.file).exists());
    }

    #[test]
    fn invalid_package_binding_actor_or_last_edit_is_rejected_before_provisioning() {
        let dir = TestDirectory::new();
        let slot = Slot::new(&dir.profile().directory, Kind::Studio).unwrap();
        let vault = FakeVault::default();
        let h = interrupted();
        let mut changed = h.clone();
        changed.project.title.push('!');
        let mut malformed = h.clone();
        malformed.edits[0].push(Edit::Vote {
            control: 2,
            option: usize::MAX,
        });
        for invalid in [
            changed,
            malformed,
            History {
                local_actor: 2,
                ..h.clone()
            },
            History {
                local_pin: [8; 32],
                ..h.clone()
            },
            History {
                peer_pin: OWNER,
                ..h.clone()
            },
            History {
                instance: [0; 16],
                ..h.clone()
            },
            History {
                edits: [vec![], vec![Edit::Increment { control: 1 }; 51]],
                ..h.clone()
            },
        ] {
            assert!(
                slot.transaction(&vault, OWNER, WriteHistory(0, None, Some(invalid)))
                    .is_err()
            );
        }
        assert!(matches!(
            vault.load(&slot.profile),
            Err(IdentityError::Missing)
        ));
        let record = Record {
            definition: None,
            history: Some(h),
        };
        let bytes = slot.encode_record(&OWNER, &record).unwrap();
        for n in 0..bytes.len() {
            assert!(slot.decode_record(&OWNER, &bytes[..n]).is_err());
        }
        assert_eq!(slot.decode_record(&OWNER, &bytes).unwrap(), record);
    }
}
