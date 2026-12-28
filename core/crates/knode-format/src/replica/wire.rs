//! What travels between devices, before it is encrypted.

use std::io::{Read, Write};

use flate2::{Compression, read::DeflateDecoder, write::DeflateEncoder};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{ActorKind, Error, NodeId, Provenance, Result};

/// The first byte of an update: the version of what follows.
const VERSION: u8 = 1;
/// The same, compressed with DEFLATE after the version.
pub(super) const COMPRESSED: u8 = 2;
/// Anything smaller travels as it is.
const COMPRESS_FROM: usize = 1024;
/// How many times bigger than what came an update may turn out. Nothing that shrinks more is
/// written compressed, so whoever sends a small update that fills the memory is refused.
const MOST_SHRUNK: usize = 16;
/// The biggest one that travels compressed, in bytes as it is. A phone has to hold it.
const MOST_COMPRESSED: usize = 64 * 1024 * 1024;

/// The highest clock the time of a device gives, in the year 2200. Only counting on from a clock
/// someone else wrote goes past it.
pub const MAX_CLOCK: u64 = 7_258_118_400_000 << 16;

/// How far past every clock a device knows an update may go, once past [`MAX_CLOCK`]. So whoever
/// writes the highest clock they can leaves room above for everyone else, for ever.
pub(super) const CLOCK_STEP: u64 = 1 << 24;

/// The highest clock there is.
pub(super) const LAST_CLOCK: u64 = i64::MAX as u64;

/// The highest clock in a snapshot of an editor.
pub const SNAPSHOT_CLOCK: u64 = MAX_CLOCK + (1 << 40);

/// The highest clock in a snapshot of an owner or an admin.
pub const ADMIN_SNAPSHOT_CLOCK: u64 = MAX_CLOCK + (1 << 62);

/// How an update came, which says what it may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source<'a> {
    /// In an update signed by the account of this device, whose name is `<account>.<device>`.
    Update(&'a str),
    /// In a snapshot: the state as someone else had it.
    Snapshot,
}

/// Whether a text names a device: its ULID, after the account it belongs to and a dot when it has
/// one. A device of someone else with the same ULID is another device.
pub fn is_device(text: &str) -> bool {
    let id = match text.split_once('.') {
        Some((account, id)) => {
            let ok = |b: u8| b.is_ascii_lowercase() || (b'2'..=b'7').contains(&b);
            if account.len() != 26 || !account.bytes().all(ok) {
                return false;
            }
            id
        }
        None => text,
    };
    NodeId::parse(id).is_ok_and(|parsed| parsed.to_string() == id)
}

/// The kinds of things that are replicated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Entity {
    /// A node: its kind, title, tags, properties and attachments.
    Node,
    /// The links made by hand from a node, by the id of the node.
    Link,
    /// A kind of link.
    LinkKind,
    /// A graph view or a canvas, with its positions and groups.
    View,
    /// A project folder.
    Folder,
    /// A setting of the space.
    Setting,
    /// The space itself: its name.
    Space,
}

impl Entity {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Entity::Node => "node",
            Entity::Link => "link",
            Entity::LinkKind => "link_kind",
            Entity::View => "view",
            Entity::Folder => "folder",
            Entity::Setting => "setting",
            Entity::Space => "space",
        }
    }

    pub(crate) fn parse(text: &str) -> Option<Entity> {
        [
            Entity::Node,
            Entity::Link,
            Entity::LinkKind,
            Entity::View,
            Entity::Folder,
            Entity::Setting,
            Entity::Space,
        ]
        .into_iter()
        .find(|e| e.as_str() == text)
    }
}

/// Who made a change: a [`Provenance`] in a form that does not name its fields.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Who(pub String, pub String, pub String, pub String);

impl Who {
    /// The author as recorded in a space.
    pub fn of(by: &Provenance) -> Who {
        Who(
            by.kind.as_str().into(),
            by.actor.clone(),
            by.session.clone().unwrap_or_default(),
            by.source.clone().unwrap_or_default(),
        )
    }

