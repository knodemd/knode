//! The log of a space: a chain of small signed entries that says who is in it, what each one may
//! do and which keys are valid. It is the only thing the engine believes about that. A carrier
//! can keep entries back, but cannot add, change or drop one unnoticed.
//!
//! ```text
//! "knode-log-v1" | lp(space id) | n u64 | previous 32 | lp(actor) | kind u8 | body | signature 64
//!
//! 1 create   signing key 32 | box key 32 | commit of the key of epoch 1, 32
//! 2 join     signing key 32 | box key 32 | hash of entry 1, 32 | invitation 32 | proof 32
//! 3 member   lp(account) | role u8 | signing key 32 | box key 32 | last
//! 4 remove   lp(account) | last
//! 5 epoch    epoch u32 | commit 32
//!
//! last       count u16 | count times: lp(device) | seq u64
//! ```
//!
//! `last` comes with an entry that ends what someone could write: the number of the last update of
//! each of their devices, in the order of the ids. Without it, whoever left could go on writing as
//! if it had been before, with a carrier that helps.
//!
//! `lp` is a big-endian u32 length and the bytes; numbers are big-endian. `previous` is the
//! SHA-256 of the whole entry before, zeros for the first. The role is 1 reader, 2 editor,
//! 3 admin, 4 owner. The signature is the actor's, over everything before it.
//!
//! The server (knodemd/cloud) has code of its own for the same rules, the crate `space-log`, so
//! that a mistake in one is not in both. What keeps them the same is one file,
//! `vectors/space-log-v1.json` there and `tests/space-log-v1.json` here, that the tests of both
//! check whole: bytes, bad entries, and every role trying everything with every other. It is
//! made there. A change to a rule changes that file, and is not done until both have it.

use std::collections::BTreeMap;

use sha2::{Digest, Sha256};

use crate::keys::{Person, SpaceKey, account_id, is_box_key, put, verify};
use crate::transport::Role;

const LABEL: &[u8] = b"knode-log-v1";
/// More than any entry takes.
const MAX_ENTRY: usize = 40_000;
/// The most devices an entry names.
pub(crate) const MAX_DEVICES: usize = 1000;

/// Why the log of a space cannot be believed. The space stops syncing until a person looks.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LogError {
    /// An entry is broken, does not follow the one before or is not signed by its actor.
    #[error("entry {0} of the log of the space is not genuine")]
    Broken(u64),
    /// An entry follows one that is not the one before it here: another branch, or one that has not
    /// arrived.
    #[error("entry {0} of the log of the space does not follow the one before it")]
    Apart(u64),
    /// An entry of a kind this version does not know.
    #[error("entry {0} of the log of the space was made by a newer Knode; update Knode to go on")]
    Newer(u64),
    /// An entry does something its actor may not.
    #[error("entry {0} of the log of the space breaks a rule: {1}")]
    Rule(u64, &'static str),
    /// The space was not made by this person, and nothing here vouches for who made it.
    #[error("nothing shows who made this space: join it with an invitation")]
    Root,
    /// The log is not the one this device saw before.
    #[error("the log of the space is not the one this device knows: it was changed or replaced")]
    Changed,
    /// The person is not in the space.
    #[error("you are not in this space any more")]
    NotIn,
    /// The person accepted an invitation, and that gives nothing yet.
    #[error("nobody has let you into this space yet: an owner or an admin has to")]
    Waiting,
    /// A key is not the one the log commits to.
    #[error("a key of the space is missing or is not the one its log names")]
    Key,
}

type Result<T> = std::result::Result<T, LogError>;

/// What an entry does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    /// Makes the space, with its actor as owner.
    Create {
        /// The actor's signing key.
        sign_key: [u8; 32],
        /// The key the space key is sealed to for them.
        box_key: [u8; 32],
        /// [`commit`] of the key of epoch 1.
        commit: [u8; 32],
    },
    /// Its actor accepts an invitation. It gives them nothing until someone lets them in.
    Join {
        /// The actor's signing key.
        sign_key: [u8; 32],
        /// Their box key.
        box_key: [u8; 32],
        /// The hash of entry 1, which came with the invitation.
        root: [u8; 32],
        /// Which invitation: [`invite_id`](crate::keys::invite_id) of its code.
        invite: [u8; 32],
        /// That they had all of its link: [`invite_proof`](crate::keys::invite_proof).
        proof: [u8; 32],
    },
    /// Lets someone in, or changes what they may do.
    Member {
        /// Who.
        account: String,
        /// What they may do.
        role: Role,
        /// Their signing key.
        sign_key: [u8; 32],
        /// Their box key.
        box_key: [u8; 32],
        /// See [`Entry::Remove`]: only when someone who could write becomes a reader.
        last: Vec<(String, u64)>,
    },
    /// Takes someone out, or its actor leaves.
    Remove {
        /// Who.
        account: String,
        /// The number of the last update of each of their devices, by the id carriers know it by.
        /// The engine fills it in.
        last: Vec<(String, u64)>,
    },
    /// Changes the key of the space.
    Epoch {
        /// The one before, plus one.
        epoch: u32,
        /// [`commit`] of its key.
        commit: [u8; 32],
    },
}

/// Names a space key without telling it.
pub fn commit(space: &str, epoch: u32, key: &SpaceKey) -> [u8; 32] {
    let mut out = b"knode-key-commit-v1".to_vec();
    put(&mut out, space.as_bytes());
    out.extend_from_slice(&epoch.to_be_bytes());
    out.extend_from_slice(key.bytes());
    Sha256::digest(&out).into()
}

