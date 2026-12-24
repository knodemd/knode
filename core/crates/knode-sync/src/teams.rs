//! Spaces shared by several people: invitations, who may do what, and read-only links.
//!
//! Who is in a space is in its [`Log`], and every change is an entry signed by whoever may make
//! it. The carrier hands invitations out and says what each person is called; nothing it says
//! lets anyone in. Whoever accepts an invitation proves that they had the whole link, which the
//! server never sees, and then the device of an owner or an admin lets them in by itself. Without
//! that proof a person has to say yes.

use std::collections::BTreeMap;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as BASE64;
use knode_format::{ChangeId, NodeId, Space};
use serde_json::json;

use crate::engine::{Engine, Result, SyncError, Trust, now_seconds, sealed};
use crate::keys::{invite_id, invite_proof, invite_secret, is_invite_proof, seal_link};
use crate::log::{Entry, Log};
use crate::transport::{Invite, RemoteMember, Role, SpaceState, Teams, Transport, TransportError};

/// What the carrier said last of the people of the space, to show it with no connection.
const PEOPLE: &str = "people";
/// The end of the log and the moment when they were asked for last.
const TENDED: &str = "tended";
/// How long the names and the keys of others are good for, in seconds.
const TEND_AGAIN: i64 = 10 * 60;
/// After a server comes back from a backup its log may still miss entries: nothing nobody asked
/// for is added for this long, in seconds.
const RESTORE_SETTLES: i64 = 24 * 60 * 60;
/// The most text a link carries: what its page shows.
const LINK_TEXT: usize = 1_000_000;

/// Whether someone is in a space.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// They are in it.
    Active,
    /// They accepted an invitation. Someone has to let them in.
    Waiting,
}

/// Someone in a space, or who waits to be let in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    /// Their account: the only thing nobody else can take.
    pub account: String,
    /// The name they chose, as the carrier says it. Empty when it is not known.
    pub name: String,
    /// What they may do or, while they wait, what their invitation says, if it is known.
    pub role: Option<Role>,
    /// Whether they are in.
    pub standing: Standing,
    /// Whether it is the person of this device.
    pub you: bool,
}

/// An invitation just made.
#[derive(Clone, PartialEq, Eq)]
pub struct NewInvite {
    /// The whole link. Whoever has it can come in, once, so it goes only to the guest.
    pub link: String,
    /// The invitation.
    pub invite: Invite,
    /// Whether nobody else had the space: capture into it stops on this device until the person
    /// turns it on again.
    pub first: bool,
}

impl std::fmt::Debug for NewInvite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NewInvite")
            .field("invite", &self.invite)
            .finish_non_exhaustive()
    }
}

/// The parts of the link of an invitation.
#[derive(Clone, PartialEq, Eq)]
pub struct InviteLink {
    /// The address of the server.
    pub server: String,
    /// The code the server knows it by.
    pub code: String,
    root: [u8; 32],
    secret: Option<[u8; 32]>,
}

/// What a link of an invitation is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invited {
    /// The space. Its name can only be read once in it.
    pub space: String,
    /// What the guest will be.
    pub role: Role,
    /// Who invites: their account, which the log of the space vouches for.
    pub account: String,
    /// Who invites: the name the server gives.
    pub name: String,
    /// When it ends, in seconds since 1970.
    pub expires_at: i64,
}

/// A read-only link just made.
#[derive(Clone, PartialEq, Eq)]
pub struct NewLink {
    /// Its id, to end it.
    pub id: String,
    /// The whole link, with the key of the text after the `#`.
    pub link: String,
}

impl std::fmt::Debug for NewLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NewLink")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

pub(crate) fn refuse<T>(code: &'static str, message: impl Into<String>) -> Result<T> {
    let message = message.into();
    Err(SyncError::Team { code, message })
}

impl InviteLink {
    /// Reads a link such as `https://knode.example.com/i/<code>#<root>.<secret>`.
    pub fn parse(link: &str) -> Result<InviteLink> {
        let read = || -> Option<InviteLink> {
            let (address, hidden) = link.trim().split_once('#')?;
            let (server, code) = address.rsplit_once("/i/")?;
            let (root, secret) = match hidden.split_once('.') {
                Some((root, secret)) => (root, Some(secret)),
                None => (hidden, None),
            };
            let bytes =
                |text: &str| -> Option<[u8; 32]> { BASE64.decode(text).ok()?.try_into().ok() };
            let good = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
            if code.is_empty() || code.len() > 128 || !code.bytes().all(good) {
                return None;
            }
            Some(InviteLink {
                server: server.to_owned(),
                code: code.to_owned(),
                root: bytes(root)?,
                secret: match secret {
                    Some(secret) => Some(bytes(secret)?),
                    None => None,
                },
            })
        };
        match read() {
            Some(link) => Ok(link),
            None => refuse(
                "bad_link",
                "this is not the whole link of an invitation: copy all of it, also what follows the #",
            ),
        }
    }
}

