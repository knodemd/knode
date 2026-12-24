//! `knode connect <agent> --check`: which space an agent's MCP settings make it use, and whether
//! that is the space a project's conversations go to. Reads the agent's settings, the folders of
//! the spaces and the agent's grants; changes nothing, and never gives the agent access.
//!
//! A project folder routes capture: it says which space a project's conversations go to. An
//! agent whose settings name a space (`--space`, or `KNODE_SPACE` in their environment) saves
//! there wherever it works. One that names none follows the default space, and in a project
//! folder saves to that folder's space when it may write there (decision 0017).

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Result;
use knode_config::{Config, Paths};
use knode_format::{GrantLevel, Manifest, Notice};
use knode_service::AgentInfo;
use knode_service::spaces::{self, MappedFolder};
use serde::Serialize;
use serde_json::Value;

use super::{Agent, SERVER, codex_config, home, json, places};

/// One `knode` MCP entry in an agent's settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Entry {
    /// The settings file.
    pub file: PathBuf,
    /// Which settings these are, for people: "Claude Code (user)".
    pub label: String,
    /// The command and its arguments, in order.
    pub command: Vec<String>,
    /// `KNODE_SPACE` in the entry's environment, if set.
    pub env_space: Option<String>,
}

impl Entry {
    pub(super) fn flag(&self, name: &str) -> Option<&str> {
        self.command
            .windows(2)
            .find(|w| w[0] == name)
            .map(|w| w[1].as_str())
    }

    pub(super) fn runs_mcp(&self) -> bool {
        self.command.iter().any(|a| a == "mcp")
    }

    /// Whether `knode connect` writes this entry. It writes the person's own settings, not those
    /// Claude Code keeps for one project, which it reads first.
    fn written_by_connect(&self) -> bool {
        self.label != CLAUDE_LOCAL && self.label != CLAUDE_PROJECT
    }
}

const CLAUDE_LOCAL: &str = "Claude Code (local)";
const CLAUDE_PROJECT: &str = "Claude Code (project)";

/// A space, with its name when it can be read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Named {
    pub space: PathBuf,
    pub name: Option<String>,
}

impl Named {
    fn of(path: &Path) -> Self {
        let space = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let name = Manifest::read(&space).ok().map(|m| m.name);
        Named { space, name }
    }

    fn shown(&self) -> String {
        match &self.name {
            Some(name) => format!("\"{name}\""),
            None => self.space.display().to_string(),
        }
    }
}

/// Where the space a check compares with comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Meant {
    /// `--space` given to the check.
    Flag,
    /// The project folder that holds `--project`.
    Project,
    /// The default space: no `--space`, and no project folder holds `--project` (or none was
    /// given).
    Default,
}

/// The space an agent is meant to use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Intended {
    #[serde(flatten)]
    pub space: Named,
    pub from: Meant,
}

/// What one settings entry makes the agent use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Reach {
    #[serde(flatten)]
    pub entry: Entry,
    /// The agent the entry runs as (`--agent`), if any.
    pub runs_as: Option<String>,
    /// The space it uses, or `None` when there is none (no `--space` and no default space).
    pub space: Option<Named>,
    /// Whether it uses the default space, and so follows it when the default changes.
    pub follows_default: bool,
}

/// What a [`Fix`] does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FixKind {
    /// Adds Knode to the agent's settings, or gives it a new key.
    Connect,
    /// Takes the space out of the agent's settings: it follows the default space, and the
    /// project folder it works in where it may write.
    Follow,
    /// Fixes the agent to a space, wherever it works.
    Fix,
    /// Lets the agent read and write a space.
    Grant,
}

/// The step that solves a problem, for the person to take: nothing takes it by itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Fix {
    pub kind: FixKind,
    /// The arguments of `knode` that do it.
    pub args: Vec<String>,
    /// The space it is about: the one granted or fixed, the default one it follows, or the one
    /// the agent uses once connected.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub space: Option<Named>,
    /// Whether taking it also lets the agent read and write `space`: connecting does that for an
    /// agent with no access to any space, unless the person took `space` away from it.
    pub grants: bool,
    /// What the agent may do in `space` once it is taken, or `None` when that is not known.
    pub access: Option<GrantLevel>,
}

impl Fix {
    fn connect(agent: Agent, space: Option<Named>) -> Self {
        Fix {
            kind: FixKind::Connect,
            args: vec!["connect".into(), agent.arg().into()],
            space,
            grants: false,
            access: None,
        }
    }

    fn use_space(kind: FixKind, agent: Agent, space: Named) -> Self {
        let path = space.space.display().to_string();
        Fix {
            kind,
            args: ["--space", &path, "connect", agent.arg()]
                .map(String::from)
                .into(),
            space: Some(space),
            grants: false,
            access: None,
        }
    }