/// A place in a log: how many entries there were, and the hash of the last one. An author puts
/// theirs in what they write, so whoever reads it learns of entries a carrier keeps back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    /// The number of the entry.
    pub n: u64,
    /// The SHA-256 of the whole entry.
    pub hash: [u8; 32],
}

impl Position {
    /// Puts the position before some bytes.
    pub fn before(&self, bytes: &[u8]) -> Vec<u8> {
        let mut out = self.n.to_be_bytes().to_vec();
        out.extend_from_slice(&self.hash);
        out.extend_from_slice(bytes);
        out
    }

    /// Takes the position from the start of some bytes.
    pub fn split(bytes: &[u8]) -> Option<(Position, &[u8])> {
        let (n, rest) = bytes.split_first_chunk::<8>()?;
        let (hash, rest) = rest.split_first_chunk::<32>()?;
        let n = u64::from_be_bytes(*n);
        Some((Position { n, hash: *hash }, rest))
    }
}

/// Someone in the space.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    /// What they may do.
    pub role: Role,
    /// Their signing key.
    pub sign_key: [u8; 32],
    /// The key a space key is sealed to for them.
    pub box_key: [u8; 32],
}

/// Someone who accepted an invitation, now or before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Join {
    pub(crate) account: String,
    pub(crate) box_key: [u8; 32],
    pub(crate) invite: [u8; 32],
    pub(crate) proof: [u8; 32],
}

/// A log that was checked from its first entry.
#[derive(Debug, Clone)]
pub struct Log {
    space: String,
    entries: Vec<Vec<u8>>,
    hashes: Vec<[u8; 32]>,
    members: BTreeMap<String, Member>,
    /// Who accepted an invitation and waits.
    joined: BTreeMap<String, ([u8; 32], [u8; 32])>,
    /// Signing keys of everyone who was ever in it.
    signers: BTreeMap<String, [u8; 32]>,
    /// Every change of a role, by entry.
    roles: Vec<(u64, String, Option<Role>)>,
    /// Every time someone could write no more, by entry, with how far their devices got.
    ended: Vec<(u64, String, BTreeMap<String, u64>)>,
    /// Everyone who ever accepted an invitation, in order.
    joins: Vec<Join>,
    /// The commits, by epoch, with the entry each one is in and who made it.
    epochs: Vec<(u64, [u8; 32], String)>,
    /// Someone left and the key has not changed since.
    needs_epoch: bool,
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(head)
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    fn text(&mut self) -> Option<String> {
        let len = u32::from_be_bytes(self.array()?) as usize;
        String::from_utf8(self.take(len)?.to_vec()).ok()
    }

    fn account(&mut self) -> Option<String> {
        let ok = |b: u8| b.is_ascii_lowercase() || (b'2'..=b'7').contains(&b);
        self.text()
            .filter(|text| text.len() == 26 && text.bytes().all(ok))
    }

    /// Devices in order, each once, with a number they did reach.
    fn last(&mut self) -> Option<Vec<(String, u64)>> {
        let count = u16::from_be_bytes(self.array()?) as usize;
        let mut out: Vec<(String, u64)> = Vec::new();
        for _ in 0..count {
            let device = self.text().filter(|text| is_device(text))?;
            let seq = u64::from_be_bytes(self.array()?);
            if seq == 0 || out.last().is_some_and(|(before, _)| *before >= device) {
                return None;
            }
            out.push((device, seq));
        }
        (count <= MAX_DEVICES).then_some(out)
    }

    /// A key a space key may be sealed to.
    fn box_key(&mut self) -> Option<[u8; 32]> {
        self.array().filter(is_box_key)
    }
}

/// A ULID as carriers write it.
pub(crate) fn is_device(text: &str) -> bool {
    let letter = |b: u8| b.is_ascii_digit() || (b.is_ascii_uppercase() && !b"ILOU".contains(&b));
    text.len() == 26 && text.as_bytes()[0] <= b'7' && text.bytes().all(letter)
}

fn put_last(out: &mut Vec<u8>, last: &[(String, u64)]) {
    out.extend_from_slice(&(last.len() as u16).to_be_bytes());
    for (device, seq) in last {
        put(out, device.as_bytes());
        out.extend_from_slice(&seq.to_be_bytes());
    }
}

fn role_number(role: Role) -> u8 {
    match role {
        Role::Reader => 1,
        Role::Editor => 2,
        Role::Admin => 3,
        Role::Owner => 4,
    }
}

fn role_of(number: u8) -> Option<Role> {
    [Role::Reader, Role::Editor, Role::Admin, Role::Owner]
        .into_iter()
        .find(|r| role_number(*r) == number)
}

/// The number, the hash of the one before, the actor and what it does.
type Parsed = (u64, [u8; 32], String, Entry);

/// The last kind of entry there is: a later one is of a newer version.
const LAST_KIND: u8 = 5;

/// What every entry begins with, of any version.
pub(crate) struct Head {
    n: u64,
    /// The hash of the one before.
    pub(crate) previous: [u8; 32],
    pub(crate) actor: String,
    kind: u8,
}

impl Head {
    fn take(space: &str, r: &mut Reader<'_>) -> Option<Head> {
        if r.take(LABEL.len())? != LABEL || r.text()? != space {
            return None;
        }
        Some(Head {
            n: u64::from_be_bytes(r.array()?),
            previous: r.array()?,
            actor: r.account()?,
            kind: r.array::<1>()?[0],
        })
    }

    pub(crate) fn of(space: &str, entry: &[u8]) -> Option<Head> {
        Head::take(space, &mut Reader(entry))
    }

    pub(crate) fn is_newer(&self) -> bool {
        self.kind > LAST_KIND
    }
}

