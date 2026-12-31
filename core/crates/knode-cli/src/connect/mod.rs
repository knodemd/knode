//! `knode connect`: give an agent its own key and add the Knode MCP server to it.
//!
//! The agent gets a key of its own, kept in the machine's credential store (never in the
//! agent's settings), and, the first time, write access to the default space only. Its MCP
//! server runs `knode mcp --agent <name>`, which reads the key from the store.
//!
//! Claude Code and Codex are configured with their own commands when they are installed.
//! Every other agent, and Codex when it is not installed, has its settings file edited: only the
//! `knode` entry is added or replaced, the file is backed up first, its permissions and (where
//! the agent allows them) its comments are kept, and running it again changes nothing. Aider has
//! no MCP client, so it gets guidance instead.

mod check;
mod json;
pub(crate) mod places;
mod projects;

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use clap::ValueEnum;
use knode_config::Paths;
use knode_format::{GrantLevel, Manifest};
use knode_service::keys::{KeyStore, default_key_store, fingerprint, generate_key};
use knode_service::{AgentInfo, SpaceGrant};
use serde_json::Value;

use places::Place;

pub use check::run as check;
pub use projects::run as check_projects;

/// The name of the MCP server in every agent's settings.
const SERVER: &str = "knode";
/// The suffix of the backup made before a settings file is changed.
const BACKUP_SUFFIX: &str = "knode-backup";

/// An agent Knode can be added to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Agent {
    /// Claude Code, through `claude mcp add`.
    ClaudeCode,
    /// Codex, through `codex mcp add` or ~/.codex/config.toml.
    Codex,
    /// Gemini CLI, through ~/.gemini/settings.json.
    #[value(alias = "gemini-cli")]
    Gemini,
    /// Claude Desktop, through claude_desktop_config.json.
    ClaudeDesktop,
    /// Cursor, through ~/.cursor/mcp.json.
    Cursor,
    /// Windsurf (Devin Desktop), through mcp_config.json.
    Windsurf,
    /// Cline, in every VS Code family editor it is installed in, and Cline CLI.
    Cline,
    /// Roo Code, in every VS Code family editor it is installed in.
    #[value(alias = "roo")]
    RooCode,
    /// GitHub Copilot CLI, through ~/.copilot/mcp-config.json.
    #[value(alias = "copilot")]
    CopilotCli,
    /// OpenCode, through ~/.config/opencode/opencode.json.
    #[value(name = "opencode")]
    OpenCode,
    /// Amp, through ~/.config/amp/settings.json.
    Amp,
    /// Aider has no MCP client: prints what to do instead.
    Aider,
    /// GitHub Copilot in VS Code (agent mode), through the user mcp.json.
    #[value(name = "vscode", alias = "vs-code")]
    VsCode,
    /// Zed, through context_servers in its settings.json.
    Zed,
    /// T3 Code, for every agent it runs, through ~/.t3/userdata/settings.json.
    #[value(alias = "t3-code", alias = "t3code")]
    T3,
}

impl Agent {
    /// The agent's name in Knode, the actor of its changes, and its kind.
    pub fn name(self) -> &'static str {
        match self {
            Agent::Gemini => "gemini-cli",
            other => other.arg(),
        }
    }

    /// What to type after `knode connect` for it.
    pub fn arg(self) -> &'static str {
        match self {
            Agent::ClaudeCode => "claude-code",
            Agent::Codex => "codex",
            Agent::Gemini => "gemini",
            Agent::ClaudeDesktop => "claude-desktop",
            Agent::Cursor => "cursor",
            Agent::Windsurf => "windsurf",
            Agent::Cline => "cline",
            Agent::RooCode => "roo-code",
            Agent::CopilotCli => "copilot-cli",
            Agent::OpenCode => "opencode",
            Agent::Amp => "amp",
            Agent::Aider => "aider",
            Agent::VsCode => "vscode",
            Agent::Zed => "zed",
            Agent::T3 => "t3",
        }
    }

    /// The agent's name as people know it.
    pub fn title(self) -> &'static str {
        match self {
            Agent::ClaudeCode => "Claude Code",
            Agent::Codex => "Codex",
            Agent::Gemini => "Gemini CLI",
            Agent::ClaudeDesktop => "Claude Desktop",
            Agent::Cursor => "Cursor",
            Agent::Windsurf => "Windsurf",
            Agent::Cline => "Cline",
            Agent::RooCode => "Roo Code",
            Agent::CopilotCli => "Copilot CLI",
            Agent::OpenCode => "OpenCode",
            Agent::Amp => "Amp",
            Agent::Aider => "Aider",
            Agent::VsCode => "GitHub Copilot in VS Code",
            Agent::Zed => "Zed",
            Agent::T3 => "T3 Code",
        }
    }

    pub const ALL: [Agent; 15] = [
        Agent::ClaudeCode,
        Agent::Codex,
        Agent::Gemini,
        Agent::ClaudeDesktop,
        Agent::Cursor,
        Agent::Windsurf,
        Agent::Cline,
        Agent::RooCode,
        Agent::CopilotCli,
        Agent::OpenCode,
        Agent::Amp,
        Agent::Aider,
        Agent::VsCode,
        Agent::Zed,
        Agent::T3,
    ];

    /// The agent with this name or `knode connect` argument.
    pub fn find(name: &str) -> Option<Agent> {
        Agent::ALL
            .into_iter()
            .find(|a| a.name() == name || a.arg() == name)
    }
}