    fn grant(agent: Agent, space: &Named) -> Self {
        let path = space.space.display().to_string();
        Fix {
            kind: FixKind::Grant,
            args: ["agents", "grant", agent.name(), &path, "write"]
                .map(String::from)
                .into(),
            space: Some(space.clone()),
            grants: true,
            access: Some(GrantLevel::Write),
        }
    }

    /// Says what the step does to the agent's access. `agents` as in [`Inputs`].
    fn with_access(mut self, agent: Agent, agents: Option<&[AgentInfo]>) -> Self {
        if let (Some(space), Some(agents)) = (&self.space, agents)
            && self.kind != FixKind::Grant
        {
            let info = agents.iter().find(|a| a.name == agent.name());
            self.grants = super::gains_access(info, &space.space);
            self.access = Some(if self.grants {
                GrantLevel::Write
            } else {
                level_in(info, space)
            });
        }
        self
    }
}

/// What the agent may do in `space`: nothing when Knode does not know the agent.
fn level_in(agent: Option<&AgentInfo>, space: &Named) -> GrantLevel {
    agent
        .and_then(|a| {
            a.spaces
                .iter()
                .find(|g| Named::of(&g.space).space == space.space)
        })
        .and_then(|g| g.level)
        .unwrap_or(GrantLevel::None)
}

/// One thing that stops the agent from using the intended space.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Problem {
    /// `not_connected`, `no_key`, `other_agent`, `no_space`, `wrong_space`, `unknown_agent`,
    /// `no_access` or `ambiguous_project`.
    pub code: &'static str,
    pub message: String,
    /// The message by its stable key, for apps that say it in the person's language.
    pub notice: Notice,
    /// The step that solves it, when one command does.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix: Option<Fix>,
}

/// The result of a check, as `--check --json` prints it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Report {
    /// What to type after `knode connect`.
    pub agent: &'static str,
    /// The agent's name in Knode.
    pub name: &'static str,
    /// The project folder checked, if any.
    pub project: Option<PathBuf>,
    /// The project folders that hold it, one per space, nearest first.
    pub destinations: Vec<MappedFolder>,
    /// The space the agent is meant to use, if there is one.
    pub intended: Option<Intended>,
    /// Every `knode` entry in the agent's settings, in the order the agent reads them.
    pub settings: Vec<Reach>,
    /// What the agent may do in the space its settings make it use: `none`, `read`, `write`,
    /// or `None` when that is not known (the agent is unknown, or Knode Service did not answer).
    pub access: Option<GrantLevel>,
    /// Whether the agent reaches the intended space with at least read access.
    pub ok: bool,
    pub problems: Vec<Problem>,
    /// Things worth knowing that do not stop it, such as read-only access.
    pub notes: Vec<String>,
    /// The notes by their stable keys, one per note, in the same order.
    pub note_notices: Vec<Notice>,
}

/// What a check needs, read from this machine: the inputs of [`assess`].
pub struct Inputs<'a> {
    pub agent: Agent,
    pub entries: Vec<Entry>,
    pub config: &'a Config,
    pub project: Option<PathBuf>,
    pub destinations: Vec<MappedFolder>,
    /// The space given with `--space`, if any.
    pub flag: Option<PathBuf>,
    /// The agents Knode Service knows, or `None` when it did not answer.
    pub agents: Option<Vec<AgentInfo>>,
}

/// The step that solves the problem `code`, when one command does. `reaches` is whether
/// the agent uses the intended space, and `known` whether Knode can give it access: it needs a
/// key first.
fn fix_for(
    code: &str,
    agent: Agent,
    used: Option<&Reach>,
    intended: Option<&Intended>,
    default: Option<&Path>,
    reaches: bool,
    known: bool,
) -> Option<Fix> {
    let default = default.filter(|d| d.exists()).map(Named::of);
    let Some(used) = used else {
        return (code == "not_connected").then(|| Fix::connect(agent, default));
    };
    let writable = used.entry.written_by_connect();
    let uses = || used.space.clone().filter(|s| s.space.exists());
    match code {
        "unknown_agent" => Some(Fix::connect(agent, uses())),
        "no_key" | "other_agent" if writable => Some(Fix::connect(agent, uses())),
        "no_space" if writable && !used.follows_default && default.is_some() => {
            default.map(|d| Fix::use_space(FixKind::Follow, agent, d))
        }
        // No space to follow, and the person named one that is here: the agent can use that.
        "no_space" if writable => intended
            .filter(|i| i.from == Meant::Flag && i.space.space.exists())
            .map(|i| Fix::use_space(FixKind::Fix, agent, i.space.clone())),
        "wrong_space" => {
            let intended = intended?;
            if used.follows_default && intended.from == Meant::Project {
                return known.then(|| Fix::grant(agent, &intended.space));
            }
            if !writable {
                return None;
            }
            Some(match default {
                Some(default) if intended.from == Meant::Project || default == intended.space => {
                    Fix::use_space(FixKind::Follow, agent, default)
                }
                _ => Fix::use_space(FixKind::Fix, agent, intended.space.clone()),
            })
        }
        "no_access" if reaches => {
            let space = intended.map(|i| &i.space).or(used.space.as_ref())?;
            Some(Fix::grant(agent, space))
        }
        _ => None,
    }
}

