//! The knode command line.

mod agents;
mod connect;
mod devices;
mod history;
mod import;
mod index;
mod instructions;
mod links;
mod maps;
mod markdown;
mod onboard;
mod projects;
mod readwise;
mod remote;
mod service;
mod setup;
mod sign_in;
mod sources;
mod spaces;
mod standalone;
mod sync;
mod team;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use knode_config::{Config, Paths, ResolvedSpace, SpaceSource};
use knode_format::{Provenance, SearchMode, Space};
use knode_mcp::Backend;

/// Knode: one local memory every AI agent shares.
#[derive(Debug, Parser)]
#[command(name = "knode", version, long_about = None)]
struct Cli {
    /// The space to use: a .knode path, or the name of a space Knode knows. Defaults to
    /// KNODE_SPACE, then the default space.
    #[arg(long, global = true, value_name = "SPACE")]
    space: Option<PathBuf>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Guided, reviewable imports into a new space, and recoverable archives.
    Onboard {
        #[command(subcommand)]
        action: onboard::Action,
    },
    /// Preview, install or remove Knode memory guidance in a project.
    Instructions(instructions::Options),
    /// Open a `knode:` address the system gave, such as that of a browser that comes back from a
    /// sign-in.
    #[command(hide = true)]
    OpenUrl {
        /// The address.
        url: String,
    },
    /// Create a space, a <name>.knode file, in ~/Knode or --dir.
    Init {
        /// The name of the space.
        name: String,
        /// The folder to create it in.
        #[arg(long, value_name = "DIR")]
        dir: Option<PathBuf>,
        /// Make it the default space even if there already is one.
        #[arg(long)]
        default: bool,
    },
    /// Search the space and print the matching nodes, ranked by words and meaning together.
    Search {
        /// What to look for.
        #[arg(required = true, num_args = 1..)]
        query: Vec<String>,
        /// How many nodes to print at most.
        #[arg(long, short = 'n', default_value_t = 10)]
        limit: usize,
        /// Search by meaning only.
        #[arg(long, conflicts_with = "words")]
        meaning: bool,
        /// Search by the words only.
        #[arg(long)]
        words: bool,
        /// Print the results as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Search by meaning: show how far the space is indexed, index it now, or turn it off.
    Index {
        #[command(subcommand)]
        action: index::IndexAction,
    },
    /// Import into the space: a Claude, ChatGPT or Gemini data export, a folder of Markdown
    /// files (an export or an Obsidian vault), a Markdown file, a Claude Code or Codex session, a
    /// PDF, a saved web page or an http(s) URL, Kindle highlights, a Readwise export or Readwise
    /// itself (`--from readwise-api`), the notes of Apple Notes, Bear, Notion or Evernote, mail
    /// (an .mbox file such as Gmail's Google Takeout export, or Apple Mail), a
    /// WhatsApp chat export (the `.zip`, its folder or the chat's `.txt`), a Telegram Desktop
    /// export in JSON (the folder with `result.json`), a Slack workspace export, or the memory
    /// Claude Code keeps for each folder (`--from claude-code-memory`), each note linked to the
    /// project of the space its folder belongs to, or photos, audio files and videos (one file,
    /// or a folder with `--from media`), each kept as a node with the original attached. Knode
    /// tells which from the path; --from says it.
    Import {
        /// A file or folder, or an http(s) URL to fetch. Leave out with `--from apple-notes`,
        /// `--from bear` or `--from apple-mail` to read the app's own store on this Mac, with
        /// `--from readwise-api`, and with `--from claude-code-memory` to read
        /// `$CLAUDE_CONFIG_DIR/projects`, else `~/.claude/projects` (or give the `.claude` folder
        /// or its `projects` folder).
        #[arg(value_name = "PATH|URL", required_unless_present = "from")]
        target: Option<String>,
        /// What it is, when Knode should not guess.
        #[arg(long, value_name = "KIND", value_parser = import::FROM)]
        from: Option<String>,
        /// The folder is an Obsidian vault (only changes the wording of the summary).
        #[arg(long, conflicts_with = "from")]
        vault: bool,
        /// Print the report as JSON.
        #[arg(long)]
        json: bool,
        /// Rehearse a Markdown-folder import locally without changing a destination space.
        #[arg(long)]
        preview: bool,
        /// Folder of Markdown files: also write the migration report, as JSON, to this file
        /// (where each file went, what was left out and why, links and attachments that did not
        /// come through).
        #[arg(long, value_name = "FILE", conflicts_with = "preview")]
        report: Option<PathBuf>,
        /// Folder of Markdown files: import again, as new notes, the notes deleted in Knode since
        /// they were imported. Without it they stay deleted.
        #[arg(long, conflicts_with = "preview")]
        include_deleted: bool,
        /// Mail: only this folder, a Gmail label or an Apple Mail mailbox. Repeat for more.
        #[arg(long, value_name = "NAME", visible_aliases = ["label", "mailbox"])]
        folder: Vec<String>,
        /// Mail: only messages sent on or after this day (YYYY-MM-DD).
        #[arg(long, value_name = "DAY")]
        since: Option<String>,
        /// Mail: only messages sent on or before this day (YYYY-MM-DD).
        #[arg(long, value_name = "DAY")]
        until: Option<String>,
        /// Mail: attach the files of the messages to their threads.
        #[arg(long)]
        attachments: bool,
        /// Import even when it would take the space past its size limit (`knode spaces storage`).
        #[arg(long, short = 'y')]
        yes: bool,
    },
    /// Show the links of a node, going out and coming in, each as it reads from the node.
    Links {
        /// A node id or exact title.
        node: String,
        /// Print the links as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Link two nodes with a kind of link, related by default.
    Link {
        /// The node the link starts from: an id or exact title.
        from: String,
        /// The node it points at: an id or exact title.
        to: String,
        /// The kind of link, such as part-of or answers; `knode kinds` lists them.
        #[arg(long)]
        kind: Option<String>,
    },
    /// Remove a link made by hand, related by default. With `knode link`, it moves a note or a
    /// project to another project: unlink its part-of link, then link it to the new one.
    Unlink {
        /// The node the link starts from: an id or exact title.
        from: String,
        /// The node it points at: an id or exact title.
        to: String,
        /// The kind of link, such as part-of; `knode links <node>` shows them.
        #[arg(long)]
        kind: Option<String>,
    },
    /// List the projects of the space, or move one, with its notes, links and history, to
    /// another space.
    Projects {
        #[command(subcommand)]
        action: Option<projects::Action>,
    },
    /// List the kinds of link, or define or remove one of the space's own.
    Kinds {
        #[command(subcommand)]
        action: Option<maps::KindsAction>,
    },
    /// Attach a file to a node, up to 100 MB; ![[name]] in its text shows it.
    Attach {
        /// A node id or exact title.
        node: String,
        /// The file.
        file: PathBuf,
    },
    /// List the files attached to a node.
    Attachments {
        /// A node id or exact title.
        node: String,
        /// Print the attachments as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Write the space to a folder of Markdown files, one per note, with YAML frontmatter.
    Export {
        /// The folder; created if needed. Files Knode did not write are never touched.
        dir: PathBuf,
        /// Then compare the export with this folder, the one imported (such as an Obsidian
        /// vault), and list what differs. Changes neither folder.
        #[arg(long, value_name = "SOURCE")]
        compare: Option<PathBuf>,
        /// With --compare: print the comparison as JSON.
        #[arg(long, requires = "compare")]
        json: bool,
    },
    /// Show the latest changes to the space, or the history of one node.
    History {
        /// A node id or exact title. Leave out for the whole space.
        node: Option<String>,
        /// How many changes to show at most.
        #[arg(long, short = 'n', default_value_t = 20)]
        limit: usize,
        /// Print the changes as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Undo a change, by its number from `knode history`.
    Undo {
        /// The change.
        change: i64,
        /// Undo it even if later changes touched the same notes; they are overwritten.
        #[arg(long)]
        force: bool,
    },
    /// Delete a node with its tags and links. The delete is a change in the history: `knode
    /// undo` brings the node back with its properties and links.
    Delete {
        /// A node id or exact title.
        node: String,
        /// Delete without asking first.
        #[arg(long, short = 'y')]
        yes: bool,
    },
    /// List the nodes in Recently Deleted. `knode restore <node>` brings one back.
    Deleted {
        /// How many to show at most.
        #[arg(long, short = 'n', default_value_t = 50)]
        limit: usize,
        /// Print them as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Put a node back to an earlier version, or bring it back from Recently Deleted.
    Restore {
        /// A node id or exact title.
        node: String,
        /// The version, from `knode history <node>`. A deleted node needs none: it comes back as
        /// it was.
        version: Option<i64>,
    },
    /// The live Markdown folder: a folder Knode Service keeps current with every note.
    Markdown {
        #[command(subcommand)]
        action: MarkdownAction,
    },
    /// Give an agent its own key and add Knode to it. `--list` shows every agent and whether it
    /// is on this machine. The first time, it may read and write the default space (or --space)
    /// only.
    #[command(group = clap::ArgGroup::new("json_with").args(["list", "check"]))]
    Connect {
        /// The agent.
        #[arg(required_unless_present_any = ["list", "detected"])]
        agent: Option<connect::Agent>,
        /// Connect every agent found on this machine that is not connected yet, or only the one
        /// named. One whose access you took away stays as it is.
        #[arg(long, conflicts_with_all = ["list", "check", "instructions"])]
        detected: bool,
        /// Only show what would be done.
        #[arg(long)]
        print: bool,
        /// List every agent Knode can be added to, and whether it is on this machine.
        #[arg(long, conflicts_with_all = ["agent", "print", "instructions"])]
        list: bool,
        /// With --list: print it as JSON, with whether each agent is already connected. With
        /// --check: print the report as JSON, and succeed whatever it says.
        #[arg(long, requires = "json_with")]
        json: bool,
        /// Also install project-local memory instructions (Codex or Claude Code only).
        /// --print previews the instructions without changing files or connecting the agent.
        #[arg(long, value_name = "PROJECT")]
        instructions: Option<PathBuf>,
        /// Check, changing nothing, that the agent's settings make it use the space meant for it:
        /// --space, else the space the conversations of --project go to, else the default space;
        /// and that it may read there. Fails when it does not.
        #[arg(long, requires = "agent", conflicts_with_all = ["print", "list", "instructions"])]
        check: bool,
        /// With --check: the project folder the agent works in.
        #[arg(long, value_name = "FOLDER", requires = "check")]
        project: Option<PathBuf>,
    },
    /// Run the MCP server on standard input and output. Agents start it themselves.
    Mcp {
        /// The agent it runs for; its key is read from this machine's credential store.
        /// Defaults to KNODE_AGENT. KNODE_AGENT_KEY, when set, is the key itself.
        #[arg(long, value_name = "NAME")]
        agent: Option<String>,
        /// Make this server enough to have a memory. When there is no Knode on this machine, the
        /// first call creates the space "Memory" and gives the agent access to it, under the name
        /// it gives itself. Other agents started this way join that space, and never any other.
        #[arg(long)]
        standalone: bool,
    },
    /// The importers and connectors of the space: connect a connector with the history to
    /// bring in, pause or resume it, exclude chats, channels or folders, or disconnect it.
    Sources {
        #[command(subcommand)]
        action: sources::Action,
    },
    /// What there is to set up: what is done, what is missing, how to go on and what only the
    /// person can do. Changes nothing. `knode setup guide <topic>` prints the guide for an agent.
    Setup {
        #[command(subcommand)]
        action: Option<setup::Action>,
        /// Print it as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Your devices: connect a phone or another computer with a QR, see them all, or take one out.
    Devices {
        #[command(subcommand)]
        action: Option<devices::Action>,
    },
    /// Keep spaces the same on all your devices, through a folder or a server that can read
    /// nothing.
    Sync {
        #[command(subcommand)]
        action: sync::Action,
    },
    /// Share a space with other people through a server: invite them, say what each may do, or
    /// take them out.
    Team {
        #[command(subcommand)]
        action: team::Action,
    },
    /// Links that show a note, a project or a space to whoever has them.
    Share {
        #[command(subcommand)]
        action: team::ShareAction,
    },
    /// Keep or forget the Readwise access token `knode import --from readwise-api` uses.
    Readwise {
        #[command(subcommand)]
        action: readwise::Action,
    },
    /// List agents, change what they may do in each space, or revoke their keys.
    Agents {
        #[command(subcommand)]
        action: agents::Action,
    },
    /// List the spaces Knode knows, with their icons, or rename one, set its icon, make it the
    /// default or turn capture into it on or off.
    Spaces {
        #[command(subcommand)]
        action: Option<spaces::SpacesAction>,
        /// Print the spaces as JSON.
        #[arg(long)]
        json: bool,
    },
    /// The folders that feed the space: projects whose agent conversations are captured into
    /// it, folders of notes, and folders of agent sessions.
    Folders {
        #[command(subcommand)]
        action: spaces::FoldersAction,
    },
    /// Let agents that do not run on this computer, such as claude.ai, Claude on a phone and
    /// ChatGPT, use the spaces you choose. Off until you set it up.
    Remote {
        #[command(subcommand)]
        action: remote::Action,
    },
    /// Run, start, stop or inspect Knode Service, or start it at login.
    Service {
        #[command(subcommand)]
        action: service::Action,
    },
}

#[derive(Debug, Subcommand)]
enum MarkdownAction {
    /// Show the live Markdown folder, turn it on at <dir>, or turn it off with --off.
    Folder {
        /// The folder; created if needed.
        #[arg(conflicts_with = "off")]
        dir: Option<PathBuf>,
        /// Turn the live Markdown folder off. Its files stay as they are.
        #[arg(long)]
        off: bool,
    },
    /// List the notes whose file was deleted from the live Markdown folder, and keep them
    /// (their files are written again) or delete them in Knode too.
    Deleted {
        /// Keep a note, by id or title, or `all`: its file is written again.
        #[arg(long, value_name = "NODE", conflicts_with = "delete")]
        keep: Option<String>,
        /// Delete a note, by id or title, or `all`, in Knode too. `knode restore` recovers it.
        #[arg(long, value_name = "NODE")]
        delete: Option<String>,
    },
}

fn main() -> ExitCode {
    quiet_broken_pipe();
    let cli = Cli::parse();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {}", message(&error));
            ExitCode::FAILURE
        }
    }
}

/// `knode history | head` closes the pipe before all of it is written: that is the end, not a
/// fault to show a backtrace for.
fn quiet_broken_pipe() {
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let message = info.payload().downcast_ref::<String>();
        if message.is_some_and(|m| {
            m.starts_with("failed printing to stdout") && m.contains("Broken pipe")
        }) {
            // As a shell says of a program ended by a closed pipe.
            std::process::exit(141);
        }
        usual(info);
    }));
}

/// An error and its causes, without those an error before them already says.
fn message(error: &anyhow::Error) -> String {
    let mut said = String::new();
    for cause in error.chain() {
        let cause = cause.to_string();
        if said.is_empty() {
            said = cause;
        } else if !said.contains(&cause) {
            said = format!("{said}: {cause}");
        }
    }
    said
}

/// A time as `2026-12-27 00:01`, where the person is.
pub(crate) fn local_time(at: knode_format::Timestamp) -> String {
    match chrono::DateTime::from_timestamp_millis(at.0) {
        Some(at) => at
            .with_timezone(&chrono::Local)
            .format("%Y-%m-%d %H:%M")
            .to_string(),
        None => at.to_string(),
    }
}

/// A path as a shell takes it: in quotes when it has a space or another mark.
pub(crate) fn shell_path(path: &Path) -> String {
    let path = path.display().to_string();
    let plain = |c: char| c.is_alphanumeric() || "/._-~+:@%,\\".contains(c);
    if path.chars().all(plain) {
        path
    } else {
        format!("\"{path}\"")
    }
}

fn run(cli: Cli) -> Result<()> {
    if let Command::OpenUrl { url } = &cli.command {
        return links::open(url);
    }
    let paths = Paths::from_env()?;
    match cli.command {
        Command::OpenUrl { .. } => unreachable!("done above"),
        Command::Init { name, dir, default } => init(&paths, &name, dir, default),
        Command::Search {
            query,
            limit,
            meaning,
            words,
            json,
        } => {
            let space = existing_space(&paths, cli.space.as_deref())?;
            let backend = service::backend(&space)?;
            let mode = if meaning {
                SearchMode::Meaning
            } else if words {
                SearchMode::Words
            } else {
                SearchMode::Hybrid
            };
            search(backend.as_ref(), &query.join(" "), mode, limit, json)
        }
        Command::Index { action } => {
            let space = existing_space(&paths, cli.space.as_deref())?;
            index::run(&paths, &space, action)
        }
        Command::Import {
            target,
            from,
            vault,
            json,
            preview,
            report,
            include_deleted,
            folder,
            since,
            until,
            attachments,
            yes,
        } => {
            if preview {
                return import::preview(target.as_deref(), from.as_deref(), json);
            }
            let space = existing_space(&paths, cli.space.as_deref())?;
            let mail =
                import::mail_options(folder, since.as_deref(), until.as_deref(), attachments)?;
            let request = import::Request {
                target: target.as_deref(),
                from: from.as_deref(),
                vault,
                json,
                home: &paths.home,
                mail,
                report: report.as_deref(),
                include_deleted,
                yes,
            };
            import::run(&space, request, &person())
        }
        Command::Links { node, json } => {
            let space = existing_space(&paths, cli.space.as_deref())?;
            maps::links(service::backend(&space)?.as_ref(), &node, json)
        }
        Command::Link { from, to, kind } => {
            let space = existing_space(&paths, cli.space.as_deref())?;
            let backend = service::backend(&space)?;
            maps::link(backend.as_ref(), &from, &to, kind.as_deref(), &person())
        }
        Command::Unlink { from, to, kind } => {
            let space = existing_space(&paths, cli.space.as_deref())?;
            let backend = service::backend(&space)?;
            maps::unlink(backend.as_ref(), &from, &to, kind.as_deref(), &person())
        }
        Command::Projects { action } => {
            let space = existing_space(&paths, cli.space.as_deref())?;
            projects::run(&paths, &space, action, &person())
        }
        Command::Kinds { action } => {
            let space = existing_space(&paths, cli.space.as_deref())?;
            maps::kinds(service::backend(&space)?.as_ref(), action, &person())
        }
        Command::Attach { node, file } => {
            let space = existing_space(&paths, cli.space.as_deref())?;
            maps::attach(service::backend(&space)?.as_ref(), &node, &file, &person())
        }
        Command::Attachments { node, json } => {
            let space = existing_space(&paths, cli.space.as_deref())?;
            maps::attachments(service::backend(&space)?.as_ref(), &node, json)
        }
        Command::Export { dir, compare, json } => {
            let space = existing_space(&paths, cli.space.as_deref())?;
            markdown::export(&absolute(&space)?, &dir, compare.as_deref(), json)
        }
        Command::History { node, limit, json } => {
            let space = existing_space(&paths, cli.space.as_deref())?;
            let backend = service::backend(&space)?;
            let names = |changes: &[_]| team::others(&paths, &space, changes);
            history::history(backend.as_ref(), node.as_deref(), limit, json, &names)
        }
        Command::Undo { change, force } => {
            let space = existing_space(&paths, cli.space.as_deref())?;
            let backend = service::backend(&space)?;
            // A move between spaces is undone in both at once.
            if let Some(detail) = backend.change(change)?
                && detail.change.action == knode_format::actions::PROJECT_MOVE
            {
                return projects::undo_move(&paths, &space, &detail.change, &person());
            }
            history::undo(backend.as_ref(), change, force, &person())
        }
        Command::Delete { node, yes } => {
            let space = existing_space(&paths, cli.space.as_deref())?;
            let backend = service::backend(&space)?;
            history::delete(backend.as_ref(), &space, &node, yes, &person())
        }
        Command::Deleted { limit, json } => {
            let space = existing_space(&paths, cli.space.as_deref())?;
            let backend = service::backend(&space)?;
            history::deleted(backend.as_ref(), limit, json)
        }
        Command::Restore { node, version } => {
            let space = existing_space(&paths, cli.space.as_deref())?;
            let backend = service::backend(&space)?;
            match version {
                Some(version) => history::restore(backend.as_ref(), &node, version, &person()),
                None => history::bring_back(backend.as_ref(), &node, &person()),
            }
        }
        Command::Markdown {
            action: MarkdownAction::Folder { dir, off },
        } => {
            let space = existing_space(&paths, cli.space.as_deref())?;
            markdown::folder(&space, dir.as_deref(), off, &person())
        }
        Command::Markdown {
            action: MarkdownAction::Deleted { keep, delete },
        } => {
            let space = existing_space(&paths, cli.space.as_deref())?;
            markdown::deleted(&space, keep.as_deref(), delete.as_deref(), &person())
        }
        Command::Connect {
            agent,
            detected: true,
            print,
            ..
        } => {
            let space = named_space(&paths, cli.space.as_deref())?;
            connect::run_detected(&paths, agent, print, space.as_deref())
        }
        Command::Connect {
            agent,
            detected: false,
            print,
            list,
            json,
            instructions,
            check,
            project,
        } => {
            match agent {
                Some(agent) if check => connect::check(
                    &paths,
                    agent,
                    cli.space.as_deref(),
                    project.as_deref(),
                    json,
                ),
                Some(agent) if !list => {
                    let options = instructions.map(|project| {
                    let agent = match agent {
                        connect::Agent::Codex => instructions::Agent::Codex,
                        connect::Agent::ClaudeCode => instructions::Agent::ClaudeCode,
                        _ => bail!("project instructions are supported for codex and claude-code only"),
                    };
                    Ok(instructions::Options { agent, project, apply: false, remove: false, json: false })
                }).transpose()?;
                    if let Some(options) = &options {
                        instructions::run(options.clone())?;
                    }
                    let space = named_space(&paths, cli.space.as_deref())?;
                    connect::run(&paths, agent, print, space.as_deref())?;
                    if !print && let Some(mut options) = options {
                        options.apply = true;
                        instructions::run(options)?;
                    }
                    Ok(())
                }
                _ if json => connect::list_json(),
                _ => connect::list(),
            }
        }
        Command::Mcp {
            agent,
            standalone: true,
        } => standalone::mcp(&paths, cli.space.as_deref(), agent),
        Command::Mcp { agent, .. } => mcp(&paths, cli.space.as_deref(), agent),
        Command::Sources { action } => {
            let space = existing_space(&paths, cli.space.as_deref())?;
            sources::run(&paths, &space, action, &person())
        }
        Command::Setup { action, json } => setup::run(&paths, action, json),
        Command::Devices { action } => {
            let action = action.unwrap_or(devices::Action::List);
            devices::run(&paths, action, cli.space.as_deref())
        }
        Command::Sync { action } => sync::run(&paths, action),
        Command::Team { action } => team::run(&paths, action),
        Command::Share { action } => {
            let space = cli.space.as_deref();
            team::share(|| existing_space(&paths, space), space.is_some(), action)
        }
        Command::Readwise { action } => readwise::run(&paths, action),
        Command::Agents { action } => agents::run(&paths, action),
        Command::Spaces { action, json } => spaces::run(&paths, action, json),
        Command::Folders {
            action: spaces::FoldersAction::Check { folder, json },
        } => connect::check_projects(&paths, folder.as_deref(), json),
        Command::Folders { action } => {
            let space = existing_space(&paths, cli.space.as_deref())?;
            spaces::folders(&paths, &space, action)
        }
        Command::Remote { action } => remote::run(&paths, action),
        Command::Service { action } => service::run(&paths, action),
        Command::Instructions(options) => instructions::run(options),
        Command::Onboard { action } => onboard::run(&paths, action),
    }
}

/// Who the person using the command is, for the provenance of their changes.
pub(crate) fn person() -> Provenance {
    let name = ["USER", "USERNAME"]
        .iter()
        .filter_map(|var| std::env::var(var).ok())
        .map(|name| name.trim().to_string())
        .find(|name| !name.is_empty())
        .unwrap_or_else(|| "me".to_string());
    Provenance::person(name)
}

pub(crate) fn absolute(path: &Path) -> Result<PathBuf> {
    std::path::absolute(path).with_context(|| format!("cannot resolve {}", path.display()))
}

pub(crate) fn resolve(paths: &Paths, flag: Option<&Path>) -> Result<ResolvedSpace> {
    let config = Config::load(paths)?;
    Ok(knode_config::resolve_space_from_env(flag, &config)?)
}

/// Whether `--space` names a space rather than its file. Only a `.knode` or something with a
/// folder in it is a file: a folder that happens to be here with the name of a space is not it.
fn is_space_name(flag: &Path) -> bool {
    let is_file = flag
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(knode_format::EXTENSION));
    let mut parts = flag.components();
    let one = matches!(parts.next(), Some(std::path::Component::Normal(_)));
    one && parts.next().is_none() && !is_file
}