/// The hash the next entry says it follows.
pub(crate) fn hash_of(entry: &[u8]) -> [u8; 32] {
    Sha256::digest(entry).into()
}

fn parse(space: &str, message: &[u8]) -> Option<Parsed> {
    let mut r = Reader(message);
    let Head {
        n,
        previous,
        actor,
        kind,
    } = Head::take(space, &mut r)?;
    let entry = match kind {
        1 => Entry::Create {
            sign_key: r.array()?,
            box_key: r.box_key()?,
            commit: r.array()?,
        },
        2 => Entry::Join {
            sign_key: r.array()?,
            box_key: r.box_key()?,
            root: r.array()?,
            invite: r.array()?,
            proof: r.array()?,
        },
        3 => Entry::Member {
            account: r.account()?,
            role: role_of(r.array::<1>()?[0])?,
            sign_key: r.array()?,
            box_key: r.box_key()?,
            last: r.last()?,
        },
        4 => Entry::Remove {
            account: r.account()?,
            last: r.last()?,
        },
        5 => Entry::Epoch {
            epoch: u32::from_be_bytes(r.array()?),
            commit: r.array()?,
        },
        _ => return None,
    };
    r.0.is_empty().then_some((n, previous, actor, entry))
}

fn write(space: &str, at: Position, person: &Person, entry: &Entry) -> Vec<u8> {
    let mut out = LABEL.to_vec();
    put(&mut out, space.as_bytes());
    out.extend_from_slice(&(at.n + 1).to_be_bytes());
    out.extend_from_slice(&at.hash);
    put(&mut out, person.account_id().as_bytes());
    let mut fixed = |kind: u8, parts: &[&[u8; 32]]| {
        out.push(kind);
        for part in parts {
            out.extend_from_slice(*part);
        }
    };
    match entry {
        Entry::Create {
            sign_key,
            box_key,
            commit,
        } => fixed(1, &[sign_key, box_key, commit]),
        Entry::Join {
            sign_key,
            box_key,
            root,
            invite,
            proof,
        } => fixed(2, &[sign_key, box_key, root, invite, proof]),
        Entry::Member {
            account,
            role,
            sign_key,
            box_key,
            last,
        } => {
            out.push(3);
            put(&mut out, account.as_bytes());
            out.push(role_number(*role));
            out.extend_from_slice(sign_key);
            out.extend_from_slice(box_key);
            put_last(&mut out, last);
        }
        Entry::Remove { account, last } => {
            out.push(4);
            put(&mut out, account.as_bytes());
            put_last(&mut out, last);
        }
        Entry::Epoch { epoch, commit } => {
            out.push(5);
            out.extend_from_slice(&epoch.to_be_bytes());
            out.extend_from_slice(commit);
        }
    }
    let signature = person.sign_entry(&out);
    out.extend_from_slice(&signature);
    out
}

/// Whether a change of role ends what someone could write.
pub(crate) fn ends_writing(before: Option<Role>, then: Option<Role>) -> bool {
    before >= Some(Role::Editor) && then < Some(Role::Editor)
}

impl Log {
    /// The first entry of a new space.
    pub fn create(space: &str, person: &Person, key: &SpaceKey) -> Vec<u8> {
        let entry = Entry::Create {
            sign_key: person.sign_key(),
            box_key: person.box_key(),
            commit: commit(space, 1, key),
        };
        let start = Position {
            n: 0,
            hash: [0; 32],
        };
        write(space, start, person, &entry)
    }

    /// Checks a whole log.
    pub fn read<B: AsRef<[u8]>>(space: &str, entries: impl IntoIterator<Item = B>) -> Result<Log> {
        let mut log = Log::empty(space);
        for entry in entries {
            log.push(entry.as_ref())?;
        }
        if log.entries.is_empty() {
            return Err(LogError::Broken(1));
        }
        Ok(log)
    }

    /// As [`read`](Self::read), up to the first entry that does not follow the one before it.
    /// Returns whether there is one.
    pub(crate) fn read_together(space: &str, entries: &[Vec<u8>]) -> Result<(Log, bool)> {
        let mut log = Log::read(space, entries.first())?;
        for entry in &entries[1..] {
            match log.push(entry) {
                Err(LogError::Apart(_)) => return Ok((log, true)),
                done => done?,
            }
        }
        Ok((log, false))
    }

    fn empty(space: &str) -> Log {
        Log {
            space: space.to_owned(),
            entries: Vec::new(),
            hashes: Vec::new(),
            members: BTreeMap::new(),
            joined: BTreeMap::new(),
            signers: BTreeMap::new(),
            roles: Vec::new(),
            ended: Vec::new(),
            joins: Vec::new(),
            epochs: Vec::new(),
            needs_epoch: false,
        }
    }

    /// Checks a whole log that went through `known` when this program last checked it. The hash
    /// there stands for every entry before, so their signatures are not checked again.
    pub(crate) fn read_again(space: &str, entries: &[Vec<u8>], known: &Position) -> Result<Log> {
        let count = usize::try_from(known.n).unwrap_or(usize::MAX);
        let mut log = Log::empty(space);
        for entry in entries.iter().take(count) {
            if log.push_unsigned(entry).is_err() {
                return Log::read(space, entries);
            }
        }
        if log.head() != *known || count == 0 {
            return Log::read(space, entries);
        }
        for entry in &entries[count..] {
            log.push(entry)?;
        }
        Ok(log)
    }