    /// The author, to record it in a space.
    pub fn provenance(&self) -> Provenance {
        let kind = match self.0.as_str() {
            "person" => ActorKind::Person,
            "agent" => ActorKind::Agent,
            _ => ActorKind::System,
        };
        let mut by = Provenance::new(
            kind,
            if self.1.trim().is_empty() {
                "unknown"
            } else {
                &self.1
            },
        );
        by.session = Some(self.2.clone()).filter(|s| !s.is_empty());
        by.source = Some(self.3.clone()).filter(|s| !s.is_empty());
        by
    }

    pub(crate) fn knode() -> Who {
        Who(
            "system".into(),
            "knode".into(),
            String::new(),
            String::new(),
        )
    }
}

/// A value with when and by whom it was written.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Held {
    pub v: Value,
    pub at: i64,
    pub by: Who,
}

impl Held {
    pub(crate) fn text(&self) -> String {
        serde_json::json!([self.v, self.at, self.by]).to_string()
    }

    pub(crate) fn parse(text: &str) -> Option<Held> {
        let (v, at, by) = serde_json::from_str(text).ok()?;
        Some(Held { v, at, by })
    }
}

/// One piece of replicated state. Merging the same piece twice, or pieces of different devices
/// in any order, gives the same state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Op {
    /// A last-writer-wins value: the highest `(clock, device)` stays.
    Field {
        /// What it belongs to.
        entity: Entity,
        /// Which one.
        id: String,
        /// The name of the value.
        field: String,
        /// The value as JSON, or `None` when it was removed.
        value: Option<String>,
        /// When it was written, in the hybrid clock.
        clock: u64,
        /// Who wrote it, as an index in [`Update::devices`].
        device: u32,
    },
    /// The last add of a member of a set by one device, and the last of them a removal saw.
    Member {
        /// What it belongs to.
        entity: Entity,
        /// Which one.
        id: String,
        /// The member. Empty for the existence of the thing itself.
        member: String,
        /// The device that added it, as an index in [`Update::devices`].
        device: u32,
        /// The clock of the add, or 0.
        added: u64,
        /// The clock of the last add removed, or 0.
        removed: u64,
        /// When, by whom, and what goes with the member, as JSON.
        value: Option<String>,
    },
    /// Changes to a document with the text of a node, as Loro updates.
    Body {
        /// The node.
        node: String,
        /// The clock of the document they belong to.
        clock: u64,
        /// The device that started the document, as an index in [`Update::devices`].
        device: u32,
        /// When it was written, in the hybrid clock. Of several documents of a node, the one
        /// written last is its text.
        edited: u64,
        /// The Loro updates.
        data: Vec<u8>,
    },
}

/// What one change did.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Group {
    /// The name every device knows the change by, or empty.
    pub uid: String,
    /// When it was made, ms UTC.
    pub at: i64,
    /// Who made it.
    pub by: Who,
    /// The action of the change, or empty when it has none of its own.
    pub action: String,
    /// The subject of the change.
    pub subject: String,
    /// The `uid` of the change it undoes, or empty.
    pub undoes: String,
    /// The details of the change, a JSON object.
    pub detail: String,
    /// The state it wrote.
    pub ops: Vec<Op>,
}

/// What a device changed since its last update.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Update {
    /// The devices the update names, by index.
    pub devices: Vec<String>,
    /// The updates of other devices this device had applied: the last `seq` of each. Whoever
    /// receives this update waits until it has them too.
    pub after: Vec<(u32, u64)>,
    /// The updates whose whole effect is in this one, by device: whoever applies it does not
    /// need them any more. Only when it holds the full state.
    pub covers: Vec<(u32, u64)>,
    /// The changes, in order.
    pub groups: Vec<Group>,
}

impl Update {
    /// The update as bytes, ready to encrypt.
    pub fn encode(&self) -> Result<Vec<u8>> {
        let failed = |e: &dyn std::fmt::Display| {
            Error::Invalid(format!("the update could not be written: {e}"))
        };
        let plain = postcard::to_extend(self, vec![VERSION]).map_err(|e| failed(&e))?;
        if !(COMPRESS_FROM..=MOST_COMPRESSED).contains(&plain.len()) {
            return Ok(plain);
        }
        let mut small = DeflateEncoder::new(vec![COMPRESSED], Compression::default());
        small.write_all(&plain[1..]).map_err(|e| failed(&e))?;
        let small = small.finish().map_err(|e| failed(&e))?;
        let good = small.len() < plain.len() && plain.len() / MOST_SHRUNK < small.len();
        Ok(if good { small } else { plain })
    }

