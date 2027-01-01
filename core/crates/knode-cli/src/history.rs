//! `knode history`, `knode undo`, `knode restore` and `knode delete`: the changes of a space,
//! through Knode Service or the space opened directly.

use std::collections::HashMap;
use std::io::{BufRead, IsTerminal, Write};
use std::path::Path;

use anyhow::{Result, anyhow, bail};
use knode_format::{ActorKind, Change, ChangeId, HistoryEntry, NodeId, Provenance, actions};
use knode_mcp::{Backend, BackendError};

/// A node by id, even a deleted one, or by its exact title.
pub fn resolve(backend: &dyn Backend, node: &str) -> Result<NodeId> {
    let node = node.trim();
    if let Ok(id) = NodeId::parse(node) {
        return Ok(id);
    }
    match backend.find_by_title(node)?.first() {
        Some(found) => Ok(found.id),
        None => bail!("no node has the id or title \"{node}\"; `knode search` finds it"),
    }
}

/// Who made each change, in a space shared with other people.
pub type Names = HashMap<ChangeId, String>;

fn who(by: &Provenance) -> String {
    format!("{} ({})", by.actor, by.kind.as_str())
}

/// A node's title for a change subject, a view's name, or the subject itself.
fn subject(backend: &dyn Backend, change: &Change) -> Result<String> {
    if change.subject.is_empty() {
        return Ok(String::new());
    }
    // An agent has an id of its own too, which says nothing to a person.
    if change.action.starts_with("grant.") || change.action.starts_with("agent.") {
        return Ok(String::new());
    }
    // A view has an id of its own, which looks like a node's.
    if change.action.starts_with("view.") {
        let view = backend
            .views()?
            .into_iter()
            .find(|v| v.id == change.subject);
        return Ok(match view {
            Some(view) => format!("\"{}\"", view.name),
            None => format!("{} (deleted)", change.subject),
        });
    }
    Ok(match NodeId::parse(&change.subject) {
        Ok(id) => match backend.get_node(&id)? {
            Some(node) => format!("\"{}\"", node.title),
            None => format!("{id} (deleted)"),
        },
        Err(_) => change.subject.clone(),
    })
}

/// Prints the changes of the space, or of one node with the versions they wrote.
///
/// `names` says who else made some of them, in a space shared with other people.
pub fn history(
    backend: &dyn Backend,
    node: Option<&str>,
    limit: usize,
    json: bool,
    names: &dyn Fn(&[ChangeId]) -> Names,
) -> Result<()> {
    let limit = limit.clamp(1, 1000);
    let Some(node) = node else {
        let changes = backend.changes(limit, None)?;
        if json {
            println!("{}", serde_json::to_string_pretty(&changes)?);
            return Ok(());
        }
        if changes.is_empty() {
            println!("No changes yet.");
            return Ok(());
        }
        let names = names(&changes.iter().map(|c| c.id).collect::<Vec<_>>());
        for change in &changes {
            print_change(change, &subject(backend, change)?, None, &names);
        }
        return Ok(());
    };
    let id = resolve(backend, node)?;
    let changes = backend.changes_of(&id.to_string(), limit)?;
    let versions = backend.history(&id)?;
    if json {
        let out = serde_json::json!({ "node": id, "changes": changes, "versions": versions });
        println!("{}", serde_json::to_string_pretty(&out)?);
        return Ok(());
    }
    if changes.is_empty() && versions.is_empty() {
        bail!("node {id} has no history");
    }
    let title = match backend.get_node(&id)? {
        Some(node) => format!("\"{}\"", node.title),
        None => match versions.last() {
            Some(last) => format!("\"{}\" (deleted)", last.title),
            None => "(purged)".to_string(),
        },
    };
    println!("{title}  {id}");
    let names = names(&changes.iter().map(|c| c.id).collect::<Vec<_>>());
    for change in &changes {
        let mine: Vec<&HistoryEntry> = versions
            .iter()
            .filter(|v| v.change_id == Some(change.id) && v.node_id == id)
            .collect();
        if change.action == knode_format::actions::PROJECT_MOVE && mine.len() > 1 {
            // A move brings every version, each with who made it and when.
            print_change(change, "", None, &names);
            for version in mine.iter().rev() {
                println!(
                    "      version {:<6} {}  {:<6} by {}",
                    version.seq,
                    crate::local_time(version.changed_at),
                    format!("{:?}", version.op).to_lowercase(),
                    who(&version.changed_by)
                );
            }
        } else {
            print_change(change, "", mine.last().copied(), &names);
        }
    }
    if changes.len() == limit {
        println!("(the latest {limit}; -n shows more)");
    }
    println!(
        "Undo a change with `knode undo <change>`; put the node back to a version with \
         `knode restore {id} <version>`."
    );
    Ok(())
}

