//! Change history: changes, undo, restore and purge (schema version 3, with attachments from
//! schema version 4).

use std::collections::BTreeSet;

use rusqlite::{Connection, OptionalExtension, Row, Transaction, TransactionBehavior, params};

use crate::attachments::{
    add_attachment, blob_file_exists, purge_node_attachments, remove_attachment, remove_blob_files,
};
use crate::space::{
    Content, DELETED_PROPERTIES, Fields, Write, add_change, add_change_with_detail, apply_fields,
    delete_in, deleted_properties, finish_rename, insert_link, insert_node, limit_param,
    link_exists, node_id, provenance, provenance_id, query_history, read_node, record, remove_link,
    write_properties,
};
use crate::types::{ActorKind, ChangeOp};
use crate::views::purge_node_views;
use crate::{
    Change, ChangeDetail, ChangeId, Error, HistoryEntry, LinkHistoryEntry, Node, NodeId,
    Provenance, Result, Space, Timestamp, actions, link_kinds,
};

/// The actions [`Space::undo`] can undo.
const UNDOABLE: &[&str] = &[
    actions::NODE_CREATE,
    actions::NODE_UPDATE,
    actions::NODE_DELETE,
    actions::NODE_RESTORE,
    actions::LINK_CREATE,
    actions::LINK_DELETE,
    actions::UNDO,
    actions::IMPORT,
    actions::ATTACHMENT_ADD,
    actions::ATTACHMENT_REMOVE,
];

/// Columns of a [`Change`], with `c` as `changes` and `p` as its provenance.
const CHANGE_COLUMNS: &str = "c.id, c.changed_at, p.actor_kind, p.actor, p.session, p.source, \
     c.action, c.subject, c.undoes, c.detail";

impl Space {
    /// The changes of the space, newest first: at most `limit`, and only those older than
    /// `before` when it is set, so a long history can be read page by page.
    pub fn changes(&self, limit: usize, before: Option<ChangeId>) -> Result<Vec<Change>> {
        query_changes(
            &self.conn,
            "c.id < ?1 ORDER BY c.id DESC LIMIT ?2",
            params![before.unwrap_or(i64::MAX), limit_param(limit)],
        )
    }

    /// The changes made to one subject, such as a node id, newest first, at most `limit`.
    /// Links made or removed by hand are changes of their source node. For a node, also the
    /// changes that wrote a version of it with another subject, such as a rename that rewrote
    /// its `[[links]]`, or a move that brought it from another space.
    pub fn changes_of(&self, subject: &str, limit: usize) -> Result<Vec<Change>> {
        query_changes(
            &self.conn,
            "(c.subject = ?1 OR c.id IN (SELECT change_id FROM history WHERE node_id = ?1))
             ORDER BY c.id DESC LIMIT ?2",
            params![subject, limit_param(limit)],
        )
    }

    /// A change with the versions of nodes and the links it wrote, or `None` if no change has
    /// this id.
    pub fn change(&self, id: ChangeId) -> Result<Option<ChangeDetail>> {
        let Some(change) = read_change(&self.conn, id)? else {
            return Ok(None);
        };
        Ok(Some(ChangeDetail {
            change,
            versions: query_history(&self.conn, "h.change_id = ?1", [id])?,
            links: query_link_history(&self.conn, "change_id = ?1", [id])?,
        }))
    }

    /// The links made or removed by hand from or to a node, oldest first. Works for deleted
    /// nodes.
    pub fn link_history(&self, id: &NodeId) -> Result<Vec<LinkHistoryEntry>> {
        query_link_history(
            &self.conn,
            "source_id = ?1 OR target_id = ?1",
            [id.to_string()],
        )
    }

