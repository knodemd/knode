//! `knode setup`: everything there is to set up, with its state and what comes next, for the
//! person and for the agent that helps them. It only reads.

use std::path::{Path, PathBuf};

use anyhow::Result;
use clap::{Subcommand, ValueEnum};
use knode_config::{Config, Paths};
use knode_format::{FolderCapture, GrantLevel, Space, folder_kinds};
use knode_ingest::sources::Permission;
use knode_service::sources::SourceReadiness;
use knode_service::spaces::{capture_since, capture_waits_for_setup, captures_now};
use knode_service::{Client, SourceState, SourceStatus};
use knode_vault::onboarding;
use serde::Serialize;

use crate::agents::space_name;
use crate::{connect, remote, service, spaces};

/// How long Claude Code keeps its sessions when `cleanupPeriodDays` is not in its settings.
const CLAUDE_CODE_DAYS: u64 = 30;

#[derive(Debug, Subcommand)]
pub enum Action {
    /// Print the guide an agent follows to set up a part of Knode.
    Guide {
        #[arg(value_enum)]
        topic: Topic,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Topic {
    /// Their notes, their projects and the memory their agents keep.
    Start,
    /// Their mail, chats, calendar and meetings.
    Connectors,
    /// Their phone or another computer.
    Devices,
    /// Claude on the phone, claude.ai and ChatGPT.
    Remote,
    /// How to write notes that are found later, and how to put a memory in order.
    Tidy,
}

impl Topic {
    fn name(self) -> &'static str {
        match self {
            Topic::Start => "start",
            Topic::Connectors => "connectors",
            Topic::Devices => "devices",
            Topic::Remote => "remote",
            Topic::Tidy => "tidy",
        }
    }
}

/// How something stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum State {
    /// Nothing to do.
    Done,
    /// Knode does not work well without it.
    Missing,
    /// It stopped, or waits for something.
    Attention,
    /// Off, and fine that way: for whoever wants it.
    Optional,
}

/// Who can do what comes next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Who {
    /// An agent can, after asking.
    Agent,
    /// Only the person: a permission, a sign-in, a password or a yes.
    Person,
}

#[derive(Debug, Serialize)]
struct Item {
    id: &'static str,
    title: &'static str,
    state: State,
    detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    who: Option<Who>,
    #[serde(skip_serializing_if = "Option::is_none")]
    guide: Option<&'static str>,
}

impl Item {
    fn new(id: &'static str, title: &'static str, state: State, detail: impl Into<String>) -> Item {
        Item {
            id,
            title,
            state,
            detail: detail.into(),
            next: None,
            who: None,
            guide: None,
        }
    }

    fn next(mut self, who: Who, next: impl Into<String>) -> Item {
        self.next = Some(next.into());
        self.who = Some(who);
        self
    }

    fn guide(mut self, topic: Topic) -> Item {
        self.guide = Some(topic.name());
        self
    }
}

pub fn run(paths: &Paths, action: Option<Action>, json: bool) -> Result<()> {
    if let Some(Action::Guide { topic }) = action {
        match onboarding::guide(topic.name()) {
            Some(guide) => print!("{guide}"),
            None => print!("{}", onboarding::agent_guide(&[])),
        }
        return Ok(());
    }
    let items = look(paths)?;
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({ "items": items }))?
        );
    } else {
        print(&items);
    }
    Ok(())
}

