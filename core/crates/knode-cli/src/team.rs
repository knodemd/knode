//! `knode team` and `knode share`: a space with other people, and links that show one note to
//! whoever has them. Both need a server; Knode Service does the work.

use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use clap::{Subcommand, ValueEnum};
use knode_config::Paths;
use knode_format::{ChangeId, NodeId, Timestamp};
use knode_service::{
    Client, InviteCapture, LinkOver, LinkShows, NoteLink, SYNC_FILE, SpaceLinkContents, Team,
    TeamPerson,
};

use crate::{history, service, sign_in, spaces, sync};

/// What someone may do in a space.
#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Role {
    /// Reads.
    Reader,
    /// Reads and writes.
    Editor,
    /// Also invites and removes editors and readers.
    Admin,
}

impl Role {
    fn name(self) -> &'static str {
        match self {
            Role::Reader => "reader",
            Role::Editor => "editor",
            Role::Admin => "admin",
        }
    }
}

const DAY: i64 = 24 * 60 * 60;

#[derive(Debug, Subcommand)]
pub enum Action {
    /// Show who is in a space and what they may do.
    People {
        /// The space: its name or its .knode path.
        #[arg(value_name = "SPACE")]
        target: String,
        /// As JSON.
        #[arg(long)]
        json: bool,
    },
    /// Make a link that lets one person into a space.
    Invite {
        /// The space: its name or its .knode path.
        #[arg(value_name = "SPACE")]
        target: String,
        /// What the guest may do.
        #[arg(long, value_enum, default_value = "editor")]
        role: Role,
        /// How many days the link works.
        #[arg(long, default_value_t = 7, value_parser = clap::value_parser!(i64).range(1..=30))]
        days: i64,
    },
    /// List the invitations nobody has used yet.
    Invites {
        /// The space: its name or its .knode path.
        #[arg(value_name = "SPACE")]
        target: String,
    },
    /// End an invitation, so its link lets nobody in.
    Cancel {
        /// The space: its name or its .knode path.
        #[arg(value_name = "SPACE")]
        target: String,
        /// The invitation, as `knode team invites` shows it.
        id: String,
    },
    /// Accept an invitation. Asks for its link; it is never an argument.
    Accept {
        /// The name the others see you with. Needed the first time on each server.
        #[arg(long)]
        name: Option<String>,
    },
    /// Let in someone who accepted an invitation and waits.
    LetIn {
        /// The space: its name or its .knode path.
        #[arg(value_name = "SPACE")]
        target: String,
        /// Their name or their account, as `knode team people` shows them.
        person: String,
        /// What they may do. The server is not asked: it could say more than you meant.
        #[arg(long, value_enum)]
        role: Role,
        /// The code of their account, as they told it to you. Asks you to compare it if left out.
        #[arg(long)]
        code: Option<String>,
    },
    /// Say no to someone who accepted an invitation and waits. They are told.
    Refuse {
        /// The space: its name or its .knode path.
        #[arg(value_name = "SPACE")]
        target: String,
        /// Their name or their account, as `knode team people` shows them.
        person: String,
    },
    /// Change what someone may do.
    Role {
        /// The space: its name or its .knode path.
        #[arg(value_name = "SPACE")]
        target: String,
        /// Their name or their account.
        person: String,
        /// What they may do from now on.
        #[arg(value_enum)]
        role: Role,
        /// To make them an admin: the code of their account, as they told it to you. Asks you to
        /// compare it if left out.
        #[arg(long)]
        code: Option<String>,
    },
    /// Take someone out. They keep what they have and get nothing that comes next.
    Remove {
        /// The space: its name or its .knode path.
        #[arg(value_name = "SPACE")]
        target: String,
        /// Their name or their account.
        person: String,
    },
    /// Lock what comes next in a space with a new key. For when `knode sync status` says that a
    /// key is missing.
    NewKey {
        /// The space: its name or its .knode path.
        #[arg(value_name = "SPACE")]
        target: String,
    },
    /// Leave a space. Your copy stays on this device and does not sync any more.
    Leave {
        /// The space: its name or its .knode path.
        #[arg(value_name = "SPACE")]
        target: String,
    },
    /// Make someone else the owner of a space. You stay as an admin.
    Pass {
        /// The space: its name or its .knode path.
        #[arg(value_name = "SPACE")]
        target: String,
        /// Their name or their account.
        person: String,
        /// The code of their account, as they told it to you. Asks you to compare it if left out.
        #[arg(long)]
        code: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
pub enum ShareAction {
    /// Make a link that shows a note, as it is now, to whoever has it.
    Note {
        /// The note: its id or its exact title.
        note: String,
        /// How many days the link works. Until you end it if left out.
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..=3650))]
        days: Option<u32>,
        /// Which server, by its id or its address, as `knode sync status` shows them. Only needed
        /// when this device has several.
        #[arg(long, value_name = "CARRIER")]
        carrier: Option<String>,
    },
    /// Make a link that shows the notes of the space, or of one project, as they are now, to
    /// whoever has it. Only titles and text: never files, nor their history. What was imported or
    /// captured stays out unless you ask for --everything.
    Space {
        /// Only this project, with the projects inside it: its id or its exact name.
        #[arg(long, value_name = "PROJECT")]
        project: Option<String>,
        /// Also its imported documents, web pages and books, conversations, messages, events,
        /// people, photos and recordings, as text.
        #[arg(long)]
        everything: bool,
        /// How many days the link works. Until you end it if left out.
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..=3650))]
        days: Option<u32>,
        /// Make it without asking.
        #[arg(long)]
        yes: bool,
        /// Which server, by its id or its address, as `knode sync status` shows them. Only needed
        /// when this device has several.
        #[arg(long, value_name = "CARRIER")]
        carrier: Option<String>,
    },
    /// List the links that work, by space. With --space, only those of that space.
    List {
        /// Which server, by its id or its address, as `knode sync status` shows them. Only needed
        /// when this device has several.
        #[arg(long, value_name = "CARRIER")]
        carrier: Option<String>,
    },
    /// End a link. Nobody can open it any more, but whoever had opened it may have kept the text.
    Stop {
        /// The link, as `knode share list` shows it.
        // Some start with a dash.
        #[arg(allow_hyphen_values = true)]
        id: String,
        /// Which server, by its id or its address, as `knode sync status` shows them. Only needed
        /// when this device has several.
        #[arg(long, value_name = "CARRIER")]
        carrier: Option<String>,
    },
}