    /// Undoes a change and returns the new change that undoes it.
    ///
    /// Every node the change wrote goes back to its version just before it: a node it created
    /// is deleted, a node it deleted is created again with the same id, and any other node is
    /// updated. Links it made by hand are removed and links it removed are made again (when both
    /// nodes exist). A title put back does not rewrite the bodies that link to it, because those
    /// bodies are put back from their own versions. Undoing an undo redoes the change.
    ///
    /// Fails with [`Error::UndoConflict`] when later changes touched the same nodes or links,
    /// unless `force` is set: undoing would overwrite them. Confirm with the person before
    /// forcing; [`restore`](Self::restore) goes back past later changes on purpose. Fails with
    /// [`Error::AlreadyUndone`] for a change already undone, and with [`Error::CannotUndo`] for
    /// changes of settings, folders, agents, grants, link kinds and views, or when the versions
    /// it needs were purged. Nothing is ever removed from the history.
    ///
    /// Undoing an `attachment.add` removes the attachment if it is still there with the same
    /// content; undoing an `attachment.remove` adds it back if the name is free and the file is
    /// in `blobs/`. Otherwise it fails with [`Error::CannotUndo`].
    pub fn undo(&mut self, id: ChangeId, by: &Provenance, force: bool) -> Result<Change> {
        if let Some(effect) = attachment_effect(&self.conn, id)? {
            return self.undo_attachment(id, effect, by);
        }
        let plan = plan_undo(&self.conn, id, force)?;
        let now = Timestamp::now();
        let tx = self.conn.transaction()?;
        let prov = provenance_id(&tx, by)?;
        let change = add_change(&tx, now, prov, actions::UNDO, &plan.subject, Some(id))?;
        let write = Write { prov, now, change };

        // Versions first, so links can be made again between nodes that come back.
        let mut back = Vec::new();
        for step in &plan.nodes {
            if let Step::Put {
                node,
                content,
                from,
            } = step
            {
                if read_node(&tx, node)?.is_none() {
                    back.push(*node);
                }
                put_version(&tx, node, content, *from, &write, false)?;
            }
        }
        for node in &back {
            put_links_back(&tx, node, &write)?;
        }
        for entry in plan.links.iter().rev() {
            let exists = link_exists(&tx, &entry.from, &entry.kind, &entry.to)?;
            match entry.op {
                ChangeOp::Create if exists => {
                    remove_link(&tx, &entry.from, &entry.kind, &entry.to, change)?
                }
                ChangeOp::Delete if !exists && both_exist(&tx, entry)? => {
                    insert_link(&tx, &entry.from, &entry.kind, &entry.to, &write)?
                }
                _ => {}
            }
        }
        for step in &plan.nodes {
            if let Step::Delete { node } = step {
                if let Some(current) = read_node(&tx, node)? {
                    delete_in(&tx, node, &current.title, &write)?;
                }
            }
        }
        tx.commit()?;
        read_change(&self.conn, change)?.ok_or(Error::ChangeNotFound(change))
    }

    /// Puts a node back to one of its versions (`seq` of a row of its
    /// [`history`](Self::history)) and returns it.
    ///
    /// Written as an ordinary update: a restored title renames the node and rewrites the bodies
    /// that link to it. A deleted node is recovered with the same id, so links by id and
    /// `[[links]]` waiting for its title come back, and so do the links other than `mentions`
    /// that its delete removed, when both nodes exist, and the properties its last delete kept.
    /// Restoring the version the node already has writes nothing.
    pub fn restore(&mut self, id: &NodeId, seq: i64, by: &Provenance) -> Result<Node> {
        let version = query_history(
            &self.conn,
            "h.node_id = ?1 AND h.seq = ?2",
            params![id.to_string(), seq],
        )?
        .pop()
        .ok_or_else(|| Error::Invalid(format!("node {id} has no version {seq}")))?;
        let content = Content::of(&version);
        let current = self.get_node(id)?;
        if current.is_none()
            && let Some(space) = crate::moving::moved_away(&self.conn, id)?
        {
            return Err(Error::Invalid(format!(
                "node {id} was moved to {space}, where it lives on; undo the move or move it back \
                 instead of restoring it here"
            )));
        }
        if let Some(current) = &current {
            if Fields::to(current, &content).is_empty() {
                return Ok(current.clone());
            }
        }
        let now = Timestamp::now();
        let tx = self.conn.transaction()?;
        let prov = provenance_id(&tx, by)?;
        let change = add_change(&tx, now, prov, actions::NODE_RESTORE, &id.to_string(), None)?;
        let write = Write { prov, now, change };
        put_version(&tx, id, &content, seq, &write, true)?;
        if current.is_none() {
            put_links_back(&tx, id, &write)?;
        }
        tx.commit()?;
        self.get_node(id)?.ok_or(Error::NotFound(*id))
    }