fn look(paths: &Paths) -> Result<Vec<Item>> {
    let config = Config::load(paths)?;
    let known: Vec<_> = spaces::known_spaces(paths)?
        .into_iter()
        .filter(|space| space.exists() && !knode_config::is_archived_space(space))
        .collect();
    let main = config
        .default_space
        .clone()
        .filter(|space| space.exists())
        .or_else(|| known.first().cloned());
    let Some(main) = main else {
        return Ok(vec![
            Item::new(
                "space",
                "A space for your notes",
                State::Missing,
                "There is none yet.",
            )
            .next(Who::Agent, "knode init <name>")
            .guide(Topic::Start),
        ]);
    };
    let client = service::connect()?;
    let mut items = vec![Item::new(
        "space",
        "A space for your notes",
        State::Done,
        format!(
            "{}{}",
            space_name(&main),
            match known.len() {
                0 | 1 => String::new(),
                more => format!(", and {} more", more - 1),
            }
        ),
    )];
    items.push(login()?);
    items.push(agents(&client)?);
    items.push(conversations(paths, &config, &known, &main)?);
    items.extend(projects(&client, &main)?);
    items.push(meaning(&client)?);
    items.push(sources(&client, &main)?);
    items.push(private(&client, &known, &main)?);
    items.push(devices(&client));
    items.push(elsewhere(&client));
    Ok(items)
}

fn login() -> Result<Item> {
    let (id, title) = ("login", "Knode running from login");
    Ok(if service::login()?.is_installed() {
        Item::new(id, title, State::Done, "Yes.")
    } else {
        Item::new(
            id,
            title,
            State::Missing,
            "Knode starts when something uses it. Connectors, devices and agents elsewhere need it always running.",
        )
        .next(Who::Agent, "knode service install")
    })
}

fn agents(client: &Client) -> Result<Item> {
    let (id, title) = ("agents", "Your AIs on this computer");
    let known = client.agents()?;
    let (connected, waiting): (Vec<_>, Vec<_>) = connect::Agent::ALL
        .into_iter()
        .filter(|agent| *agent != connect::Agent::Aider && connect::places::detected(*agent))
        .partition(|agent| {
            connect::connected(*agent)
                && known
                    .iter()
                    .any(|a| a.name == agent.name() && a.has_valid_key())
        });
    let names = |list: &[connect::Agent]| {
        list.iter()
            .map(|agent| agent.title())
            .collect::<Vec<_>>()
            .join(", ")
    };
    Ok(match (connected.is_empty(), waiting.is_empty()) {
        (true, true) => Item::new(
            id,
            title,
            State::Missing,
            "None was found on this computer.",
        )
        .next(Who::Person, "Install one, such as Claude Code"),
        (false, true) => Item::new(
            id,
            title,
            State::Done,
            format!("Connected: {}.", names(&connected)),
        ),
        (none, false) => Item::new(
            id,
            title,
            if none {
                State::Missing
            } else {
                State::Optional
            },
            if none {
                format!("Not connected: {}.", names(&waiting))
            } else {
                format!(
                    "Connected: {}. Not connected: {}.",
                    names(&connected),
                    names(&waiting)
                )
            },
        )
        .next(Who::Agent, format!("knode connect {}", waiting[0].arg())),
    })
}