/// One person, by account, by the start of it or by name. Two people may have the same name.
fn one<'a>(team: &'a Team, person: &str, waiting: bool) -> Result<&'a TeamPerson> {
    let wanted = person.trim().to_lowercase();
    let found: Vec<&TeamPerson> = team
        .people
        .iter()
        .filter(|p| p.waiting == waiting)
        .filter(|p| {
            p.name.to_lowercase() == wanted
                || (wanted.len() >= 6 && p.account.to_lowercase().starts_with(&wanted))
                || p.code == wanted
        })
        .collect();
    match found[..] {
        [one] => Ok(one),
        [] if waiting => bail!("nobody called {person:?} waits to be let in"),
        [] => bail!("nobody called {person:?} is in this space: see `knode team people`"),
        _ => bail!(
            "more than one person is called {person:?}: give their account, as `knode team \
             people` shows it"
        ),
    }
}

/// Whether a person said that this account is who they mean. The server says the names, and only
/// the code comes from the account, so the code is what they compare.
fn is_them(person: &TeamPerson, code: Option<&str>, what: &str) -> Result<()> {
    let name = named(person);
    if let Some(code) = code {
        if code.trim().to_lowercase() != person.code {
            bail!(
                "that is not the code of {name}, which is {}: nothing was done",
                person.code
            );
        }
        return Ok(());
    }
    let stdin = std::io::stdin();
    if !stdin.is_terminal() {
        bail!("ask {name} for the code of their account and give it with --code");
    }
    if let Some(before) = &person.known_as {
        println!("Careful: this account was called {before} before.");
    }
    print!(
        "{what}. The server says this is {name}, and the code of the account is {}.\nAsk them, \
         not through Knode, for the code `knode sync status` shows them. Is it the same? [y/N] ",
        person.code
    );
    std::io::stdout().flush()?;
    let mut answer = String::new();
    stdin.lock().read_line(&mut answer)?;
    if !matches!(answer.trim().to_lowercase().as_str(), "y" | "yes") {
        bail!("nothing was done");
    }
    Ok(())
}

fn named(person: &TeamPerson) -> &str {
    match person.name.as_str() {
        "" => "(no name yet)",
        name => name,
    }
}

fn show(team: &Team) {
    for person in &team.people {
        let name = named(person);
        let role = person.role.as_deref().unwrap_or("");
        let note = match (person.waiting, person.you) {
            (true, _) => "  waits to be let in",
            (_, true) => "  you",
            _ => "",
        };
        let before = match &person.known_as {
            Some(before) => format!("  was called {before} before"),
            None => String::new(),
        };
        println!("{}  {name}  {role}{note}{before}", person.code);
    }
}