    /// Erases a node and every version of it for good, such as after pasting a secret into it,
    /// and returns the change that records it, which holds no content.
    ///
    /// Deletes the node if it exists, its history and the history of its links, its canvas and
    /// its positions in views, and its attachments with the files no other node uses (their
    /// hashes in the change's `detail`). The changes made to it stay, without content. A purged node cannot be restored, and undoing a change
    /// that needs its versions fails. Only a person can purge: any other provenance fails with
    /// [`Error::PersonOnly`].
    ///
    /// In a space that syncs the node is over on every device, where what each one had goes to
    /// its Recently Deleted for 30 days. Purging it there is about that device only.
    pub fn purge(&mut self, id: &NodeId, by: &Provenance) -> Result<Change> {
        self.purge_at(id, None, by)
    }

    /// Like [`purge`](Self::purge), of a deleted node as a list showed it: `version` is the one of
    /// its delete, as in [`DeletedNode`](crate::DeletedNode). When the node is back, or was deleted
    /// again since, nothing is erased: the person said yes to another thing.
    pub fn purge_deleted(&mut self, id: &NodeId, version: i64, by: &Provenance) -> Result<Change> {
        self.purge_at(id, Some(version), by)
    }

    fn purge_at(&mut self, id: &NodeId, version: Option<i64>, by: &Provenance) -> Result<Change> {
        if by.kind != ActorKind::Person {
            return Err(Error::PersonOnly("purge a node and its history".into()));
        }
        let may = self.may_purge()?;
        // Read inside the transaction: another program may bring the node back at this moment.
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let copy = crate::replica::is_copy(&tx, id)?;
        if !copy && !may {
            return Err(Error::Invalid(
                "in a space with other people only its owners and admins erase a note for good: \
                 delete it instead"
                    .into(),
            ));
        }
        let node = read_node(&tx, id)?;
        let last: Option<i64> = tx.query_row(
            "SELECT MAX(seq) FROM history WHERE node_id = ?1",
            [id.to_string()],
            |row| row.get(0),
        )?;
        if node.is_none() && last.is_none() {
            return Err(Error::NotFound(*id));
        }
        if version.is_some() && (node.is_some() || last != version) {
            return Err(Error::Invalid(
                "this note changed after the list was read, so it was not erased: look again"
                    .into(),
            ));
        }
        let now = Timestamp::now();
        let prov = provenance_id(&tx, by)?;
        let change = add_change(&tx, now, prov, actions::NODE_PURGE, &id.to_string(), None)?;
        let blobs = if copy {
            crate::replica::erase_copy(&tx, id)?
        } else {
            let blobs = purge_in(&tx, id, node.as_ref())?;
            crate::replica::note_purge(&tx, id, now, by)?;
            blobs
        };
        if !blobs.is_empty() {
            tx.execute(
                "UPDATE changes SET detail = ?2 WHERE id = ?1",
                params![change, serde_json::json!({ "hashes": blobs }).to_string()],
            )?;
        }
        tx.commit()?;
        remove_blob_files(self.path(), &blobs);
        let _ = std::fs::remove_dir_all(self.loro_dir(id));
        self.clear_erased();
        read_change(&self.conn, change)?.ok_or(Error::ChangeNotFound(change))
    }

    /// Undoes a change that attached a file or removed an attachment, or an undo of one.
    fn undo_attachment(
        &mut self,
        id: ChangeId,
        effect: AttachmentEffect,
        by: &Provenance,
    ) -> Result<Change> {
        if let Some(undone_by) = active_undo(&self.conn, id)? {
            return Err(Error::AlreadyUndone {
                change: id,
                undone_by,
            });
        }
        let cannot = |reason: &str| Error::CannotUndo {
            change: id,
            reason: reason.into(),
        };
        let current: Option<String> = self
            .conn
            .query_row(
                "SELECT hash FROM attachments WHERE node_id = ?1 AND name = ?2",
                params![effect.node.to_string(), effect.name],
                |row| row.get(0),
            )
            .optional()?;
        // Undoing an add removes the attachment; undoing a remove adds it back.
        if effect.added {
            if current.as_deref() != Some(effect.hash.as_str()) {
                return Err(cannot(
                    "the attachment is no longer there as it was attached",
                ));
            }
        } else {
            if current.is_some() {
                return Err(cannot("the node has another attachment with that name"));
            }
            if !blob_file_exists(self.path(), &effect.hash) {
                return Err(cannot("the file of the attachment is missing"));
            }
        }
        let now = Timestamp::now();
        let tx = self.conn.transaction()?;
        let prov = provenance_id(&tx, by)?;
        if effect.added {
            remove_attachment(&tx, &effect.node, &effect.name, prov, now)?;
        } else {
            add_attachment(&tx, &effect.node, &effect.name, &effect.hash, prov, now)?;
        }
        let detail = serde_json::json!({ "name": effect.name, "hash": effect.hash }).to_string();
        let change = add_change_with_detail(
            &tx,
            now,
            prov,
            actions::UNDO,
            &effect.node.to_string(),
            Some(id),
            &detail,
        )?;
        tx.commit()?;
        read_change(&self.conn, change)?.ok_or(Error::ChangeNotFound(change))
    }
}