/// Decides whether the agent reaches the intended space. Pure: everything comes in `inputs`.
pub fn assess(inputs: Inputs<'_>) -> Report {
    let Inputs {
        agent,
        entries,
        config,
        project,
        destinations,
        flag,
        agents,
    } = inputs;
    let mut problems = Vec::new();
    let mut notes: Vec<Notice> = Vec::new();
    let problem = |code, key: &str, args: Vec<String>, message: String| Problem {
        code,
        notice: Notice::new(key, args, message.clone()),
        message,
        fix: None,
    };
    let (name, arg) = (agent.name().to_string(), agent.arg().to_string());
    let folder = project
        .as_deref()
        .map_or_else(String::new, |p| p.display().to_string());

    let default = config
        .default_space
        .as_deref()
        .filter(|p| !p.as_os_str().is_empty());
    let mut destination_spaces: Vec<&Path> = Vec::new();
    for folder in &destinations {
        if !destination_spaces.contains(&folder.space.as_path()) {
            destination_spaces.push(&folder.space);
        }
    }
    let intended = match (&flag, destination_spaces.as_slice()) {
        (Some(flag), _) => Some(Intended {
            space: Named::of(flag),
            from: Meant::Flag,
        }),
        (None, [one]) => Some(Intended {
            space: Named::of(one),
            from: Meant::Project,
        }),
        (None, []) => default.map(|d| Intended {
            space: Named::of(d),
            from: Meant::Default,
        }),
        (None, several) => {
            let names: Vec<String> = several.iter().map(|s| Named::of(s).shown()).collect();
            problems.push(problem(
                "ambiguous_project",
                "check.ambiguous_project",
                vec![destinations[0].path.to_string(), names.join(", ")],
                format!(
                    "{} is a project folder of several spaces ({}): its conversations are \
                     captured into each, and an agent uses one space. Remove the folder from \
                     the spaces it does not belong to (`knode folders remove`), or check with \
                     --space.",
                    destinations[0].path,
                    names.join(", ")
                ),
            ));
            None
        }
    };
    if let (Some(project), None, Meant::Default) = (
        &project,
        destinations.first(),
        intended.as_ref().map_or(Meant::Flag, |i| i.from),
    ) {
        notes.push(Notice::new(
            "check.note.no_project_folder",
            vec![folder.clone()],
            format!(
                "No project folder holds {}: its conversations go to the default space.",
                project.display()
            ),
        ));
    }

    let settings: Vec<Reach> = entries
        .into_iter()
        .filter(Entry::runs_mcp)
        .map(|entry| {
            let pinned = entry.flag("--space").map(PathBuf::from);
            let env = entry.env_space.as_deref().map(PathBuf::from);
            let resolved = knode_config::resolve_space(pinned.as_deref(), env.as_deref(), config);
            let follows_default = resolved
                .as_ref()
                .is_ok_and(|r| r.source == knode_config::SpaceSource::Config);
            Reach {
                runs_as: entry.flag("--agent").map(str::to_string),
                space: resolved.ok().map(|r| Named::of(&r.path)),
                follows_default,
                entry,
            }
        })
        .collect();

    // The entry the agent uses: the first, in the order it reads them.
    let used = settings.first();
    let mut access = None;
    match used {
        None => problems.push(problem(
            "not_connected",
            "check.not_connected",
            vec![name.clone(), arg.clone()],
            format!(
                "Knode is not in the settings of {}. `knode connect {}` adds it.",
                agent.name(),
                agent.arg()
            ),
        )),
        Some(reach) => {
            match reach.runs_as.as_deref() {
                None => problems.push(problem(
                    "no_key",
                    "check.no_key",
                    vec![
                        name.clone(),
                        reach.entry.file.display().to_string(),
                        arg.clone(),
                    ],
                    format!(
                        "{} runs Knode without an agent key ({}), set up before keys: it gets \
                         nothing. `knode connect {}` gives it a key.",
                        agent.name(),
                        reach.entry.file.display(),
                        agent.arg()
                    ),
                )),
                Some(other) if other != agent.name() => problems.push(problem(
                    "other_agent",
                    "check.other_agent",
                    vec![
                        name.clone(),
                        other.to_string(),
                        reach.entry.file.display().to_string(),
                        arg.clone(),
                    ],
                    format!(
                        "{} runs Knode as the agent {other} ({}), with that agent's access. \
                         `knode connect {}` sets it up as itself.",
                        agent.name(),
                        reach.entry.file.display(),
                        agent.arg()
                    ),
                )),
                Some(_) => {}
            }
            match &reach.space {
                None => problems.push(problem(
                    "no_space",
                    "check.no_space.none",
                    vec![],
                    "Knode has no default space, and the agent's settings name none: it can \
                     see nothing. `knode init <name>` creates one."
                        .into(),
                )),
                Some(space) if !space.space.exists() => problems.push(problem(
                    "no_space",
                    "check.no_space.missing",
                    vec![space.space.display().to_string()],
                    format!(
                        "The agent uses {}, which does not exist on this machine.",
                        space.space.display()
                    ),
                )),
                Some(default_or_fixed) => {
                    let info = agents
                        .as_ref()
                        .and_then(|all| all.iter().find(|a| a.name == agent.name()));
                    // Without a space in its settings, the agent saves to the space of the
                    // project folder it works in when it may write there (decision 0017).
                    let follows_folder = reach.follows_default
                        && intended.as_ref().is_some_and(|i| i.from == Meant::Project);
                    let space = match &intended {
                        Some(i)
                            if follows_folder && level_in(info, &i.space) == GrantLevel::Write =>
                        {
                            &i.space
                        }
                        _ => default_or_fixed,
                    };
                    if let Some(intended) = &intended
                        && intended.space.space != space.space
                    {
                        let why = match intended.from {
                            Meant::Flag => "you asked to check".to_string(),
                            Meant::Project => format!("the conversations of {folder} go to"),
                            Meant::Default => "is the default space".to_string(),
                        };
                        let wanted = intended.space.shown();
                        let at = intended.space.space.display().to_string();
                        let (key, mut args, message) = if follows_folder {
                            (
                                "check.wrong_space.folder",
                                vec![name.clone(), wanted, space.shown(), at],
                                format!(
                                    "{} follows the folder it works in, but may not write to {}, \
                                 which {why}, so it saves to {} there, the default space. \
                                 Only you can change that: `knode agents grant {} {} write`.",
                                    agent.name(),
                                    intended.space.shown(),
                                    space.shown(),
                                    agent.name(),
                                    intended.space.space.display()
                                ),
                            )
                        } else if reach.follows_default {
                            (
                                match intended.from {
                                    Meant::Project => "check.wrong_space.default.project",
                                    _ => "check.wrong_space.default.flag",
                                },
                                vec![name.clone(), space.shown(), wanted, arg.clone(), at],
                                format!(
                                    "{} follows the default space, {}, not {}, which {why}: it \
                                 saves to another space only in that space's project folders. \
                                 `knode connect {} --space {}` fixes it to that space; it gets \
                                 access only if it has none anywhere, else `knode agents grant \
                                 {} <space> write`.",
                                    agent.name(),
                                    space.shown(),
                                    intended.space.shown(),
                                    agent.arg(),
                                    intended.space.space.display(),
                                    agent.name()
                                ),
                            )
                        } else {
                            (
                                match intended.from {
                                    Meant::Flag => "check.wrong_space.fixed.flag",
                                    Meant::Project => "check.wrong_space.fixed.project",
                                    Meant::Default => "check.wrong_space.fixed.default",
                                },
                                vec![
                                    name.clone(),
                                    space.shown(),
                                    reach.entry.file.display().to_string(),
                                    wanted,
                                    arg.clone(),
                                    at,
                                ],
                                format!(
                                    "{} is fixed to {} by its settings ({}), so it saves there \
                                 wherever it works, not to {}, which {why}. `knode connect {} \
                                 --space <default space>` lets it follow the default space \
                                 and the project folder it works in; `knode connect {} --space {}` \
                                 fixes it to {} instead.",
                                    agent.name(),
                                    space.shown(),
                                    reach.entry.file.display(),
                                    intended.space.shown(),
                                    agent.arg(),
                                    agent.arg(),
                                    intended.space.space.display(),
                                    intended.space.shown()
                                ),
                            )
                        };
                        if intended.from == Meant::Project {
                            args.push(folder.clone());
                        }
                        problems.push(problem("wrong_space", key, args, message));
                    } else if follows_folder {
                        notes.push(Notice::new(
                            "check.note.follows_folder",
                            vec![name.clone(), folder.clone(), space.shown()],
                            format!(
                                "{} has no space in its settings, so in {} it saves to {}, the \
                             space of that project folder.",
                                agent.name(),
                                project
                                    .as_deref()
                                    .map_or_else(String::new, |p| p.display().to_string()),
                                space.shown()
                            ),
                        ));
                    }
                    match agents.as_ref().map(|_| info) {
                        None => notes.push(Notice::new(
                            "check.note.no_answer",
                            vec![],
                            "Knode Service did not answer, so the agent's access is not known.",
                        )),
                        Some(None) => problems.push(problem(
                            "unknown_agent",
                            "check.unknown_agent",
                            vec![name.clone(), arg.clone()],
                            format!(
                                "Knode does not know the agent {}: it has no key. `knode \
                                 connect {}` gives it one.",
                                agent.name(),
                                agent.arg()
                            ),
                        )),
                        Some(Some(info)) if !info.has_valid_key() => problems.push(problem(
                            "unknown_agent",
                            "check.revoked",
                            vec![name.clone(), arg.clone()],
                            format!(
                                "The keys of {} were revoked. `knode connect {}` gives it a \
                                 new one.",
                                agent.name(),
                                agent.arg()
                            ),
                        )),
                        Some(Some(info)) => {
                            let level = level_in(Some(info), space);
                            access = Some(level);
                            match level {
                                GrantLevel::None => problems.push(problem(
                                    "no_access",
                                    "check.no_access",
                                    vec![
                                        name.clone(),
                                        space.shown(),
                                        space.space.display().to_string(),
                                    ],
                                    format!(
                                        "{} may not see {}, so it can read nothing there. \
                                         Only you can change that: `knode agents grant {} {} \
                                         read|write`.",
                                        agent.name(),
                                        space.shown(),
                                        agent.name(),
                                        space.space.display()
                                    ),
                                )),
                                GrantLevel::Read => notes.push(Notice::new(
                                    "check.note.read_only",
                                    vec![name.clone(), space.shown()],
                                    format!(
                                        "{} may only read {}: it cannot save there.",
                                        agent.name(),
                                        space.shown()
                                    ),
                                )),
                                GrantLevel::Write => {}
                            }
                        }
                    }
                }
            }
        }
    }
    for other in settings.iter().skip(1) {
        if other.space.as_ref().map(|s| &s.space)
            != used.and_then(|u| u.space.as_ref().map(|s| &s.space))
        {
            notes.push(Notice::new(
                "check.note.other_entry",
                vec![
                    name.clone(),
                    other.entry.file.display().to_string(),
                    used.map_or_else(String::new, |u| u.entry.file.display().to_string()),
                ],
                format!(
                    "{} also has a Knode entry in {} that uses another space; the agent reads {} \
                 first.",
                    agent.name(),
                    other.entry.file.display(),
                    used.map_or_else(String::new, |u| u.entry.file.display().to_string())
                ),
            ));
        }
    }
    // An agent without a key cannot be given access: connecting it comes first.
    problems.sort_by_key(|p| p.code != "unknown_agent");
    let known = !problems.iter().any(|p| p.code == "unknown_agent");
    let reaches = !problems.iter().any(|p| p.code == "wrong_space");
    for problem in &mut problems {
        problem.fix = fix_for(
            problem.code,
            agent,
            used,
            intended.as_ref(),
            default,
            reaches,
            known,
        )
        .map(|fix| fix.with_access(agent, agents.as_deref()));
    }
    Report {
        agent: agent.arg(),
        name: agent.name(),
        project,
        destinations,
        intended,
        ok: problems.is_empty(),
        settings,
        access,
        problems,
        notes: notes.iter().map(|n| n.message.clone()).collect(),
        note_notices: notes,
    }
}

