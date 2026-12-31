//! `knode mcp --standalone`: a memory for someone who only adds one MCP server to their agent.
//!
//! Nothing happens until the agent calls a tool. Then, on a machine with no Knode at all, it makes
//! the space [`SPACE_NAME`], notes its id in `config.toml` and gives the agent its own key and
//! write access to it. Another agent started the same way joins that space by itself, only while:
//!
//! - it is the only space Knode knows here, and its id is the one noted;
//! - every agent of this machine can still write to it. Once the person takes access away from
//!   one, they decide who comes in: agents choose their own names, so one that was put out could
//!   come back under another.
//!
//! With any other space, nothing is given: the agent gets a message with the command the person
//! runs, as with `knode mcp`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use knode_config::{Config, Paths, SpaceSource};
use knode_format::{GrantLevel, Manifest, setting_keys};
use knode_mcp::{Backend, DirectBackend, FirstUse, KnodeServer};
use knode_service::keys::{fingerprint, generate_key};
use knode_service::{AGENTS_FILE, AgentInfo, Client, FileLock, REMOTE_AGENT_PREFIX};

use crate::connect::{self, Agent};
use crate::spaces::canonical;

/// The name of the space made on a machine with no Knode.
const SPACE_NAME: &str = "Memory";
/// The file in the Knode home that one agent at a time holds while it joins.
const LOCK_FILE: &str = "standalone.lock";
/// How long an agent waits for another that is joining.
const LOCK_WAIT: Duration = Duration::from_secs(30);
/// The most characters of the name a client gives itself that are kept.
const LONGEST_NAME: usize = 40;

/// Runs the MCP server of `knode mcp --standalone`.
pub fn mcp(paths: &Paths, flag: Option<&Path>, agent: Option<String>) -> Result<()> {
    let Ok(flag) = crate::named_space(paths, flag) else {
        // It says which space is missing.
        return crate::mcp(paths, flag, agent);
    };
    let given = crate::resolve(paths, flag.as_deref())
        .ok()
        .filter(|r| matches!(r.source, SpaceSource::Flag | SpaceSource::Env))
        .map(|r| r.path);
    let not_yet = DirectBackend::unavailable("Knode has not started yet: call a tool first.");
    let server = KnodeServer::new(Box::new(not_yet) as Box<dyn Backend>)
        .given(given.is_some())
        .working_in(std::env::current_dir().ok())
        .first_use(Standalone {
            paths: paths.clone(),
            given,
            agent: agent.or_else(|| crate::env(crate::AGENT_VAR)),
            key: crate::env(crate::AGENT_KEY_VAR),
        });
    knode_mcp::serve_stdio(server).context("the MCP server stopped")
}

struct Standalone {
    paths: Paths,
    /// The space given with `--space` or `KNODE_SPACE`.
    given: Option<PathBuf>,
    /// The name given with `--agent` or `KNODE_AGENT`.
    agent: Option<String>,
    /// The key in `KNODE_AGENT_KEY`.
    key: Option<String>,
}

impl FirstUse<Box<dyn Backend>> for Standalone {
    fn look(&self, client: &str) -> Option<Box<dyn Backend>> {
        if self.is_new_here().unwrap_or(true) {
            return None;
        }
        let service = crate::service::connect().ok()?;
        let config = Config::load(&self.paths).ok()?;
        self.already_in(&service, &config, &self.name(client))
            .ok()?
    }

    fn start(&self, client: &str) -> Result<Box<dyn Backend>, String> {
        self.join(&self.name(client))
            .unwrap_or_else(|e| Err(format!("Knode cannot start this memory: {e:#}.")))
    }
}

/// The backend, or what to tell the person.
type Joined = Result<Box<dyn Backend>, String>;

impl Standalone {
    fn name(&self, client: &str) -> String {
        agent_name(self.agent.as_deref().unwrap_or(client))
    }