fn print_change(change: &Change, subject: &str, version: Option<&HistoryEntry>, names: &Names) {
    let mut line = format!(
        "  change {:<6} {}  {:<12}",
        change.id,
        crate::local_time(change.changed_at),
        change.action
    );
    if !subject.is_empty() {
        line.push_str(&format!(" {subject}"));
    }
    let mut line = line.trim_end().to_string();
    let by = &change.changed_by;
    line.push_str(&match (names.get(&change.id), by.kind) {
        // The name a change gives itself is whatever its device wrote.
        (Some(name), ActorKind::Person) => format!("  by {name} ({})", by.kind.as_str()),
        (Some(name), _) => format!("  by {}, of {name}", who(by)),
        (None, _) => format!("  by {}", who(by)),
    });
    if let Some(version) = version {
        line.push_str(&format!("  version {}", version.seq));
    }
    if let Some(undoes) = change.undoes {
        line.push_str(&format!("  (undoes change {undoes})"));
    }
    println!("{line}");
}

/// Undoes a change, as the person using the command.
pub fn undo(backend: &dyn Backend, change: ChangeId, force: bool, by: &Provenance) -> Result<()> {
    let Some(detail) = backend.change(change)? else {
        bail!("there is no change {change}; `knode history` lists them");
    };
    let undo = backend.undo(change, force, by).map_err(|e| match e {
        BackendError::Invalid(message) if message.contains("would overwrite later changes") => {
            anyhow!(
                "{message}\nThose changes are lost if you undo it: check them with `knode \
                 history`, then run `knode undo {change} --force` to undo it anyway."
            )
        }
        other => other.into(),
    })?;
    let what = subject(backend, &detail.change)?;
    let what = if what.is_empty() {
        String::new()
    } else {
        format!(" of {what}")
    };
    println!(
        "Undid change {change} ({}{what}). The undo is change {}; `knode undo {}` redoes it.",
        detail.change.action, undo.id, undo.id
    );
    Ok(())
}

/// Puts a node back to one of its versions, or recovers it after a delete.
pub fn restore(backend: &dyn Backend, node: &str, version: i64, by: &Provenance) -> Result<()> {
    let id = resolve(backend, node)?;
    let was_deleted = backend.get_node(&id)?.is_none();
    let node = backend.restore(&id, version, by)?;
    if was_deleted {
        println!(
            "Recovered \"{}\" ({id}) from version {version}.",
            node.title
        );
    } else {
        println!("Restored \"{}\" ({id}) to version {version}.", node.title);
    }
    Ok(())
}

/// Prints the nodes in Recently Deleted, most recently deleted first.
pub fn deleted(backend: &dyn Backend, limit: usize, json: bool) -> Result<()> {
    let nodes = backend.deleted_nodes(limit)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&nodes)?);
        return Ok(());
    }
    if nodes.is_empty() {
        println!("Nothing deleted.");
        return Ok(());
    }
    for node in &nodes {
        let date = node.deleted_at.to_string();
        let mut line = format!(
            "  {}  deleted {}  \"{}\"",
            node.id,
            date[..16].replace('T', " "),
            node.title
        );
        if let Some(until) = node.until {
            line.push_str(&format!(
                "  (erased on another device; here until {})",
                &until.to_string()[..10]
            ));
        }
        println!("{line}");
    }
    if nodes.len() == limit {
        println!("(the latest {limit}; -n shows more)");
    }
    println!("`knode restore <node>` brings one back.");
    Ok(())
}