fn date(seconds: i64) -> String {
    Timestamp(seconds.saturating_mul(1000)).to_string()[..16].replace('T', " ")
}

pub fn run(paths: &Paths, action: Action) -> Result<()> {
    let client = service::connect()?;
    let find = |space: &str| -> Result<PathBuf> { spaces::find(paths, space) };
    match action {
        Action::People { target, json } => {
            let team = client.team(find(&target)?)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&team)?);
            } else {
                show(&team);
            }
        }
        Action::Invite { target, role, days } => {
            let made_in = find(&target)?;
            let made = client.team_invite(&made_in, role.name(), Some(days * DAY))?;
            println!("{}\n", made.link);
            println!(
                "Send it only to the person you invite: whoever has it comes in as {}, once, until \
                 {}. It is not shown again. They open it with `knode team accept`.",
                role.name(),
                date(made.invite.expires_at)
            );
            println!("\n{ANYONE_SHARES}");
            let space = made_in.display();
            match made.capture {
                InviteCapture::Off => {}
                InviteCapture::Stopped => println!(
                    "\nYour conversations with agents were being captured into this space. That has \
                     stopped on this device; those already there will be read by whoever comes in. \
                     To go on, also with other people: `knode spaces capture {space} on`."
                ),
                InviteCapture::On => println!(
                    "\nYour conversations with agents are captured into this space, and whoever \
                     comes in reads them. To stop: `knode spaces capture {space} off`."
                ),
            }
            for source in made.paused_sources {
                println!(
                    "{source} wrote into this space and is paused. To go on, also with other \
                     people: `knode --space {space} sources resume {source}`."
                );
            }
        }
        Action::Invites { target } => {
            let invites = client.team_invites(find(&target)?)?;
            if invites.is_empty() {
                println!("No invitation waits for anyone.");
            }
            for invite in invites {
                let until = date(invite.expires_at);
                println!("{}  {}  until {until}", invite.id, invite.role);
            }
        }
        Action::Cancel { target, id } => {
            client.team_cancel_invite(find(&target)?, &id)?;
            println!("That link lets nobody in any more.");
        }
        Action::Accept { name } => accept(&client, name)?,
        Action::LetIn {
            target,
            person,
            role,
            code,
        } => {
            let space = find(&target)?;
            let team = client.team(&space)?;
            let person = one(&team, &person, true)?;
            let what = format!("They will be {} of {target}", role.name());
            is_them(person, code.as_deref(), &what)?;
            show(&client.team_let_in(&space, &person.account, role.name())?);
        }
        Action::Refuse { target, person } => {
            let space = find(&target)?;
            let team = client.team(&space)?;
            let person = one(&team, &person, true)?;
            show(&client.team_refuse(&space, &person.account)?);
            println!("{} is not let in.", named(person));
        }
        Action::Role {
            target,
            person,
            role,
            code,
        } => {
            let space = find(&target)?;
            let team = client.team(&space)?;
            let person = one(&team, &person, false)?;
            if matches!(role, Role::Admin) {
                let what = format!("They will be admin of {target}");
                is_them(person, code.as_deref(), &what)?;
            }
            show(&client.team_set_role(&space, &person.account, role.name())?);
            println!("{ANYONE_SHARES}");
        }
        Action::Remove { target, person } => {
            let space = find(&target)?;
            let team = client.team(&space)?;
            let person = one(&team, &person, false)?;
            if person.you {
                bail!("that is you: use `knode team leave`");
            }
            show(&client.team_remove(&space, &person.account)?);
            println!("They keep what they already had. What comes next has a new key.");
        }
        Action::NewKey { target } => {
            client.team_change_key(find(&target)?)?;
            println!("What comes next has a new key, and everybody in the space gets it.");
        }
        Action::Leave { target } => {
            let space = find(&target)?;
            client.team_leave(&space)?;
            println!(
                "You left. {} stays on this device, only yours now.",
                space.display()
            );
        }
        Action::Pass {
            target,
            person,
            code,
        } => {
            let space = find(&target)?;
            let team = client.team(&space)?;
            let person = one(&team, &person, false)?;
            let what = format!("They will be the owner of {target}, and only they can undo it");
            is_them(person, code.as_deref(), &what)?;
            show(&client.team_pass_ownership(&space, &person.account)?);
        }
    }
    Ok(())
}