fn number(role: Role) -> u8 {
    match role {
        Role::Reader => 1,
        Role::Editor => 2,
        Role::Admin => 3,
        Role::Owner => 4,
    }
}

fn teams(transport: &dyn Transport) -> Result<&dyn Teams> {
    match transport.teams() {
        Some(teams) => Ok(teams),
        None => refuse(
            "no_teams",
            "only a server shares spaces with other people: a folder is for your own devices",
        ),
    }
}

/// What the carrier said last of the people of a space.
fn people(space: &Space) -> Result<BTreeMap<String, (String, Option<String>)>> {
    let kept = space.sync_value(PEOPLE)?;
    Ok(kept
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default())
}

impl Engine {
    fn me(&self) -> String {
        self.person().account_id()
    }

    /// What the person may do in a space, as this device last knew.
    pub fn my_role(&self, space: &Space) -> Result<Role> {
        self.role(&self.trust(space)?.log)
    }

    /// Refuses what only owners and admins do, in words a person understands.
    fn manages(&self, log: &Log) -> Result<Role> {
        match self.role(log)? {
            role if role >= Role::Admin => Ok(role),
            _ => refuse(
                "not_allowed",
                "only owners and admins of the space can do that",
            ),
        }
    }

    fn may_change(&self, log: &Log, now: Option<Role>, gives: Option<Role>) -> Result<()> {
        let mine = self.manages(log)?;
        if mine != Role::Owner && now.max(gives) >= Some(Role::Admin) {
            return refuse(
                "owners_only",
                "only an owner of the space can make, change or remove an admin or an owner",
            );
        }
        Ok(())
    }

    /// Everyone in a space, and who waits to be let in, as this device last knew.
    pub fn people(&self, space: &Space) -> Result<Vec<Person>> {
        let log = self.trust(space)?.log;
        let known = people(space)?;
        let me = self.me();
        let name = |account: &str| known.get(account).map(|p| p.0.clone()).unwrap_or_default();
        let mut out: Vec<Person> = log
            .members()
            .iter()
            .map(|(account, member)| Person {
                account: account.clone(),
                name: name(account),
                role: Some(member.role),
                standing: Standing::Active,
                you: *account == me,
            })
            .collect();
        out.sort_by(|a, b| b.role.cmp(&a.role).then_with(|| a.name.cmp(&b.name)));
        out.extend(log.waiting().map(|(account, _)| {
            Person {
                account: account.to_owned(),
                name: name(account),
                role: known
                    .get(account)
                    .and_then(|p| p.1.as_deref())
                    .and_then(Role::parse),
                standing: Standing::Waiting,
                you: account == me,
            }
        }));
        Ok(out)
    }

    /// Who really made some changes: the account whose signature brought each one, and the name
    /// that person goes by. Changes that never left this device are not in the answer.
    pub fn authors(
        &self,
        space: &Space,
        changes: &[ChangeId],
    ) -> Result<Vec<(ChangeId, String, String)>> {
        let known = people(space)?;
        let found = space.sync_authors(changes)?.into_iter();
        Ok(found
            .filter_map(|(change, device)| {
                let account = device.split_once('.')?.0.to_owned();
                let name = known.get(&account).map(|p| p.0.clone()).unwrap_or_default();
                Some((change, account, name))
            })
            .collect())
    }