/// Brings a node back from Recently Deleted, by id or title, as it was.
pub fn bring_back(backend: &dyn Backend, node: &str, by: &Provenance) -> Result<()> {
    let node = node.trim();
    let all = backend.deleted_nodes(knode_service::protocol::MAX_LIMIT)?;
    let id = NodeId::parse(node).ok();
    let mut found: Vec<_> = all
        .iter()
        .filter(|d| match &id {
            Some(id) => d.id == *id,
            None => knode_md::title_key(&d.title) == knode_md::title_key(node),
        })
        .collect();
    if found.len() > 1 {
        let ids: Vec<String> = found.iter().map(|d| format!("  {}", d.id)).collect();
        bail!(
            "{} deleted notes have the title \"{node}\"; bring one back by its id:\n{}",
            found.len(),
            ids.join("\n")
        );
    }
    let Some(found) = found.pop() else {
        bail!(
            "no deleted note has the id or title \"{node}\": `knode deleted` lists them. To put \
             back an earlier version of a note, add its version from `knode history`"
        );
    };
    let node = backend.restore(&found.id, found.version, by)?;
    println!("Brought back \"{}\" ({}).", node.title, node.id);
    Ok(())
}

/// Deletes a node as the person using the command, after asking unless `yes`.
pub fn delete(
    backend: &dyn Backend,
    space: &Path,
    node: &str,
    yes: bool,
    by: &Provenance,
) -> Result<()> {
    let reference = node.trim();
    let found = match NodeId::parse(reference) {
        Ok(id) => backend.get_node(&id)?.map(|node| (id, node.title)),
        Err(_) => {
            let same = backend.find_by_title(reference)?;
            if same.len() > 1 {
                let ids: Vec<String> = same.iter().map(|n| format!("  {}", n.id)).collect();
                bail!(
                    "{} notes have the title \"{reference}\"; delete one by its id:\n{}",
                    same.len(),
                    ids.join("\n")
                );
            }
            same.into_iter().next().map(|n| (n.id, n.title))
        }
    };
    let Some((id, title)) = found else {
        bail!("no node has the id or title \"{reference}\"; `knode search` finds it");
    };
    let links = backend.links_from(&id)?.len() + backend.backlinks(&id)?.len();
    if !yes && !confirm(&title, id, links)? {
        println!("Nothing was deleted.");
        return Ok(());
    }
    backend.delete_node(&id, by)?;
    let change = backend
        .changes_of(&id.to_string(), 1)?
        .into_iter()
        .next()
        .filter(|c| c.action == actions::NODE_DELETE);
    match change {
        Some(change) => println!(
            "Deleted \"{title}\" ({id}). `knode undo {}` brings it back with its links.",
            change.id
        ),
        None => println!("Deleted \"{title}\" ({id})."),
    }
    crate::team::say_links_showing(space, &id);
    Ok(())
}

/// Asks on the terminal before a delete. Without a terminal, refuses: pass --yes.
fn confirm(title: &str, id: NodeId, links: usize) -> Result<bool> {
    let stdin = std::io::stdin();
    if !stdin.is_terminal() {
        bail!("not deleting \"{title}\" without asking; pass --yes to delete it");
    }
    let links = match links {
        0 => String::new(),
        1 => " and its link".to_string(),
        n => format!(" and its {n} links"),
    };
    print!("Delete \"{title}\" ({id}){links}? It can be undone with `knode undo`. [y/N] ");
    std::io::stdout().flush()?;
    let mut answer = String::new();
    stdin.lock().read_line(&mut answer)?;
    Ok(matches!(answer.trim().to_lowercase().as_str(), "y" | "yes"))
}