fn accept(client: &Client, name: Option<String>) -> Result<()> {
    let link = sign_in::ask_hidden("Link of the invitation")?;
    let look = client.team_look(&link)?;
    if look.invited.is_none() && name.is_none() {
        bail!(
            "you have no account on {} here: give the name the others will see you with, as in \
             `knode team accept --name <name>`",
            look.server
        );
    }
    let done = client.team_accept(&link, name.as_deref())?;
    if let Some(phrase) = &done.phrase {
        println!("Sync is on.");
        sync::show_new_phrase(phrase);
        println!();
    }
    println!(
        "You accepted the invitation of {} as {}. When a device of theirs is on it lets you in; \
         then `knode sync spaces` shows the space and `knode sync get <space>` brings it.",
        done.invited.name, done.invited.role
    );
    if let Some(code) = client.sync_status()?.code {
        println!("If they ask who you are, the code of your account is {code}.");
    }
    Ok(())
}

fn project_of(client: &Client, space: &Path, name: &str) -> Result<NodeId> {
    let backend = service::backend(space)?;
    let id = history::resolve(backend.as_ref(), name)?;
    match client.projects(space)?.iter().any(|p| p.node.id == id) {
        true => Ok(id),
        false => bail!("\"{name}\" is not a project; `knode projects` lists them"),
    }
}

pub fn count(n: usize, one: &str, many: &str) -> String {
    match n {
        1 => format!("1 {one}"),
        n => format!("{n} {many}"),
    }
}

/// What the link of a space would show, before it is made.
fn will_show(shows: &SpaceLinkContents) -> String {
    let written = shows.notes - shows.documents - shows.others;
    let mut parts = vec![count(written, "note", "notes")];
    if shows.documents > 0 {
        let mut titles: Vec<String> = shows.document_titles.iter().map(quoted).collect();
        match shows.documents - titles.len() {
            0 => {}
            more => titles.push(format!("{more} more")),
        }
        let documents = count(shows.documents, "imported document", "imported documents");
        parts.push(format!("{documents} ({})", titles.join(", ")));
    }
    if shows.others > 0 {
        parts.push(format!(
            "{} from conversations, messages, events, people, photos and recordings",
            shows.others
        ));
    }
    let left = match shows.left_out {
        0 => String::new(),
        n => format!(
            " {n} more stay out: imported documents, web pages and books, conversations, messages, \
             events, people, photos and recordings. --everything adds their text."
        ),
    };
    format!(
        "The link shows the title and the text of {} of {}, without attached files.{left}",
        parts.join(", "),
        quoted(&shows.name)
    )
}

fn quoted(title: &String) -> String {
    format!("\"{title}\"")
}

/// Said to whoever makes the link of a space with other people in it, or lets someone in.
const ANYONE_SHARES: &str = "Anyone in a space, also with the role of reader, can make a link that \
                             shows all of it. Owners do not see those links and cannot end them.";

/// After a note was deleted: the links made here that still show it.
pub fn say_links_showing(space: &Path, note: &NodeId) {
    // Without the service, or without sync, there is no link to tell of.
    let Ok(client) = service::connect() else {
        return;
    };
    let links = client.links_showing(space, note).unwrap_or_default();
    if links.is_empty() {
        return;
    }
    let (count, it) = match links.len() {
        1 => ("1 link still shows".to_owned(), "it"),
        n => (format!("{n} links still show"), "one"),
    };
    println!("{count} it to anyone who has it. End {it} with:");
    for link in links {
        println!("  knode share stop {}", link.id);
    }
    println!("Links made on other devices are not known here: see `knode share list`.");
}

fn agrees(question: &str) -> Result<bool> {
    if !std::io::stdin().is_terminal() {
        bail!("nothing was shared: run it again with --yes to make the link");
    }
    eprint!("{question} [y/N] ");
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    Ok(matches!(answer.trim().to_lowercase().as_str(), "y" | "yes"))
}

/// The links by space, and those made on other devices last: only they know what theirs show.
fn listed(links: &[NoteLink]) -> String {
    use std::fmt::Write as _;
    let mut spaces: BTreeMap<(bool, String), Vec<&NoteLink>> = BTreeMap::new();
    for link in links {
        let name = link.space.as_deref().map(|space| {
            let known = knode_format::Manifest::read(space).map(|m| m.name);
            known.unwrap_or_else(|_| space.display().to_string())
        });
        let key = (name.is_none(), name.unwrap_or_default());
        spaces.entry(key).or_default().push(link);
    }
    let mut out = String::new();
    for ((elsewhere, name), links) in spaces {
        let name = if elsewhere {
            "Made on another device"
        } else {
            &name
        };
        let _ = writeln!(out, "{name}");
        for link in links {
            let title = link.title.as_deref().unwrap_or("(only that device knows)");
            let what = match link.shows {
                Some(LinkShows::Space) => "all its notes".to_owned(),
                Some(LinkShows::Project) => format!("project {title}"),
                _ => title.to_owned(),
            };
            let until = match link.expires_at {
                Some(at) => format!("until {}", date(at)),
                None => "until you end it".into(),
            };
            let note = match link.over {
                Some(LinkOver::Ended) => "  ended: a note it showed was erased for good",
                Some(LinkOver::Ending) => {
                    "  ends when the server answers: a note it shows was erased for good"
                }
                None if link.deleted => {
                    "  something it shows is not here any more, and it still does"
                }
                None => "",
            };
            let _ = writeln!(out, "  {}  {what}  {until}{note}", link.id);
        }
    }
    out
}

