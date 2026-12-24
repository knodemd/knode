//! What this device knows of the read-only links it made: the server only has their ids. It tells
//! which ones still show something that was deleted here, and ends those that show a note a
//! person erased for good, as soon as the server answers.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use knode_format::{NodeId, Space};
use knode_sync::links::{LinkScope, NewLink};
use knode_sync::{SharedLink, SyncError, TransportError};
use serde::{Deserialize, Serialize};

use super::{Account, Lane, now_ms, teams};
use crate::protocol::RpcError;
use crate::sync::{Held, Shared};
use crate::team::{LinkOver, LinkShows, NewNoteLink, NoteLink, SpaceLinkContents};

/// How long a link that was ended because of a note stays in the list, in seconds.
const TOLD: i64 = 30 * 24 * 60 * 60;

/// A link made on this device.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(in crate::sync) struct KeptLink {
    id: String,
    #[serde(default = "one_note")]
    shows: LinkShows,
    title: String,
    space: PathBuf,
    /// The id of that space: another may be at the path one day.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    space_id: Option<String>,
    /// Other spaces where something it shows is or was: a project that moves keeps its nodes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    places: Vec<PathBuf>,
    /// The note or the project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    node: Option<NodeId>,
    /// Every node it shows.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    nodes: Vec<NodeId>,
    #[serde(default)]
    created_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expires_at: Option<i64>,
    /// A note it shows was erased for good, so the link ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    over: Option<Over>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct Over {
    at: i64,
    /// Whether the server deleted it.
    ended: bool,
}

fn one_note() -> LinkShows {
    LinkShows::Note
}

impl KeptLink {
    fn shown(&self) -> &[NodeId] {
        match (&self.nodes[..], self.shows, &self.node) {
            ([], LinkShows::Note, Some(note)) => std::slice::from_ref(note),
            (nodes, _, _) => nodes,
        }
    }

    fn is_of(&self, id: &str, path: &Path) -> bool {
        match &self.space_id {
            Some(of) => of == id,
            None => self.space == path,
        }
    }

    /// Which of these nodes are in no space this device knows of. One that moved is where it went.
    fn nowhere(&self, nodes: Vec<NodeId>, but: &str) -> Vec<NodeId> {
        let mut left = nodes;
        for path in std::iter::once(&self.space).chain(&self.places) {
            if left.is_empty() {
                break;
            }
            let Ok(space) = Space::open(path) else {
                continue;
            };
            if space.manifest().id == but {
                continue;
            }
            if let Ok(gone) = space.gone(&left) {
                left.retain(|id| gone.deleted.contains(id) || gone.erased.contains(id));
            }
        }
        left
    }

    fn works(&self) -> bool {
        self.over.is_none() && self.expires_at.is_none_or(|at| at > now())
    }

    fn is_ending(&self) -> bool {
        self.over.is_some_and(|over| !over.ended)
    }

    fn told(&self, carrier: &str, deleted: bool) -> NoteLink {
        NoteLink {
            id: self.id.clone(),
            carrier: carrier.to_owned(),
            shows: Some(self.shows),
            title: Some(self.title.clone()),
            space: Some(self.space.clone()),
            node: self.node,
            deleted,
            over: self.over.map(|over| match over.ended {
                true => LinkOver::Ended,
                false => LinkOver::Ending,
            }),
            created_at: self.created_at,
            expires_at: self.expires_at,
            unchecked: None,
        }
    }
}

fn now() -> i64 {
    now_ms() / 1000
}

impl Held {
    fn made_here(&self) -> impl Iterator<Item = &KeptLink> {
        self.links.iter().chain(&self.space_links)
    }

    pub(in crate::sync) fn made_link(&self, id: &str) -> bool {
        self.made_here().any(|link| link.id == id)
    }

    /// How many links made here work, with those that wait to end: whoever has one opens it.
    pub(in crate::sync) fn links_left(&self) -> usize {
        let works = |link: &&KeptLink| link.works() || link.is_ending();
        self.made_here().filter(works).count()
    }

    fn keep_link(&mut self, link: KeptLink) {
        match link.node {
            Some(_) => self.links.push(link),
            None => self.space_links.push(link),
        }
    }

    fn change_links(&mut self, change: impl Fn(&mut KeptLink)) {
        let all = self.links.iter_mut().chain(&mut self.space_links);
        all.for_each(change);
    }