/// `--space` as a path: a name of a space Knode knows is looked up, anything else is taken as
/// a path.
pub(crate) fn named_space(paths: &Paths, flag: Option<&Path>) -> Result<Option<PathBuf>> {
    match flag {
        Some(flag) if is_space_name(flag) => {
            Ok(Some(spaces::find(paths, &flag.to_string_lossy())?))
        }
        Some(flag) => Ok(Some(absolute(flag)?)),
        None => Ok(None),
    }
}

/// The space to use, which must exist. `--space` may also name a space Knode knows.
fn existing_space(paths: &Paths, flag: Option<&Path>) -> Result<PathBuf> {
    if let Some(flag) = flag.filter(|f| is_space_name(f)) {
        return spaces::find(paths, &flag.to_string_lossy());
    }
    let resolved = resolve(paths, flag)?;
    let path = &resolved.path;
    if !path.exists() {
        let from = match resolved.source {
            SpaceSource::Flag => String::new(),
            other => format!(" (from {other})"),
        };
        bail!(
            "there is no space at {}{from}; create one with `knode init <name>`",
            path.display()
        );
    }
    Ok(resolved.path)
}

fn init(paths: &Paths, name: &str, dir: Option<PathBuf>, make_default: bool) -> Result<()> {
    let name = name.trim();
    if name.is_empty() || name.contains(['/', '\\']) || name.starts_with('.') {
        bail!("{name:?} cannot be a space name: use letters, numbers and spaces, such as `work`");
    }
    let dir = match dir {
        Some(dir) => absolute(&dir)?,
        None => paths.spaces_dir.clone(),
    };
    let path = dir.join(format!("{name}.{}", knode_format::EXTENSION));
    if path.exists() {
        bail!("{} already exists", path.display());
    }
    create_space(&path, name)
        .with_context(|| format!("cannot create the space at {}", path.display()))?;
    println!("Created space \"{name}\" at {}", path.display());

    let mut config = Config::load(paths)?;
    // One whose folder is not here may be on a disk that is not connected now: it stays the
    // default. One deleted from a folder that is here is replaced.
    let current = config
        .default_space
        .clone()
        .filter(|p| p.exists() || p.parent().is_some_and(|folder| !folder.exists()));
    if make_default || current.is_none() {
        config.set_default_space(&path);
        config.save(paths)?;
        println!("It is now your default space.");
    } else if let Some(current) = current {
        config.remember_space(&path);
        config.save(paths)?;
        println!(
            "Your default space is still {}. Use this one with --space {} or `knode init --default`.",
            current.display(),
            shell_path(&path)
        );
    }
    println!("Next:");
    println!("  knode connect --detected  gives the agents on this machine this memory");
    println!("  knode onboard found       lists the notes on this machine you can bring in");
    Ok(())
}