    /// Looks after the people of a space, as often as it is worth it: learns their names, lets in
    /// whoever proves that they had the link of an invitation, changes the key when someone left
    /// and gives a key to whoever lacks one. Returns what the space is like when it changed.
    pub(crate) fn tend(
        &self,
        space: &mut Space,
        transport: &dyn Transport,
        trust: &Trust,
        state: Option<&SpaceState>,
    ) -> Result<Option<Trust>> {
        let Some(teams) = transport.teams() else {
            return Ok(None);
        };
        let id = space.manifest().id.clone();
        let manages = self.role(&trust.log)? >= Role::Admin;
        let now = now_seconds();
        let last: (u64, i64) = space
            .sync_value(TENDED)?
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        let settled = state
            .and_then(|s| s.restored_at)
            .is_none_or(|at| now - at > RESTORE_SETTLES);
        let news = trust.log.waiting().next().is_some() || (trust.log.needs_epoch() && settled);
        let fresh = last.0 == trust.log.head().n && (now - last.1).abs() < TEND_AGAIN;
        if fresh && !(manages && news) {
            return Ok(None);
        }
        let there = teams.members(&id)?;
        self.keep_people(space, &there)?;
        let mut changed = None;
        if manages {
            let let_in = self.proved(&id, trust, &there)?;
            if !let_in.is_empty() || (trust.log.needs_epoch() && settled) {
                let plan = |log: &Log| {
                    let still = let_in.iter().filter(|(who, _)| log.member(who).is_none());
                    Ok(still
                        .filter_map(|(who, role)| log.with_role(who, *role))
                        .collect())
                };
                changed = Some(self.amend(space, transport, plan)?);
            }
            self.give_missing_keys(&id, changed.as_ref().unwrap_or(trust), &there, transport)?;
        }
        let head = changed.as_ref().unwrap_or(trust).log.head().n;
        space.set_sync_value(TENDED, Some(&json!([head, now]).to_string()))?;
        Ok(changed)
    }

    /// Those who wait and proved that they had the whole link: made with a key of the space, it
    /// says that someone in it invited them, to that role. No server can make one up.
    fn proved(
        &self,
        id: &str,
        trust: &Trust,
        there: &[RemoteMember],
    ) -> Result<Vec<(String, Role)>> {
        let (_, key) = trust.key()?;
        let mine = self.role(&trust.log)?;
        let mut out = Vec::new();
        for (account, box_key) in trust.log.waiting() {
            let Some(RemoteMember {
                role: Some(role),
                invite: Some(invite),
                proof: Some(proof),
                ..
            }) = there.iter().find(|m| m.account == account)
            else {
                continue;
            };
            if *role >= mine {
                continue;
            }
            let secret = invite_secret(key, id, invite, number(*role));
            if is_invite_proof(&secret, account, box_key, proof) {
                out.push((account.to_owned(), *role));
            }
        }
        Ok(out)
    }

    fn keep_people(&self, space: &mut Space, there: &[RemoteMember]) -> Result<()> {
        let mut known = people(space)?;
        for member in there {
            let entry = known.entry(member.account.clone()).or_default();
            // The name of someone whose account is gone stays for the history.
            if !member.name.is_empty() {
                entry.0.clone_from(&member.name);
            }
            entry.1 = member.role.map(|r| r.as_str().to_owned());
        }
        space.set_sync_value(PEOPLE, Some(&json!(known).to_string()))?;
        Ok(())
    }

    /// Someone may lack a key: a server lost it, or gave them one that is not good.
    fn give_missing_keys(
        &self,
        id: &str,
        trust: &Trust,
        there: &[RemoteMember],
        transport: &dyn Transport,
    ) -> Result<()> {
        let mut keys = Vec::new();
        for (account, member) in trust.log.members() {
            let Some(found) = there.iter().find(|m| m.account == *account) else {
                continue;
            };
            // Whoever came in just now has them all.
            if found.epochs.is_empty() && found.proof.is_some() {
                continue;
            }
            for epoch in (1..=trust.log.epoch()).filter(|e| !found.epochs.contains(e)) {
                keys.push(sealed(trust, account, &member.box_key, epoch)?);
            }
        }
        if keys.is_empty() {
            return Ok(());
        }
        match transport.append_log(id, trust.log.head().n, &[], &keys) {
            // Someone else gave it first, or changed something: next time.
            Err(TransportError::LogConflict) => Ok(()),
            Err(TransportError::Refused { code, .. }) if code == "key_exists" => Ok(()),
            done => Ok(done?),
        }
    }

    /// Asks the carrier now who is in the space and who waits.
    pub fn refresh_people(&self, space: &mut Space, transport: &dyn Transport) -> Result<()> {
        let teams = teams(transport)?;
        let id = space.manifest().id.clone();
        self.refresh(space, transport, &mut Default::default())?;
        self.keep_people(space, &teams.members(&id)?)
    }

