//! Spaces shared by several people: invitations, who may do what, and read-only links.
//!
//! Who is in a space is in its [`Log`], and every change is an entry signed by whoever may make
//! it. The carrier hands invitations out and says what each person is called; nothing it says
//! lets anyone in. Each invitation has a random secret that is only in its link and in the record
//! its maker keeps, with the role and the end. Whoever accepts it proves in the log that they had
//! the secret, and a device of its maker lets them in by itself, once, if the record is still
//! good. In every other case a person has to say yes.

use std::collections::BTreeMap;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as BASE64;
use knode_format::{ChangeId, NodeId, Space};
use serde_json::json;

use crate::engine::{Engine, Report, Result, SyncError, Trust, now_seconds, sealed};
use crate::keys::{
    InviteRecord, account_code, invite_code, invite_id, invite_proof, is_invite_proof, plain_text,
    seal_link,
};
use crate::log::{Entry, Log};
use crate::transport::{Invite, RemoteMember, Role, SpaceState, Teams, Transport, TransportError};

/// What the carrier said last of the people of the space, to show it with no connection.
const PEOPLE: &str = "people";
/// The invitations this device made or cancelled: see [`Noted`].
const INVITES: &str = "invites";
/// How long an invitation is good for unless someone says otherwise, in seconds.
const WEEK: i64 = 7 * 24 * 60 * 60;
/// How long a cancelled one is remembered: longer than any lasts.
const REMEMBERED: i64 = 60 * 24 * 60 * 60;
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
    /// The part of the account to compare with what they see on their own device.
    pub code: String,
    /// What they were called when this device first saw them, when that was something else. The
    /// carrier says the names, so it could give someone the name of another.
    pub known_as: Option<String>,
    /// The name they chose, as the carrier says it. Empty when it is not known.
    pub name: String,
    /// What they may do or, while they wait, what their invitation says, if it is known.
    pub role: Option<Role>,
    /// Whether they are in.
    pub standing: Standing,
    /// Whether it is the person of this device.
    pub you: bool,
}

/// What this device knows of an invitation without asking the carrier.
#[derive(serde::Serialize, serde::Deserialize)]
struct Noted {
    /// Its record, sealed: the secret of the link is in it.
    record: Option<String>,
    cancelled: bool,
    /// When this can be forgotten.
    until: i64,
}

