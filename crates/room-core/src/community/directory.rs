//! One private directory per authenticated local member. The root grant
//! controls directory metadata. Channel grants are independently required.
//! Only pass records authenticated by a dedicated private store. The host
//! supplies current policy on every operation; restore never issues grants.
use super::*;

const HEADER: &[u8] = b"IRCD\x01";
const MAX_RETIRED: usize = 1024;
pub const MAX_DIRECTORY_BYTES: usize =
    5 + 48 + 8 + 1 + MAX_NAME_BYTES + 4 + MAX_CHANNELS * (17 + MAX_NAME_BYTES) + MAX_RETIRED * 16;

pub struct Directory {
    actor: MemberId,
    generation: u64,
    name: String,
    list: ChannelList,
    retired: Vec<RoomId>,
}

fn root(access: &Access<'_>) -> Result<(Role, Capabilities, u64), Error> {
    let id = access.actor.0;
    let (role, caps) = ChannelList::new(id)
        .permissions(access, id)
        .ok_or(Error::Unauthorized)?;
    Ok((
        role,
        caps,
        access.host.ok_or(Error::Unauthorized)?.generation,
    ))
}

impl Directory {
    pub fn authorize_creation(access: &Access<'_>) -> Result<u64, Error> {
        let (role, caps, generation) = root(access)?;
        if role != Role::Owner || !caps.add {
            return Err(Error::Unauthorized);
        }
        Ok(generation)
    }

    pub fn create(access: &Access<'_>, name: &str) -> Result<Self, Error> {
        let generation = Self::authorize_creation(access)?;
        if !printable(name, MAX_NAME_BYTES) {
            return Err(Error::Invalid);
        }
        Ok(Self {
            actor: access.actor,
            generation,
            name: name.into(),
            list: ChannelList::new(access.actor.0),
            retired: Vec::new(),
        })
    }

    fn check(&self, access: &Access<'_>) -> Result<(Role, Capabilities), Error> {
        let (role, caps, generation) = root(access)?;
        if self.actor != access.actor || self.generation != generation {
            return Err(Error::Unauthorized);
        }
        Ok((role, caps))
    }

    pub fn name(&self, access: &Access<'_>) -> Result<&str, Error> {
        self.check(access)?;
        Ok(&self.name)
    }

    pub fn rename(&mut self, access: &Access<'_>, name: &str) -> Result<(), Error> {
        let (role, caps) = self.check(access)?;
        if role != Role::Owner || !caps.rename {
            return Err(Error::Unauthorized);
        }
        if !printable(name, MAX_NAME_BYTES) {
            return Err(Error::Invalid);
        }
        self.name = name.into();
        Ok(())
    }

