//! What writes into a space by itself, once other people have the space too.
//!
//! Capture and the connectors write what a person does on their computer. In a space of their own
//! that is what they asked for. In one with other people it would send them conversations nobody
//! meant to share, so there it stays off on each device until the person of that device turns it
//! on, and then takes only what comes after. Once it is turned off, on any of their devices, only
//! the person of this one turns it on here again.
//!
//! Two settings say so. They are about one device and never travel: `capture.others`, and
//! `capture.folder.<id>` for a folder. Both stay when the space stops syncing.

use rusqlite::{Connection, OptionalExtension, params};

use crate::{Result, Space, Timestamp};

/// Present once other people have the space: `ask` until the person of this device turns capture
/// on, then `on`.
const OTHERS: &str = "capture.others";
/// The prefix of the setting of a folder: `ask`, or since when it takes conversations.
pub(crate) const FOLDER_PREFIX: &str = "capture.folder.";
const ASK: &str = "ask";
const ON: &str = "on";

/// How capture stands for a folder of a space other people have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderCapture {
    /// It came from someone else, or someone else made it take more, and nobody chose here. It
    /// is as if this device did not have it.
    Unasked,
    /// It was turned on here at this moment: what is older stays out.
    Since(Timestamp),
}

pub(crate) fn get(conn: &Connection, key: &str) -> Result<Option<String>> {
    let sql = "SELECT value FROM settings WHERE key = ?1";
    let found = conn.prepare_cached(sql)?.query_row([key], |r| r.get(0));
    Ok(found.optional()?)
}

fn set(conn: &Connection, key: &str, value: Option<&str>) -> Result<()> {
    match value {
        Some(value) => conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            [key, value],
        )?,
        None => conn.execute("DELETE FROM settings WHERE key = ?1", params![key])?,
    };
    Ok(())
}

/// Whether other people have the space.
pub(crate) fn has_others(conn: &Connection) -> Result<bool> {
    Ok(get(conn, OTHERS)?.is_some())
}

/// Notes that whether conversations are captured is not as it was: with other people in the space,
/// the person of this device has to turn capture on again, here, and then only what comes after is
/// taken.
pub(crate) fn ask_again(conn: &Connection) -> Result<()> {
    if has_others(conn)? {
        set(conn, OTHERS, Some(ASK))?;
    }
    Ok(())
}

/// Notes that the capture of a folder was changed here, from `before`.
pub(crate) fn folder_chosen(conn: &Connection, id: &str, before: bool, now: bool) -> Result<()> {
    let key = format!("{FOLDER_PREFIX}{id}");
    if !now || !has_others(conn)? {
        return set(conn, &key, None);
    }
    if !before {
        set(conn, &key, Some(&Timestamp::now().0.to_string()))?;
    }
    Ok(())
}

/// Notes that nobody chose here what to do with a folder.
pub(crate) fn folder_unasked(conn: &Connection, id: &str) -> Result<()> {
    set(conn, &format!("{FOLDER_PREFIX}{id}"), Some(ASK))
}

pub(crate) fn forget_folder(conn: &Connection, id: &str) -> Result<()> {
    set(conn, &format!("{FOLDER_PREFIX}{id}"), None)
}

pub(crate) fn folder_capture(conn: &Connection, id: &str) -> Result<Option<FolderCapture>> {
    let value = get(conn, &format!("{FOLDER_PREFIX}{id}"))?;
    Ok(value.map(|value| match value.parse() {
        Ok(at) => FolderCapture::Since(Timestamp(at)),
        Err(_) => FolderCapture::Unasked,
    }))
}

/// Present from before sync stops in a space to start again at once, until it has.
pub(crate) const AGAIN: &str = "sync.again";

impl Space {
    /// Whether sync stopped in the middle of starting again.
    pub fn starts_sync_again(&self) -> Result<bool> {
        Ok(get(&self.conn, AGAIN)?.is_some())
    }

    /// Notes that sync stops to start again, or that it has.
    pub fn set_starts_sync_again(&mut self, again: bool) -> Result<()> {
        set(&self.conn, AGAIN, again.then_some("1"))
    }

    /// Whether the person of this device turned capture on for a space other people have, or
    /// `None` when nobody else has it.
    pub fn capture_among_others(&self) -> Result<Option<bool>> {
        Ok(get(&self.conn, OTHERS)?.map(|value| value == ON))
    }

    /// Notes that other people have the space, or may soon: capture and the connectors stop on
    /// this device until its person turns them on. With `again`, also when they did before.
    /// Returns whether it was new.
    pub fn meet_others(&mut self, again: bool) -> Result<bool> {
        let known = has_others(&self.conn)?;
        if !known || again {
            set(&self.conn, OTHERS, Some(ASK))?;
        }
        Ok(!known)
    }

    /// Notes that the person of this device turned capture on in a space other people have.
    pub fn allow_capture_among_others(&mut self) -> Result<()> {
        if has_others(&self.conn)? {
            set(&self.conn, OTHERS, Some(ON))?;
        }
        Ok(())
    }

    /// How capture stands for a folder, in a space other people have. `None` for a folder that is
    /// as its person left it: on or off, as it says.
    pub fn folder_capture(&self, id: &str) -> Result<Option<FolderCapture>> {
        folder_capture(&self.conn, id)
    }
}