    /// Checks that this person has a reason to believe who made the space: they did, or they
    /// joined it with the hash of its first entry from an invitation.
    pub fn trusted_by(&self, person: &Person) -> Result<()> {
        let me = person.account_id();
        let vouched = self.entries.iter().any(|entry| {
            let message = &entry[..entry.len() - 64];
            matches!(
                parse(&self.space, message),
                Some((_, _, actor, Entry::Create { .. } | Entry::Join { .. })) if actor == me
            )
        });
        if !vouched {
            return Err(LogError::Root);
        }
        match self.member(&me) {
            Some(_) => Ok(()),
            None if self.joined.contains_key(&me) => Err(LogError::Waiting),
            None => Err(LogError::NotIn),
        }
    }

    /// Checks the next entry and adds it. One that is not right changes nothing.
    pub fn push(&mut self, bytes: &[u8]) -> Result<()> {
        self.take(bytes, true)
    }

    fn push_unsigned(&mut self, bytes: &[u8]) -> Result<()> {
        self.take(bytes, false)
    }

    fn take(&mut self, bytes: &[u8], signed: bool) -> Result<()> {
        let n = self.entries.len() as u64 + 1;
        let broken = LogError::Broken(n);
        if bytes.len() > MAX_ENTRY {
            return Err(broken);
        }
        let (message, signature) = bytes
            .len()
            .checked_sub(64)
            .map(|at| bytes.split_at(at))
            .ok_or_else(|| broken.clone())?;
        let head = Head::of(&self.space, message).ok_or_else(|| broken.clone())?;
        if head.n != n {
            return Err(broken);
        }
        let apart = head.previous != self.head().hash;
        if apart || head.is_newer() {
            // Only someone of the space says that there is something newer, or another branch.
            let signer = self.member(&head.actor).map(|m| m.sign_key);
            let real = signer.is_some_and(|key| verify(&key, message, signature).is_ok());
            return Err(match real {
                true if apart => LogError::Apart(n),
                true => LogError::Newer(n),
                false => broken,
            });
        }
        let (_, _, actor, entry) = parse(&self.space, message).ok_or_else(|| broken.clone())?;
        let sign_key = match &entry {
            Entry::Create { sign_key, .. } | Entry::Join { sign_key, .. } => *sign_key,
            _ => {
                self.member(&actor)
                    .ok_or(LogError::Rule(n, "its author is not in the space"))?
                    .sign_key
            }
        };
        let good = || verify(&sign_key, message, signature).is_ok();
        if account_id(&sign_key) != actor || (signed && !good()) {
            return Err(broken);
        }
        self.apply(n, &actor, entry)?;
        self.entries.push(bytes.to_vec());
        self.hashes.push(Sha256::digest(bytes).into());
        Ok(())
    }

    fn owners(&self) -> usize {
        let owner = |m: &&Member| m.role == Role::Owner;
        self.members.values().filter(owner).count()
    }

    fn apply(&mut self, n: u64, actor: &str, entry: Entry) -> Result<()> {
        let rule = |why| Err(LogError::Rule(n, why));
        if matches!(entry, Entry::Create { .. }) != (n == 1) {
            return rule("a space is made once, by the first entry");
        }
        let mine = self.member(actor).map(|m| m.role);
        let theirs = |account: &str| self.member(account).map(|m| m.role);
        let manages = mine.is_some_and(|r| r >= Role::Admin);
        // Only an owner makes, changes or takes out an admin or an owner.
        let below = |role: Option<Role>| mine == Some(Role::Owner) || role < Some(Role::Admin);
        match entry {
            Entry::Create {
                sign_key,
                box_key,
                commit,
            } => {
                self.epochs.push((n, commit, actor.to_owned()));
                self.set(n, actor, Role::Owner, sign_key, box_key);
            }
            Entry::Join {
                sign_key,
                box_key,
                root,
                invite,
                proof,
            } => {
                if root != self.hashes[0] {
                    return rule("it joins another space");
                }
                if mine.is_some() {
                    return rule("its author is already in the space");
                }
                self.joined.insert(actor.to_owned(), (sign_key, box_key));
                self.joins.push(Join {
                    account: actor.to_owned(),
                    box_key,
                    invite,
                    proof,
                });
            }
            Entry::Member {
                account,
                role,
                sign_key,
                box_key,
                last,
            } => {
                let before = theirs(&account);
                if !manages || !below(before) || !below(Some(role)) {
                    return rule("its author may not do that");
                }
                if account_id(&sign_key) != account {
                    return Err(LogError::Broken(n));
                }
                let known = self
                    .member(&account)
                    .map(|m| (m.sign_key, m.box_key))
                    .or_else(|| self.joined.get(&account).copied());
                if known.is_some_and(|k| k != (sign_key, box_key)) {
                    return rule("it gives someone another key");
                }
                if before == Some(Role::Owner) && role != Role::Owner && self.owners() == 1 {
                    return rule("the last owner stays");
                }
                self.end(n, &account, before, Some(role), last)?;
                self.joined.remove(&account);
                self.set(n, &account, role, sign_key, box_key);
            }
            // Someone who waits is told no. They never had a key, so it stays.
            Entry::Remove { account, last } if self.joined.contains_key(&account) => {
                if !manages {
                    return rule("its author may not do that");
                }
                if !last.is_empty() {
                    return Err(LogError::Broken(n));
                }
                self.joined.remove(&account);
            }
            Entry::Remove { account, last } => {
                let Some(before) = theirs(&account) else {
                    return rule("who it removes is not in the space");
                };
                if account != actor && !(manages && below(Some(before))) {
                    return rule("its author may not do that");
                }
                if before == Role::Owner && self.owners() == 1 {
                    return rule("the last owner stays");
                }
                self.end(n, &account, Some(before), None, last)?;
                self.members.remove(&account);
                self.roles.push((n, account, None));
                self.needs_epoch = true;
            }
            Entry::Epoch { epoch, commit } => {
                if !manages {
                    return rule("its author may not do that");
                }
                if epoch != self.epoch() + 1 {
                    return rule("an epoch follows the one before");
                }
                self.epochs.push((n, commit, actor.to_owned()));
                self.needs_epoch = false;
            }
        }
        Ok(())
    }