    fn forget_links(&mut self, forget: impl Fn(&KeptLink) -> bool) {
        self.links.retain(|link| !forget(link));
        self.space_links.retain(|link| !forget(link));
    }
}

impl Shared {
    /// Notes which links show a node that was erased for good in a space, whatever server they
    /// are on and whatever space they were made from: nodes move. Whether there is any new.
    pub(in crate::sync) fn end_links_of_erased(&self, space: &Space) -> Result<bool, RpcError> {
        let id = &space.manifest().id;
        let mut any = false;
        for held in self.file().map_or(Vec::new(), |file| file.carriers) {
            let (mut over, mut moved) = (Vec::new(), Vec::new());
            for link in held.made_here().filter(|link| link.over.is_none()) {
                let shown = link.shown();
                let gone = space.gone(shown)?;
                let here = gone.deleted.len() + gone.erased.len() < shown.len();
                if here
                    && !link.is_of(id, space.path())
                    && !link.places.contains(&space.path().into())
                {
                    moved.push(link.id.clone());
                }
                if !gone.erased.is_empty() && !link.nowhere(gone.erased, id).is_empty() {
                    over.push(link.id.clone());
                }
            }
            if over.is_empty() && moved.is_empty() {
                continue;
            }
            any |= !over.is_empty();
            let ending = Over {
                at: now(),
                ended: false,
            };
            self.change(&held.id, |held| {
                held.change_links(|link| {
                    if moved.contains(&link.id) {
                        link.places.push(space.path().to_owned());
                    }
                    if over.contains(&link.id) {
                        link.over = Some(ending);
                    }
                });
            })?;
        }
        Ok(any)
    }

    /// The spaces with something that the links made here show.
    pub(in crate::sync) fn spaces_of_links(&self) -> BTreeSet<PathBuf> {
        let carriers = self.file().map_or(Vec::new(), |file| file.carriers);
        let links = carriers.iter().flat_map(Held::made_here);
        let paths = links.flat_map(|link| std::iter::once(&link.space).chain(&link.places));
        paths.cloned().collect()
    }

    /// The links made here that show a node now, as far as this device knows.
    pub(in crate::sync) fn links_showing(&self, node: &NodeId) -> Vec<NoteLink> {
        let carriers = self.file().map_or(Vec::new(), |file| file.carriers);
        let mut found = Vec::new();
        for held in &carriers {
            let links = held
                .made_here()
                .filter(|link| link.works() && link.shown().contains(node));
            found.extend(links.map(|link| link.told(&held.id, false)));
        }
        found
    }
}

impl Lane {
    pub(in crate::sync) fn share(
        self: &Arc<Self>,
        path: &Path,
        node: NodeId,
        expires_in: Option<i64>,
    ) -> Result<NewNoteLink, RpcError> {
        let account = self.account()?;
        // The note need not be in a space that syncs: the link holds a copy of its text.
        let space = Space::open(path)?;
        let title = space
            .get_node(&node)?
            .ok_or(knode_format::Error::NotFound(node))?
            .title;
        let made = account
            .engine()?
            .share_note(&space, &*account.transport, &node, expires_in)?;
        let of = (LinkShows::Note, Some(node), title);
        self.keep_link(&space, path, of, made, expires_in)
    }

    pub(in crate::sync) fn share_space(
        self: &Arc<Self>,
        path: &Path,
        scope: &LinkScope,
        agreed: &str,
        expires_in: Option<i64>,
    ) -> Result<(NewNoteLink, SpaceLinkContents), RpcError> {
        let account = self.account()?;
        let space = Space::open(path)?;
        let engine = account.engine()?;
        let (made, contents) =
            engine.share_space(&space, &*account.transport, scope, agreed, expires_in)?;
        let shows = match scope.project {
            Some(_) => LinkShows::Project,
            None => LinkShows::Space,
        };
        let of = (shows, scope.project, contents.name.clone());
        let made = self.keep_link(&space, path, of, made, expires_in)?;
        Ok((made, contents.into()))
    }