/// The arguments the agent runs `knode` with.
fn mcp_args(agent: Agent, space: Option<&Path>) -> Vec<String> {
    let mut args = vec!["mcp".to_string(), "--agent".into(), agent.name().into()];
    if let Some(space) = space {
        args.push("--space".into());
        args.push(space.to_string_lossy().into_owned());
    }
    args
}

/// A settings file about to be changed: what it holds now and what it will hold, or `None`
/// when Knode is already there.
struct Change {
    place: Place,
    current: Option<String>,
    updated: Option<String>,
}

/// Whether `space` is the default space, links resolved.
fn is_default_space(paths: &Paths, space: &Path) -> bool {
    let real = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    knode_config::Config::load(paths)
        .ok()
        .and_then(|c| c.default_space)
        .filter(|d| !d.as_os_str().is_empty())
        .is_some_and(|d| real(&d) == real(space))
}

/// The space the agent's settings fix it to now (`--space` in the `knode` entry `connect`
/// writes), if any.
fn current_pin(agent: Agent) -> Option<String> {
    check::entries(agent, None)
        .iter()
        .find_map(|e| e.flag("--space").map(str::to_string))
}

/// `knode connect <agent>`. `space` is the space given with `--space`, if any; the agent gets
/// access to it, or to the default space, the first time.
///
/// Only a space other than the default is written into the agent's settings: an agent without
/// one follows the default space and saves to the space of the project folder it works in
/// (decision 0017). An agent fixed to another space stays fixed to it until `--space` names the
/// default one: a limit someone set is not lifted by connecting again, which the Mac app also
/// does to give a new key.
pub fn run(paths: &Paths, agent: Agent, print: bool, space: Option<&Path>) -> Result<()> {
    if agent == Agent::Aider {
        print_aider();
        return Ok(());
    }
    let knode = knode_path()?;
    let flag = space.map(crate::absolute).transpose()?;
    let previous = current_pin(agent);
    let kept = previous
        .as_deref()
        .map(Path::new)
        .filter(|old| flag.is_none() && !is_default_space(paths, old));
    let pin = kept.or_else(|| flag.as_deref().filter(|f| !is_default_space(paths, f)));
    let args = mcp_args(agent, pin);
    let would = if print { "would" } else { "will" };
    if let Some(kept) = kept {
        println!(
            "{} stays fixed to {}. To let it follow the default space and the project folder it \
             works in, name the default space: `knode connect {} --space <default space>`.\n",
            agent.name(),
            kept.display(),
            agent.arg()
        );
    }
    if let Some(flag) = &flag
        && pin.is_none()
    {
        println!(
            "{} is the default space, so the settings {would} not name it.",
            flag.display()
        );
    }
    match (&previous, pin) {
        (Some(old), None) => println!(
            "{} is fixed to {old}; it {would} follow the default space instead, and save to \
             the space of the project folder it works in when it may write there.\n",
            agent.name()
        ),
        (Some(old), Some(new)) if Path::new(old) != new => println!(
            "{} is fixed to {old}; it {would} be fixed to {} instead.\n",
            agent.name(),
            new.display()
        ),
        (None, None) if flag.is_some() => println!(),
        _ => {}
    }
    // Every settings file is read and checked before the agent gets a key, so a file that
    // cannot be changed leaves nothing half done.
    let changes = places::places(agent)?
        .into_iter()
        .map(|place| {
            let current = read_optional(&place.file)?;
            let entry = places::entry(agent, &knode, &args);
            let updated = json::set_entry(
                current.as_deref().unwrap_or(""),
                place.syntax,
                place.container,
                SERVER,
                &entry,
            )
            .with_context(|| format!("cannot add Knode to {}", place.file.display()))?;
            Ok(Change {
                place,
                current,
                updated,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let named = crate::resolve(paths, flag.as_deref().or(kept))
        .ok()
        .map(|r| r.path);
    let target = named.clone().filter(|p| p.exists());
    if print {
        println!(
            "Would give {} its own key, kept in {}.",
            agent.name(),
            store(paths).describe()
        );
        if let Some(space) = &target {
            println!(
                "Would let it read and write {} if it has no access to any space yet and you \
                 did not take that one away from it.",
                space.display()
            );
        }
        println!();
    } else {
        issue_key(paths, agent, named.as_deref())?;
    }
    match agent {
        Agent::ClaudeCode => claude_code(&knode, &args, print),
        Agent::Codex => codex(&knode, &args, print),
        _ => {
            for (i, change) in changes.into_iter().enumerate() {
                if i > 0 {
                    println!();
                }
                finish_edit(
                    &change.place.label,
                    &change.place.file,
                    change.current,
                    change.updated,
                    print,
                    &change.place.restart,
                )?;
            }
            Ok(())
        }
    }
}

/// Whether connecting `agent` lets it read and write `space`: it has access to no space yet, and
/// the person decided nothing about this one. A space taken away from it stays so, except after
/// its keys were revoked, which takes every space away: connecting it again starts over.
fn gains_access(agent: Option<&AgentInfo>, space: &Path) -> bool {
    let space = crate::spaces::canonical(space);
    let refuses = |agent: &AgentInfo| {
        let id = Manifest::read(&space).map(|m| m.id).unwrap_or_default();
        agent.has_valid_key() && agent.refused.iter().any(|r| r.is(&id, &space))
    };
    agent.is_none_or(|agent| {
        !refuses(agent)
            && agent.spaces.iter().all(|g| {
                g.level.unwrap_or(GrantLevel::None) == GrantLevel::None
                    && (!agent.has_valid_key() || crate::spaces::canonical(&g.space) != space)
            })
    })
}

/// Whether the person took Knode away from this agent: every key it had was revoked, or it was
/// told that it may see nothing in some space and may see no other. A space that cannot be read
/// now, such as one on a disk that is not here, may be one that said so. Connecting the agents found
/// on this machine leaves it so, whichever space is the default now and whatever its settings
/// say; only connecting it by name starts over.
fn taken_away(agent: &AgentInfo) -> bool {
    if !agent.has_valid_key() {
        return !agent.keys.is_empty();
    }
    let sees = |g: &SpaceGrant| g.level.is_some_and(|l| l > GrantLevel::None);
    let decided = !agent.spaces.is_empty() || !agent.refused.is_empty();
    decided && !agent.spaces.iter().any(sees)
}

/// Whether an agent whose settings already run Knode is still to be given its first access, such
/// as one connected before there was a space. One whose key was revoked is not, nor one whose
/// access cannot be read now: its space may be on a disk that is not here.
fn waits_for_access(paths: &Paths, agent: Agent, known: &[AgentInfo], flag: Option<&Path>) -> bool {
    let info = known.iter().find(|a| a.name == agent.name());
    if info.is_some_and(|i| {
        !i.has_valid_key() || taken_away(i) || i.spaces.iter().any(|g| g.level.is_none())
    }) {
        return false;
    }
    let pin = current_pin(agent).map(PathBuf::from);
    crate::resolve(paths, flag.or(pin.as_deref()))
        .is_ok_and(|r| r.path.exists() && gains_access(info, &r.path))
}

/// `knode connect --detected`: connects every agent on this machine whose settings do not run
/// Knode yet, or that has no access because there was no space when it was connected, one after
/// another, or `only` one of them. One that fails does not stop the others.
pub fn run_detected(
    paths: &Paths,
    only: Option<Agent>,
    print: bool,
    space: Option<&Path>,
) -> Result<()> {
    let found: Vec<Agent> = Agent::ALL
        .into_iter()
        .filter(|&agent| only.is_none_or(|only| only == agent))
        .filter(|&agent| agent != Agent::Aider && places::detected(agent))
        .collect();
    if found.is_empty() {
        println!(
            "No agents found on this machine. `knode connect --list` shows the ones Knode knows."
        );
        return Ok(());
    }
    // Without knowing what the person took away, nothing is connected.
    let known = match crate::service::connect().and_then(|c| c.agents()) {
        Ok(known) => Some(known),
        Err(_) if print => None,
        Err(error) => return Err(error).context("cannot read what each agent may do"),
    };
    let flag = space.map(crate::absolute).transpose()?;
    let mut missed = Vec::new();
    for agent in found {
        println!("{}", agent.title());
        let info = known.iter().flatten().find(|a| a.name == agent.name());
        let connected_before = connected(agent);
        if info.is_some_and(taken_away)
            || connected_before
                && !known
                    .as_deref()
                    .is_some_and(|known| waits_for_access(paths, agent, known, flag.as_deref()))
        {
            if connected_before {
                println!("Already connected.");
            } else {
                println!("Left as it is.");
            }
            if let Some(info) = info {
                if !info.has_valid_key() {
                    println!(
                        "Its key was revoked. `knode connect {}` gives it a new one.",
                        agent.arg()
                    );
                } else if taken_away(info) && info.spaces.iter().any(|g| g.level.is_none()) {
                    println!(
                        "What it may do cannot be read: a space it was given is not here now. \
                         `knode connect {}` connects it.",
                        agent.arg()
                    );
                } else if !info
                    .spaces
                    .iter()
                    .any(|g| g.level.is_some_and(|l| l > GrantLevel::None))
                {
                    println!(
                        "It has no access to any space. `knode agents grant {} <space> write` \
                         gives it.",
                        agent.name()
                    );
                }
            }
            println!();
            continue;
        }
        if let Err(error) = run(paths, agent, print, space) {
            eprintln!("error: {error:#}");
            missed.push(agent.arg());
        } else if !print && !connected(agent) {
            missed.push(agent.arg());
        }
        println!();
    }
    if !missed.is_empty() {
        bail!(
            "not connected: {}. `knode connect <agent>` tries one again",
            missed.join(", ")
        );
    }
    if !print {
        println!("Open a new session of each agent: it reads its settings when it starts.");
    }
    Ok(())
}

/// What to do for Aider, which cannot run MCP servers.
fn print_aider() {
    println!(
        "Aider has no MCP client yet, so Knode cannot be added to it, and nothing was changed.\n\
         \n\
         To give Aider what is in Knode:\n\
         \n\
         - Keep a live Markdown copy of a space, then add notes to the chat as read-only files:\n\
         \n\
         \x20   knode markdown folder ~/Knode/markdown\n\
         \x20   aider --read ~/Knode/markdown/<note>.md\n\
         \n\
         - Or, inside Aider, search Knode and add the results to the chat:\n\
         \n\
         \x20   /run knode search <words>\n\
         \n\
         Both read your default space (or the one in --space) as you, not as an agent."
    );
}

/// `knode connect --list`: every agent, whether it is on this machine and where Knode goes.
pub fn list() -> Result<()> {
    let home = home().ok();
    let short = |path: &Path| -> String {
        match home.as_deref().and_then(|h| path.strip_prefix(h).ok()) {
            Some(rest) => format!("~/{}", rest.display()),
            None => path.display().to_string(),
        }
    };
    let rows: Vec<(Agent, bool, String)> = Agent::ALL
        .into_iter()
        .map(|agent| {
            let detected = places::detected(agent);
            let how = match agent {
                Agent::ClaudeCode => "claude mcp add --scope user".to_string(),
                Agent::Codex if which("codex").is_some() => "codex mcp add".to_string(),
                Agent::Codex => codex_config().map_or_else(|e| e.to_string(), |f| short(&f)),
                Agent::Aider => "no MCP client; prints what to do instead".to_string(),
                _ => match places::places(agent) {
                    Ok(found) => found
                        .iter()
                        .map(|p| {
                            let known = if places::has_knode(p) {
                                " (has Knode)"
                            } else {
                                ""
                            };
                            format!("{}{known}", short(&p.file))
                        })
                        .collect::<Vec<_>>()
                        .join(", "),
                    Err(_) => "not installed in any editor".to_string(),
                },
            };
            (agent, detected, how)
        })
        .collect();
    let width = rows
        .iter()
        .map(|(a, _, _)| a.arg().len())
        .max()
        .unwrap_or(0);
    println!("{:width$}  {:8}  Where", "Agent", "Detected");
    for (agent, detected, how) in rows {
        let detected = if detected { "yes" } else { "no" };
        println!("{:width$}  {detected:8}  {how}", agent.arg());
    }
    println!("\nConnect one with `knode connect <agent>`; `--print` shows what it would change.");
    Ok(())
}

/// `knode connect --list --json`: every agent, in the order `--list` shows them, with whether it
/// is on this machine, whether its settings already run Knode as itself, and whether Knode can be
/// added to it at all (Aider has no MCP client). For the apps: they show and decide nothing else.
pub fn list_json() -> Result<()> {
    // Listing starts nothing: when Knode Service is not running, this is not known (`null`).
    let known = knode_service::Client::connect_default()
        .and_then(|c| c.agents())
        .ok();
    let taken_away = |agent: Agent| {
        known.as_ref().map(|known| {
            known
                .iter()
                .any(|a| a.name == agent.name() && taken_away(a))
        })
    };
    let agents: Vec<Value> = Agent::ALL
        .into_iter()
        .map(|agent| {
            serde_json::json!({
                "agent": agent.arg(),
                "name": agent.name(),
                "title": agent.title(),
                "detected": places::detected(agent),
                "connected": connected(agent),
                "can_connect": agent != Agent::Aider,
                "taken_away": taken_away(agent),
            })
        })
        .collect();
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({ "agents": agents }))?
    );
    Ok(())
}

/// Whether the agent's settings already run Knode as this agent (`knode mcp --agent <name>`), as
/// `knode connect` leaves them. Settings from before agent keys, or written by hand without
/// `--agent`, do not count. Whether its key still works is for Knode Service to say.
pub fn connected(agent: Agent) -> bool {
    let runs_as = |strings: Vec<String>| {
        strings
            .windows(2)
            .any(|w| w[0] == "--agent" && w[1] == agent.name())
    };
    match agent {
        Agent::Aider => false,
        Agent::ClaudeCode => claude_code_settings()
            .iter()
            .any(|f| json_server(f, "mcpServers").is_some_and(runs_as)),
        Agent::Codex => codex_server().is_some_and(runs_as),
        _ => places::places(agent).is_ok_and(|found| {
            found
                .iter()
                .any(|p| json_server(&p.file, p.container).is_some_and(runs_as))
        }),
    }
}

/// The strings of the `knode` entry under `container` in a JSON or JSONC settings file: its
/// command and its arguments, in order.
fn json_server(file: &Path, container: &str) -> Option<Vec<String>> {
    let text = fs::read_to_string(file).ok()?;
    let entry = json::get_entry(&text, container, SERVER)?;
    Some(entry_strings(&entry))
}

fn entry_strings(entry: &Value) -> Vec<String> {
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

/// Where Claude Code keeps its user MCP servers: `~/.claude.json`, and the one in
/// `CLAUDE_CONFIG_DIR` when it is set.
fn claude_code_settings() -> Vec<PathBuf> {
    let mut files = Vec::new();
    if let Ok(home) = home() {
        files.push(home.join(".claude.json"));
    }
    if let Some(dir) = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|d| !d.is_empty()) {
        files.push(PathBuf::from(dir).join(".claude.json"));
    }
    files
}

/// The arguments of `[mcp_servers.knode]` in Codex's `config.toml`.
fn codex_server() -> Option<Vec<String>> {
    let file = codex_config().ok()?;
    let doc: toml_edit::DocumentMut = fs::read_to_string(file).ok()?.parse().ok()?;
    let args = doc
        .get("mcp_servers")?
        .get(SERVER)?
        .get("args")?
        .as_array()?;
    Some(
        args.iter()
            .filter_map(|a| a.as_str().map(str::to_string))
            .collect(),
    )
}

/// The credential store of this machine.
pub fn store(paths: &Paths) -> Box<dyn KeyStore> {
    default_key_store(&paths.home)
}

/// Makes sure the agent has a valid key in the credential store and in Knode Service, and,
/// when it has no access to any space and `space` was not taken away from it, gives it write
/// access to `space`. Prints what it can do.
fn issue_key(paths: &Paths, agent: Agent, space: Option<&Path>) -> Result<()> {
    let client = crate::service::connect().context("Knode Service could not start")?;
    let store = store(paths);
    let name = agent.name();
    let known = client.agents()?.into_iter().find(|a| a.name == name);
    let gains = space.is_some_and(|space| gains_access(known.as_ref(), space));
    let stored = store
        .get(name)
        .with_context(|| format!("cannot read the key of {name} from {}", store.describe()))?;
    let valid = match (&known, &stored) {
        (Some(known), Some(key)) => {
            let fingerprint = fingerprint(key);
            known
                .keys
                .iter()
                .any(|k| k.fingerprint == fingerprint && k.revoked_at.is_none())
        }
        _ => false,
    };
    if !valid {
        let key = generate_key().context("cannot make a key")?;
        store
            .set(name, &key)
            .with_context(|| format!("cannot keep the key of {name} in {}", store.describe()))?;
        client.add_agent(name, name, &fingerprint(&key), &crate::person())?;
        println!(
            "Gave {name} its own key, kept in {}. Its old keys, if any, no longer work.",
            store.describe()
        );
    }
    match space {
        Some(space) if space.exists() => {
            if gains {
                client.set_grant(name, space, GrantLevel::Write, &crate::person())?;
            }
        }
        Some(space) => println!(
            "{} is not on this machine now, so {name} was not given access to it.",
            space.display()
        ),
        None => {
            println!(
                "There is no space yet, so {name} cannot see anything. Create one with \
                 `knode init <name>`, then run `knode connect {}` again.",
                agent.arg()
            );
            return Ok(());
        }
    }
    let info = client
        .agents()?
        .into_iter()
        .find(|a| a.name == name)
        .context("the agent was not saved")?;
    crate::agents::print_access(&info);
    if let Some(space) = space.filter(|s| s.exists()) {
        let real = crate::spaces::canonical(space);
        let sees = info.spaces.iter().any(|g| {
            g.level.is_some_and(|l| l > GrantLevel::None)
                && crate::spaces::canonical(&g.space) == real
        });
        if !sees {
            println!(
                "Its settings make it use {}, which it may not see, and connecting does not \
                 change that: `knode agents grant {name} {} write` does.",
                crate::agents::space_name(space),
                space.display()
            );
        }
    }
    println!(
        "It cannot see any other space. Change this with `knode agents grant {name} <space> \
         none|read|write`."
    );
    Ok(())
}

/// The agents whose settings run `knode mcp` without an agent key: set up before keys. They
/// stop working until they are connected again.
pub fn without_key() -> Vec<Agent> {
    let unkeyed =
        |args: Option<Vec<String>>| args.is_some_and(|a| !a.iter().any(|a| a == "--agent"));
    let mut found = Vec::new();
    if claude_code_settings()
        .iter()
        .any(|f| unkeyed(json_server(f, "mcpServers")))
    {
        found.push(Agent::ClaudeCode);
    }
    if unkeyed(codex_server()) {
        found.push(Agent::Codex);
    }
    if home().is_ok_and(|h| unkeyed(json_server(&h.join(".gemini/settings.json"), "mcpServers"))) {
        found.push(Agent::Gemini);
    }
    if claude_desktop_config().is_ok_and(|f| unkeyed(json_server(&f, "mcpServers"))) {
        found.push(Agent::ClaudeDesktop);
    }
    found
}

fn home() -> Result<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .context("cannot find your home folder: HOME is not set")
}

fn claude_desktop_config() -> Result<PathBuf> {
    let home = home()?;
    let dir = if cfg!(target_os = "macos") {
        home.join("Library/Application Support/Claude")
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join(".config"))
            .join("Claude")
    };
    Ok(dir.join("claude_desktop_config.json"))
}