/// The strings of a JSON MCP entry: its command, then its arguments.
fn entry_command(entry: &Value) -> Vec<String> {
    let mut strings = Vec::new();
    for key in ["command", "args"] {
        match entry.get(key) {
            Some(Value::String(s)) => strings.push(s.clone()),
            Some(Value::Array(items)) => {
                strings.extend(items.iter().filter_map(|a| a.as_str().map(str::to_string)))
            }
            _ => {}
        }
    }
    strings
}

fn entry_env_space(entry: &Value) -> Option<String> {
    ["env", "environment"]
        .iter()
        .find_map(|key| entry.get(key)?.get(knode_config::KNODE_SPACE_VAR)?.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn json_entry(file: &Path, label: &str, value: Option<Value>) -> Option<Entry> {
    let entry = value?;
    Some(Entry {
        file: file.to_path_buf(),
        label: label.to_string(),
        command: entry_command(&entry),
        env_space: entry_env_space(&entry),
    })
}

fn read(file: &Path) -> Option<String> {
    fs::read_to_string(file).ok()
}

/// The file Claude Code keeps its user and local scopes in: `.claude.json` in
/// `$CLAUDE_CONFIG_DIR` when it is set, else in the home folder. Claude Code reads only that one.
fn claude_user_file(config_dir: Option<std::ffi::OsString>, home: Option<PathBuf>) -> Vec<PathBuf> {
    match config_dir.filter(|d| !d.is_empty()) {
        Some(dir) => vec![PathBuf::from(dir).join(".claude.json")],
        None => home.map(|h| h.join(".claude.json")).into_iter().collect(),
    }
}

/// The `knode` entries in the agent's settings, in the order the agent reads them: for Claude
/// Code, the local scope of `project`, its `.mcp.json`, then the user scope.
pub fn entries(agent: Agent, project: Option<&Path>) -> Vec<Entry> {
    let mut found = Vec::new();
    match agent {
        Agent::Aider => {}
        Agent::ClaudeCode => {
            let files = claude_user_file(std::env::var_os("CLAUDE_CONFIG_DIR"), home().ok());
            let parsed: Vec<(PathBuf, Value)> = files
                .into_iter()
                .filter_map(|f| {
                    let value = serde_json::from_str(&read(&f)?).ok()?;
                    Some((f, value))
                })
                .collect();
            if let Some(project) = project {
                let key = project.to_string_lossy();
                for (file, value) in &parsed {
                    let entry = value
                        .get("projects")
                        .and_then(|p| p.get(key.as_ref()))
                        .and_then(|p| p.get("mcpServers"))
                        .and_then(|s| s.get(SERVER))
                        .cloned();
                    found.extend(json_entry(file, CLAUDE_LOCAL, entry));
                }
                let shared = project.join(".mcp.json");
                if let Some(text) = read(&shared) {
                    let entry = json::get_entry(&text, "mcpServers", SERVER);
                    found.extend(json_entry(&shared, CLAUDE_PROJECT, entry));
                }
            }
            for (file, value) in &parsed {
                let entry = value.get("mcpServers").and_then(|s| s.get(SERVER)).cloned();
                found.extend(json_entry(file, "Claude Code (user)", entry));
            }
        }
        Agent::Codex => {
            let Ok(file) = codex_config() else {
                return found;
            };
            let Some(doc) = read(&file).and_then(|t| t.parse::<toml_edit::DocumentMut>().ok())
            else {
                return found;
            };
            let Some(server) = doc
                .get("mcp_servers")
                .and_then(|s| s.get(SERVER))
                .and_then(|s| s.as_table_like())
            else {
                return found;
            };
            let mut command = Vec::new();
            if let Some(c) = server.get("command").and_then(|c| c.as_str()) {
                command.push(c.to_string());
            }
            if let Some(args) = server.get("args").and_then(|a| a.as_array()) {
                command.extend(args.iter().filter_map(|a| a.as_str().map(str::to_string)));
            }
            let env_space = server
                .get("env")
                .and_then(|e| e.as_table_like())
                .and_then(|e| e.get(knode_config::KNODE_SPACE_VAR))
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            found.push(Entry {
                file,
                label: "Codex".into(),
                command,
                env_space,
            });
        }
        _ => {
            for place in places::places(agent).unwrap_or_default() {
                if let Some(text) = read(&place.file) {
                    let entry = json::get_entry(&text, place.container, SERVER);
                    found.extend(json_entry(&place.file, &place.label, entry));
                }
            }
        }
    }
    found
}

/// `knode connect <agent> --check`: prints whether the agent reaches the space meant for it
/// (`--space`, else the space `project`'s conversations go to, else the default space). Fails
/// when it does not, unless `json` asks for the report.
pub fn run(
    paths: &Paths,
    agent: Agent,
    flag: Option<&Path>,
    project: Option<&Path>,
    json: bool,
) -> Result<()> {
    let config = Config::load(paths)?;
    let flag = crate::named_space(paths, flag)?;
    let project = project.map(crate::absolute).transpose()?;
    let client = crate::service::client();
    let destinations = match &project {
        Some(project) => {
            let all = crate::spaces::routed_spaces(paths, client.as_ref(), None)?;
            // As given, as an agent records where it runs; else with links resolved.
            let found = spaces::project_destinations(&all, project);
            match fs::canonicalize(project) {
                Ok(real) if found.is_empty() => spaces::project_destinations(&all, &real),
                _ => found,
            }
        }
        None => Vec::new(),
    };
    let agents = client.as_ref().and_then(|c| c.agents().ok());
    let report = assess(Inputs {
        agent,
        entries: entries(agent, project.as_deref()),
        config: &config,
        project,
        destinations,
        flag,
        agents,
    });
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }
    print(&report);
    if !report.ok {
        anyhow::bail!("{} does not reach the space meant for it", report.name);
    }
    Ok(())
}

fn print(report: &Report) {
    for folder in &report.destinations {
        println!(
            "{} is in the project folder {} of \"{}\"{}.",
            report
                .project
                .as_deref()
                .map_or_else(String::new, |p| p.display().to_string()),
            folder.path,
            folder.space_name,
            if folder.capture { "" } else { " (capture off)" }
        );
    }
    if let Some(intended) = &report.intended {
        let from = match intended.from {
            Meant::Flag => "given with --space",
            Meant::Project => "where the project's conversations go",
            Meant::Default => "the default space",
        };
        println!("Meant to use: {} ({from}).", intended.space.shown());
    }
    for reach in &report.settings {
        let uses = reach.space.as_ref().map_or("no space".into(), Named::shown);
        let how = if reach.follows_default {
            ", the default space"
        } else {
            ""
        };
        println!(
            "{} uses {uses}{how} ({}, {}).",
            report.name,
            reach.entry.label,
            reach.entry.file.display()
        );
    }
    if let Some(level) = report.access {
        println!(
            "It may {} there.",
            match level {
                GrantLevel::None => "not see anything",
                GrantLevel::Read => "read",
                GrantLevel::Write => "read and write",
            }
        );
    }
    for note in &report.notes {
        println!("Note: {note}");
    }
    for problem in &report.problems {
        eprintln!("problem: {}", problem.message);
    }
    if report.ok {
        println!(
            "OK: {} reaches the space meant for it. Nothing was changed.",
            report.name
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use knode_service::SpaceGrant;

    #[test]
    fn claude_code_reads_only_the_config_dir_when_it_is_set() {
        let home = Some(PathBuf::from("/home/ada"));
        assert_eq!(
            claude_user_file(Some("/cfg".into()), home.clone()),
            [PathBuf::from("/cfg/.claude.json")]
        );
        assert_eq!(
            claude_user_file(None, home.clone()),
            [PathBuf::from("/home/ada/.claude.json")]
        );
        assert_eq!(
            claude_user_file(Some("".into()), home),
            [PathBuf::from("/home/ada/.claude.json")]
        );
        assert!(claude_user_file(None, None).is_empty());
    }

    fn entry(args: &[&str]) -> Entry {
        let mut command = vec!["/bin/knode".to_string()];
        command.extend(args.iter().map(|a| a.to_string()));
        Entry {
            file: PathBuf::from("/home/.gemini/settings.json"),
            label: "Gemini CLI".into(),
            command,
            env_space: None,
        }
    }

    fn agent(grants: &[(&Path, GrantLevel)]) -> AgentInfo {
        AgentInfo {
            id: "01".into(),
            name: "gemini-cli".into(),
            kind: "gemini-cli".into(),
            created_at: 0,
            keys: vec![knode_service::KeyInfo {
                fingerprint: "sha256:x".into(),
                created_at: 0,
                revoked_at: None,
            }],
            spaces: grants
                .iter()
                .map(|(space, level)| SpaceGrant {
                    space: space.to_path_buf(),
                    level: Some(*level),
                })
                .collect(),
            refused: Vec::new(),
        }
    }

    fn mapped(space: &Path) -> MappedFolder {
        MappedFolder {
            space: space.to_path_buf(),
            space_name: "x".into(),
            folder: "f".into(),
            path: "~/code/site".into(),
            project: None,
            capture: true,
            space_capture: true,
        }
    }

    /// The step the first problem that has one offers: what it does and what it runs.
    fn step(report: &Report) -> (&'static str, Vec<&str>) {
        let fix = report.problems.iter().find_map(|p| p.fix.as_ref()).unwrap();
        let kind = match fix.kind {
            FixKind::Connect => "connect",
            FixKind::Follow => "follow",
            FixKind::Fix => "fix",
            FixKind::Grant => "grant",
        };
        (kind, fix.args.iter().map(String::as_str).collect())
    }

    fn codes(report: &Report) -> Vec<&'static str> {
        report.problems.iter().map(|p| p.code).collect()
    }

    #[test]
    fn the_agent_must_use_the_space_of_the_project() {
        let work = Path::new("/nowhere/Work.knode");
        let personal = Path::new("/nowhere/Personal.knode");
        let config = Config {
            default_space: Some(personal.to_path_buf()),
            ..Config::default()
        };
        let check = |entries: Vec<Entry>, grants: &[(&Path, GrantLevel)], dests| {
            assess(Inputs {
                agent: Agent::Gemini,
                entries,
                config: &config,
                project: Some(PathBuf::from("/code/site")),
                destinations: dests,
                flag: None,
                agents: Some(vec![agent(grants)]),
            })
        };
        // Not connected at all.
        let report = check(vec![], &[], vec![mapped(work)]);
        assert_eq!(codes(&report), ["not_connected"]);
        assert_eq!(report.intended.unwrap().from, Meant::Project);

        // Follows the default space (Personal), which does not exist here, and is not Work.
        let report = check(
            vec![entry(&["mcp", "--agent", "gemini-cli"])],
            &[],
            vec![mapped(work)],
        );
        assert!(report.settings[0].follows_default);
        assert_eq!(codes(&report), ["no_space"]);

        // No key, and the default space is not missing when it is a real folder: see the
        // integration tests. Two spaces hold the project: ambiguous.
        let report = check(
            vec![entry(&["mcp"])],
            &[],
            vec![mapped(work), mapped(personal)],
        );
        assert_eq!(codes(&report), ["ambiguous_project", "no_key", "no_space"]);
        assert!(report.intended.is_none());
    }

    #[test]
    fn existing_spaces_are_compared_with_access() {
        let dir = tempfile::tempdir().unwrap();
        let work = dir.path().join("Work.knode");
        let personal = dir.path().join("Personal.knode");
        fs::create_dir(&work).unwrap();
        fs::create_dir(&personal).unwrap();
        let work = fs::canonicalize(work).unwrap();
        let personal = fs::canonicalize(personal).unwrap();
        let config = Config {
            default_space: Some(personal.clone()),
            ..Config::default()
        };
        let pinned = |space: &Path| {
            entry(&[
                "mcp",
                "--agent",
                "gemini-cli",
                "--space",
                space.to_str().unwrap(),
            ])
        };
        let check = |entries: Vec<Entry>, grants: &[(&Path, GrantLevel)]| {
            assess(Inputs {
                agent: Agent::Gemini,
                entries,
                config: &config,
                project: Some(PathBuf::from("/code/site")),
                destinations: vec![mapped(&work)],
                flag: None,
                agents: Some(vec![agent(grants)]),
            })
        };
        let report = check(vec![pinned(&work)], &[(&work, GrantLevel::Write)]);
        assert!(report.ok, "{report:?}");
        assert_eq!(report.access, Some(GrantLevel::Write));

        // Pinned to another space: wrong space, and access is about the space it uses.
        let report = check(vec![pinned(&personal)], &[(&work, GrantLevel::Write)]);
        assert_eq!(codes(&report), ["wrong_space", "no_access"]);
        // The step frees it to follow the project folder; access to a space the project does not
        // use is no step of its own.
        let personal_arg = personal.to_str().unwrap();
        let free = vec!["--space", personal_arg, "connect", "gemini"];
        assert_eq!(step(&report), ("follow", free));
        assert!(report.problems[1].fix.is_none());

        // Settings Claude Code keeps for the project are not the ones `knode connect` writes.
        let mut local = pinned(&personal);
        local.label = CLAUDE_LOCAL.into();
        let report = check(vec![local], &[(&work, GrantLevel::Write)]);
        assert!(
            report.problems.iter().all(|p| p.fix.is_none()),
            "{report:?}"
        );
        let report = check(vec![pinned(&personal)], &[(&work, GrantLevel::Write)]);
        assert!(
            report.problems[0]
                .message
                .contains("--space <default space>")
        );

        // No space in its settings: it saves to the project's space when it may write there.
        let free = entry(&["mcp", "--agent", "gemini-cli"]);
        let report = check(vec![free.clone()], &[(&work, GrantLevel::Write)]);
        assert!(report.ok, "{report:?}");
        assert_eq!(report.access, Some(GrantLevel::Write));
        assert!(
            report.notes[0].contains("no space in its settings"),
            "{report:?}"
        );
        let report = check(
            vec![free],
            &[(&work, GrantLevel::Read), (&personal, GrantLevel::Write)],
        );
        assert_eq!(codes(&report), ["wrong_space"]);
        assert!(report.problems[0].message.contains("may not write to"));
        let work_arg = work.to_str().unwrap();
        let grant = vec!["agents", "grant", "gemini-cli", work_arg, "write"];
        assert_eq!(step(&report), ("grant", grant.clone()));
        let notice = &report.problems[0].notice;
        assert_eq!(notice.key, "check.wrong_space.folder");
        assert_eq!(notice.message, report.problems[0].message);
        assert_eq!(notice.args.len(), 5);

        // The right space, but no grant there: never granted by the check.
        let report = check(vec![pinned(&work)], &[(&personal, GrantLevel::Write)]);
        assert_eq!(codes(&report), ["no_access"]);
        assert_eq!(step(&report), ("grant", grant));

        // Read only is a note, not a problem.
        let report = check(vec![pinned(&work)], &[(&work, GrantLevel::Read)]);
        assert!(report.ok);
        assert!(report.notes[0].contains("only read"), "{report:?}");
        assert_eq!(report.note_notices[0].key, "check.note.read_only");
        assert_eq!(report.note_notices[0].message, report.notes[0]);

        // KNODE_SPACE in the entry's environment counts like --space.
        let mut by_env = entry(&["mcp", "--agent", "gemini-cli"]);
        by_env.env_space = Some(work.to_string_lossy().into_owned());
        let report = check(vec![by_env], &[(&work, GrantLevel::Write)]);
        assert!(report.ok, "{report:?}");
        assert!(!report.settings[0].follows_default);

        // Runs as another agent.
        let report = check(
            vec![entry(&[
                "mcp",
                "--agent",
                "codex",
                "--space",
                work.to_str().unwrap(),
            ])],
            &[(&work, GrantLevel::Write)],
        );
        assert_eq!(codes(&report), ["other_agent"]);

        assert_eq!(step(&report), ("connect", vec!["connect", "gemini"]));

        // Unknown to Knode Service.
        let report = assess(Inputs {
            agent: Agent::Gemini,
            entries: vec![pinned(&work)],
            config: &config,
            project: None,
            destinations: vec![],
            flag: Some(work.clone()),
            agents: Some(vec![]),
        });
        assert_eq!(codes(&report), ["unknown_agent"]);
        assert_eq!(report.intended.unwrap().from, Meant::Flag);
    }
}