    fn keep_link(
        &self,
        space: &Space,
        path: &Path,
        (shows, node, title): (LinkShows, Option<NodeId>, String),
        made: NewLink,
        expires_in: Option<i64>,
    ) -> Result<NewNoteLink, RpcError> {
        let kept = KeptLink {
            id: made.id.clone(),
            shows,
            title,
            space: path.to_owned(),
            space_id: Some(space.manifest().id.clone()),
            places: Vec::new(),
            node,
            nodes: made.shown,
            created_at: now(),
            expires_at: expires_in.map(|s| now().saturating_add(s)),
            over: None,
        };
        self.shared.change(&self.id, |held| held.keep_link(kept))?;
        // Something may have been erased while the server answered.
        if self.shared.end_links_of_erased(space)? {
            self.try_now();
        }
        Ok(NewNoteLink {
            id: made.id,
            link: made.link,
        })
    }

    /// The links that work, and those that ended because of a note that was erased. When the
    /// server cannot be asked, those made here, as this device knows them.
    pub(crate) fn shared(self: &Arc<Self>) -> Result<Vec<NoteLink>, RpcError> {
        for path in self.shared.spaces_of_links() {
            if let Ok(space) = Space::open(&path) {
                let _ = self.shared.end_links_of_erased(&space);
            }
        }
        let before = self.shared.held(&self.id);
        // Links outlive what they show, and the person should know.
        let is_deleted = |link: &KeptLink| match Space::open(&link.space) {
            Ok(space) if link.is_of(&space.manifest().id, space.path()) => {
                space.gone(link.shown()).is_ok_and(|gone| {
                    let missing = [gone.deleted, gone.erased].concat();
                    !link.nowhere(missing, &space.manifest().id).is_empty()
                })
            }
            Err(_) if link.space.exists() => false,
            _ => !link.nowhere(link.shown().to_vec(), "").is_empty(),
        };
        let links = before.iter().flat_map(Held::made_here);
        let deleted: Vec<&String> = links.filter(|l| is_deleted(l)).map(|l| &l.id).collect();
        let found = match self.account().and_then(|account| self.ask_shared(&account)) {
            Ok(found) => found,
            Err(e) => {
                let kept = self.shared.held(&self.id);
                let known: Vec<NoteLink> = kept
                    .iter()
                    .flat_map(Held::made_here)
                    .filter(|link| link.over.is_some() || link.works())
                    .map(|link| NoteLink {
                        unchecked: Some(e.message.clone()),
                        ..link.told(&self.id, deleted.contains(&&link.id))
                    })
                    .collect();
                return if known.is_empty() { Err(e) } else { Ok(known) };
            }
        };
        let there = |id: &str| found.iter().any(|link| link.id == id);
        let kept = self.shared.held(&self.id);
        // Those that ended by themselves or from another device, and those told long enough. One
        // made while the server answered is not in `before`.
        let done = |link: &KeptLink| match link.over {
            Some(over) => over.ended && over.at < now() - TOLD,
            None => before.iter().any(|b| b.made_link(&link.id)) && !there(&link.id),
        };
        if kept.iter().flat_map(Held::made_here).any(done) {
            self.shared
                .change(&self.id, |held| held.forget_links(done))?;
        }
        let kept: Vec<&KeptLink> = kept.iter().flat_map(Held::made_here).collect();
        let ended = kept.iter().filter(|link| {
            link.over.is_some_and(|over| over.ended) && !done(link) && !there(&link.id)
        });
        let ended: Vec<NoteLink> = ended.map(|link| link.told(&self.id, false)).collect();
        let working = found.iter().map(|link| {
            let known = kept.iter().find(|k| k.id == link.id);
            let known = known.map(|k| k.told(&self.id, deleted.contains(&&k.id)));
            NoteLink {
                created_at: link.created_at,
                expires_at: link.expires_at,
                ..known.unwrap_or_else(|| NoteLink {
                    id: link.id.clone(),
                    carrier: self.id.clone(),
                    shows: None,
                    title: None,
                    space: None,
                    node: None,
                    deleted: false,
                    over: None,
                    created_at: 0,
                    expires_at: None,
                    unchecked: None,
                })
            }
        });
        Ok(working.chain(ended).collect())
    }