    /// Whether there is no Knode on this machine: no space, known or in the spaces folder, no
    /// agent, and none ever made here by this mode.
    fn is_new_here(&self) -> Result<bool> {
        let config = Config::load(&self.paths)?;
        Ok(self.given.is_none()
            && self.key.is_none()
            && config.standalone_space.is_none()
            && config.known_spaces().is_empty()
            && self.paths.spaces_in_dir()?.is_empty()
            && !self.paths.home.join(AGENTS_FILE).exists())
    }

    fn join(&self, name: &str) -> Result<Joined> {
        std::fs::create_dir_all(&self.paths.home)
            .with_context(|| format!("cannot make {}", self.paths.home.display()))?;
        let _one_at_a_time = FileLock::wait(&self.paths.home.join(LOCK_FILE), LOCK_WAIT)?;
        if self.is_new_here()? {
            self.create()?;
        }
        let config = Config::load(&self.paths)?;
        let client = crate::service::connect().context("Knode Service could not start")?;
        if let Some(backend) = self.already_in(&client, &config, name)? {
            return Ok(Ok(backend));
        }
        let agents = client.agents()?;
        let known = agents.iter().find(|a| a.name == name);
        let memory = Memory::find(&self.paths, &config)?
            .filter(|m| self.given.as_ref().is_none_or(|given| same(given, &m.path)))
            // A new key would open its other spaces too.
            .filter(|m| known.is_none_or(|a| sees(a).all(|space| same(space, &m.path))));
        let Some(memory) = memory else {
            return Ok(Err(self.no_access(&config, name)));
        };
        if known.is_some_and(|agent| sees(agent).next().is_some()) {
            // The person gave it a level again after revoking its key, or the key is gone from
            // this machine: a new key, and the level it has.
            let key = self.give_key(&client, name, known)?;
            return Ok(Ok(crate::service::agent_backend(&memory.path, key)?));
        }
        if !memory.is_open(&agents, known) {
            // With a key and no access, `knode agents grant` is all the person has to run.
            if known.is_none() {
                self.give_key(&client, name, None)?;
            }
            return Ok(Err(format!(
                "{name} has no access to this memory: the user decides who comes in. If they \
                 want {name} to use it, they can run `knode agents grant {name} {} write` in a \
                 terminal; then try again.",
                crate::shell_path(&memory.path)
            )));
        }
        let key = self.give_key(&client, name, known)?;
        client.set_grant(name, &memory.path, GrantLevel::Write, &crate::person())?;
        Ok(Ok(crate::service::agent_backend(&memory.path, key)?))
    }

    /// Makes the space, the default one from now on.
    fn create(&self) -> Result<()> {
        let mut config = Config::load(&self.paths)?;
        if config.embeddings.is_none() {
            // Before Knode Service starts, or it would download the search model at once.
            config.set_embeddings(false);
            config.save(&self.paths)?;
        }
        let client = crate::service::connect().context("Knode Service could not start")?;
        // One that was running already reads the setting again.
        client.index_status()?;
        let path = self.paths.space_path(SPACE_NAME);
        let space = client
            .create_space(&path, SPACE_NAME)
            .with_context(|| format!("cannot create the space at {}", path.display()))?;
        // Only what agents save: not every conversation, once the space has a project.
        client.set_setting(
            &path,
            setting_keys::CAPTURE_ENABLED,
            Some("off"),
            &crate::person(),
        )?;
        let mut config = Config::load(&self.paths)?;
        config.set_default_space(&path);
        config.standalone_space = Some(space.id);
        Ok(config.save(&self.paths)?)
    }