/// What a change did to an attachment: added (`added`) or removed it.
struct AttachmentEffect {
    added: bool,
    node: NodeId,
    name: String,
    hash: String,
}

/// What a change did to an attachment, following undos back to the `attachment.add` or
/// `attachment.remove` they undo, or `None` for any other change.
fn attachment_effect(conn: &Connection, id: ChangeId) -> Result<Option<AttachmentEffect>> {
    let mut flips = false;
    let mut next = id;
    loop {
        let Some(change) = read_change(conn, next)? else {
            return Ok(None);
        };
        let added = match change.action.as_str() {
            actions::ATTACHMENT_ADD => true,
            actions::ATTACHMENT_REMOVE => false,
            actions::UNDO => match change.undoes {
                Some(undone) if undone < next => {
                    flips = !flips;
                    next = undone;
                    continue;
                }
                _ => return Ok(None),
            },
            _ => return Ok(None),
        };
        let field = |key: &str| {
            change
                .detail
                .get(key)
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
        };
        let (Some(name), Some(hash), Ok(node)) =
            (field("name"), field("hash"), NodeId::parse(&change.subject))
        else {
            return Ok(None);
        };
        return Ok(Some(AttachmentEffect {
            added: added != flips,
            node,
            name,
            hash,
        }));
    }
}

