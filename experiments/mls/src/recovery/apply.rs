use super::{Anchor, Approval, Command, Observation, Output, Transition};
use crate::{
    active::verified_roster,
    durable::{Application, Error, Provider},
    membership::{Action, Change, Commit, Head, Membership, Pin, VERSION},
};
use openmls::prelude::{tls_codec::Deserialize as _, *};
use openmls_basic_credential::SignatureKeyPair;
use openmls_traits::{crypto::OpenMlsCrypto, random::OpenMlsRand, types::HashType};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

const BODY: usize = 16 * 1024;
const WIRE: usize = 32 * 1024;
const PREFIX: &[u8; 8] = b"MLSAPP01";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Message {
    policy: u64,
    id: u64,
    identity: Vec<u8>,
    signing: [u8; 32],
    bytes: Vec<u8>,
}

impl Drop for Message {
    fn drop(&mut self) {
        self.bytes.zeroize();
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    version: u8,
    nonce: [u8; 32],
    clock: u64,
    policy: String,
    sent: u64,
    received: Vec<([u8; 32], u64)>,
    outbox: Option<Message>,
    inbox: Option<Message>,
}

impl Drop for State {
    fn drop(&mut self) {
        self.policy.zeroize();
    }
}

fn abort<T>(_: T) -> Error {
    Error::Aborted
}

fn digest(p: &Provider, bytes: &[u8]) -> Result<[u8; 32], Error> {
    p.crypto()
        .hash(HashType::Sha2_256, bytes)
        .map_err(abort)?
        .try_into()
        .map_err(abort)
}

fn member(group: &MlsGroup, sender: &Sender) -> Result<Pin, Error> {
    let Sender::Member(index) = sender else {
        return Err(Error::Aborted);
    };
    let member = group.member_at(*index).ok_or(Error::Aborted)?;
    let basic = BasicCredential::try_from(member.credential).map_err(abort)?;
    Pin::new(basic.identity(), &member.signature_key).map_err(abort)
}

fn leaf_pin(leaf: &LeafNode) -> Result<Pin, Error> {
    let basic = BasicCredential::try_from(leaf.credential().clone()).map_err(abort)?;
    Pin::new(basic.identity(), leaf.signature_key().as_slice()).map_err(abort)
}

struct Active<'a> {
    p: &'a Provider,
    group: MlsGroup,
    signer: SignatureKeyPair,
    local: Pin,
    policy: Membership,
    now: u64,
}