/// Whether the conversations with their agents are kept. Not keeping them can be what the person
/// wants, so it only says it, and what is lost meanwhile.
fn conversations(paths: &Paths, config: &Config, known: &[PathBuf], main: &Path) -> Result<Item> {
    let (id, title) = ("conversations", "Conversations with your AIs");
    let name = space_name(main);
    let space = Space::open(main)?;
    let on = config.capture_enabled();
    let default = config.default_space.as_deref() == Some(main);
    if on && default && captures_now(&space)? {
        let since = capture_since(&space)?
            .map(|since| format!(", those started since {}", since.format("%Y-%m-%d")))
            .unwrap_or_default();
        return Ok(Item::new(
            id,
            title,
            State::Done,
            format!("Kept in {name}{since}."),
        ));
    }

    let capture = format!("knode spaces capture \"{name}\" on");
    let (why, next) = if !on {
        (
            "They are not being kept in any space.".to_owned(),
            Some(format!(
                "Remove `capture = false` from {}",
                paths.config_file().display()
            )),
        )
    } else if space.is_read_only()? {
        (
            format!("They are not being kept in {name}, which you can only read."),
            None,
        )
    } else if captures_now(&space)? {
        (
            format!("Only those of its projects are kept in {name}: it is not your default space."),
            Some(format!("knode spaces default \"{name}\"")),
        )
    } else if capture_waits_for_setup(&space)? {
        (
            format!("They are not being kept yet: {name} is not set up."),
            Some(capture),
        )
    } else if space.capture_among_others()?.is_some() {
        (
            format!("They are not being kept in {name}. Other people have it and would read them."),
            Some(capture),
        )
    } else {
        (format!("They are not being kept in {name}."), Some(capture))
    };
    let mut detail = vec![why];
    let elsewhere: Vec<_> = known
        .iter()
        .filter(|other| on && *other != main && keeps_projects(other).unwrap_or(false))
        .map(|other| space_name(other))
        .collect();
    match elsewhere.as_slice() {
        [] => {}
        [one] => detail.push(format!("Those of the projects of {one} are.")),
        [one, rest @ ..] => detail.push(format!(
            "Those of the projects of {one} and {} are.",
            count(rest.len(), "other space")
        )),
    }
    if let Some(days) = claude_code_keeps() {
        detail.push(format!(
            "Claude Code deletes its own after {}.",
            count(usize::try_from(days).unwrap_or(usize::MAX), "day")
        ));
    }
    if next.is_some() {
        detail.push(
            "Turned on, Knode keeps those started from then on; `knode import <session file>` brings in an earlier one."
                .to_owned(),
        );
    }
    let item = Item::new(id, title, State::Optional, detail.join(" "));
    Ok(match next {
        Some(next) => item.next(Who::Person, next),
        None => item,
    })
}

