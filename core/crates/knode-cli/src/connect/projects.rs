//! `knode folders check`: for each project folder, the space its conversations go to, the folders
//! it overlaps, and what each connected agent may do there and where it saves. A project folder
//! routes conversations and nothing else, so this says when an agent's settings, or its access,
//! send it to another space, with the step that solves it. Changes nothing.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Result;
use knode_config::workflow::{self, Status};
use knode_config::{Config, Paths};
use knode_format::GrantLevel;
use knode_service::AgentInfo;
use knode_service::markdown::resolve_path;
use knode_service::spaces::{self, FolderOverlap, MappedFolder, SpaceFolders};
use serde::Serialize;

use super::Agent;
use super::check::{self, Entry, Inputs, Report};
use crate::instructions;

/// Everything `knode folders check --json` prints.
#[derive(Debug, Serialize)]
struct Projects {
    projects: Vec<Project>,
    /// Whether Knode Service said what the agents may do. When it did not, `may` is empty.
    access_known: bool,
    /// Whether any agent is connected.
    any_agent: bool,
}

/// A project folder, once however many spaces have it.
#[derive(Debug, Serialize)]
struct Project {
    /// The folder as the spaces record it.
    path: String,
    /// The folder on this machine, when it can be resolved.
    local: Option<PathBuf>,
    missing: bool,
    /// The spaces that have it: where its conversations go when capture is on.
    destinations: Vec<MappedFolder>,
    /// The project folders it overlaps, in these spaces or others.
    overlaps: Vec<FolderOverlap>,
    agents: Vec<ProjectAgent>,
    /// Knode's instructions for the connected agents that read them from the project.
    instructions: Vec<ProjectInstructions>,
}

/// A connected agent, as it works in one project.
#[derive(Debug, Serialize)]
struct ProjectAgent {
    /// Its name in Knode.
    name: String,
    title: String,
    /// What it may do in each space of the project.
    may: Vec<Access>,
    /// Which space it uses there, and what is wrong. `None` for an agent whose settings are not
    /// on this machine, or that Knode did not write.
    check: Option<Report>,
}

#[derive(Debug, Serialize)]
struct Access {
    space: PathBuf,
    space_name: String,
    level: GrantLevel,
}

#[derive(Debug, Serialize)]
struct ProjectInstructions {
    /// What to type after `knode instructions`.
    agent: &'static str,
    title: &'static str,
    file: PathBuf,
    /// `missing`, `current`, `outdated`, `broken`, `unreadable` or `overridden`.
    state: &'static str,
}

impl Project {
    fn has_problem(&self) -> bool {
        self.agents
            .iter()
            .any(|a| a.check.as_ref().is_some_and(|c| !c.ok))
    }
}

/// `knode folders check`: every project folder, or with `folder` the one that holds it. Fails when
/// an agent does not reach the space of a project, unless `json` asks for the report.
pub fn run(paths: &Paths, folder: Option<&Path>, json: bool) -> Result<()> {
    let config = Config::load(paths)?;
    let client = crate::service::client();
    let all = crate::spaces::routed_spaces(paths, client.as_ref(), None)?;
    let agents = client.as_ref().and_then(|c| c.agents().ok());
    let mut found = Projects {
        projects: look(&all, &config, agents.as_deref(), &check::entries),
        access_known: agents.is_some(),
        any_agent: false,
    };
    found.any_agent = found.projects.iter().any(|p| !p.agents.is_empty());
    if let Some(folder) = folder {
        let folder = crate::absolute(folder)?;
        let mut holders = spaces::project_destinations(&all, &folder);
        if holders.is_empty()
            && let Ok(real) = fs::canonicalize(&folder)
        {
            holders = spaces::project_destinations(&all, &real);
        }
        found
            .projects
            .retain(|p| holders.first().is_some_and(|h| h.path == p.path));
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&found)?);
        return Ok(());
    }
    print(&found, folder);
    let wrong = found.projects.iter().filter(|p| p.has_problem()).count();
    if wrong > 0 {
        anyhow::bail!("in {wrong} of the projects, an agent does not reach the project's space");
    }
    Ok(())
}

/// Looks at every project folder of `spaces`. `entries` reads the agents' settings.
fn look(
    spaces: &[SpaceFolders],
    config: &Config,
    agents: Option<&[AgentInfo]>,
    entries: &dyn Fn(Agent, Option<&Path>) -> Vec<Entry>,
) -> Vec<Project> {
    let mut by_path: BTreeMap<String, Vec<MappedFolder>> = BTreeMap::new();
    for folder in spaces::project_folders(spaces) {
        by_path.entry(folder.path.clone()).or_default().push(folder);
    }
    let overlaps = spaces::folder_overlaps(spaces);
    by_path
        .into_iter()
        .map(|(path, destinations)| {
            let local = resolve_path(&path);
            let mut project = Project {
                overlaps: overlaps
                    .iter()
                    .filter(|o| o.outer.path == path || o.inner.path == path)
                    .cloned()
                    .collect(),
                missing: !local.as_deref().is_some_and(Path::is_dir),
                agents: Vec::new(),
                instructions: Vec::new(),
                path,
                local,
                destinations,
            };
            project.agents = agents_in(&project, config, agents, entries);
            project.instructions = instructions_in(&project);
            project
        })
        .collect()
}