impl Active<'_> {
    fn process(
        &mut self,
        wire: &[u8],
        kind: ContentType,
    ) -> Result<(Pin, ProcessedMessage), Error> {
        if wire.len() > WIRE {
            return Err(Error::TooLarge);
        }
        let msg = MlsMessageIn::tls_deserialize_exact(wire)
            .map_err(abort)?
            .try_into_protocol_message()
            .map_err(abort)?;
        if !matches!(msg, ProtocolMessage::PrivateMessage(_))
            || msg.content_type() != kind
            || msg.group_id() != self.group.group_id()
            || msg.epoch() != self.group.epoch()
        {
            return Err(Error::Aborted);
        }
        let processed = self.group.process_message(self.p, msg).map_err(abort)?;
        let Sender::Member(index) = processed.sender() else {
            return Err(Error::Aborted);
        };
        let author = self.group.member_at(*index).ok_or(Error::Aborted)?;
        if processed.credential() != &author.credential {
            return Err(Error::Aborted);
        }
        let actor = member(&self.group, processed.sender())?;
        if self.policy.role(&actor).is_none() || actor == self.local {
            return Err(Error::Aborted);
        }
        Ok((actor, processed))
    }

    fn advance(&mut self, step: &Transition, approval: Approval) -> Result<(), Error> {
        let base = self.policy.head();
        if let Action::RoleChanged(role) = step.action() {
            if !matches!(approval, Approval::Accept) || !step.commit().is_empty() {
                return Err(Error::Aborted);
            }
            return self
                .policy
                .set_role(&base, step.actor(), step.subject(), role)
                .map_err(abort);
        }
        let source = verified_roster(&self.group, &self.local).map_err(abort)?;
        let (actor, msg) = self.process(step.commit(), ContentType::Commit)?;
        let origin = msg.sender().clone();
        let ProcessedMessageContent::StagedCommitMessage(staged) = msg.into_content() else {
            return Err(Error::Aborted);
        };
        if &actor != step.actor() || staged.queued_proposals().count() != 1 {
            return Err(Error::Aborted);
        }
        if let Some(leaf) = staged.update_path_leaf_node()
            && leaf_pin(leaf)? != actor
        {
            return Err(Error::Aborted);
        }
        let subject = step.subject();
        let invitation;
        let change = match (step.action(), approval) {
            (Action::Removed, Approval::Accept) => {
                let remove = staged.remove_proposals().next().ok_or(Error::Aborted)?;
                let target = Sender::Member(remove.remove_proposal().removed());
                if remove.sender() != &origin || &member(&self.group, &target)? != subject {
                    return Err(Error::Aborted);
                }
                Change::Remove { removed: subject }
            }
            (Action::Admitted, Approval::Admit { expires_at }) => {
                let add = staged.add_proposals().next().ok_or(Error::Aborted)?;
                if add.sender() != &origin
                    || &leaf_pin(add.add_proposal().key_package().leaf_node())? != subject
                {
                    return Err(Error::Aborted);
                }
                invitation = self
                    .policy
                    .invite(&base, &actor, subject, self.now, expires_at)
                    .map_err(abort)?;
                self.policy
                    .approve(&invitation, subject, self.now)
                    .map_err(abort)?;
                Change::Admit {
                    invitation: &invitation,
                    added: subject,
                }
            }
            _ => return Err(Error::Aborted),
        };
        let next_authenticator = staged
            .epoch_authenticator()
            .ok_or(Error::Aborted)?
            .as_slice()
            .try_into()
            .map_err(abort)?;
        let pending = self
            .policy
            .authorize(
                &source,
                Commit {
                    base: &base,
                    committer: &actor,
                    change,
                    next_authenticator,
                },
                self.now,
            )
            .map_err(abort)?;
        self.group
            .merge_staged_commit(self.p, *staged)
            .map_err(abort)?;
        let selected = verified_roster(&self.group, &self.local).map_err(abort)?;
        self.policy
            .accept(pending, selected, self.now)
            .map_err(abort)
    }

    fn command(&mut self, state: &mut State, command: Command<'_>) -> Result<Output, Error> {
        let policy = self.policy.head().revision();
        match command {
            Command::Sync => {}
            Command::Send { id, body } => {
                if id <= state.sent
                    || state.outbox.is_some()
                    || body.is_empty()
                    || body.len() > BODY
                {
                    return Err(Error::Aborted);
                }
                let mut aad = PREFIX.to_vec();
                aad.extend(policy.to_be_bytes());
                aad.extend(id.to_be_bytes());
                self.group.set_aad(aad);
                let wire = self
                    .group
                    .create_message(self.p, &self.signer, body)
                    .map_err(abort)?
                    .to_bytes()
                    .map_err(abort)?;
                if wire.len() > WIRE {
                    return Err(Error::TooLarge);
                }
                state.sent = id;
                state.outbox = Some(Message {
                    policy,
                    id,
                    identity: self.local.identity().to_vec(),
                    signing: *self.local.signing_key(),
                    bytes: wire,
                });
                return self.command(state, Command::Retry(id));
            }
            Command::Retry(id) => {
                let msg = state.outbox.as_ref().ok_or(Error::Aborted)?;
                if msg.id != id || msg.policy != policy {
                    return Err(Error::Aborted);
                }
                return Ok(Output::Outgoing {
                    id,
                    wire: Zeroizing::new(msg.bytes.clone()),
                });
            }
            Command::ClearSent(id) => {
                if state.outbox.take().is_none_or(|m| m.id != id) {
                    return Err(Error::Aborted);
                }
            }
            Command::Receive(wire) => {
                if state.inbox.is_some() {
                    return Err(Error::Aborted);
                }
                let (sender, msg) = self.process(wire, ContentType::Application)?;
                let aad = msg.aad();
                if aad.len() != 24 || &aad[..8] != PREFIX || aad[8..16] != policy.to_be_bytes() {
                    return Err(Error::Aborted);
                }
                let id = u64::from_be_bytes(aad[16..].try_into().map_err(abort)?);
                let ProcessedMessageContent::ApplicationMessage(body) = msg.into_content() else {
                    return Err(Error::Aborted);
                };
                let signing = *sender.signing_key();
                let mut bytes = Zeroizing::new(body.into_bytes());
                if bytes.is_empty()
                    || bytes.len() > BODY
                    || id == 0
                    || state
                        .received
                        .iter()
                        .any(|(key, n)| *key == signing && *n >= id)
                {
                    return Err(Error::Aborted);
                }
                state.received.retain(|(key, _)| *key != signing);
                state.received.push((signing, id));
                state.inbox = Some(Message {
                    policy,
                    id,
                    signing,
                    identity: sender.identity().to_vec(),
                    bytes: std::mem::take(&mut *bytes),
                });
                return self.command(state, Command::Inbox);
            }
            Command::Inbox => {
                let msg = state.inbox.as_ref().ok_or(Error::Aborted)?;
                if msg.policy != policy {
                    return Err(Error::Aborted);
                }
                let sender = Pin::new(&msg.identity, &msg.signing).map_err(abort)?;
                return Ok(Output::Incoming {
                    sender,
                    id: msg.id,
                    body: Zeroizing::new(msg.bytes.clone()),
                });
            }
            Command::ClearInbox { sender, id } => {
                let msg = state.inbox.take().ok_or(Error::Aborted)?;
                if msg.id != id
                    || msg.identity != sender.identity()
                    || &msg.signing != sender.signing_key()
                {
                    return Err(Error::Aborted);
                }
            }
        }
        Ok(Output::Installed)
    }
}