/// Whether a space that is not the default one keeps the conversations held in its folders.
fn keeps_projects(space: &Path) -> knode_format::Result<bool> {
    let space = Space::open(space)?;
    if !captures_now(&space)? {
        return Ok(false);
    }
    for folder in space.folders()? {
        if folder.capture
            && matches!(
                folder.kind.as_str(),
                folder_kinds::PROJECT | folder_kinds::AGENT
            )
            && !matches!(
                space.folder_capture(&folder.id)?,
                Some(FolderCapture::Unasked)
            )
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// How many days Claude Code keeps its sessions, if there are any on this computer.
fn claude_code_keeps() -> Option<u64> {
    let projects = knode_ingest::default_root(knode_ingest::Agent::ClaudeCode)?;
    let sessions = knode_ingest::discover(knode_ingest::Agent::ClaudeCode, &projects).ok()?;
    if sessions.is_empty() {
        return None;
    }
    let days = std::fs::read(projects.with_file_name("settings.json"))
        .ok()
        .and_then(|text| serde_json::from_slice::<serde_json::Value>(&text).ok())
        .and_then(|settings| settings["cleanupPeriodDays"].as_u64());
    // Zero is not a number of days it keeps them.
    Some(days.unwrap_or(CLAUDE_CODE_DAYS)).filter(|days| *days > 0)
}

fn projects(client: &Client, main: &Path) -> Result<Vec<Item>> {
    let projects = client.projects(main)?;
    let folders = client
        .folders(main)?
        .into_iter()
        .filter(|folder| folder.folder.kind == folder_kinds::PROJECT)
        .count();
    let (id, title) = ("projects", "Your projects");
    let mut items = vec![if projects.is_empty() {
        Item::new(id, title, State::Missing, "There are none in your space.")
            .next(Who::Agent, "knode setup guide start")
            .guide(Topic::Start)
    } else if folders == 0 {
        Item::new(
            id,
            title,
            State::Missing,
            format!(
                "{}, and Knode knows the folder of none: what an agent saves goes in no project by itself.",
                count(projects.len(), "project")
            ),
        )
        .next(Who::Agent, "knode folders add <folder> --kind project")
        .guide(Topic::Tidy)
    } else {
        Item::new(
            id,
            title,
            State::Done,
            format!(
                "{}. Knode knows {} of work.",
                count(projects.len(), "project"),
                count(folders, "folder")
            ),
        )
        .guide(Topic::Tidy)
    }];
    let unfiled = service::backend(main)?.notes_without_project(0)?.total;
    if unfiled > 0 && !projects.is_empty() {
        items.push(
            Item::new(
                "unfiled",
                "Notes in no project",
                State::Optional,
                format!(
                    "{}. Fine for what is about you or everything; the rest is harder to find.",
                    count(usize::try_from(unfiled).unwrap_or(usize::MAX), "note")
                ),
            )
            .next(Who::Agent, "knode projects unfiled")
            .guide(Topic::Tidy),
        );
    }
    Ok(items)
}

fn meaning(client: &Client) -> Result<Item> {
    let (id, title) = ("meaning", "Search by meaning");
    let index = client.index_status()?;
    Ok(if !index.available {
        Item::new(
            id,
            title,
            State::Optional,
            "This build does not have it. Search by words works.",
        )
    } else if !index.enabled {
        Item::new(
            id,
            title,
            State::Optional,
            "Off. It downloads a model of about 490 MB, once.",
        )
        .next(Who::Agent, "knode index run")
    } else {
        Item::new(
            id,
            title,
            State::Done,
            crate::index::describe(&index).swap_remove(0),
        )
    })
}

/// The connectors of every space in one line.
fn sources(client: &Client, main: &Path) -> Result<Item> {
    let (id, title) = ("connectors", "Mail, chats, calendar and meetings");
    let spaces = client.sources_status(None)?;
    let on: Vec<(&Path, &SourceStatus)> = spaces
        .iter()
        .flat_map(|space| space.sources.iter().map(|s| (space.space.as_path(), s)))
        .collect();
    let guide = "knode setup guide connectors";
    if on.is_empty() {
        let all = client.sources_list(main)?;
        let can: Vec<&str> = all
            .iter()
            .filter(|s| {
                !matches!(s.state, SourceState::Importer | SourceState::Unavailable)
                    && !matches!(s.readiness, Some(SourceReadiness::Unsupported { .. }))
            })
            .map(|source| source.info.name.as_str())
            .collect();
        return Ok(Item::new(
            id,
            title,
            State::Optional,
            format!("None is connected. There are: {}.", can.join(", ")),
        )
        .next(Who::Agent, guide)
        .guide(Topic::Connectors));
    }
    let stopped = on.iter().find(|(_, source)| {
        matches!(
            source.state,
            SourceState::Failing
                | SourceState::NeedsUpdate
                | SourceState::NeedsAttention
                | SourceState::Stopped
                | SourceState::Unavailable
        )
    });
    let list = on
        .iter()
        .map(|(space, source)| {
            let paused = if source.state == SourceState::Paused {
                ", paused"
            } else {
                ""
            };
            format!("{} (to {}{paused})", source.info.name, space_name(space))
        })
        .collect::<Vec<_>>()
        .join(", ");
    Ok(match stopped {
        None if on.iter().all(|(_, s)| s.state == SourceState::Paused) => {
            let (space, source) = on[0];
            Item::new(
                id,
                title,
                State::Attention,
                format!("Connected, and nothing comes in while they are paused: {list}."),
            )
            .next(
                Who::Agent,
                format!(
                    "knode --space \"{}\" sources resume {}",
                    space_name(space),
                    source.info.id
                ),
            )
            .guide(Topic::Connectors)
        }
        None => Item::new(id, title, State::Done, format!("Connected: {list}."))
            .guide(Topic::Connectors),
        Some((space, source)) => {
            // A permission or a sign-in is the person's.
            let who = if source.state == SourceState::NeedsAttention
                && source
                    .info
                    .permissions
                    .iter()
                    .any(|p| *p != Permission::Network)
            {
                Who::Person
            } else {
                Who::Agent
            };
            let why = source
                .last_error
                .as_ref()
                .map(|e| format!(": {}", e.message))
                .unwrap_or_default();
            Item::new(
                id,
                title,
                State::Attention,
                format!(
                    "{} is not coming in{why}. Connected: {list}.",
                    source.info.name
                ),
            )
            .next(
                who,
                format!("knode --space \"{}\" sources list", space_name(space)),
            )
            .guide(Topic::Connectors)
        }
    })
}

/// Whether there is a place no agent reads. The space of their notes does not count: its agents may
/// not be connected yet.
fn private(client: &Client, known: &[PathBuf], main: &Path) -> Result<Item> {
    let (id, title) = ("private", "A space no AI reads");
    let agents = client.agents()?;
    let closed = known.iter().filter(|space| *space != main).find(|space| {
        !agents.iter().any(|agent| {
            agent.has_valid_key()
                && agent.spaces.iter().any(|grant| {
                    grant.space == **space && grant.level.is_none_or(|l| l != GrantLevel::None)
                })
        })
    });
    Ok(match closed {
        Some(space) => Item::new(id, title, State::Done, space_name(space)),
        None => Item::new(
            id,
            title,
            State::Optional,
            "There is none. It is the usual place for mail, chats, health and money.",
        )
        .next(Who::Agent, "knode init \"Private\"")
        .guide(Topic::Connectors),
    })
}

fn devices(client: &Client) -> Item {
    let (id, title) = ("devices", "Your phone and other computers");
    let item = match client.devices_list() {
        Ok(list) if list.devices.iter().any(|device| !device.current) => {
            let others: Vec<_> = list
                .devices
                .iter()
                .filter(|device| !device.current)
                .map(|device| knode_service::plain_text(&device.name))
                .collect();
            return Item::new(
                id,
                title,
                State::Done,
                format!("Connected: {}.", others.join(", ")),
            )
            .guide(Topic::Devices);
        }
        Ok(_) => client.devices_host(),
        Err(error) => Err(error),
    };
    match item {
        Ok(host) => Item::new(
            id,
            title,
            State::Optional,
            match host.advice {
                Some(advice) if !host.ready => format!("None. {advice}"),
                _ => "None. This computer is ready to connect one.".to_owned(),
            },
        )
        .next(
            Who::Person,
            "In Knode: Settings > Devices > Connect a device",
        )
        .guide(Topic::Devices),
        Err(error) => {
            Item::new(id, title, State::Attention, error.to_string()).guide(Topic::Devices)
        }
    }
}

fn elsewhere(client: &Client) -> Item {
    let (id, title) = ("remote", "Claude on the phone, claude.ai and ChatGPT");
    let item = match remote::state(client) {
        Err(error) => Item::new(id, title, State::Attention, error.to_string()),
        Ok((status, _)) if !status.enabled => Item::new(id, title, State::Optional, "Off.")
            .next(Who::Person, "knode setup guide remote"),
        Ok((status, _)) if status.problem.is_some() => Item::new(
            id,
            title,
            State::Attention,
            status.problem.unwrap_or_default(),
        )
        .next(Who::Agent, "knode remote status"),
        Ok((_, 0)) => Item::new(id, title, State::Attention, "On, and no agent uses it.")
            .next(Who::Person, "knode setup guide remote"),
        Ok((_, agents)) => Item::new(
            id,
            title,
            State::Done,
            format!("On, for {}.", count(agents, "agent")),
        ),
    };
    item.guide(Topic::Remote)
}

fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

fn print(items: &[Item]) {
    for item in items {
        let mark = match item.state {
            State::Done => "done    ",
            State::Missing => "missing ",
            State::Attention => "look    ",
            State::Optional => "optional",
        };
        println!("{mark}  {}", item.title);
        println!("          {}", item.detail);
        if let Some(next) = &item.next {
            let who = match item.who {
                Some(Who::Person) => "You",
                _ => "Next",
            };
            println!("          {who}: {next}");
        }
    }
    println!(
        "\nAny agent can go on from here: ask it to run `knode setup` and to follow the guide of what you want."
    );
}
