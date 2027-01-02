use super::*;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) enum Operation {
    Current,
    Since(View),
    Select(View, Proposal),
    Register(View, u64),
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    actor: Id,
    channel: Fingerprint,
    checkpoint: Option<(u64, u64)>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Log {
    version: u16,
    operator: Fingerprint,
    directory: Vec<Binding>,
    anchor: View,
    entries: Vec<Transition>,
}

impl Log {
    fn binding(&self, actor: &Id) -> Result<&Binding, Error> {
        self.directory
            .iter()
            .find(|b| &b.actor == actor)
            .ok_or(Error::WrongDevice)
    }

    fn validate(&self, operator: Fingerprint, group: &[u8]) -> Result<View, Error> {
        if self.version != VERSION
            || self.entries.len() > RETENTION
            || self.directory.len() > MAX_MEMBERS
        {
            return Err(Error::Invalid);
        }
        if self.operator != operator {
            return Err(Error::WrongOperator);
        }
        if self.anchor.group_id() != group {
            return Err(Error::WrongGroup);
        }
        for (i, b) in self.directory.iter().enumerate() {
            if b.channel == operator
                || self.directory[..i]
                    .iter()
                    .any(|other| overlaps(&b.actor, &other.actor) || other.channel == b.channel)
            {
                return Err(Error::WrongDevice);
            }
        }
        self.anchor.validate()?;
        for (p, _, _) in &self.anchor.members {
            self.binding(p)?;
        }
        let mut current = self.anchor.clone();
        for entry in &self.entries {
            self.binding(&entry.change.subject)?;
            current = current.successor(entry)?;
        }
        for b in &self.directory {
            if let Some((record, policy)) = b.checkpoint {
                check_revision(record)?;
                if policy > current.revision {
                    return Err(Error::Invalid);
                }
            }
        }
        Ok(current)
    }

    fn suffix(&self, base: &View, actor: &Id, joined: u64) -> Result<&[Transition], Error> {
        if base.group != self.anchor.group {
            return Err(Error::WrongGroup);
        }
        if base.revision < joined || base.joined(actor)? != joined {
            return Err(Error::Rejoined);
        }
        let distance = base
            .revision
            .checked_sub(self.anchor.revision)
            .ok_or(Error::RetentionGap)?;
        if distance > self.entries.len() as u64 {
            return Err(Error::Conflict);
        }
        let (prefix, suffix) = self.entries.split_at(distance as usize);
        let mut expected = self.anchor.clone();
        for step in prefix {
            expected = expected.successor(step)?;
        }
        if base != &expected {
            return Err(Error::Conflict);
        }
        Ok(suffix)
    }
}

fn check_revision(revision: u64) -> Result<(), Error> {
    if !(1..=i64::MAX as u64).contains(&revision) {
        return Err(Error::StaleRecord);
    }
    Ok(())
}

/// One protected store and dedicated TLS identity per group. Serialize all
/// requests through this writer; another handle still has to win SQLite CAS.
pub struct Operator {
    store: Store,
    group: Vec<u8>,
    operator: Fingerprint,
    floor: u64,
    stopped: bool,
}

impl Operator {
    /// Explicit provisioning only. Directory entries are independently paired
    /// MLS pins and direct device fingerprints, including prospective members.
    pub fn provision(
        mut store: Store,
        device: &Device,
        initial: View,
        directory: &[(Pin, Fingerprint)],
    ) -> Result<Self, Error> {
        if directory.len() > MAX_MEMBERS || initial.members.iter().any(|m| m.2 != initial.revision)
        {
            return Err(Error::Invalid);
        }
        let operator = device.fingerprint();
        let group = initial.group_id().to_vec();
        let log = Log {
            version: VERSION,
            operator,
            directory: directory
                .iter()
                .map(|(p, f)| Binding {
                    actor: Id(p.clone()),
                    channel: *f,
                    checkpoint: None,
                })
                .collect(),
            anchor: initial,
            entries: vec![],
        };
        log.validate(operator, &group)?;
        let floor = persist(&mut store, 0, &log)?;
        Ok(Self {
            store,
            group,
            operator,
            floor,
            stopped: false,
        })
    }

    /// Supply the independently retained minimum operator store generation.
    pub fn resume(store: Store, device: &Device, group: &[u8], floor: u64) -> Result<Self, Error> {
        if floor == 0 {
            return Err(Error::Rollback);
        }
        let mut this = Self {
            store,
            group: group.to_vec(),
            operator: device.fingerprint(),
            floor,
            stopped: false,
        };
        this.read()?;
        Ok(this)
    }

    pub fn generation(&self) -> u64 {
        self.floor
    }

    fn read(&mut self) -> Result<(Log, View), Error> {
        if self.stopped {
            return Err(Error::Storage);
        }
        let (generation, bytes) = self
            .store
            .read()
            .map_err(|_| Error::Storage)?
            .ok_or(Error::Storage)?;
        let bytes = Zeroizing::new(bytes);
        if generation < self.floor {
            return Err(Error::Rollback);
        }
        let log: Log = serde_json::from_slice(&bytes).map_err(|_| Error::Storage)?;
        let current = log.validate(self.operator, &self.group)?;
        self.floor = generation;
        Ok((log, current))
    }

    pub(super) fn check_peer(
        &mut self,
        device: &Device,
        channel: Fingerprint,
    ) -> Result<(), Error> {
        if device.fingerprint() != self.operator {
            return Err(Error::WrongOperator);
        }
        if !self
            .read()?
            .0
            .directory
            .iter()
            .any(|b| b.channel == channel)
        {
            return Err(Error::WrongDevice);
        }
        Ok(())
    }

    pub(super) fn execute(
        &mut self,
        operator: Fingerprint,
        channel: Fingerprint,
        group: &[u8],
        local: Id,
        floor: u64,
        op: Operation,
    ) -> Result<Observation, Error> {
        if operator != self.operator {
            return Err(Error::WrongOperator);
        }
        if group != self.group {
            return Err(Error::WrongGroup);
        }
        let (mut log, mut current) = self.read()?;
        if floor == 0 || floor > self.floor {
            return Err(Error::Rollback);
        }
        let index = log
            .directory
            .iter()
            .position(|b| b.channel == channel)
            .ok_or(Error::WrongDevice)?;
        let actor = log.directory[index].actor.clone();
        if actor != local {
            return Err(Error::WrongDevice);
        }
        let joined = current.joined(&actor)?;
        let mut outcome = Outcome::Observed;
        let mut suffix = vec![];
        match op {
            Operation::Current => {}
            Operation::Since(base) => suffix = log.suffix(&base, &actor, joined)?.to_vec(),
            Operation::Register(base, record) => {
                check_revision(record)?;
                if base != current {
                    return Err(Error::Conflict);
                }
                let slot = &mut log.directory[index].checkpoint;
                if *slot == Some((record, current.revision)) {
                    outcome = Outcome::Replayed;
                } else {
                    if slot.is_some_and(|(old, _)| record <= old) {
                        return Err(Error::StaleRecord);
                    }
                    *slot = Some((record, current.revision));
                    outcome = Outcome::Applied;
                }
            }
            Operation::Select(base, change) => {
                suffix = log.suffix(&base, &actor, joined)?.to_vec();
                if let Some(winner) = suffix.first() {
                    if winner.actor != actor || winner.change != change {
                        return Err(Error::Conflict);
                    }
                    outcome = Outcome::Replayed;
                } else {
                    log.binding(&change.subject)?;
                    let step = Transition {
                        group: current.group.clone(),
                        base_epoch: current.epoch,
                        actor,
                        revision: current.revision.checked_add(1).ok_or(Error::Capacity)?,
                        change,
                    };
                    current = current.successor(&step)?;
                    if log.entries.len() == RETENTION {
                        log.anchor = log.anchor.successor(&log.entries.remove(0))?;
                    }
                    suffix.push(step.clone());
                    log.entries.push(step);
                    outcome = Outcome::Applied;
                }
            }
        }
        if outcome == Outcome::Applied {
            // Even an ambiguous error requires a new authenticated read on resume.
            self.stopped = true;
            self.floor = persist(&mut self.store, self.floor, &log)?;
            self.stopped = false;
        }
        Ok(Observation {
            current,
            suffix,
            outcome,
            generation: self.floor,
            checkpoint: log.directory[index].checkpoint,
        })
    }
}

fn persist(store: &mut Store, expected: u64, log: &Log) -> Result<u64, Error> {
    let bytes = Zeroizing::new(serde_json::to_vec(log).map_err(|_| Error::Storage)?);
    store.commit(expected, &bytes).map_err(|err| match err {
        iarsee_private_store::Error::Conflict { .. } => Error::Conflict,
        _ => Error::Storage,
    })
}