    /// Makes an invitation for one person. `expires_in` is in seconds, a week if left out.
    pub fn invite(
        &self,
        space: &mut Space,
        transport: &dyn Transport,
        role: Role,
        expires_in: Option<u64>,
    ) -> Result<NewInvite> {
        let teams = teams(transport)?;
        if role == Role::Owner {
            return refuse(
                "bad_role",
                "invite them as something else, and make them owner once they are in",
            );
        }
        let trust = self.refresh(space, transport, &mut Default::default())?;
        self.may_change(&trust.log, None, Some(role))?;
        let id = space.manifest().id.clone();
        let (code, invite) = teams.invite(&id, role, expires_in)?;
        let (_, key) = trust.key()?;
        let secret = invite_secret(key, &id, &invite.id, number(role));
        let link = format!(
            "{}/i/{code}#{}.{}",
            teams.address(),
            BASE64.encode(trust.log.root()),
            BASE64.encode(secret)
        );
        // Whoever comes in reads what is written from now on: nothing writes by itself any more.
        let first = space.meet_others(false)?;
        Ok(NewInvite {
            link,
            invite,
            first,
        })
    }

    /// The invitations of a space nobody has used yet.
    pub fn invites(&self, space: &Space, transport: &dyn Transport) -> Result<Vec<Invite>> {
        self.manages(&self.trust(space)?.log)?;
        Ok(teams(transport)?.invites(&space.manifest().id)?)
    }

    /// Cancels an invitation.
    pub fn cancel_invite(
        &self,
        space: &Space,
        transport: &dyn Transport,
        id: &[u8; 32],
    ) -> Result<()> {
        self.manages(&self.trust(space)?.log)?;
        Ok(teams(transport)?.cancel_invite(&space.manifest().id, id)?)
    }

    /// What an invitation is for, checked as far as a guest can: the server shows the space of
    /// the link, and whoever invites is someone who could.
    pub fn look_at_invite(&self, link: &InviteLink, transport: &dyn Transport) -> Result<Invited> {
        let teams = teams(transport)?;
        let found = teams.invitation(&link.code)?;
        let log = self.guest_log(link, teams, &found.space)?;
        let inviter = log.member(&found.account).map(|m| m.role);
        if inviter < Some(Role::Admin) {
            return refuse(
                "not_allowed",
                "whoever made this invitation cannot invite people to the space",
            );
        }
        Ok(Invited {
            space: found.space,
            role: found.role,
            account: found.account,
            name: found.name,
            expires_at: found.expires_at,
        })
    }

    fn guest_log(&self, link: &InviteLink, teams: &dyn Teams, space: &str) -> Result<Log> {
        if link.server.trim_end_matches('/').to_lowercase() != teams.address() {
            return refuse(
                "other_server",
                format!("this invitation is for the server {}", link.server),
            );
        }
        let log = Log::read(space, teams.invitation_log(&link.code)?)?;
        if log.root() != link.root {
            return refuse(
                "wrong_space",
                "the server shows another space than the one of the link: do not go on, and tell \
                 whoever invited you",
            );
        }
        Ok(log)
    }

    /// Accepts an invitation. The person is in once a device of an owner or an admin lets them
    /// in, which it does by itself when it next syncs, unless the link had no proof.
    pub fn accept_invite(&self, link: &InviteLink, transport: &dyn Transport) -> Result<Invited> {
        let teams = teams(transport)?;
        let invited = self.look_at_invite(link, transport)?;
        let person = self.person();
        let proof = link
            .secret
            .map(|secret| invite_proof(&secret, &self.me(), &person.box_key()));
        for _ in 0..5 {
            let mut log = self.guest_log(link, teams, &invited.space)?;
            if log.member(&self.me()).is_some() {
                return refuse("already_member", "you are in this space already");
            }
            let entry = log.add(
                person,
                &Entry::Join {
                    sign_key: person.sign_key(),
                    box_key: person.box_key(),
                    root: link.root,
                },
            )?;
            match teams.accept(&link.code, &entry, proof.as_ref()) {
                Ok(()) => return Ok(invited),
                Err(TransportError::LogConflict) => {}
                Err(e) => return Err(e.into()),
            }
        }
        Err(TransportError::LogConflict.into())
    }

    /// Lets someone who waits in, because a person checked who they are.
    pub fn let_in(
        &self,
        space: &mut Space,
        transport: &dyn Transport,
        account: &str,
        role: Role,
    ) -> Result<()> {
        teams(transport)?;
        let plan = |log: &Log| {
            self.may_change(log, None, Some(role))?;
            if log.member(account).is_some() {
                return Ok(Vec::new());
            }
            match log.with_role(account, role) {
                Some(entry) => Ok(vec![entry]),
                None => refuse("not_waiting", "nobody with that account waits to be let in"),
            }
        };
        self.amend(space, transport, plan).map(|_| ())
    }