/// What the carrier said of someone.
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Known {
    name: String,
    /// What they were called when this device first saw them.
    first: String,
    /// The role of the invitation they used, while they wait.
    role: Option<String>,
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
    secret: [u8; 32],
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
            let (root, secret) = hidden.split_once('.')?;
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
                secret: bytes(secret)?,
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
fn people(space: &Space) -> Result<BTreeMap<String, Known>> {
    let kept = space.sync_value(PEOPLE)?;
    Ok(kept
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default())
}

fn noted(space: &Space) -> Result<BTreeMap<String, Noted>> {
    let kept = space.sync_value(INVITES)?;
    Ok(kept
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default())
}

/// Notes something about an invitation, and forgets those of long ago.
fn note(space: &mut Space, id: &[u8; 32], change: impl FnOnce(&mut Noted)) -> Result<()> {
    let mut all = noted(space)?;
    let now = now_seconds();
    all.retain(|_, one| one.until > now);
    change(all.entry(invite_name(id)).or_insert(Noted {
        record: None,
        cancelled: false,
        until: now + REMEMBERED,
    }));
    space.set_sync_value(INVITES, Some(&json!(all).to_string()))?;
    Ok(())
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
        let name = |account: &str| {
            let known = known.get(account);
            known.map(|p| p.name.clone()).unwrap_or_default()
        };
        let before = |account: &str| {
            let known = known.get(account)?;
            (known.first != known.name).then(|| known.first.clone())
        };
        let mut out: Vec<Person> = log
            .members()
            .iter()
            .map(|(account, member)| Person {
                account: account.clone(),
                name: name(account),
                code: account_code(account),
                known_as: before(account),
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
                code: account_code(account),
                known_as: before(account),
                role: known
                    .get(account)
                    .and_then(|p| p.role.as_deref())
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
                let name = known
                    .get(&account)
                    .map(|p| p.name.clone())
                    .unwrap_or_default();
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
            let records = self.records(space, trust, &there)?;
            let let_in = !self.proved(&trust.log, &records).is_empty();
            if let_in || (trust.log.needs_epoch() && settled) {
                // Looked at again with every log it is about: the invitation may be used by then.
                let plan = |log: &Log| Ok(self.proved(log, &records));
                changed = Some(self.amend(space, transport, false, plan)?);
            }
            self.give_missing_keys(&id, changed.as_ref().unwrap_or(trust), &there, transport)?;
        }
        let head = changed.as_ref().unwrap_or(trust).log.head().n;
        space.set_sync_value(TENDED, Some(&json!([head, now]).to_string()))?;
        Ok(changed)
    }

    /// The records of this person's invitations that someone waits with. One this device cancelled
    /// is left out, and one it made is as it was made, whatever the carrier says.
    fn records(
        &self,
        space: &Space,
        trust: &Trust,
        there: &[RemoteMember],
    ) -> Result<BTreeMap<[u8; 32], InviteRecord>> {
        let id = &space.manifest().id;
        let noted = noted(space)?;
        let mut out = BTreeMap::new();
        for (account, _) in trust.log.waiting() {
            let Some(join) = trust.log.joins().iter().rfind(|j| j.account == account) else {
                continue;
            };
            let ours = noted.get(&invite_name(&join.invite));
            if ours.is_some_and(|one| one.cancelled) {
                continue;
            }
            let ours = ours.and_then(|one| BASE64.decode(one.record.as_ref()?).ok());
            let theirs = there.iter().find(|m| m.account == account);
            let sealed = ours.or_else(|| theirs?.record.clone());
            // One of another person does not open.
            if let Some(record) =
                sealed.and_then(|s| self.person().open_invite(id, &join.invite, &s).ok())
            {
                out.insert(join.invite, record);
            }
        }
        Ok(out)
    }

    /// Lets in those who wait and proved that they had the link of a live invitation of this
    /// person. One is live between its two moments, while its maker could make it without a break,
    /// and for the first and only one who ever proved it: whoever was taken out does not come back
    /// with it, and when two people have the link a person decides.
    fn proved(&self, log: &Log, records: &BTreeMap<[u8; 32], InviteRecord>) -> Vec<Entry> {
        let (me, now) = (self.me(), now_seconds());
        let let_in = |account: &str| {
            let join = log.joins().iter().rfind(|j| j.account == account)?;
            let record = records.get(&join.invite)?;
            let role = Role::parse(&record.role).filter(|role| *role < Role::Owner)?;
            let needed = match role {
                Role::Admin => Role::Owner,
                _ => Role::Admin,
            };
            let proves = |j: &&crate::log::Join| {
                j.invite == join.invite
                    && is_invite_proof(&record.secret, &j.account, &j.box_key, &j.proof)
            };
            let live = (record.made_at..record.expires_at).contains(&now)
                && log.held(&me, needed, record.position)
                && proves(&join)
                && log.joins().iter().filter(proves).count() == 1;
            live.then(|| log.with_role(account, role))?
        };
        log.waiting().filter_map(|(who, _)| let_in(who)).collect()
    }

    fn keep_people(&self, space: &mut Space, there: &[RemoteMember]) -> Result<()> {
        let mut known = people(space)?;
        for member in there {
            let entry = known.entry(member.account.clone()).or_default();
            // The name of someone whose account is gone stays for the history.
            if !member.name.is_empty() {
                entry.name.clone_from(&member.name);
                if entry.first.is_empty() {
                    entry.first.clone_from(&member.name);
                }
            }
            entry.role = member.role.map(|r| r.as_str().to_owned());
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
            if found.epochs.is_empty() && found.role.is_some() {
                continue;
            }
            for epoch in (1..=trust.log.epoch()).filter(|e| !found.epochs.contains(e)) {
                keys.extend(sealed(trust, account, &member.box_key, epoch)?);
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
        expires_in: Option<i64>,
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
        let code = invite_code();
        let invite = invite_id(&code);
        let (now, lasts) = (now_seconds(), expires_in.unwrap_or(WEEK));
        let ends = now.saturating_add(lasts);
        let record = InviteRecord::new(role.as_str(), now, ends, trust.log.head().n);
        let sealed = self.person().seal_invite(&id, &invite, &record);
        note(space, &invite, |one| {
            one.record = Some(BASE64.encode(&sealed));
        })?;
        teams.invite(&id, &invite, role, lasts, &sealed)?;
        let link = format!(
            "{}/i/{code}#{}.{}",
            teams.address(),
            BASE64.encode(trust.log.root()),
            BASE64.encode(record.secret)
        );
        let invite = Invite {
            id: invite,
            role,
            created_by: self.me(),
            expires_at: ends,
        };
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

    /// Cancels an invitation. This device never lets anyone in with it from now on, whatever the
    /// carrier says.
    pub fn cancel_invite(
        &self,
        space: &mut Space,
        transport: &dyn Transport,
        id: &[u8; 32],
    ) -> Result<()> {
        self.manages(&self.trust(space)?.log)?;
        let teams = teams(transport)?;
        let ours = noted(space)?.contains_key(&invite_name(id));
        note(space, id, |one| one.cancelled = true)?;
        match teams.cancel_invite(&space.manifest().id, id) {
            // Used, over or never there: what counts for one of ours is the note.
            Err(TransportError::NotFound) if ours => Ok(()),
            done => Ok(done?),
        }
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

    /// Accepts an invitation. The person is in once a device of whoever invited them lets them in,
    /// which it does by itself when it next syncs, or another owner or admin does.
    pub fn accept_invite(&self, link: &InviteLink, transport: &dyn Transport) -> Result<Invited> {
        let teams = teams(transport)?;
        let invited = self.look_at_invite(link, transport)?;
        let person = self.person();
        let proof = invite_proof(&link.secret, &self.me(), &person.box_key());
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
                    invite: link.id(),
                    proof,
                },
            )?;
            match teams.accept(&link.code, &entry) {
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
        if role == Role::Owner {
            return refuse(
                "bad_role",
                "let them in as something else, and make them owner once they are in",
            );
        }
        let plan = |log: &Log| {
            self.may_change(log, None, Some(role))?;
            if log.member(account).is_some() {
                return Ok(Vec::new());
            }
            match log.with_role(account, role) {
                Some(entry) => Ok(vec![entry]),
                None => not_waiting(),
            }
        };
        self.amend(space, transport, false, plan).map(|_| ())
    }

    /// Says no to someone who waits. They get nothing, are told, and may come back with another
    /// invitation.
    pub fn refuse(
        &self,
        space: &mut Space,
        transport: &dyn Transport,
        account: &str,
    ) -> Result<()> {
        teams(transport)?;
        let plan = |log: &Log| {
            self.manages(log)?;
            if !log.waiting().any(|(who, _)| who == account) {
                return not_waiting();
            }
            let account = account.to_owned();
            let last = Vec::new();
            Ok(vec![Entry::Remove { account, last }])
        };
        self.amend(space, transport, false, plan).map(|_| ())
    }

    /// Deletes a space from the server, for everyone and for good, as its owner. `name` is its
    /// name, which the person wrote to say that they mean it. Every copy stays where it is, also
    /// this one, which the caller stops syncing.
    ///
    /// First it brings what this device lacks: the server may have the only copy of a file.
    /// Unless `anyway`, nothing is deleted while something could not come.
    pub fn delete_space(
        &mut self,
        space: &mut Space,
        transport: &dyn Transport,
        name: &str,
        anyway: bool,
    ) -> Result<()> {
        let teams = teams(transport)?;
        let trust = self.refresh(space, transport, &mut Report::default())?;
        if self.role(&trust.log)? != Role::Owner {
            return refuse("owners_only", "only an owner can delete the space");
        }
        let manifest = space.manifest().clone();
        if ![manifest.name.trim(), &plain_text(&manifest.name)].contains(&name.trim()) {
            return refuse(
                "wrong_name",
                "that is not the name of the space: nothing was deleted",
            );
        }
        match self.bring_all(space, transport) {
            Err(e) if !anyway => return Err(e),
            Ok(left) if !anyway && !left.is_nothing() => {
                let others = match trust.log.members().len() > 1 {
                    true => {
                        ". Files the others never downloaded would be lost for them too, wherever \
                         they are"
                    }
                    false => "",
                };
                return refuse(
                    "files_missing",
                    format!(
                        "{left} of this space could not be brought to this device and would be \
                         lost: nothing was deleted. Sync it on the device that has them first, or \
                         delete it anyway{others}"
                    ),
                );
            }
            _ => {}
        }
        Ok(teams.delete_space(&manifest.id)?)
    }

    /// Deletes the account of the person from the server, with the spaces only they are in, after
    /// leaving those of others. Not while they own one with other people. What is on their devices
    /// stays. One that was cut short can be asked for again until it ends.
    ///
    /// `here` are the spaces that sync on this device. First it brings what they lack: the server
    /// may have the only copy of a file. Unless `anyway`, nothing is deleted while something could
    /// not come, or while the server has a space of the person that is not here.
    pub fn delete_account(
        &mut self,
        transport: &dyn Transport,
        here: &mut [&mut Space],
        anyway: bool,
    ) -> Result<()> {
        let teams = teams(transport)?;
        let there = match transport.spaces() {
            // The answer to an earlier try did not arrive.
            Err(TransportError::UnknownAccount) => return Ok(()),
            there => there?,
        };
        let (mut owned, mut others, mut all) = (Vec::new(), Vec::new(), Vec::new());
        for remote in there.into_iter().filter(|s| !s.waiting) {
            // One that cannot be believed cannot be left either: the server says if it matters.
            let Ok(log) = Log::read(&remote.id, transport.log(&remote.id, 0)?) else {
                all.push(remote);
                continue;
            };
            let role = log.member(&self.me()).map(|m| m.role);
            match role {
                Some(Role::Owner) if log.members().len() > 1 => {
                    owned.push(self.name_of(&remote, transport))
                }
                Some(_) if log.members().len() > 1 => others.push(remote.id.clone()),
                _ => {}
            }
            if role.is_some() {
                all.push(remote);
            }
        }
        if !owned.is_empty() {
            return refuse(
                "owns_shared",
                format!(
                    "you own spaces with other people: {}. Make someone else the owner, take the \
                     others out or delete the space, and then your account",
                    owned.join(", ")
                ),
            );
        }
        let (mut away, mut lacking) = (Vec::new(), Vec::new());
        for remote in &all {
            let Some(space) = here.iter_mut().find(|s| s.manifest().id == remote.id) else {
                away.push(self.name_of(remote, transport));
                continue;
            };
            // This also sends what the others in it do not have yet.
            match self.bring_all(space, transport) {
                Err(e) if !anyway => return Err(e),
                Ok(left) if !left.is_nothing() => {
                    lacking.push(format!("{left} of {}", plain_text(&space.manifest().name)));
                }
                _ => {}
            }
        }
        if !anyway && !away.is_empty() {
            return refuse(
                "spaces_missing",
                format!(
                    "{} of your spaces on the server {} not on this device and would be lost: {}. \
                     Nothing was deleted. Bring them here first, or delete the account anyway",
                    away.len(),
                    if away.len() == 1 { "is" } else { "are" },
                    away.join(", ")
                ),
            );
        }
        if !anyway && !lacking.is_empty() {
            return refuse(
                "files_missing",
                format!(
                    "{} could not be brought to this device and would be lost: nothing was \
                     deleted. Sync on the device that has them first, or delete the account anyway",
                    lacking.join(", ")
                ),
            );
        }
        for id in others {
            self.leave_unseen(&id, transport)?;
        }
        match teams.delete_account() {
            Err(TransportError::UnknownAccount) => Ok(()),
            done => Ok(done?),
        }
    }

    /// What to call a space of the carrier.
    fn name_of(&self, remote: &crate::RemoteSpace, transport: &dyn Transport) -> String {
        match self.look(remote, transport) {
            Ok(space) => plain_text(&space.name),
            Err(_) => remote.id.clone(),
        }
    }

    /// Leaves a space that may have no copy on this device.
    fn leave_unseen(&self, id: &str, transport: &dyn Transport) -> Result<()> {
        for _ in 0..5 {
            let mut log = Log::read(id, transport.log(id, 0)?)?;
            let after = log.head().n;
            let account = self.me();
            let last = Vec::new();
            let out = Entry::Remove { account, last };
            let out = self.with_last(id, None, transport, &log, &out)?;
            let entry = log.add(self.person(), &out)?;
            match transport.append_log(id, after, &[entry], &[]) {
                Ok(()) => return Ok(()),
                Err(TransportError::LogConflict) => {}
                Err(TransportError::Refused { code, .. }) if code == "updates_missing" => {}
                Err(e) => return Err(e.into()),
            }
        }
        Err(TransportError::LogConflict.into())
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
            // First a reader: that entry says how far each of their devices got, so nobody takes
            // later what they say they erased for good before.
            let first = (now >= Role::Admin && role == Role::Editor).then_some(Role::Reader);
            let steps = first.into_iter().chain([role]);
            Ok(steps.filter_map(|r| log.with_role(account, r)).collect())
        };
        self.amend(space, transport, false, plan).map(|_| ())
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
            let last = Vec::new();
            Ok(vec![Entry::Remove { account, last }])
        };
        self.amend(space, transport, false, plan).map(|_| ())
    }

    /// Leaves a space. What is on this device stays. Someone else's device changes the key.
    pub fn leave(&self, space: &mut Space, transport: &dyn Transport) -> Result<()> {
        let plan = |log: &Log| {
            let account = self.me();
            last_owner_stays(log, &account, None)?;
            let last = Vec::new();
            Ok(vec![Entry::Remove { account, last }])
        };
        self.amend(space, transport, false, plan).map(|_| ())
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
        self.amend(space, transport, false, plan).map(|_| ())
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

fn not_waiting<T>() -> Result<T> {
    refuse("not_waiting", "nobody with that account waits to be let in")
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