/// `only` is whether the person named the space.
pub fn share(
    space: impl FnOnce() -> Result<PathBuf>,
    only: bool,
    action: ShareAction,
) -> Result<()> {
    let client = service::connect()?;
    match action {
        ShareAction::Note {
            note,
            days,
            carrier,
        } => {
            let carrier = sync::carrier_id(&client, carrier)?;
            let space = space()?;
            let backend = service::backend(&space)?;
            let id = history::resolve(backend.as_ref(), &note)?;
            let seconds = days.map(|d| i64::from(d) * DAY);
            let made = client.share_note(&space, &id, seconds, carrier.as_deref())?;
            println!("{}\n", made.link);
            println!(
                "Whoever has it reads the note as it is now. It is not shown again. End it with \
                 `knode share stop {}`.",
                made.id
            );
        }
        ShareAction::Space {
            project,
            everything,
            days,
            yes,
            carrier,
        } => {
            let carrier = sync::carrier_id(&client, carrier)?;
            let space = space()?;
            let project = match &project {
                Some(name) => Some(project_of(&client, &space, name)?),
                None => None,
            };
            let project = project.as_ref();
            let shows = client.preview_space_link(&space, project, everything)?;
            println!("{}", will_show(&shows));
            let team = client.team(&space).ok();
            if team.is_some_and(|team| team.people.iter().any(|p| !p.you)) {
                println!("It is a space with other people. {ANYONE_SHARES}");
            }
            if shows.notes == 0 {
                bail!("there is nothing to share");
            }
            if shows.too_large {
                bail!("that is too much for a link: share one project with --project");
            }
            if let Some(title) = &shows.too_long {
                bail!(
                    "{} is too long for a link: split it, or share a project without it",
                    quoted(title)
                );
            }
            if !yes && !agrees("Make the link?")? {
                return Ok(());
            }
            let seconds = days.map(|d| i64::from(d) * DAY);
            let digest = &shows.digest;
            let carrier = carrier.as_deref();
            let made = client.share_space(&space, project, everything, digest, seconds, carrier)?;
            println!("{}\n", made.made.link);
            println!(
                "Whoever has it reads those notes as they are now: what changes later does not \
                 show. The link is not shown again. End it with `knode share stop {}`.",
                made.made.id
            );
        }
        ShareAction::List { carrier } => {
            let carrier = sync::carrier_id(&client, carrier)?;
            let mut links = client.shared_notes(carrier.as_deref())?;
            if only {
                let space = space()?;
                let real = std::fs::canonicalize(&space).unwrap_or(space);
                links.retain(|link| {
                    let of = link.space.as_ref();
                    of.is_some_and(|s| std::fs::canonicalize(s).is_ok_and(|s| s == real))
                });
            }
            if links.is_empty() {
                println!("No link made with this account works.");
            }
            if let Some(why) = links.iter().find_map(|link| link.unchecked.as_deref()) {
                println!(
                    "The server could not be asked: {why}. These are the links made on this \
                     device, as it knows them; one may have ended since.\n"
                );
            }
            print!("{}", listed(&links));
        }
        ShareAction::Stop { id, carrier } => {
            let carrier = sync::carrier_id(&client, carrier)?;
            client.unshare_note(&id, carrier.as_deref())?;
            println!(
                "Nobody can open that link any more. Whoever had opened it may have kept the text."
            );
        }
    }
    Ok(())
}

/// The names of the other people who made some changes of a space, when it is shared. Without
/// sync, or without Knode Service, there is nobody else.
pub fn others(paths: &Paths, space: &Path, changes: &[ChangeId]) -> HashMap<ChangeId, String> {
    if changes.is_empty() || !paths.home.join(SYNC_FILE).exists() {
        return HashMap::new();
    }
    let found = service::connect()
        .ok()
        .and_then(|client| client.team_authors(space, changes).ok())
        .unwrap_or_default();
    found
        .into_iter()
        .filter(|a| !a.you && !a.name.is_empty())
        .map(|a| (a.change, a.name))
        .collect()
}