    /// Gives someone another role.
    pub fn set_role(
        &self,
        space: &mut Space,
        transport: &dyn Transport,
        account: &str,
        role: Role,
    ) -> Result<()> {
        let plan = |log: &Log| {
            let Some(now) = log.member(account).map(|m| m.role) else {
                return not_in();
            };
            self.may_change(log, Some(now), Some(role))?;
            last_owner_stays(log, account, Some(role))?;
            if now == role {
                return Ok(Vec::new());
            }
            Ok(log.with_role(account, role).into_iter().collect())
        };
        self.amend(space, transport, plan).map(|_| ())
    }

    /// Takes someone out and changes the key of the space. What they had stays with them; what
    /// comes after they cannot read.
    pub fn remove_person(
        &self,
        space: &mut Space,
        transport: &dyn Transport,
        account: &str,
    ) -> Result<()> {
        if account == self.me() {
            return self.leave(space, transport);
        }
        let plan = |log: &Log| {
            let Some(now) = log.member(account).map(|m| m.role) else {
                return not_in();
            };
            self.may_change(log, Some(now), None)?;
            let account = account.to_owned();
            Ok(vec![Entry::Remove { account }])
        };
        self.amend(space, transport, plan).map(|_| ())
    }

    /// Leaves a space. What is on this device stays. Someone else's device changes the key.
    pub fn leave(&self, space: &mut Space, transport: &dyn Transport) -> Result<()> {
        let plan = |log: &Log| {
            let account = self.me();
            last_owner_stays(log, &account, None)?;
            Ok(vec![Entry::Remove { account }])
        };
        self.amend(space, transport, plan).map(|_| ())
    }

    /// Makes someone in the space its owner, and the person of this device an admin, in one step.
    pub fn pass_ownership(
        &self,
        space: &mut Space,
        transport: &dyn Transport,
        account: &str,
    ) -> Result<()> {
        let me = self.me();
        let plan = |log: &Log| {
            if self.role(log)? != Role::Owner {
                return refuse("owners_only", "only an owner can pass the space on");
            }
            if account == me {
                return refuse("already_owner", "you own this space already");
            }
            if log.member(account).is_none() {
                return not_in();
            }
            let both = [(account, Role::Owner), (me.as_str(), Role::Admin)];
            Ok(both
                .iter()
                .filter_map(|(who, role)| log.with_role(who, *role))
                .collect())
        };
        self.amend(space, transport, plan).map(|_| ())
    }

    /// Makes a link that shows one note as it is now to whoever has it, with no account. The
    /// server keeps the text encrypted; its key is only in the link. `expires_in` is in seconds.
    pub fn share_note(
        &self,
        space: &Space,
        transport: &dyn Transport,
        note: &NodeId,
        expires_in: Option<i64>,
    ) -> Result<NewLink> {
        let teams = teams(transport)?;
        let node = space
            .get_node(note)?
            .ok_or(knode_format::Error::NotFound(*note))?;
        if node.body.chars().count() > LINK_TEXT {
            return refuse("too_large", "the note is too long for a link");
        }
        let content = json!({ "v": 1, "nodes": [{ "title": node.title, "body": node.body }] });
        let (key, ct) = seal_link(content.to_string().as_bytes());
        let id = teams.share(&ct, expires_in.map(|s| now_seconds() + s))?;
        let link = format!("{}/s/{id}#{}", teams.address(), BASE64.encode(key));
        Ok(NewLink { id, link })
    }
}

/// The name of an invitation, as text.
pub fn invite_name(id: &[u8; 32]) -> String {
    BASE64.encode(id)
}

/// Reads the name of an invitation.
pub fn read_invite_name(text: &str) -> Option<[u8; 32]> {
    BASE64.decode(text).ok()?.try_into().ok()
}

impl InviteLink {
    /// The name of the invitation.
    pub fn id(&self) -> [u8; 32] {
        invite_id(&self.code)
    }
}

fn not_in<T>() -> Result<T> {
    refuse("not_member", "nobody with that account is in the space")
}

fn last_owner_stays(log: &Log, account: &str, role: Option<Role>) -> Result<()> {
    let owner = |m: &crate::log::Member| m.role == Role::Owner;
    let others = log
        .members()
        .iter()
        .any(|(who, m)| who != account && owner(m));
    let is_owner = log.member(account).is_some_and(owner);
    if is_owner && !others && role != Some(Role::Owner) {
        return refuse(
            "last_owner",
            "a space always has an owner: make someone else its owner first",
        );
    }
    Ok(())
}