    /// Notes how far the devices of someone got who could write until now.
    fn end(
        &mut self,
        n: u64,
        account: &str,
        before: Option<Role>,
        then: Option<Role>,
        last: Vec<(String, u64)>,
    ) -> Result<()> {
        if ends_writing(before, then) {
            let last = last.into_iter().collect();
            self.ended.push((n, account.to_owned(), last));
        } else if !last.is_empty() {
            return Err(LogError::Broken(n));
        }
        Ok(())
    }

    fn set(&mut self, n: u64, account: &str, role: Role, sign_key: [u8; 32], box_key: [u8; 32]) {
        self.signers.insert(account.to_owned(), sign_key);
        self.roles.push((n, account.to_owned(), Some(role)));
        self.members.insert(
            account.to_owned(),
            Member {
                role,
                sign_key,
                box_key,
            },
        );
    }

    /// Makes the next entry, checks it as anyone would and adds it. Returns it, to append it to
    /// the log of the carrier.
    pub fn add(&mut self, person: &Person, entry: &Entry) -> Result<Vec<u8>> {
        let bytes = write(&self.space, self.head(), person, entry);
        self.push(&bytes)?;
        Ok(bytes)
    }

    /// Where the log ends.
    pub fn head(&self) -> Position {
        Position {
            n: self.hashes.len() as u64,
            hash: self.hashes.last().copied().unwrap_or_default(),
        }
    }

    /// The hash of the first entry: what an invitation carries, out of sight of the carrier.
    pub fn root(&self) -> [u8; 32] {
        self.hashes[0]
    }

    /// The entries, whole.
    pub fn entries(&self) -> &[Vec<u8>] {
        &self.entries
    }

    /// Whether a position is one of this log, or `None` when it is past its end.
    pub fn has(&self, at: &Position) -> Option<bool> {
        if at.n > self.head().n {
            return None;
        }
        let index = usize::try_from(at.n).ok()?.checked_sub(1);
        Some(index.is_some_and(|i| self.hashes[i] == at.hash))
    }

    /// Who is in the space now.
    pub fn members(&self) -> &BTreeMap<String, Member> {
        &self.members
    }

    /// Someone in the space now.
    pub fn member(&self, account: &str) -> Option<&Member> {
        self.members.get(account)
    }

    /// The signing key of someone who is or was in the space.
    pub fn sign_key(&self, account: &str) -> Option<&[u8; 32]> {
        self.signers.get(account)
    }

    /// What someone could do when the log had `n` entries.
    pub fn role_at(&self, account: &str, n: u64) -> Option<Role> {
        self.roles
            .iter()
            .rev()
            .find(|(at, who, _)| *at <= n && who == account)
            .and_then(|(_, _, role)| *role)
    }

    /// Whether an update that says it was made when the log had `n` entries may be from then. The
    /// next entry that ended what its author could write says how far each of their devices got.
    pub fn counts(&self, account: &str, device: &str, seq: u64, n: u64) -> bool {
        let end = self
            .ended
            .iter()
            .find(|(at, who, _)| *at > n && who == account);
        end.is_none_or(|(_, _, last)| last.get(device).is_some_and(|last| seq <= *last))
    }

    /// Where the log was when it had ended what someone could write that many times.
    pub fn ended_at(&self, count: u64) -> u64 {
        let last = (count as usize).checked_sub(1);
        last.and_then(|at| self.ended.get(at))
            .map_or(0, |(at, ..)| *at)
    }

    /// The last entry that ended what someone could write, or 0.
    pub fn ended(&self, account: &str) -> u64 {
        let mut ends = self.ended.iter().rev();
        ends.find(|(_, who, _)| who == account)
            .map_or(0, |(at, ..)| *at)
    }

    /// Everyone who was ever in the space, in the order they came, some more than once.
    pub(crate) fn everyone(&self) -> impl Iterator<Item = &str> {
        self.roles.iter().map(|(_, who, _)| who.as_str())
    }

    /// Whether someone was ever an owner or an admin. Every device with the log says the same.
    pub(crate) fn ever_admin(&self, account: &str) -> bool {
        let mut roles = self.roles.iter();
        roles.any(|(_, who, role)| who == account && *role >= Some(Role::Admin))
    }

    /// How often someone could write no more.
    pub fn ends(&self) -> u64 {
        self.ended.len() as u64
    }

    /// Whether someone could do at least this ever since the log had `n` entries.
    pub fn held(&self, account: &str, role: Role, n: u64) -> bool {
        let mut later = self
            .roles
            .iter()
            .filter(|(at, who, _)| *at > n && who == account);
        self.role_at(account, n) >= Some(role) && later.all(|(_, _, then)| *then >= Some(role))
    }

    /// Whether someone could erase for good when the log had `n` entries, and an update that says it
    /// is from then may be: whatever took that from them later also ended what they could write, so
    /// [`counts`](Self::counts) tells which updates came before. An entry that did not, as no
    /// device of Knode makes, takes it from all of them.
    pub fn purges(&self, account: &str, n: u64) -> bool {
        if self.role_at(account, n) < Some(Role::Admin) {
            return false;
        }
        let lost = self
            .roles
            .iter()
            .find(|(at, who, role)| *at > n && who == account && *role < Some(Role::Admin));
        lost.is_none_or(|(at, ..)| {
            let mut ends = self.ended.iter();
            ends.any(|(end, who, _)| end == at && who == account)
        })
    }