    /// Reads an update.
    pub fn decode(bytes: &[u8]) -> Result<Update> {
        let failed = |e: &dyn std::fmt::Display| {
            Error::Invalid(format!("the update could not be read: {e}"))
        };
        match bytes.split_first() {
            Some((&VERSION, rest)) => postcard::from_bytes(rest).map_err(|e| failed(&e)),
            Some((&COMPRESSED, rest)) => {
                let most = bytes.len().saturating_mul(MOST_SHRUNK);
                let most = most.min(MOST_COMPRESSED);
                let mut plain = Vec::new();
                DeflateDecoder::new(rest)
                    .take(most as u64 + 1)
                    .read_to_end(&mut plain)
                    .map_err(|e| failed(&e))?;
                if plain.len() > most {
                    return Err(failed(&"it is too big"));
                }
                postcard::from_bytes(&plain).map_err(|e| failed(&e))
            }
            _ => Err(Error::Invalid(
                "the update was written by a newer Knode; update Knode to read it".into(),
            )),
        }
    }

    /// The position of a device in the list, added if it is not there.
    pub fn index(&mut self, device: &str) -> u32 {
        match self.devices.iter().position(|d| d == device) {
            Some(found) => found as u32,
            None => {
                self.devices.push(device.to_owned());
                (self.devices.len() - 1) as u32
            }
        }
    }

    /// The highest clock in it.
    pub fn newest(&self) -> u64 {
        let ops = self.groups.iter().flat_map(|g| &g.ops);
        ops.map(|op| match op {
            Op::Field { clock, .. } => *clock,
            Op::Member { added, removed, .. } => *added.max(removed),
            Op::Body { clock, edited, .. } => *clock.max(edited),
        })
        .max()
        .unwrap_or(0)
    }

    /// Whether there is nothing in it to send.
    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }

    /// Roughly how many bytes a piece takes.
    pub fn weight_of(op: &Op) -> usize {
        let text = |t: &Option<String>| t.as_ref().map_or(0, String::len);
        match op {
            Op::Field {
                id, field, value, ..
            } => 40 + id.len() + field.len() + text(value),
            Op::Member {
                id, member, value, ..
            } => 40 + id.len() + member.len() + text(value),
            Op::Body { data, .. } => 60 + data.len(),
        }
    }

    /// Roughly how many bytes a change takes.
    pub fn weight(group: &Group) -> usize {
        200 + group.detail.len() + group.ops.iter().map(Self::weight_of).sum::<usize>()
    }
}

impl Group {
    /// The change without what it wrote.
    pub fn clone_head(&self) -> Group {
        Group {
            uid: self.uid.clone(),
            at: self.at,
            by: self.by.clone(),
            action: self.action.clone(),
            subject: self.subject.clone(),
            undoes: self.undoes.clone(),
            detail: self.detail.clone(),
            ops: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(text: String) -> Update {
        Update {
            devices: vec![text],
            ..Update::default()
        }
    }

    #[test]
    fn a_long_update_travels_compressed_and_a_short_one_as_it_is() {
        let words: String = (0..2000)
            .map(|n| format!("note {} ", n * 7919 % 977))
            .collect();
        for (update, version) in [(with("a".into()), VERSION), (with(words), COMPRESSED)] {
            let bytes = update.encode().unwrap();
            assert_eq!(bytes[0], version);
            assert_eq!(Update::decode(&bytes).unwrap(), update);
        }
    }

    #[test]
    fn what_was_written_before_is_still_read() {
        let update = with("x y z ".repeat(1000));
        let plain = postcard::to_extend(&update, vec![VERSION]).unwrap();
        assert_eq!(Update::decode(&plain).unwrap(), update);
    }

    #[test]
    fn an_update_that_grows_too_much_is_refused_and_never_written() {
        let update = with("a".repeat(1 << 20));
        let written = update.encode().unwrap();
        assert_eq!(written[0], VERSION);
        assert_eq!(Update::decode(&written).unwrap(), update);
        let mut bomb = DeflateEncoder::new(vec![COMPRESSED], Compression::best());
        bomb.write_all(&written[1..]).unwrap();
        let refused = Update::decode(&bomb.finish().unwrap()).unwrap_err();
        assert!(refused.to_string().contains("too big"), "{refused}");
    }
}