    /// The backend of an agent with a key that works and a space it may read, or with the key in
    /// `KNODE_AGENT_KEY`.
    fn already_in(
        &self,
        client: &Client,
        config: &Config,
        name: &str,
    ) -> Result<Option<Box<dyn Backend>>> {
        let default = knode_config::resolve_space_from_env(self.given.as_deref(), config)
            .ok()
            .map(|r| r.path);
        if let (Some(key), Some(space)) = (&self.key, &default) {
            return Ok(Some(crate::service::agent_backend(space, key.clone())?));
        }
        let Some(agent) = client.agents()?.into_iter().find(|a| a.name == name) else {
            return Ok(None);
        };
        let Some(key) = self.working_key(&agent)? else {
            return Ok(None);
        };
        let seen: Vec<&PathBuf> = sees(&agent).collect();
        let space = match (&self.given, &default) {
            (Some(given), _) => Some(given),
            (None, Some(default)) if seen.iter().any(|s| same(s, default)) => Some(default),
            _ => seen.first().copied(),
        };
        match space {
            Some(space) if !seen.is_empty() => Ok(Some(crate::service::agent_backend(space, key)?)),
            _ => Ok(None),
        }
    }

    /// The key kept on this machine for the agent, when it is one of its valid ones.
    fn working_key(&self, agent: &AgentInfo) -> Result<Option<String>> {
        let store = connect::store(&self.paths);
        let key = store.get(&agent.name).with_context(|| {
            format!(
                "cannot read the key of {} from {}",
                agent.name,
                store.describe()
            )
        })?;
        Ok(key.filter(|key| {
            let fingerprint = fingerprint(key);
            agent
                .keys
                .iter()
                .any(|k| k.fingerprint == fingerprint && k.revoked_at.is_none())
        }))
    }

    /// The key of the agent that joins, made now unless it has one that works.
    fn give_key(&self, client: &Client, name: &str, known: Option<&AgentInfo>) -> Result<String> {
        if let Some(agent) = known
            && let Some(key) = self.working_key(agent)?
        {
            return Ok(key);
        }
        let store = connect::store(&self.paths);
        let key = generate_key().context("cannot make a key")?;
        store
            .set(name, &key)
            .with_context(|| format!("cannot keep the key of {name} in {}", store.describe()))?;
        let kind = Agent::find(name).map(Agent::name).unwrap_or(name);
        client.add_agent(name, kind, &fingerprint(&key), &crate::person())?;
        Ok(key)
    }

    /// What to say on a machine whose spaces this mode did not make.
    fn no_access(&self, config: &Config, name: &str) -> String {
        let space = match crate::resolve(&self.paths, self.given.as_deref()) {
            Ok(space) => space.path,
            Err(e) => {
                return format!(
                    "Knode has no space to use: {e:#}. Ask the user to run `knode init <name>` \
                     in a terminal."
                );
            }
        };
        if !space.exists() {
            let made = match config.standalone_space {
                Some(_) => " It was made for this memory, and no other is made in its place.",
                None => "",
            };
            return format!(
                "The Knode space {} is not there now.{made} Ask the user to put it back or \
                 connect its disk, or to run `knode init <name>` in a terminal for a new one.",
                space.display()
            );
        }
        match Agent::find(name) {
            Some(agent) => format!(
                "This machine already has a Knode, and {name} has no access to it. Ask the user \
                 to run `knode connect {}` in a terminal, then try again.",
                agent.arg()
            ),
            None => format!(
                "This machine already has a Knode, and {name} has no access to it. Knode gives \
                 access to the agents `knode connect --list` shows, with `knode connect \
                 <agent>`, and {name} is not one of them. Tell the user."
            ),
        }
    }
}

/// The space this mode made, on this machine now.
struct Memory {
    path: PathBuf,
    /// Whether Knode knows no other space here.
    alone: bool,
}

impl Memory {
    fn find(paths: &Paths, config: &Config) -> Result<Option<Memory>> {
        let Some(id) = &config.standalone_space else {
            return Ok(None);
        };
        // One that is not here now, such as on another disk, counts as another space.
        let mut all = config.known_spaces();
        for path in paths.spaces_in_dir()? {
            if !all.iter().any(|known| same(known, &path)) {
                all.push(path);
            }
        }
        let memory = all
            .iter()
            .find(|path| Manifest::read(path).is_ok_and(|m| m.id == *id));
        Ok(memory.map(|path| Memory {
            path: path.clone(),
            alone: all.len() == 1,
        }))
    }