    pub fn channels<'a>(
        &'a self,
        access: &'a Access<'_>,
        query: Option<&str>,
    ) -> Result<Vec<&'a Channel>, Error> {
        self.check(access)?;
        match query {
            None => Ok(self.list.visible(access)),
            Some(q) => self.list.search(access, q),
        }
    }

    /// The host must allocate a fresh ID and independently authorize it.
    /// Retire removed IDs permanently, including across restarts.
    pub fn can_add(&self, access: &Access<'_>, id: RoomId) -> bool {
        self.check(access).is_ok()
            && matches!(self.list.permissions(access, id), Some((Role::Owner, c)) if c.add)
            && id != self.actor.0
            && !self.retired.contains(&id)
            && !self.list.channels.iter().any(|c| c.id == id)
            && self.list.channels.len() < MAX_CHANNELS
    }

    /// Synchronous only. Deferred callers must also pin the reviewed store
    /// revision, actor and policy generation and compare at commit.
    pub fn edit(&mut self, access: &Access<'_>, id: RoomId, edit: Edit<'_>) -> Result<(), Error> {
        self.check(access)?;
        if matches!(edit, Edit::Add(_)) && self.retired.contains(&id) {
            return Err(Error::Unauthorized);
        }
        if matches!(edit, Edit::Remove) {
            self.list.authorize_edit(access, id, edit)?;
            if self.retired.len() >= MAX_RETIRED {
                return Err(Error::Full);
            }
        }
        self.list.apply(access, id, edit)?;
        if matches!(edit, Edit::Remove) {
            self.retired.push(id);
        }
        Ok(())
    }

    /// Trusted storage boundary only. This includes hidden records. Never
    /// export, display, log or write this buffer outside authenticated storage.
    pub fn private_snapshot(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(MAX_DIRECTORY_BYTES);
        bytes.extend_from_slice(HEADER);
        bytes.extend_from_slice(&self.actor.0.0);
        bytes.extend_from_slice(&self.actor.1.0);
        bytes.extend_from_slice(&self.generation.to_le_bytes());
        bytes.push(self.name.len() as u8);
        bytes.extend_from_slice(self.name.as_bytes());
        bytes.extend_from_slice(&(self.list.channels.len() as u16).to_le_bytes());
        bytes.extend_from_slice(&(self.retired.len() as u16).to_le_bytes());
        for channel in &self.list.channels {
            bytes.extend_from_slice(&channel.id.0);
            bytes.push(channel.name.len() as u8);
            bytes.extend_from_slice(channel.name.as_bytes());
        }
        for id in &self.retired {
            bytes.extend_from_slice(&id.0);
        }
        bytes
    }

    pub fn restore_authenticated(access: &Access<'_>, mut bytes: &[u8]) -> Result<Self, Error> {
        let (_, _, generation) = root(access)?;
        if bytes.len() > MAX_DIRECTORY_BYTES {
            return Err(Error::Full);
        }
        bytes = bytes.strip_prefix(HEADER).ok_or(Error::Version)?;
        let actor = MemberId(
            RoomId(take(&mut bytes)?),
            crate::DeviceId(take(&mut bytes)?),
        );
        let saved = u64::from_le_bytes(take(&mut bytes)?);
        if actor != access.actor || saved == 0 || saved > generation {
            return Err(Error::Unauthorized);
        }
        let name = read_name(&mut bytes)?;
        let count = u16::from_le_bytes(take(&mut bytes)?) as usize;
        let removed = u16::from_le_bytes(take(&mut bytes)?) as usize;
        if count > MAX_CHANNELS || removed > MAX_RETIRED {
            return Err(Error::Full);
        }
        let mut list = ChannelList::new(actor.0);
        let mut retired = Vec::with_capacity(removed);
        let mut seen = std::collections::HashSet::from([actor.0]);
        for i in 0..count + removed {
            let id = RoomId(take(&mut bytes)?);
            if !seen.insert(id) {
                return Err(Error::Invalid);
            }
            if i < count {
                list.channels.push(Arc::new(Channel {
                    id,
                    name: read_name(&mut bytes)?,
                }));
            } else {
                retired.push(id);
            }
        }
        if !bytes.is_empty() {
            return Err(Error::Invalid);
        }
        Ok(Self {
            actor,
            generation,
            name,
            list,
            retired,
        })
    }
}

fn take<const N: usize>(bytes: &mut &[u8]) -> Result<[u8; N], Error> {
    let (value, rest) = bytes.split_at_checked(N).ok_or(Error::Invalid)?;
    *bytes = rest;
    value.try_into().map_err(|_| Error::Invalid)
}

fn read_name(bytes: &mut &[u8]) -> Result<String, Error> {
    let [len] = take(bytes)?;
    let (raw, rest) = bytes.split_at_checked(len as usize).ok_or(Error::Invalid)?;
    let value = std::str::from_utf8(raw).map_err(|_| Error::Invalid)?;
    if !printable(value, MAX_NAME_BYTES) {
        return Err(Error::Invalid);
    }
    *bytes = rest;
    Ok(value.into())
}