pub(crate) fn codex_config() -> Result<PathBuf> {
    let dir = match std::env::var_os("CODEX_HOME").filter(|d| !d.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => home()?.join(".codex"),
    };
    Ok(dir.join("config.toml"))
}

/// The path agents should run: the `knode` found on PATH when it is this program (a stable
/// link that survives upgrades), else this program's own path.
pub(crate) fn knode_path() -> Result<PathBuf> {
    let exe = std::env::current_exe().context("cannot find the knode program")?;
    if let Some(found) = which("knode")
        && same_file(&found, &exe)
    {
        return Ok(found);
    }
    Ok(exe)
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Finds a program on PATH.
fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|candidate| is_executable(candidate))
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

/// A command line as a person would type it, quoting what needs it.
pub(crate) fn shell_line<I, S>(program: &str, args: I) -> String
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut line = program.to_string();
    for arg in args {
        let arg = arg.as_ref().to_string_lossy();
        line.push(' ');
        let plain = !arg.is_empty()
            && arg
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_./=:@+,".contains(c));
        if plain {
            line.push_str(&arg);
        } else {
            line.push('\'');
            line.push_str(&arg.replace('\'', r"'\''"));
            line.push('\'');
        }
    }
    line
}

fn run_program(program: &Path, args: &[&OsStr], shown: &str) -> Result<()> {
    let output = Command::new(program)
        .args(args)
        .output()
        .with_context(|| format!("cannot run `{shown}`"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let detail = if stderr.trim().is_empty() {
            stdout
        } else {
            stderr
        };
        bail!("`{shown}` failed: {}", detail.trim());
    }
    Ok(())
}

fn claude_code(knode: &Path, mcp: &[String], print: bool) -> Result<()> {
    let mut args: Vec<&OsStr> = [
        OsStr::new("mcp"),
        OsStr::new("add"),
        OsStr::new("--scope"),
        OsStr::new("user"),
        OsStr::new(SERVER),
        OsStr::new("--"),
        knode.as_os_str(),
    ]
    .to_vec();
    args.extend(mcp.iter().map(OsStr::new));
    let line = shell_line("claude", &args);
    if print {
        println!("Would run:\n\n  {line}");
        return Ok(());
    }
    let Some(claude) = which("claude") else {
        println!(
            "Claude Code (`claude`) is not on your PATH. Once it is installed, run:\n\n  {line}"
        );
        return Ok(());
    };
    let existing = Command::new(&claude)
        .args(["mcp", "get", SERVER])
        .output()
        .with_context(|| "cannot run `claude mcp get knode`".to_string())?;
    if existing.status.success() {
        let shown = String::from_utf8_lossy(&existing.stdout);
        if claude_runs(&shown, mcp) {
            println!("Knode is already in Claude Code.");
            return Ok(());
        }
        // Set up before agent keys, or for another space, or fixed to one: replace it.
        let remove = [
            OsStr::new("mcp"),
            OsStr::new("remove"),
            OsStr::new("--scope"),
            OsStr::new("user"),
            OsStr::new(SERVER),
        ];
        run_program(
            &claude,
            &remove,
            &shell_line("claude", remove.iter().copied()),
        )?;
    }
    run_program(&claude, &args, &line)?;
    println!("Added Knode to Claude Code. Start a new Claude Code session to use it.");
    Ok(())
}

/// Whether `claude mcp get knode` shows Knode running with exactly `mcp`: an entry with more
/// arguments, such as one that also names a space, is not the same.
fn claude_runs(shown: &str, mcp: &[String]) -> bool {
    let wanted = mcp.join(" ");
    match shown
        .lines()
        .find_map(|l| l.trim_start().strip_prefix("Args:"))
    {
        Some(args) => args.trim() == wanted,
        None => {
            shown.contains(&wanted)
                && (mcp.iter().any(|a| a == "--space") || !shown.contains("--space"))
        }
    }
}

fn codex(knode: &Path, mcp: &[String], print: bool) -> Result<()> {
    if let Some(codex) = which("codex") {
        let mut args: Vec<&OsStr> = [
            OsStr::new("mcp"),
            OsStr::new("add"),
            OsStr::new(SERVER),
            OsStr::new("--"),
            knode.as_os_str(),
        ]
        .to_vec();
        args.extend(mcp.iter().map(OsStr::new));
        let line = shell_line("codex", &args);
        if print {
            println!("Would run:\n\n  {line}");
            return Ok(());
        }
        run_program(&codex, &args, &line)?;
        println!("Added Knode to Codex. Start a new Codex session to use it.");
        return Ok(());
    }
    let file = codex_config()?;
    let current = read_optional(&file)?;
    let updated = codex_toml(current.as_deref().unwrap_or(""), knode, mcp)
        .with_context(|| format!("{} is not valid TOML; fix it and try again", file.display()))?;
    finish_edit(
        "Codex",
        &file,
        current,
        updated,
        print,
        "Start a new Codex session to use it",
    )
}

/// `config.toml` for Codex with `[mcp_servers.knode]` running `knode` with `mcp`, or `None`
/// when it already does.
fn codex_toml(text: &str, knode: &Path, mcp: &[String]) -> Result<Option<String>> {
    let mut doc: toml_edit::DocumentMut = text.parse()?;
    let command = knode.to_string_lossy().into_owned();
    let servers = doc
        .entry("mcp_servers")
        .or_insert_with(|| {
            let mut table = toml_edit::Table::new();
            table.set_implicit(true);
            toml_edit::Item::Table(table)
        })
        .as_table_like_mut()
        .context("mcp_servers must be a table")?;
    let same = servers
        .get(SERVER)
        .and_then(|s| s.as_table_like())
        .is_some_and(|s| {
            let args: Option<Vec<&str>> = s
                .get("args")
                .and_then(|a| a.as_array())
                .map(|a| a.iter().filter_map(|v| v.as_str()).collect());
            s.get("command").and_then(|c| c.as_str()) == Some(command.as_str())
                && args.is_some_and(|a| a.iter().eq(mcp.iter()))
        });
    if same {
        return Ok(None);
    }
    let mut table = toml_edit::Table::new();
    table.insert("command", toml_edit::value(command));
    let mut args = toml_edit::Array::new();
    for arg in mcp {
        args.push(arg.as_str());
    }
    table.insert("args", toml_edit::value(args));
    servers.insert(SERVER, toml_edit::Item::Table(table));
    Ok(Some(doc.to_string()))
}

fn read_optional(file: &Path) -> Result<Option<String>> {
    match fs::read_to_string(file) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("cannot read {}", file.display())),
    }
}