/// Creates a space through Knode Service, or directly when the service cannot run.
fn create_space(path: &Path, name: &str) -> Result<()> {
    match service::connect() {
        Ok(client) => {
            client.create_space(path, name)?;
        }
        Err(error) => {
            service::warn_direct(&error);
            Space::create(path, name)?;
        }
    }
    Ok(())
}

fn search(
    backend: &dyn Backend,
    query: &str,
    mode: SearchMode,
    limit: usize,
    json: bool,
) -> Result<()> {
    let found = backend.search(query, mode, limit.max(1))?;
    if json {
        println!("{}", serde_json::to_string_pretty(&found)?);
        return Ok(());
    }
    if let Some(note) = &found.note {
        eprintln!("note: {note}");
    }
    let hits = &found.hits;
    if hits.is_empty() {
        println!("Nothing matches \"{query}\".");
        return Ok(());
    }
    for (i, hit) in hits.iter().enumerate() {
        let node = &hit.node;
        let date = node.updated_at.to_string();
        println!(
            "{}. {}  ({}, {} by {})",
            i + 1,
            node.title,
            node.kind,
            &date[..10],
            node.updated_by.actor
        );
        let snippet = hit.snippet.split_whitespace().collect::<Vec<_>>().join(" ");
        if !snippet.is_empty() {
            println!("   {snippet}");
        }
        println!("   {}", node.id);
    }
    Ok(())
}