/// The blobs a person or an agent took out of a node, whose undo needs them: every change that
/// removed an attachment and was not undone, but for those that discarded it.
pub(crate) fn hashes_removed_by_hand(conn: &Connection) -> Result<BTreeSet<String>> {
    let ids: Vec<ChangeId> = conn
        .prepare(
            "SELECT id FROM changes WHERE action IN (?1, ?2) AND instr(detail, '\"hash\"') > 0",
        )?
        .query_map([actions::ATTACHMENT_REMOVE, actions::UNDO], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut hashes = BTreeSet::new();
    for id in ids {
        let discarded = read_change(conn, id)?
            .is_some_and(|c| c.detail.get("discarded").is_some_and(|d| d == true));
        if !discarded
            && let Some(effect) = attachment_effect(conn, id)?
            && !effect.added
            && active_undo(conn, id)?.is_none()
        {
            hashes.insert(effect.hash);
        }
    }
    Ok(hashes)
}

/// What an undo does to one node.
enum Step {
    /// Put a version back, creating the node again if it does not exist.
    Put {
        node: NodeId,
        content: Content,
        from: i64,
    },
    /// Delete the node, if it exists.
    Delete { node: NodeId },
}

/// Everything an undo will do, worked out before writing.
struct UndoPlan {
    subject: String,
    nodes: Vec<Step>,
    links: Vec<LinkHistoryEntry>,
}

fn plan_undo(conn: &Connection, id: ChangeId, force: bool) -> Result<UndoPlan> {
    let change = read_change(conn, id)?.ok_or(Error::ChangeNotFound(id))?;
    if change.action == actions::PROJECT_MOVE {
        return Err(Error::CannotUndo {
            change: id,
            reason: "a move is undone in both spaces at once, with the space it left and the one \
                     it went to (Space::undo_move, `knode undo`)"
                .into(),
        });
    }
    if change.action == actions::UNDO
        && let Some(undone) = change.undoes
        && read_change(conn, undone)?.is_some_and(|c| c.action == actions::PROJECT_MOVE)
    {
        return Err(Error::CannotUndo {
            change: id,
            reason: "it undid a move; move the project again instead".into(),
        });
    }
    if !UNDOABLE.contains(&change.action.as_str()) {
        return Err(Error::CannotUndo {
            change: id,
            reason: format!(
                "a {} change is not undone; change it again instead",
                change.action
            ),
        });
    }
    if let Some(undone_by) = active_undo(conn, id)? {
        return Err(Error::AlreadyUndone {
            change: id,
            undone_by,
        });
    }
    let versions = query_history(conn, "h.change_id = ?1", [id])?;
    let links = query_link_history(conn, "change_id = ?1", [id])?;

    let mut touched: BTreeSet<String> = versions.iter().map(|v| v.node_id.to_string()).collect();
    for link in &links {
        touched.insert(link.from.to_string());
        touched.insert(link.to.to_string());
    }
    if NodeId::parse(&change.subject).is_ok() {
        touched.insert(change.subject.clone());
    }
    let mut purged = false;
    for node in &touched {
        purged |= conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM changes WHERE subject = ?1 AND action = ?2 AND id > ?3)",
            params![node, actions::NODE_PURGE, id],
            |row| row.get::<_, bool>(0),
        )?;
    }
    if purged || (versions.is_empty() && links.is_empty()) {
        let reason = if purged {
            "the versions it needs were purged"
        } else {
            "it wrote nothing that can be put back"
        };
        return Err(Error::CannotUndo {
            change: id,
            reason: reason.into(),
        });
    }

    // Changes that only undo or redo this one do not count as later work.
    let chain = undo_chain(conn, id)?;
    let mut later = BTreeSet::new();
    let mut nodes = Vec::new();
    let mut seen = BTreeSet::new();
    for version in &versions {
        let node = version.node_id;
        if !seen.insert(node) {
            continue;
        }
        let mine: Vec<&HistoryEntry> = versions.iter().filter(|v| v.node_id == node).collect();
        let (first, last) = (mine[0], mine[mine.len() - 1]);
        let before = query_history(
            conn,
            "h.node_id = ?1 AND h.seq < ?2",
            params![node.to_string(), first.seq],
        )?
        .pop();
        later.extend(later_changes(
            conn,
            "SELECT change_id FROM history WHERE node_id = ?1 AND seq > ?2",
            params![node.to_string(), last.seq],
        )?);
        let step = match before {
            _ if last.op == ChangeOp::Delete => Step::Put {
                node,
                content: Content::of(last),
                from: last.seq,
            },
            Some(before) if before.op != ChangeOp::Delete => Step::Put {
                node,
                content: Content::of(&before),
                from: before.seq,
            },
            _ => {
                // Undoing the create removes the node, with the links made to it later.
                later.extend(later_changes(
                    conn,
                    "SELECT change_id FROM link_history
                     WHERE (source_id = ?1 OR target_id = ?1) AND change_id > ?2",
                    params![node.to_string(), id],
                )?);
                Step::Delete { node }
            }
        };
        nodes.push(step);
    }
    for link in &links {
        later.extend(later_changes(
            conn,
            "SELECT change_id FROM link_history
             WHERE source_id = ?1 AND kind = ?2 AND target_id = ?3 AND seq > ?4",
            params![
                link.from.to_string(),
                link.kind,
                link.to.to_string(),
                link.seq
            ],
        )?);
    }
    let later: Vec<ChangeId> = later.difference(&chain).copied().collect();
    if !later.is_empty() && !force {
        return Err(Error::UndoConflict { change: id, later });
    }
    Ok(UndoPlan {
        subject: change.subject,
        nodes,
        links,
    })
}