pub(super) fn run(
    p: &Provider,
    app: &mut Application,
    anchor: &mut Anchor,
    live: &Observation,
    command: Command<'_>,
    now: u64,
    review: &mut impl FnMut(&Head, &Transition) -> Approval,
) -> Result<Output, Error> {
    let local = anchor.local().map_err(abort)?;
    let id = GroupId::from_slice(anchor.view.group_id());
    let group = MlsGroup::load(p.storage(), &id)
        .map_err(abort)?
        .ok_or(Error::Aborted)?;
    if group.group_id() != &id
        || group.epoch().as_u64() != anchor.view.epoch()
        || group.epoch_authenticator().as_slice() != anchor.authenticator
    {
        return Err(Error::Aborted);
    }
    let signer = SignatureKeyPair::read(
        p.storage(),
        local.signing_key(),
        group.ciphersuite().signature_algorithm(),
    )
    .ok_or(Error::Aborted)?;
    if signer.public() != local.signing_key()
        || signer.signature_scheme() != group.ciphersuite().signature_algorithm()
    {
        return Err(Error::Aborted);
    }
    let roster = verified_roster(&group, &local).map_err(abort)?;
    let approved = anchor.view.approved();
    let (policy, mut state) = match anchor.seal {
        None if app.get().is_empty() => (
            Membership::new(VERSION, roster, &approved).map_err(abort)?,
            State {
                version: 1,
                nonce: [0; 32],
                clock: now,
                policy: String::new(),
                sent: 0,
                received: vec![],
                outbox: None,
                inbox: None,
            },
        ),
        Some(seal) if digest(p, app.get())? == seal => {
            let state: State = serde_json::from_slice(app.get()).map_err(abort)?;
            if state.version != 1 {
                return Err(Error::Unsupported);
            }
            let expected = Head::from_roster(&roster, anchor.view.revision());
            let policy = Membership::restore_checkpoint(
                state.policy.as_bytes(),
                roster,
                &approved,
                &expected,
            )
            .map_err(abort)?;
            (policy, state)
        }
        _ => return Err(Error::Aborted),
    };
    if state.clock > now {
        return Err(Error::Aborted);
    }
    state.clock = now;
    let mut active = Active {
        p,
        group,
        signer,
        local,
        policy,
        now,
    };
    for step in &live.suffix {
        let approval = review(&active.policy.head(), step);
        let successor = if step.action() == Action::SelfUpdated {
            if !matches!(approval, Approval::Accept) {
                return Err(Error::Aborted);
            }
            anchor
                .view
                .apply_self_update(
                    step,
                    &mut active.policy,
                    (&mut active.group, active.p),
                    &active.local,
                    now,
                )
                .map_err(abort)?
        } else {
            let next = anchor.view.successor(step).map_err(abort)?;
            active.advance(step, approval)?;
            next
        };
        if !successor.matches_public_head(&active.policy.head())
            || successor
                .approved()
                .iter()
                .any(|(p, r)| active.policy.role(p) != Some(*r))
        {
            return Err(Error::Aborted);
        }
        anchor.view = successor;
    }
    if anchor.view != live.current {
        return Err(Error::Aborted);
    }
    let output = active.command(&mut state, command)?;
    let roster = verified_roster(&active.group, &active.local).map_err(abort)?;
    state.policy.zeroize();
    state.policy = String::from_utf8(active.policy.encode_checkpoint(&roster).map_err(abort)?)
        .map_err(abort)?;
    let approved = anchor.view.approved();
    state
        .received
        .retain(|(key, _)| approved.iter().any(|(pin, _)| pin.signing_key() == key));
    state.nonce = p.rand().random_array().map_err(abort)?;
    let bytes = Zeroizing::new(serde_json::to_vec(&state).map_err(abort)?);
    app.replace(&bytes)?;
    anchor.seal = Some(digest(p, &bytes)?);
    anchor.authenticator = active
        .group
        .epoch_authenticator()
        .as_slice()
        .try_into()
        .map_err(abort)?;
    Ok(output)
}