    /// Everyone who ever accepted an invitation, in order.
    pub(crate) fn joins(&self) -> &[Join] {
        &self.joins
    }

    /// Who made the key of an epoch.
    pub fn epoch_by(&self, epoch: u32) -> Option<&str> {
        let at = (epoch as usize).checked_sub(1)?;
        self.epochs.get(at).map(|(_, _, who)| who.as_str())
    }

    /// Who accepted an invitation and waits to be let in: their account and box key.
    pub fn waiting(&self) -> impl Iterator<Item = (&str, &[u8; 32])> {
        self.joined
            .iter()
            .map(|(who, (_, key))| (who.as_str(), key))
    }

    /// What lets someone who waits in, or gives a member another role, with the keys the log has
    /// for them.
    pub fn with_role(&self, account: &str, role: Role) -> Option<Entry> {
        let member = self.member(account).map(|m| (m.sign_key, m.box_key));
        let (sign_key, box_key) = member.or_else(|| self.joined.get(account).copied())?;
        Some(Entry::Member {
            account: account.to_owned(),
            role,
            sign_key,
            box_key,
            last: Vec::new(),
        })
    }

    /// Whether someone left and the key has not changed since.
    pub fn needs_epoch(&self) -> bool {
        self.needs_epoch
    }

    /// Whether this person made the space.
    pub fn made_by(&self, person: &Person) -> bool {
        self.role_at(&person.account_id(), 1) == Some(Role::Owner)
    }

    /// Whether nobody but this person was ever in the space or waited to be let in.
    pub(crate) fn is_only_of(&self, person: &Person) -> bool {
        let me = person.account_id();
        self.joins.is_empty() && self.joined.is_empty() && self.signers.keys().all(|who| *who == me)
    }

    /// The epoch new content is encrypted with.
    pub fn epoch(&self) -> u32 {
        self.epochs.len() as u32
    }

    /// The epoch when the log had `n` entries.
    pub fn epoch_at(&self, n: u64) -> u32 {
        self.epochs.iter().filter(|(at, ..)| *at <= n).count() as u32
    }