fn backup_path(file: &Path) -> PathBuf {
    let mut name = file.file_name().unwrap_or_default().to_os_string();
    name.push(".");
    name.push(BACKUP_SUFFIX);
    file.with_file_name(name)
}

fn finish_edit(
    name: &str,
    file: &Path,
    current: Option<String>,
    updated: Option<String>,
    print: bool,
    restart: &str,
) -> Result<()> {
    let Some(updated) = updated else {
        println!("Knode is already in {name} ({}).", file.display());
        return Ok(());
    };
    if print {
        println!("Would write {}:\n\n{updated}", file.display());
        return Ok(());
    }
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
    }
    if current.is_some() {
        let backup = backup_path(file);
        fs::copy(file, &backup)
            .with_context(|| format!("cannot back up {} first", file.display()))?;
        println!("Backed up {} to {}", file.display(), backup.display());
    }
    write_atomic(file, &updated)?;
    println!("Added Knode to {name} in {}. {restart}.", file.display());
    Ok(())
}

/// Replaces a file in one step, keeping its permissions.
fn write_atomic(file: &Path, text: &str) -> Result<()> {
    let mut tmp_name = file.file_name().unwrap_or_default().to_os_string();
    tmp_name.push(".knode-tmp");
    let tmp = file.with_file_name(tmp_name);
    fs::write(&tmp, text).with_context(|| format!("cannot write {}", tmp.display()))?;
    if let Ok(meta) = fs::metadata(file) {
        let _ = fs::set_permissions(&tmp, meta.permissions());
    }
    fs::rename(&tmp, file).with_context(|| format!("cannot write {}", file.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_only_what_needs_it() {
        assert_eq!(
            shell_line(
                "claude",
                ["mcp", "--", "/Applications/Knode.app/knode", "mcp"]
            ),
            "claude mcp -- /Applications/Knode.app/knode mcp"
        );
        assert_eq!(
            shell_line("x", ["/Users/a b/knode", "it's"]),
            r"x '/Users/a b/knode' 'it'\''s'"
        );
    }

    fn mcp() -> Vec<String> {
        mcp_args(Agent::Gemini, None)
    }

    #[test]
    fn an_entry_fixed_to_a_space_is_not_the_same_as_one_that_is_not() {
        let free = mcp_args(Agent::ClaudeCode, None);
        let fixed = mcp_args(Agent::ClaudeCode, Some(Path::new("/k/Work.knode")));
        let get = |args: &str| {
            format!(
                "knode:\n  Scope: User config\n  Type: stdio\n  Command: /bin/knode\n  Args: {args}\n"
            )
        };
        let pinned = get("mcp --agent claude-code --space /k/Work.knode");
        assert!(!claude_runs(&pinned, &free));
        assert!(claude_runs(&pinned, &fixed));
        assert!(claude_runs(&get("mcp --agent claude-code"), &free));
        assert!(!claude_runs(&get("mcp --agent claude-code"), &fixed));
        // Without an Args line, the arguments are looked for anywhere.
        assert!(!claude_runs(
            "mcp --agent claude-code --space /k/Work.knode",
            &free
        ));
        assert!(claude_runs("mcp --agent claude-code", &free));
    }

    #[test]
    fn json_keeps_other_servers_and_order() {
        let knode = Path::new("/bin/knode");
        let entry = places::entry(Agent::Gemini, knode, &mcp());
        let set =
            |text: &str| json::set_entry(text, json::Syntax::Json, "mcpServers", SERVER, &entry);
        let text = r#"{"theme": "dark", "mcpServers": {"other": {"command": "x"}}, "a": 1}"#;
        let out = set(text).unwrap().unwrap();
        let value: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(value["mcpServers"]["other"]["command"], "x");
        assert_eq!(value["mcpServers"]["knode"]["command"], "/bin/knode");
        assert_eq!(
            value["mcpServers"]["knode"]["args"],
            serde_json::json!(["mcp", "--agent", "gemini-cli"])
        );
        let keys: Vec<&String> = value.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["theme", "mcpServers", "a"]);
        assert_eq!(set(&out).unwrap(), None);
        assert!(set("").unwrap().is_some());
        assert!(set("[1]").is_err());
        assert!(set("{nope").is_err());
        assert!(set(r#"{"mcpServers": 3}"#).is_err());
    }

    #[test]
    fn every_agent_has_a_distinct_name() {
        for agent in Agent::ALL {
            assert_eq!(Agent::find(agent.arg()), Some(agent));
            assert_eq!(Agent::find(agent.name()), Some(agent));
            let value = agent.to_possible_value().unwrap();
            assert_eq!(value.get_name(), agent.arg());
        }
    }

    #[test]
    fn toml_keeps_the_rest_of_the_file() {
        let knode = Path::new("/bin/knode");
        let mcp = &mcp_args(Agent::Codex, None);
        let text = "# my settings\nmodel = \"o3\"\n\n[mcp_servers.other]\ncommand = \"x\"\n";
        let out = codex_toml(text, knode, mcp).unwrap().unwrap();
        assert!(out.starts_with("# my settings\nmodel = \"o3\"\n"), "{out}");
        assert!(
            out.contains("[mcp_servers.other]\ncommand = \"x\""),
            "{out}"
        );
        assert!(
            out.contains(
                "[mcp_servers.knode]\ncommand = \"/bin/knode\"\nargs = [\"mcp\", \"--agent\", \"codex\"]"
            ),
            "{out}"
        );
        assert_eq!(codex_toml(&out, knode, mcp).unwrap(), None);
        let fresh = codex_toml("", knode, mcp).unwrap().unwrap();
        assert_eq!(
            fresh,
            "[mcp_servers.knode]\ncommand = \"/bin/knode\"\nargs = [\"mcp\", \"--agent\", \"codex\"]\n"
        );
        assert!(codex_toml("mcp_servers = 3", knode, mcp).is_err());
    }
}
