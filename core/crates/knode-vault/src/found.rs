//! The notes already on this machine that Knode can bring in, for the first run to offer. It only
//! looks where apps say they keep them: no folder of the person's is searched or read.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::claude_memory;

/// What kind of notes were found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FoundKind {
    /// A vault in Obsidian's own list, for the guided import.
    ObsidianVault,
    /// The memory Claude Code keeps for each folder, for
    /// [`import_claude_code_memory`](claude_memory::import_claude_code_memory).
    ClaudeCodeMemory,
}

/// Notes on this machine that can be brought in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Found {
    /// What they are.
    pub kind: FoundKind,
    /// The name of the vault, or of the app.
    pub name: String,
    /// The vault, or Claude Code's `projects` folder.
    pub path: PathBuf,
    /// How many notes there are, when counting them opens none of the person's folders.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<usize>,
}

/// The notes found on this machine, from the environment `var` reads: Obsidian's vaults, the one
/// opened last first, then Claude Code's memory.
pub fn found(var: impl Fn(&str) -> Option<OsString>) -> Vec<Found> {
    let mut all = Vec::new();
    if let Some(list) = obsidian_list(&var) {
        all.extend(vaults(&fs::read_to_string(list).unwrap_or_default()));
    }
    if let Some(projects) = claude_memory::default_location(&var) {
        let notes = memory_notes(&projects);
        if notes > 0 {
            all.push(Found {
                kind: FoundKind::ClaudeCodeMemory,
                name: "Claude Code".into(),
                path: projects,
                notes: Some(notes),
            });
        }
    }
    all
}

/// The file where Obsidian lists its vaults.
fn obsidian_list(var: &impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let set = |name: &str| var(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let data = if cfg!(target_os = "macos") {
        set("HOME")?.join("Library/Application Support")
    } else {
        set("XDG_CONFIG_HOME").or_else(|| set("HOME").map(|h| h.join(".config")))?
    };
    Some(data.join("obsidian/obsidian.json"))
}

/// The vaults in the text of Obsidian's list that are still there. A list that cannot be read has
/// none.
fn vaults(text: &str) -> Vec<Found> {
    let list: Value = serde_json::from_str(text).unwrap_or_default();
    let mut vaults: Vec<(u64, PathBuf)> = list
        .get("vaults")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(_, vault)| {
            let path = PathBuf::from(vault.get("path")?.as_str()?);
            let opened = vault.get("ts").and_then(Value::as_u64).unwrap_or(0);
            (path.is_absolute() && path.is_dir()).then_some((opened, path))
        })
        .collect();
    vaults.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    vaults
        .into_iter()
        .map(|(_, path)| Found {
            kind: FoundKind::ObsidianVault,
            name: path
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
            path,
            notes: None,
        })
        .collect()
}

/// How many notes the import of Claude Code's memory would read: it leaves out indexes and links.
fn memory_notes(projects: &Path) -> usize {
    let entries = |dir: &Path| {
        fs::read_dir(dir)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .collect::<Vec<_>>()
    };
    let is_dir = |path: &Path| fs::symlink_metadata(path).is_ok_and(|m| m.is_dir());
    entries(projects)
        .iter()
        .filter(|folder| !folder.file_name().to_string_lossy().starts_with('.'))
        .filter(|folder| is_dir(&folder.path()))
        .map(|folder| folder.path().join("memory"))
        .filter(|memory| is_dir(memory))
        .flat_map(|memory| entries(&memory))
        .filter(|file| {
            let name = file.file_name();
            let name = name.to_string_lossy();
            !name.starts_with('.')
                && name.ends_with(".md")
                && name != claude_memory::INDEX_FILE
                && file.file_type().is_ok_and(|t| t.is_file())
        })
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_obsidian_vaults_and_claude_code_memory() {
        let home = tempfile::tempdir().unwrap();
        let var = |name: &str| (name == "HOME").then(|| home.path().as_os_str().to_owned());
        assert_eq!(found(var), []);

        let (old, new) = (home.path().join("Old"), home.path().join("Notes"));
        fs::create_dir_all(&old).unwrap();
        fs::create_dir_all(&new).unwrap();
        let list = obsidian_list(&var).unwrap();
        fs::create_dir_all(list.parent().unwrap()).unwrap();
        let text = serde_json::json!({ "vaults": {
            "a": { "path": old, "ts": 1 },
            "b": { "path": new, "ts": 2, "open": true },
            "c": { "path": home.path().join("Deleted"), "ts": 3 },
        }});
        fs::write(&list, text.to_string()).unwrap();
        let memory = home.path().join(".claude/projects/-code-site/memory");
        fs::create_dir_all(&memory).unwrap();
        fs::write(memory.join(claude_memory::INDEX_FILE), "- [A](a.md)").unwrap();

        // An index alone is no memory.
        let names = |all: &[Found]| all.iter().map(|f| f.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&found(var)), ["Notes", "Old"]);

        fs::write(memory.join("a.md"), "a").unwrap();
        let all = found(var);
        assert_eq!(names(&all), ["Notes", "Old", "Claude Code"]);
        assert_eq!(all[2].notes, Some(1));
        assert_eq!(all[0].path, new);

        // A list that cannot be read offers no vault.
        fs::write(&list, "{").unwrap();
        assert_eq!(names(&found(var)), ["Claude Code"]);
    }
}
