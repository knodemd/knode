//! `knode agents`: list the agents of this machine, the ones whose conversations are captured,
//! change what they may do in each space, and revoke their keys.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Subcommand, ValueEnum};
use knode_config::{Config, Paths};
use knode_format::{GrantLevel, Manifest};
use knode_service::AgentInfo;

use crate::connect::{self, Agent};

#[derive(Debug, Subcommand)]
pub enum Action {
    /// List the agents of this machine, what they may do in each space, and the agents whose
    /// conversations are captured.
    List,
    /// Set what an agent may do in a space: none (the space is invisible to it), read or write.
    Grant {
        /// The agent, such as claude-code.
        agent: String,
        /// The space: a .knode path, or the name of a space in ~/Knode.
        #[arg(value_name = "SPACE")]
        target: String,
        /// none, read or write.
        level: Level,
    },
    /// Revoke every key of an agent and take away its access to every space.
    Revoke {
        /// The agent, such as claude-code.
        agent: String,
    },
}

/// What an agent may do in a space.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Level {
    /// Nothing: the space is invisible to it.
    None,
    /// Read only.
    Read,
    /// Read and write.
    Write,
}

impl From<Level> for GrantLevel {
    fn from(level: Level) -> Self {
        match level {
            Level::None => GrantLevel::None,
            Level::Read => GrantLevel::Read,
            Level::Write => GrantLevel::Write,
        }
    }
}

pub fn run(paths: &Paths, action: Action) -> Result<()> {
    match action {
        Action::List => list(paths),
        Action::Grant {
            agent,
            target,
            level,
        } => grant(paths, &agent, &target, level.into()),
        Action::Revoke { agent } => revoke(paths, &agent),
    }
}

/// The agent's name in Knode: `gemini` is `gemini-cli`.
fn agent_name(arg: &str) -> String {
    Agent::find(arg).map_or_else(|| arg.to_string(), |a| a.name().to_string())
}

/// A space given as a path, or as the name of a space in ~/Knode.
/// Where the space `arg` names is, or was.
pub(crate) fn named_path(paths: &Paths, arg: &str) -> Result<PathBuf> {
    let looks_like_path = arg.contains('/') || arg.ends_with(knode_format::EXTENSION);
    let path = if looks_like_path {
        crate::absolute(Path::new(arg))?
    } else {
        // One made before some characters were left out of file names.
        let literal = paths.spaces_dir.join(format!("{arg}.knode"));
        match literal.exists() {
            true => literal,
            false => paths.space_path(arg),
        }
    };
    Ok(path)
}

pub(crate) fn space_name(path: &Path) -> String {
    Manifest::read(path).map_or_else(|_| path.display().to_string(), |m| m.name)
}

pub(crate) fn describe(level: GrantLevel) -> &'static str {
    match level {
        GrantLevel::None => "cannot see",
        GrantLevel::Read => "can read",
        GrantLevel::Write => "can read and write",
    }
}

/// Prints what an agent may do in each space it was given.
pub fn print_access(agent: &AgentInfo) {
    let mut any = false;
    for grant in &agent.spaces {
        let Some(level) = grant.level else {
            continue;
        };
        any = true;
        println!(
            "{} {} {} ({}).",
            agent.name,
            describe(level),
            space_name(&grant.space),
            grant.space.display()
        );
    }
    if !any {
        println!("{} cannot see any space.", agent.name);
    }
}