/// The connected agents: those whose settings run Knode, then those Knode knows by their key only,
/// such as one that connects from elsewhere.
fn agents_in(
    project: &Project,
    config: &Config,
    agents: Option<&[AgentInfo]>,
    entries: &dyn Fn(Agent, Option<&Path>) -> Vec<Entry>,
) -> Vec<ProjectAgent> {
    let may = |name: &str| -> Vec<Access> {
        let Some(agents) = agents else {
            return Vec::new();
        };
        let info = agents.iter().find(|a| a.name == name && a.has_valid_key());
        project
            .destinations
            .iter()
            .map(|d| Access {
                space: d.space.clone(),
                space_name: d.space_name.clone(),
                level: info
                    .and_then(|i| {
                        i.spaces
                            .iter()
                            .find(|g| crate::spaces::canonical(&g.space) == d.space)
                    })
                    .and_then(|g| g.level)
                    .unwrap_or(GrantLevel::None),
            })
            .collect()
    };
    let mut found = Vec::new();
    for agent in Agent::ALL {
        let settings = entries(agent, project.local.as_deref());
        if !settings.iter().any(Entry::runs_mcp) {
            continue;
        }
        found.push(ProjectAgent {
            name: agent.name().into(),
            title: agent.title().into(),
            may: may(agent.name()),
            check: Some(check::assess(Inputs {
                agent,
                entries: settings,
                config,
                project: project.local.clone(),
                destinations: project.destinations.clone(),
                flag: None,
                agents: agents.map(<[_]>::to_vec),
            })),
        });
    }
    for info in agents.unwrap_or_default() {
        if info.has_valid_key() && !found.iter().any(|a| a.name == info.name) {
            found.push(ProjectAgent {
                name: info.name.clone(),
                title: info.name.clone(),
                may: may(&info.name),
                check: None,
            });
        }
    }
    found
}

/// Whether Knode's instructions are in the project, for its connected agents that read them there.
fn instructions_in(project: &Project) -> Vec<ProjectInstructions> {
    let Some(folder) = project.local.as_deref().filter(|_| !project.missing) else {
        return Vec::new();
    };
    [
        (Agent::ClaudeCode, instructions::Agent::ClaudeCode),
        (Agent::Codex, instructions::Agent::Codex),
    ]
    .into_iter()
    .filter(|(agent, _)| {
        project
            .agents
            .iter()
            .any(|a| a.name == agent.name() && a.check.is_some())
    })
    .map(|(agent, reads)| {
        let file = instructions::file_in(folder, reads);
        let text = file.as_ref().ok().map(|file| instructions::read(file));
        ProjectInstructions {
            agent: agent.arg(),
            title: agent.title(),
            state: if reads.is_overridden(folder) {
                "overridden"
            } else {
                match text {
                    None | Some(Err(_)) => "unreadable",
                    Some(Ok(text)) => match workflow::status(text.as_deref().unwrap_or("")) {
                        Status::Missing => "missing",
                        Status::Current => "current",
                        Status::Outdated => "outdated",
                        Status::Broken => "broken",
                    },
                }
            },
            file: file.unwrap_or_else(|_| folder.join(reads.filename())),
        }
    })
    .collect()
}

fn print(found: &Projects, folder: Option<&Path>) {
    if found.projects.is_empty() {
        match folder {
            Some(folder) => println!("No project folder holds {}.", folder.display()),
            None => println!("No project folders yet. Add one with `knode folders add <path>`."),
        }
        return;
    }
    for project in &found.projects {
        println!("{}", project.path);
        if project.missing {
            println!("  Not on this machine.");
        }
        for to in &project.destinations {
            let how = if to.capture && to.space_capture {
                "Conversations go to"
            } else {
                "Capture is off, of"
            };
            let named = to
                .project
                .as_ref()
                .map_or_else(String::new, |p| format!(", project \"{p}\""));
            println!("  {how} \"{}\"{named}.", to.space_name);
        }
        for overlap in &project.overlaps {
            println!("  Warning: {}", overlap.message);
        }
        for agent in &project.agents {
            let may: Vec<String> = agent
                .may
                .iter()
                .map(|a| {
                    let level = match a.level {
                        GrantLevel::None => "no access to",
                        GrantLevel::Read => "may read",
                        GrantLevel::Write => "may read and write",
                    };
                    format!("{level} \"{}\"", a.space_name)
                })
                .collect();
            println!(
                "  {}: {}.",
                agent.title,
                if may.is_empty() {
                    "its access is not known".to_string()
                } else {
                    may.join(", ")
                }
            );
            let Some(check) = &agent.check else {
                continue;
            };
            for problem in &check.problems {
                println!("    Problem: {}", problem.message);
            }
            for note in &check.notes {
                println!("    Note: {note}");
            }
        }
        for one in &project.instructions {
            let state = match one.state {
                "current" => "installed",
                "outdated" => "another version, `knode instructions` updates them",
                "broken" => "their markers are damaged, repair the file by hand",
                "unreadable" => {
                    "Knode cannot read their file, or it links to one outside the project"
                }
                "overridden" => "not read, AGENTS.override.md takes their place",
                _ => "not in this project (optional)",
            };
            println!("  Instructions for {}: {state}.", one.title);
        }
        println!();
    }
    if !found.any_agent {
        println!("No agent is connected. `knode connect --detected` connects those found here.");
    }
    if !found.access_known {
        println!("Knode Service did not answer, so what the agents may do is not known.");
    }
    println!(
        "A project folder decides where its conversations go. It does not change the space an \
         agent's settings fix it to, or what an agent may do."
    );
}