    /// Asks the server for the links that work, after ending those that should not. What cannot
    /// end now is told as such, and tried again.
    fn ask_shared(&self, account: &Account) -> Result<Vec<SharedLink>, RpcError> {
        let _ = self.end_links(account);
        let found = teams(account)?.shared()?;
        let held = self.shared.held(&self.id);
        let wrong = |link: &KeptLink| {
            link.over.is_some_and(|over| over.ended) && found.iter().any(|f| f.id == link.id)
        };
        if !held.iter().flat_map(Held::made_here).any(wrong) {
            return Ok(found);
        }
        // It was taken for ended, and the server still has it.
        self.shared.change(&self.id, |held| {
            held.change_links(|link| {
                if wrong(link) {
                    link.over = link.over.map(|over| Over {
                        ended: false,
                        ..over
                    });
                }
            });
        })?;
        if self.end_links(account).is_err() {
            self.try_links();
        }
        Ok(teams(account)?.shared()?)
    }

    /// Ends a link, or takes one that ended already off the list. It leaves the list only when
    /// the server says that it does not have it.
    pub(crate) fn unshare(self: &Arc<Self>, id: &str) -> Result<(), RpcError> {
        let held = self.shared.held(&self.id);
        let known = held
            .iter()
            .flat_map(Held::made_here)
            .find(|link| link.id == id);
        let account = self.account()?;
        match teams(&account)?.unshare(id) {
            Err(TransportError::NotFound) if known.is_some() => {}
            done => done?,
        }
        self.shared
            .change(&self.id, |held| held.forget_links(|link| link.id == id))
    }

    pub(in crate::sync) fn has_ending_links(&self) -> bool {
        let held = self.shared.held(&self.id);
        held.iter()
            .flat_map(Held::made_here)
            .any(KeptLink::is_ending)
    }

    /// Before this carrier goes: ends what waits to end, and counts the links made here that go
    /// on.
    pub(in crate::sync) fn settle_links(self: &Arc<Self>) -> usize {
        if self.has_ending_links() {
            let _ = self.account().and_then(|account| self.end_links(&account));
        }
        let held = self.shared.held(&self.id);
        held.map_or(0, |held| held.links_left())
    }

    /// Ends on the server the links that show a note that was erased for good. The first thing
    /// that fails is the answer; those left stay for later.
    pub(in crate::sync) fn end_links(&self, account: &Account) -> Result<(), RpcError> {
        let held = self.shared.held(&self.id);
        for link in held.iter().flat_map(Held::made_here) {
            if !link.is_ending() {
                continue;
            }
            match teams(account)?.unshare(&link.id) {
                Ok(()) | Err(TransportError::NotFound) => {}
                Err(e) => return Err(SyncError::from(e).into()),
            }
            self.shared.change(&self.id, |held| {
                held.change_links(|kept| {
                    if kept.id == link.id {
                        kept.over = kept.over.map(|over| Over {
                            ended: true,
                            ..over
                        });
                    }
                });
            })?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `KeptLink` as the first version with links reads it.
    #[derive(Deserialize)]
    struct Before {
        #[allow(dead_code)]
        links: Vec<BeforeLink>,
    }

    #[derive(Deserialize)]
    #[allow(dead_code)]
    struct BeforeLink {
        id: String,
        title: String,
        space: PathBuf,
        node: NodeId,
    }

    #[test]
    fn an_older_version_reads_the_file_and_its_links_are_read() {
        let old = r#"{ "id": "c", "kind": "cloud", "url": "https://a.example", "device": "d",
            "links": [{ "id": "one", "title": "Plums", "space": "/a.knode",
                        "node": "01JZN0TE000000000000000000" }] }"#;
        let mut held: Held = serde_json::from_str(old).unwrap();
        let note: NodeId = "01JZN0TE000000000000000000".parse().unwrap();
        assert_eq!(held.links[0].shown(), [note]);
        assert!(held.links[0].is_of("any", Path::new("/a.knode")));

        let whole = KeptLink {
            id: "whole".into(),
            shows: LinkShows::Space,
            node: None,
            nodes: vec![note],
            space_id: Some("s".into()),
            ..held.links[0].clone()
        };
        held.keep_link(whole);
        assert!(held.made_link("whole") && held.made_link("one"));
        let text = serde_json::to_string(&held).unwrap();
        assert!(!text.contains("null"), "{text}");
        let before: Before = serde_json::from_str(&text).unwrap();
        assert_eq!(before.links.len(), 1);
        let held: Held = serde_json::from_str(&text).unwrap();
        assert_eq!(held.made_here().count(), 2);
    }
}