/// Writes a version of a node as part of `write`: an update if the node exists, or creates it
/// again with the same id. `rename` rewrites the bodies that link to a restored title.
pub(crate) fn put_version(
    tx: &Transaction<'_>,
    id: &NodeId,
    content: &Content,
    from: i64,
    write: &Write,
    rename: bool,
) -> Result<()> {
    match read_node(tx, id)? {
        Some(current) => {
            let fields = Fields::to(&current, content);
            if fields.is_empty() {
                return Ok(());
            }
            apply_fields(tx, id, &fields, write)?;
            record(
                tx,
                id,
                ChangeOp::Update,
                write.prov,
                write.now,
                write.change,
                Some(from),
            )?;
            finish_rename(tx, id, &current.title, &fields, write, rename)?;
        }
        None => {
            // Read before the new row: the properties its last delete kept.
            let properties = deleted_properties(tx, id)?;
            // The node keeps when and by whom it was first created.
            let created: (i64, i64) = tx
                .query_row(
                    "SELECT changed_at, changed_by FROM history WHERE node_id = ?1
                     ORDER BY seq LIMIT 1",
                    [id.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?
                .unwrap_or((write.now.0, write.prov));
            insert_node(
                tx,
                id,
                content,
                (Timestamp(created.0), created.1),
                write.prov,
                write.now,
            )?;
            write_properties(tx, id, &properties, write.prov, write.now)?;
            crate::replica::restored(tx, id)?;
            record(
                tx,
                id,
                ChangeOp::Create,
                write.prov,
                write.now,
                write.change,
                Some(from),
            )?;
        }
    }
    Ok(())
}

/// Erases a node, its history and everything it left in the space. Returns the blobs to remove.
pub(crate) fn purge_in(
    tx: &Transaction<'_>,
    id: &NodeId,
    node: Option<&Node>,
) -> Result<Vec<String>> {
    if let Some(node) = node {
        tx.execute(
            "INSERT OR IGNORE INTO unresolved_links (source_id, target_key, target)
             SELECT source_id, ?2, ?3 FROM links
             WHERE target_id = ?1 AND kind = ?4 AND source_id <> ?1",
            params![
                id.to_string(),
                knode_md::title_key(&node.title),
                node.title,
                link_kinds::MENTIONS
            ],
        )?;
        tx.execute("DELETE FROM nodes WHERE id = ?1", [id.to_string()])?;
    }
    tx.execute("DELETE FROM history WHERE node_id = ?1", [id.to_string()])?;
    forget_deleted_properties(tx, id)?;
    // The names of its files.
    tx.execute(
        "UPDATE changes SET detail = '{}'
         WHERE subject = ?1 AND substr(action, 1, 11) = 'attachment.'",
        [id.to_string()],
    )?;
    tx.execute(
        "DELETE FROM link_history WHERE source_id = ?1 OR target_id = ?1",
        [id.to_string()],
    )?;
    // Whatever was purged must not stay in the package: its canvas, its positions, its
    // attachments and the files no other node uses.
    purge_node_views(tx, id)?;
    crate::replica::forget_erased(tx, &id.to_string())?;
    purge_node_attachments(tx, id)
}

/// Removes the properties of a purged node from the `detail` of the changes that deleted it.
fn forget_deleted_properties(tx: &Transaction<'_>, id: &NodeId) -> Result<()> {
    let id = id.to_string();
    let found: Vec<(ChangeId, String)> = {
        let mut stmt = tx.prepare("SELECT id, detail FROM changes WHERE instr(detail, ?1) > 0")?;
        let rows = stmt.query_map([format!("\"{id}\"")], |row| Ok((row.get(0)?, row.get(1)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for (change, detail) in found {
        let Ok(mut detail) = serde_json::from_str::<serde_json::Value>(&detail) else {
            continue;
        };
        let Some(kept) = detail
            .get_mut(DELETED_PROPERTIES)
            .and_then(serde_json::Value::as_object_mut)
        else {
            continue;
        };
        if kept.remove(&id).is_none() {
            continue;
        }
        if kept.is_empty() {
            detail.as_object_mut().map(|o| o.remove(DELETED_PROPERTIES));
        }
        tx.execute(
            "UPDATE changes SET detail = ?2 WHERE id = ?1",
            params![change, detail.to_string()],
        )?;
    }
    Ok(())
}

/// Links a node that comes back again to the nodes that are there: every link that went because
/// one of its two ends was deleted, whichever went or came back first. A link someone removed
/// stays removed.
fn put_links_back(tx: &Transaction<'_>, id: &NodeId, write: &Write) -> Result<()> {
    let gone = query_link_history(
        tx,
        "op = 'delete' AND (source_id = ?1 OR target_id = ?1)
         AND seq = (SELECT MAX(l.seq) FROM link_history l
                    WHERE l.source_id = link_history.source_id AND l.kind = link_history.kind
                      AND l.target_id = link_history.target_id)
         AND EXISTS (SELECT 1 FROM history h
                     WHERE h.change_id = link_history.change_id AND h.op = 'delete'
                       AND h.node_id IN (link_history.source_id, link_history.target_id))",
        [id.to_string()],
    )?;
    for entry in gone {
        if !link_exists(tx, &entry.from, &entry.kind, &entry.to)? && both_exist(tx, &entry)? {
            insert_link(tx, &entry.from, &entry.kind, &entry.to, write)?;
        }
    }
    Ok(())
}

fn both_exist(conn: &Connection, link: &LinkHistoryEntry) -> Result<bool> {
    Ok(read_node(conn, &link.from)?.is_some() && read_node(conn, &link.to)?.is_some())
}

/// The undo of `id` that is in effect: an undo of it that has not itself been undone.
pub(crate) fn active_undo(conn: &Connection, id: ChangeId) -> Result<Option<ChangeId>> {
    for undo in undos_of(conn, id)? {
        if active_undo(conn, undo)?.is_none() {
            return Ok(Some(undo));
        }
    }
    Ok(None)
}

/// A change with its undos, the undos of those, and so on.
fn undo_chain(conn: &Connection, id: ChangeId) -> Result<BTreeSet<ChangeId>> {
    let mut chain = BTreeSet::from([id]);
    let mut open = vec![id];
    while let Some(next) = open.pop() {
        for undo in undos_of(conn, next)? {
            if chain.insert(undo) {
                open.push(undo);
            }
        }
    }
    Ok(chain)
}

fn undos_of(conn: &Connection, id: ChangeId) -> Result<Vec<ChangeId>> {
    let mut stmt = conn.prepare_cached(
        "SELECT id FROM changes WHERE undoes = ?1 AND action = 'undo' ORDER BY id",
    )?;
    let rows = stmt.query_map([id], |row| row.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn later_changes<P: rusqlite::Params>(
    conn: &Connection,
    sql: &str,
    params: P,
) -> Result<Vec<ChangeId>> {
    let mut stmt = conn.prepare_cached(sql)?;
    let rows = stmt.query_map(params, |row| row.get::<_, Option<ChangeId>>(0))?;
    let ids: Vec<Option<ChangeId>> = rows.collect::<rusqlite::Result<_>>()?;
    Ok(ids.into_iter().flatten().collect())
}

/// Reads a change, or `None` if no change has this id.
pub(crate) fn read_change(conn: &Connection, id: ChangeId) -> Result<Option<Change>> {
    Ok(query_changes(conn, "c.id = ?1", [id])?.pop())
}

fn query_changes<P: rusqlite::Params>(
    conn: &Connection,
    tail: &str,
    params: P,
) -> Result<Vec<Change>> {
    let sql = format!(
        "SELECT {CHANGE_COLUMNS} FROM changes c JOIN provenance p ON p.id = c.changed_by
         WHERE {tail}"
    );
    let mut stmt = conn.prepare_cached(&sql)?;
    let rows = stmt.query_map(params, change_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn change_row(row: &Row<'_>) -> rusqlite::Result<Change> {
    let detail: String = row.get(9)?;
    Ok(Change {
        id: row.get(0)?,
        changed_at: Timestamp(row.get(1)?),
        changed_by: provenance(row, 2)?,
        action: row.get(6)?,
        subject: row.get(7)?,
        undoes: row.get(8)?,
        detail: serde_json::from_str(&detail)
            .unwrap_or_else(|_| serde_json::Value::Object(Default::default())),
    })
}

/// The links a change made or removed by hand, in order.
pub(crate) fn link_history_of(
    conn: &Connection,
    change: ChangeId,
) -> Result<Vec<LinkHistoryEntry>> {
    query_link_history(conn, "change_id = ?1", [change])
}

fn query_link_history<P: rusqlite::Params>(
    conn: &Connection,
    filter: &str,
    params: P,
) -> Result<Vec<LinkHistoryEntry>> {
    let sql = format!(
        "SELECT seq, change_id, op, source_id, kind, target_id FROM link_history
         WHERE {filter} ORDER BY seq"
    );
    let mut stmt = conn.prepare_cached(&sql)?;
    let rows = stmt.query_map(params, |row| {
        Ok(LinkHistoryEntry {
            seq: row.get(0)?,
            change_id: row.get(1)?,
            op: ChangeOp::parse(&row.get::<_, String>(2)?),
            from: node_id(row, 3)?,
            kind: row.get(4)?,
            to: node_id(row, 5)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}