    /// Checks that a key is the one of an epoch.
    pub fn check_key(&self, epoch: u32, key: &SpaceKey) -> Result<()> {
        let named = (epoch as usize)
            .checked_sub(1)
            .and_then(|i| self.epochs.get(i));
        if named.is_some_and(|(_, c, _)| *c == commit(&self.space, epoch, key)) {
            Ok(())
        } else {
            Err(LogError::Key)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPACE: &str = "01ARZ3NDEKTSV4RRFFQ69G5FAV";

    fn person(first: u8) -> Person {
        Person::from_secret(std::array::from_fn(|i| first + i as u8))
    }

    fn key() -> SpaceKey {
        SpaceKey::from_bytes(std::array::from_fn(|i| 0x20 + i as u8))
    }

    fn started(owner: &Person) -> Log {
        Log::read(SPACE, [Log::create(SPACE, owner, &key())]).unwrap()
    }

    fn member(who: &Person, role: Role) -> Entry {
        Entry::Member {
            account: who.account_id(),
            role,
            sign_key: who.sign_key(),
            box_key: who.box_key(),
            last: Vec::new(),
        }
    }

    fn remove(who: &Person) -> Entry {
        Entry::Remove {
            account: who.account_id(),
            last: Vec::new(),
        }
    }

    /// Two entries other implementations must make, byte for byte: the hashes say it all.
    #[test]
    fn vectors() {
        let (ada, grace) = (person(0), person(64));
        let mut log = started(&ada);
        log.add(&ada, &member(&grace, Role::Editor)).unwrap();
        let hex = |bytes: &[u8]| -> String { bytes.iter().map(|b| format!("{b:02x}")).collect() };
        let expected = include_str!("../tests/log-vectors.txt");
        let found = format!(
            "commit {}\nentry1 {}\nhash1 {}\nentry2 {}\nhash2 {}\n",
            hex(&commit(SPACE, 1, &key())),
            hex(&log.entries()[0]),
            hex(&log.root()),
            hex(&log.entries()[1]),
            hex(&log.head().hash)
        );
        if std::env::var_os("UPDATE_VECTORS").is_some() {
            let file = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/log-vectors.txt");
            std::fs::write(file, found).unwrap();
            return;
        }
        assert_eq!(found, expected);
    }

    #[test]
    fn roles_decide_who_changes_what() {
        let (ada, grace, hal, ida) = (person(0), person(64), person(96), person(128));
        let mut log = started(&ada);
        let no = |log: &mut Log, by: &Person, entry: Entry| {
            let before = log.head();
            assert!(matches!(log.add(by, &entry), Err(LogError::Rule(..))));
            assert_eq!(log.head(), before);
        };
        no(&mut log, &grace, member(&grace, Role::Owner));
        no(&mut log, &ada, remove(&ada));
        no(&mut log, &ada, member(&ada, Role::Reader));
        log.add(&ada, &member(&grace, Role::Admin)).unwrap();
        log.add(&ada, &member(&hal, Role::Editor)).unwrap();
        no(&mut log, &hal, member(&ida, Role::Reader));
        no(&mut log, &grace, member(&ida, Role::Owner));
        no(&mut log, &grace, remove(&ada));
        no(&mut log, &grace, member(&ada, Role::Reader));
        no(&mut log, &grace, member(&ida, Role::Admin));
        log.add(&grace, &member(&ida, Role::Editor)).unwrap();
        no(&mut log, &grace, member(&ida, Role::Admin));
        log.add(&ada, &member(&ida, Role::Admin)).unwrap();
        no(&mut log, &grace, remove(&ida));
        no(&mut log, &grace, member(&ida, Role::Reader));
        let epoch = |epoch| Entry::Epoch {
            epoch,
            commit: [7; 32],
        };
        no(&mut log, &hal, epoch(2));
        no(&mut log, &grace, epoch(3));
        no(&mut log, &grace, epoch(1));
        let before = log.head().n;
        log.add(&grace, &remove(&hal)).unwrap();
        log.add(&grace, &epoch(2)).unwrap();
        assert_eq!(log.role_at(&hal.account_id(), before), Some(Role::Editor));
        assert_eq!(log.role_at(&hal.account_id(), before + 1), None);
        assert_eq!((log.epoch_at(before), log.epoch()), (1, 2));
        assert_eq!(log.check_key(2, &key()), Err(LogError::Key));
        assert_eq!(log.check_key(1, &key()), Ok(()));
        log.add(&ida, &remove(&ida)).unwrap();
        assert_eq!(Log::read(SPACE, log.entries()).unwrap().head(), log.head());
    }

    #[test]
    fn a_guest_needs_the_root_of_the_invitation() {
        let (ada, grace) = (person(0), person(64));
        let mut log = started(&ada);
        let mut join = Entry::Join {
            sign_key: grace.sign_key(),
            box_key: grace.box_key(),
            root: [1; 32],
            invite: [2; 32],
            proof: [3; 32],
        };
        assert!(matches!(log.add(&grace, &join), Err(LogError::Rule(..))));
        if let Entry::Join { root, .. } = &mut join {
            *root = log.root();
        }
        // Let in without having joined: she cannot know who made it.
        let mut planted = log.clone();
        planted.add(&ada, &member(&grace, Role::Editor)).unwrap();
        assert_eq!(planted.trusted_by(&grace), Err(LogError::Root));

        log.add(&grace, &join).unwrap();
        assert_eq!(log.member(&grace.account_id()), None);
        assert_eq!(log.trusted_by(&grace), Err(LogError::Waiting));
        let other = Entry::Member {
            account: grace.account_id(),
            role: Role::Editor,
            sign_key: grace.sign_key(),
            box_key: [9; 32],
            last: Vec::new(),
        };
        assert!(matches!(log.add(&ada, &other), Err(LogError::Rule(..))));
        log.add(&ada, &member(&grace, Role::Editor)).unwrap();
        assert_eq!(log.trusted_by(&grace), Ok(()));
        assert_eq!(log.trusted_by(&ada), Ok(()));
    }

    #[test]
    fn a_box_key_that_keeps_no_secret_is_refused() {
        let (ada, grace) = (person(0), person(64));
        let mut log = started(&ada);
        for first in [0, 1] {
            let mut box_key = [0; 32];
            box_key[0] = first;
            let entry = Entry::Member {
                account: grace.account_id(),
                role: Role::Editor,
                sign_key: grace.sign_key(),
                box_key,
                last: Vec::new(),
            };
            assert_eq!(log.add(&ada, &entry), Err(LogError::Broken(2)));
        }
    }

    /// The same log, made by the crate of the server, gives the same people, roles and keys.
    #[test]
    fn the_vectors_of_the_server_say_the_same() {
        let all: serde_json::Value =
            serde_json::from_str(include_str!("../tests/space-log-v1.json")).unwrap();
        let bytes = |v: &serde_json::Value| -> Vec<u8> {
            let hex = v.as_str().unwrap();
            let byte = |i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap();
            (0..hex.len()).step_by(2).map(byte).collect()
        };
        let entries = all["log"].as_array().unwrap();
        let first = bytes(&entries[0]["entry"]);
        let space = String::from_utf8(first[LABEL.len() + 4..][..26].to_vec()).unwrap();
        let mut log = Log::read(&space, [&first]).unwrap();
        for (n, step) in entries.iter().enumerate() {
            if n > 0 {
                log.push(&bytes(&step["entry"])).unwrap();
            }
            assert_eq!(log.head().hash.to_vec(), bytes(&step["hash"]));
            let then = &step["then"];
            assert_eq!(u64::from(log.epoch()), then["epoch"].as_u64().unwrap());
            for (account, member) in then["members"].as_object().unwrap() {
                let role = log.member(account).map(|m| m.role.as_str());
                let active = member["status"] == "active";
                assert_eq!(role, active.then(|| member["role"].as_str().unwrap()));
            }
        }
    }

    /// Every role tries everything with every other: this code and that of the server, which was
    /// written apart, agree on each. The file is the one of `vectors/` in knodemd/cloud.
    #[test]
    fn the_rules_are_those_of_the_server() {
        let all: serde_json::Value =
            serde_json::from_str(include_str!("../tests/space-log-v1.json")).unwrap();
        let bytes = |v: &serde_json::Value| -> Vec<u8> {
            let hex = v.as_str().unwrap();
            let byte = |i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap();
            (0..hex.len()).step_by(2).map(byte).collect()
        };
        let list = |v: &serde_json::Value| -> Vec<Vec<u8>> {
            v.as_array().unwrap().iter().map(bytes).collect()
        };
        let space = all["space_id"].as_str().unwrap();
        let log = Log::read(space, list(&all["roles"]["log"])).unwrap();
        let tries = all["roles"]["tries"].as_array().unwrap();
        assert_eq!(tries.len(), 8 * (8 * 5 + 1));
        for step in tries {
            let good = log.clone().push(&bytes(&step["entry"])).is_ok();
            assert_eq!(good, step["error"].is_null(), "{}", step["what"]);
        }
        let entries = all["log"].as_array().unwrap();
        let log = Log::read(space, entries[..5].iter().map(|e| bytes(&e["entry"]))).unwrap();
        for step in all["refused_after_entry_5"].as_array().unwrap() {
            let done = log.clone().push(&bytes(&step["entry"]));
            assert!(done.is_err(), "{}", step["what"]);
        }
    }

    #[test]
    fn who_waits_is_told_no_and_the_key_stays() {
        let (ada, grace, eve) = (person(0), person(64), person(128));
        let mut log = started(&ada);
        log.add(&ada, &member(&grace, Role::Editor)).unwrap();
        let join = Entry::Join {
            sign_key: eve.sign_key(),
            box_key: eve.box_key(),
            root: log.root(),
            invite: [1; 32],
            proof: [2; 32],
        };
        log.add(&eve, &join).unwrap();
        assert!(matches!(
            log.add(&grace, &remove(&eve)),
            Err(LogError::Rule(..))
        ));
        assert!(log.add(&eve, &remove(&eve)).is_err());
        log.add(&ada, &remove(&eve)).unwrap();
        assert_eq!(log.waiting().count(), 0);
        assert!(!log.needs_epoch());
        assert!(log.with_role(&eve.account_id(), Role::Reader).is_none());
        assert!(log.add(&ada, &remove(&eve)).is_err());
        log.add(&eve, &join).unwrap();
        assert_eq!(log.waiting().count(), 1, "they may ask again");
    }

    #[test]
    fn a_log_checked_before_is_only_believed_if_it_is_the_same() {
        let (ada, grace) = (person(0), person(64));
        let mut log = started(&ada);
        log.add(&ada, &member(&grace, Role::Reader)).unwrap();
        let known = log.head();
        log.add(&ada, &member(&grace, Role::Editor)).unwrap();
        let good = log.entries().to_vec();
        let again = Log::read_again(SPACE, &good, &known).unwrap();
        assert_eq!(again.head(), log.head());
        for entry in 0..good.len() {
            let mut bad = good.clone();
            *bad[entry].last_mut().unwrap() ^= 1;
            assert!(Log::read_again(SPACE, &bad, &known).is_err(), "{entry}");
        }
        assert!(Log::read_again(SPACE, &good[..1], &known).is_ok());
    }

    #[test]
    fn whoever_left_wrote_no_more_than_was_said() {
        let (ada, grace) = (person(0), person(64));
        let who = grace.account_id();
        let (one, two) = ("01JFDEV1CE000000000000000B", "01JFDEV1CE000000000000000C");
        let mut log = started(&ada);
        log.add(&ada, &member(&grace, Role::Editor)).unwrap();
        let mut reader = member(&grace, Role::Reader);
        if let Entry::Member { last, .. } = &mut reader {
            last.push((one.into(), 5));
        }
        log.add(&ada, &reader).unwrap();
        log.add(&ada, &member(&grace, Role::Editor)).unwrap();
        assert!(log.counts(&who, one, 5, 2) && !log.counts(&who, one, 6, 2));
        assert!(!log.counts(&who, two, 1, 2), "a device nobody knew of");
        assert!(log.counts(&who, one, 6, 4) && log.counts(&who, two, 1, 4));
        assert_eq!((log.ended(&who), log.ended(&ada.account_id())), (3, 0));
        assert!(log.held(&who, Role::Reader, 2) && !log.held(&who, Role::Editor, 2));
        assert!(log.held(&who, Role::Editor, 4) && !log.held(&who, Role::Reader, 1));
    }

    #[test]
    fn a_newer_entry_and_one_of_elsewhere_are_not_broken() {
        let ada = Person::generate();
        let first = Log::create("space", &ada, &SpaceKey::generate());
        let mut log = Log::read("space", [&first]).unwrap();
        let entry = Entry::Epoch {
            epoch: 2,
            commit: [7; 32],
        };
        let signed = |person: &Person, mut bytes: Vec<u8>, kind: u8| {
            bytes.truncate(bytes.len() - 64);
            let at = LABEL.len() + 4 + "space".len() + 8 + 32 + 4 + 26;
            assert_eq!(bytes[at], 5);
            bytes[at] = kind;
            bytes.extend_from_slice(&person.sign_entry(&bytes));
            bytes
        };
        let next = write("space", log.head(), &ada, &entry);
        assert_eq!(
            log.push(&signed(&ada, next.clone(), 6)),
            Err(LogError::Newer(2))
        );
        // Anyone can say it, and only someone of the space is believed.
        let other = Person::generate();
        assert_eq!(log.push(&signed(&other, next, 6)), Err(LogError::Broken(2)));
        let elsewhere = Position {
            n: 1,
            hash: [9; 32],
        };
        let next = write("space", elsewhere, &ada, &entry);
        assert_eq!(log.push(&next), Err(LogError::Apart(2)));
        let next = write("space", elsewhere, &other, &entry);
        assert_eq!(log.push(&next), Err(LogError::Broken(2)));
        assert_eq!(log.entries().len(), 1);
    }

    #[test]
    fn a_changed_entry_breaks_the_chain() {
        let (ada, grace) = (person(0), person(64));
        let mut log = started(&ada);
        log.add(&ada, &member(&grace, Role::Reader)).unwrap();
        let good = log.entries().to_vec();
        for (entry, bytes) in good.iter().enumerate() {
            for at in 0..bytes.len() {
                let mut bad = good.clone();
                bad[entry][at] ^= 1;
                assert!(Log::read(SPACE, &bad).is_err(), "byte {at} of {entry}");
            }
        }
        assert!(Log::read(SPACE, &good[1..]).is_err());
        assert!(Log::read(SPACE, [&good[0], &good[0]]).is_err());
        assert!(Log::read("01BX5ZZKBKACTAV9WEVGEMMVRZ", &good).is_err());
    }
}