    /// Whether the agent `known` (`None` for one Knode never saw here) joins by itself: the
    /// person made no other space, and took nothing away from any agent.
    fn is_open(&self, agents: &[AgentInfo], known: Option<&AgentInfo>) -> bool {
        // One stopped halfway through joining has a key, and nothing was decided about it.
        let undecided =
            |a: &AgentInfo| a.has_valid_key() && a.spaces.is_empty() && a.refused.is_empty();
        let writes = |a: &AgentInfo| {
            a.has_valid_key()
                && a.spaces
                    .iter()
                    .any(|g| g.level == Some(GrantLevel::Write) && same(&g.space, &self.path))
        };
        self.alone
            && known.is_none_or(undecided)
            && agents.iter().all(|a| undecided(a) || writes(a))
    }
}

/// The spaces an agent may read.
fn sees(agent: &AgentInfo) -> impl Iterator<Item = &PathBuf> {
    agent
        .spaces
        .iter()
        .filter(|g| g.level.is_some_and(|l| l > GrantLevel::None))
        .map(|g| &g.space)
}

fn same(a: &Path, b: &Path) -> bool {
    canonical(a) == canonical(b)
}

/// The name in Knode of a client that calls itself `claimed`: that of an agent Knode knows, or
/// what is left of it as lower case letters, digits and `-`. It is text of others: it goes into
/// commands the person is asked to run.
fn agent_name(claimed: &str) -> String {
    let words: String = claimed
        .chars()
        .map(|c| match c.is_ascii_alphanumeric() {
            true => c.to_ascii_lowercase(),
            false => '-',
        })
        .collect();
    let words: Vec<&str> = words.split('-').filter(|w| !w.is_empty()).collect();
    let mut name = words.join("-");
    let starts_well = name.starts_with(|c: char| c.is_ascii_lowercase());
    if name.is_empty() {
        name = knode_mcp::UNKNOWN_AGENT.into();
    } else if !starts_well || format!("{name}-").starts_with(REMOTE_AGENT_PREFIX) {
        name.insert_str(0, "agent-");
    }
    name.truncate(LONGEST_NAME);
    let name = name.trim_end_matches('-');
    let agent = match name {
        "claude-ai" => Some(Agent::ClaudeDesktop),
        "codex-mcp-client" => Some(Agent::Codex),
        "gemini-cli-mcp-client" => Some(Agent::Gemini),
        "cursor-vscode" => Some(Agent::Cursor),
        "visual-studio-code" => Some(Agent::VsCode),
        name => Agent::find(name),
    };
    agent.map(Agent::name).unwrap_or(name).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_claimed_name_is_only_ever_a_plain_agent_name() {
        for (claimed, name) in [
            ("claude-code", "claude-code"),
            ("Claude Code", "claude-code"),
            ("claude-ai", "claude-desktop"),
            ("codex-mcp-client", "codex"),
            ("gemini", "gemini-cli"),
            ("Visual Studio Code", "vscode"),
            ("T3 Code", "t3-code"),
            ("", "mcp-client"),
            ("\u{202e}\u{1b}[2J", "agent-2j"),
            ("../../etc/passwd", "etc-passwd"),
            ("x; rm -rf ~ #`id`", "x-rm-rf-id"),
            ("remote-claude", "agent-remote-claude"),
            ("Remote", "agent-remote"),
            ("7zip", "agent-7zip"),
            ("---", "mcp-client"),
        ] {
            assert_eq!(agent_name(claimed), name, "{claimed:?}");
        }
        let long = agent_name(&"ab ".repeat(500));
        assert!(long.len() <= LONGEST_NAME && !long.ends_with('-'), "{long}");
    }
}