fn list(paths: &Paths) -> Result<()> {
    let client = crate::service::connect().context("Knode Service could not start")?;
    let agents = client.agents()?;
    if agents.is_empty() {
        println!("No agents yet. Connect one with `knode connect claude-code`.");
    }
    let remote = crate::remote::claims(&client, &agents);
    for agent in &agents {
        let key = if agent.has_valid_key() {
            "has a key"
        } else {
            "revoked"
        };
        let claim = remote
            .get(&agent.name)
            .map(|claim| format!(", from elsewhere: {claim}"))
            .unwrap_or_default();
        println!("{} ({}, {key}){claim}", agent.name, agent.kind);
        for grant in &agent.spaces {
            if !grant.space.exists() {
                println!(
                    "  {}  missing; `knode agents grant {} \"{}\" none` forgets it",
                    grant.space.display(),
                    agent.name,
                    grant.space.display()
                );
                continue;
            }
            let level = grant.level.map_or("cannot be opened now", |l| l.as_str());
            println!(
                "  {}  {}  {level}",
                space_name(&grant.space),
                grant.space.display()
            );
        }
        if agent.spaces.is_empty() {
            println!("  no spaces");
        }
    }
    let unkeyed: Vec<Agent> = connect::without_key()
        .into_iter()
        .filter(|a| !agents.iter().any(|known| known.name == a.name()))
        .collect();
    if !unkeyed.is_empty() {
        println!();
        println!(
            "Set up before agents had their own keys, and stopped until connected again: {}.",
            unkeyed
                .iter()
                .map(|a| a.name())
                .collect::<Vec<_>>()
                .join(", ")
        );
        for agent in unkeyed {
            println!(
                "  `knode connect {}` gives it a key and write access to your default space.",
                agent.arg()
            );
        }
    }
    println!();
    print_captured(paths)?;
    Ok(())
}

/// Prints the agents whose sessions are on this machine, and so are captured, or that capture
/// is off.
fn print_captured(paths: &Paths) -> Result<()> {
    if !Config::load(paths)?.capture_enabled() {
        println!(
            "Capture of agent conversations is off (`capture = false` in {}).",
            paths.config_file().display()
        );
        return Ok(());
    }
    let found = captured_agents();
    if found.is_empty() {
        println!("No agent sessions on this machine yet: nothing to capture.");
        return Ok(());
    }
    println!("Conversations captured from:");
    let width = found.iter().map(|(a, _)| a.name().len()).max().unwrap_or(0);
    for (agent, root) in &found {
        println!("  {:width$}  {}", agent.name(), root.display());
    }
    Ok(())
}

/// The agents whose session folder is on this machine, with the folder.
fn captured_agents() -> Vec<(knode_ingest::Agent, PathBuf)> {
    knode_ingest::Agent::ALL
        .into_iter()
        .filter_map(|agent| {
            let root = knode_ingest::default_roots(agent)
                .into_iter()
                .find(|root| root.is_dir())?;
            Some((agent, root))
        })
        .collect()
}

fn grant(paths: &Paths, agent: &str, space: &str, level: GrantLevel) -> Result<()> {
    let name = agent_name(agent);
    let path = named_path(paths, space)?;
    let client = crate::service::connect().context("Knode Service could not start")?;
    if !path.exists() {
        let listed = client
            .agents()?
            .iter()
            .any(|a| a.name == name && a.spaces.iter().any(|g| g.space == path));
        if level != GrantLevel::None || !listed {
            bail!("there is no space at {}", path.display());
        }
        client.set_grant(&name, &path, level, &crate::person())?;
        println!(
            "Forgot {} for {name}: the space is not there any more. If it is somewhere else now, \
             {name} cannot open it there either until you give it access again.",
            path.display()
        );
        return Ok(());
    }
    client.set_grant(&name, &path, level, &crate::person())?;
    println!(
        "{name} {} {} ({}) now.",
        describe(level),
        space_name(&path),
        path.display()
    );
    let has_key = client
        .agents()?
        .iter()
        .any(|a| a.name == name && a.has_valid_key());
    if level != GrantLevel::None && !has_key {
        println!(
            "It has no key, so it cannot use this yet: `knode connect {}` connects it.",
            Agent::find(&name).map_or(name.as_str(), |a| a.arg())
        );
    }
    Ok(())
}

fn revoke(paths: &Paths, agent: &str) -> Result<()> {
    let name = agent_name(agent);
    let client = crate::service::connect().context("Knode Service could not start")?;
    client.revoke_agent(&name, &crate::person())?;
    let store = connect::store(paths);
    store
        .delete(&name)
        .with_context(|| format!("cannot remove the key of {name} from {}", store.describe()))?;
    println!(
        "Revoked the keys of {name}: it cannot see any space now. `knode connect {}` connects it \
         again.",
        Agent::find(&name).map_or(name.as_str(), |a| a.arg())
    );
    Ok(())
}