/// The environment variable with the name of the agent `knode mcp` runs for.
const AGENT_VAR: &str = "KNODE_AGENT";
/// The environment variable with the key of the agent `knode mcp` runs for, for setups
/// without a credential store. Never pass a key on the command line.
const AGENT_KEY_VAR: &str = "KNODE_AGENT_KEY";

/// An environment variable that is set to something.
fn env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// The key `knode mcp` connects with: `KNODE_AGENT_KEY`, else the key of `--agent` (or
/// `KNODE_AGENT`) in the credential store. Otherwise, what to tell the person.
fn agent_key(paths: &Paths, agent: Option<String>) -> Result<String, String> {
    if let Some(key) = env(AGENT_KEY_VAR) {
        return Ok(key);
    }
    let Some(agent) = agent.or_else(|| env(AGENT_VAR)) else {
        return Err(
            "Knode now gives each agent its own key, and this agent was set up \
                    without one, so it cannot use Knode until it is connected again. Ask the \
                    user to run `knode connect <agent>` in a terminal (for example `knode \
                    connect claude-code`), then start a new session."
                .to_string(),
        );
    };
    let arg = connect::Agent::find(&agent).map_or(agent.as_str(), |a| a.arg());
    let reconnect = format!(
        "Ask the user to run `knode connect {arg}` in a terminal, then start a new session."
    );
    let store = connect::store(paths);
    match store.get(&agent) {
        Ok(Some(key)) => Ok(key),
        Ok(None) => Err(format!(
            "There is no key for the agent {agent} on this machine. {reconnect}"
        )),
        Err(e) => Err(format!(
            "Cannot read the key of {agent} from {}: {e}. {reconnect}",
            store.describe()
        )),
    }
}

fn mcp(paths: &Paths, flag: Option<&Path>, agent: Option<String>) -> Result<()> {
    let mut given = false;
    let resolved = named_space(paths, flag).and_then(|flag| resolve(paths, flag.as_deref()));
    let backend = match resolved {
        Ok(resolved) => {
            // A space given with --space or KNODE_SPACE is where the agent saves, wherever it
            // works; otherwise the folder it works in chooses (decision 0017).
            given = matches!(resolved.source, SpaceSource::Flag | SpaceSource::Env);
            match agent_key(paths, agent) {
                Ok(key) => service::agent_backend(&resolved.path, key)?,
                Err(message) => Box::new(knode_mcp::DirectBackend::unavailable(message)),
            }
        }
        // The server still starts, so the agent can tell the person what to do.
        Err(error) => Box::new(knode_mcp::DirectBackend::unavailable(format!(
            "Knode has no space to use: {error:#}. Ask the user to run `knode init <name>` in a terminal."
        ))),
    };
    // Claude Code and Codex start the server in the folder the agent works in.
    let server = knode_mcp::KnodeServer::new(backend)
        .given(given)
        .working_in(std::env::current_dir().ok());
    knode_mcp::serve_stdio(server).context("the MCP server stopped")
}
