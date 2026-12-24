//! `knode sync`: the same spaces on every device of the person, through a folder or a server
//! that can read nothing. Knode Service does the work; people only.

use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};
use knode_config::{Config, Paths};
use knode_format::Timestamp;
use knode_service::{
    CarriedSpace, Carrier, Client, LinkOver, SyncCarrier, SyncState, SyncStatus, SyncedSpace,
};

use crate::{service, sign_in, spaces};

#[derive(Debug, Subcommand)]
pub enum Action {
    /// Set sync up, or add another carrier. The first time it prints the recovery phrase that
    /// other devices need, and every carrier uses the same one.
    Setup {
        #[command(flatten)]
        carrier: CarrierArgs,
        /// A code that lets you open an account on a server that asks for one.
        #[arg(long, requires = "server")]
        invite: bool,
        /// The name others on the server see you with.
        #[arg(long, requires = "server")]
        name: Option<String>,
    },
    /// Set sync up on another device. Asks for the recovery phrase, which is never an argument, if
    /// this device does not have it.
    Join {
        #[command(flatten)]
        carrier: CarrierArgs,
    },
    /// Start syncing a space of this device.
    Add {
        /// The space: its name or its .knode path.
        #[arg(value_name = "SPACE")]
        target: String,
        /// Which carrier, by its id or its address, as `knode sync status` shows them. Only needed
        /// when this device has several.
        #[arg(long, value_name = "CARRIER")]
        carrier: Option<String>,
    },
    /// Bring a space of another device to this one.
    Get {
        /// The space: its name or its id, as `knode sync spaces` shows them.
        #[arg(value_name = "SPACE")]
        target: String,
        /// Where to put it: a path that ends in .knode. In the folder of spaces if left out.
        #[arg(long, value_name = "PATH")]
        to: Option<PathBuf>,
        /// Which carrier, by its id or its address, as `knode sync status` shows them. Only needed
        /// when this device has several.
        #[arg(long, value_name = "CARRIER")]
        carrier: Option<String>,
    },
    /// List the spaces that sync, on this device or not.
    Spaces,
    /// Stop syncing a space on this device. Its content stays.
    Remove {
        /// The space: its name or its .knode path.
        #[arg(value_name = "SPACE")]
        target: String,
    },
    /// Stop one carrier on this device. Its spaces keep their content, here and there.
    RemoveCarrier {
        /// The carrier: its id or its address, as `knode sync status` shows them.
        carrier: String,
        /// End the links made on this device first. After, they go on working and cannot be ended
        /// from here.
        #[arg(long)]
        end_links: bool,
    },
    /// Delete a space from its server, for everyone and for good. Asks for its name. Every copy
    /// stays on its device.
    DeleteSpace {
        /// The space: its name or its .knode path.
        #[arg(value_name = "SPACE")]
        target: String,
        /// Also when something of it could not be brought to this device and is lost.
        #[arg(long)]
        anyway: bool,
    },
    /// Delete your account from a server, with the spaces only you are in. Asks first. What is on
    /// your devices stays.
    DeleteAccount {
        /// Which carrier, by its id or its address, as `knode sync status` shows them. Only needed
        /// when this device has several.
        #[arg(long, value_name = "CARRIER")]
        carrier: Option<String>,
        /// Also when something could not be brought to this device and is lost.
        #[arg(long)]
        anyway: bool,
    },
    /// Show how each space is doing.
    Status {
        /// As JSON.
        #[arg(long)]
        json: bool,
    },
    /// Try every space now.
    Now,
    /// Bring the file of an attachment that is not on this device yet.
    Fetch {
        /// The space: its name or its .knode path.
        #[arg(value_name = "SPACE")]
        target: String,
        /// The hash of the file.
        hash: String,
    },
    /// Show the recovery phrase again.
    Phrase,
    /// List your devices on the server.
    Devices {
        /// Which carrier, by its id or its address, as `knode sync status` shows them. Only needed
        /// when this device has several.
        #[arg(long, value_name = "CARRIER")]
        carrier: Option<String>,
    },
    /// Sign another of your devices out of the server, such as one you lost. What it already has
    /// stays on it.
    SignOut {
        /// The device, as `knode sync devices` shows it.
        device: String,
        /// Which carrier, by its id or its address, as `knode sync status` shows them. Only needed
        /// when this device has several.
        #[arg(long, value_name = "CARRIER")]
        carrier: Option<String>,
    },
    /// Show or change the name others see you with.
    Name {
        /// The new name.
        name: Option<String>,
        /// Which carrier, by its id or its address, as `knode sync status` shows them. Only needed
        /// when this device has several.
        #[arg(long, value_name = "CARRIER")]
        carrier: Option<String>,
    },
    /// Stop sync on this device, with every carrier, and forget its recovery phrase. The spaces
    /// keep their content.
    Stop {
        /// End the links made on this device first. After, they go on working and cannot be ended
        /// from here.
        #[arg(long)]
        end_links: bool,
    },
}

#[derive(Debug, Args)]
#[group(required = true, multiple = false)]
pub struct CarrierArgs {
    /// A folder all your devices reach: an external disk, a NAS, a folder another program syncs.
    #[arg(long, value_name = "PATH")]
    folder: Option<PathBuf>,
    /// The address of a Knode Cloud server.
    #[arg(long, value_name = "URL")]
    server: Option<String>,
}

impl CarrierArgs {
    fn carrier(self) -> Result<Carrier> {
        Ok(match (self.folder, self.server) {
            (Some(path), _) => Carrier::Folder {
                path: std::path::absolute(path)?,
            },
            (None, Some(url)) => Carrier::Cloud { url },
            (None, None) => bail!("give --folder or --server"),
        })
    }
}

pub fn run(paths: &Paths, action: Action) -> Result<()> {
    let client = service::connect()?;
    match action {
        Action::Setup {
            carrier,
            invite,
            name,
        } => {
            let carrier = carrier.carrier()?;
            let invite = match invite {
                true => Some(sign_in::ask_hidden("Invitation code of the server")?),
                false => None,
            };
            let done = client.sync_set_up(&carrier, name.as_deref(), invite.as_deref())?;
            println!("Sync is on through {carrier}.");
            match &done.phrase {
                Some(phrase) => show_new_phrase(phrase),
                None => println!("Your recovery phrase opens it too: there is only one."),
            }
            println!(
                "Choose what syncs with `knode sync add <space>`, and on \
                 another device run `knode sync join`."
            );
        }
        Action::Join { carrier } => {
            let carrier = carrier.carrier()?;
            let phrase = match client.sync_status()?.account {
                Some(_) => None,
                None => Some(sign_in::ask_hidden("Recovery phrase (24 words)")?),
            };
            let status = client.sync_join(&carrier, phrase.as_deref())?;
            println!("Sync is on through {carrier}.");
            // The one just added.
            let added = status.carriers.last().map(|c| c.id.as_str());
            list(&client.sync_spaces(added)?);
            println!("Bring one here with `knode sync get <space>`.");
        }
        Action::Add { target, carrier } => {
            let space = spaces::find(paths, &target)?;
            let carrier = carrier_id(&client, carrier)?;
            client.sync_add(&space, carrier.as_deref())?;
            println!("{} syncs now.", space.display());
        }
        Action::Get {
            target,
            to,
            carrier,
        } => {
            let there = all_spaces(&client, carrier)?;
            let mut found = there
                .iter()
                .filter(|s| !s.refused)
                .filter(|s| s.id == target || s.name.to_lowercase() == target.to_lowercase());
            let Some(space) = found.next() else {
                bail!("no space called {target:?} syncs: see `knode sync spaces`");
            };
            if found.next().is_some() {
                bail!("more than one space is called {target:?}: give its id");
            }
            let to = match to {
                Some(path) => std::path::absolute(path)?,
                None => paths.space_path(&space.name),
            };
            if let Some(folder) = to.parent() {
                std::fs::create_dir_all(folder)?;
            }
            client.sync_bring(&space.id, &to, Some(&space.carrier))?;
            let mut config = Config::load(paths)?;
            // Never the default by itself: other people may have it, and what an agent writes
            // without saying where goes to the default space.
            config.remember_space(&to);
            config.save(paths)?;
            println!("{} is coming to {}.", space.name, to.display());
            if config.default_space.is_none() {
                println!(
                    "You have no default space: `knode spaces default {}` makes it this one.",
                    to.display()
                );
            }
        }
        Action::Spaces => list(&all_spaces(&client, None)?),
        Action::Remove { target } => {
            let space = find_synced(&client, paths, &target)?;
            client.sync_remove(&space)?;
            println!("{} stays here and does not sync any more.", space.display());
        }
        Action::RemoveCarrier { carrier, end_links } => {
            let id = carrier_id(&client, Some(carrier))?.unwrap_or_default();
            before_links_are_lost(&client, Some(&id), end_links)?;
            let status = client.sync_remove_carrier(&id)?;
            println!(
                "This device does not sync through it any more. Your spaces are as they were."
            );
            say_links_left(status.links_left);
            if client.sync_status()?.phrase_kept {
                println!(
                    "It was the last one. Your recovery phrase is still on this device: \
                     `knode sync phrase` shows it, and only `knode sync stop` forgets it."
                );
            }
        }
        Action::DeleteSpace { target, anyway } => {
            let space = find_synced(&client, paths, &target)?;
            println!(
                "This deletes the space from the server for everyone in it, for good. The copies on \
                 your devices and on theirs stay, and do not sync any more. The files missing here \
                 are brought first; the ones the others never downloaded are lost for them."
            );
            let name = ask("Write the name of the space to delete it: ")?;
            match anyway {
                true => client.sync_delete_space_anyway(&space, &name)?,
                false => client.sync_delete_space(&space, &name).map_err(or_anyway)?,
            };
            println!("Deleted. {} stays on this device.", space.display());
        }
        Action::DeleteAccount { carrier, anyway } => {
            let carrier = one_server(&client, carrier)?;
            println!(
                "This deletes your account from {} for good, with the spaces only you are in, and \
                 takes you out of the others. What is on your devices stays. What is missing here is \
                 brought first.",
                carrier.carrier
            );
            if ask("Write \"delete\" to go on: ")? != "delete" {
                bail!("nothing was done");
            }
            match anyway {
                true => client.sync_delete_account_anyway(&carrier.id)?,
                false => client.sync_delete_account(&carrier.id).map_err(or_anyway)?,
            };
            println!("Your account there is gone. Your spaces stay on this device.");
        }
        Action::Status { json } => {
            let status = client.sync_status()?;
            if json {
                println!("{}", serde_json::to_string_pretty(&status)?);
            } else {
                show(&status);
                if std::io::stdout().is_terminal() {
                    for space in status.spaces.iter().filter(|s| !s.kept_notes.is_empty()) {
                        let told: Vec<_> = space.kept_notes.iter().map(|note| note.id).collect();
                        client.sync_kept_seen(&space.space, &told)?;
                    }
                }
            }
        }
        Action::Now => {
            client.sync_now()?;
            println!("Trying every space now: see `knode sync status`.");
        }
        Action::Fetch { target, hash } => {
            let space = find_synced(&client, paths, &target)?;
            if !client.sync_fetch(&space, &hash)? {
                bail!("the file is not there yet: the device that attached it has not sent it");
            }
            println!("The file is on this device.");
        }
        Action::Phrase => {
            // Whoever has it reads everything: it is for the eyes of a person, not for a script
            // or an agent.
            if !std::io::stdout().is_terminal() {
                bail!("the recovery phrase is only shown in a terminal");
            }
            show_phrase(&client.sync_phrase()?);
        }
        Action::Devices { carrier } => {
            let carrier = carrier_id(&client, carrier)?;
            for device in client.sync_devices(carrier.as_deref())? {
                let seen = Timestamp(device.last_seen_at.saturating_mul(1000));
                let this = if device.current { "  this one" } else { "" };
                println!("{}  {}  last seen {seen}{this}", device.id, device.name);
            }
        }
        Action::SignOut { device, carrier } => {
            let carrier = carrier_id(&client, carrier)?;
            client.sync_sign_out(&device, carrier.as_deref())?;
            println!(
                "It is signed out of the server. The key of your account is still on it: whoever \
                 can unlock that device can use your account and read your spaces. If that may \
                 happen, move your spaces to a new account, made on a device where sync is off: \
                 invite it with `knode team invite <space> --role admin`, make it the owner with \
                 `knode team pass`, and from it take this one out with `knode team remove`."
            );
        }
        Action::Name { name, carrier } => {
            let carrier = carrier_id(&client, carrier)?;
            let name = client.sync_name(name.as_deref(), carrier.as_deref())?;
            println!("{name}");
        }
        Action::Stop { end_links } => {
            println!(
                "This also forgets the recovery phrase on this device. Whoever has it nowhere else \
                 never opens again what is on the carriers: `knode sync phrase` shows it."
            );
            if std::io::stdin().is_terminal() && ask("Write \"stop\" to go on: ")? != "stop" {
                bail!("nothing was done");
            }
            before_links_are_lost(&client, None, end_links)?;
            let status = client.sync_stop()?;
            println!("Sync is off on this device. Your spaces are as they were.");
            say_links_left(status.links_left);
        }
    }
    Ok(())
}

/// Before a carrier goes, or all: the links made here on it that work, which nothing here can end
/// after. Ends them when the person wants to, and fails if one does not end.
fn before_links_are_lost(client: &Client, carrier: Option<&str>, end: bool) -> Result<()> {
    let mut carriers = client.sync_status()?.carriers;
    carriers.retain(|c| c.links > 0 && carrier.is_none_or(|id| id == c.id));
    let links = carriers.iter().map(|c| c.links).sum();
    if links == 0 {
        return Ok(());
    }
    println!(
        "{} on this device: {} working after this, and cannot be ended from here any more.",
        crate::team::count(links, "read-only link made", "read-only links made"),
        if links == 1 {
            "it goes on"
        } else {
            "they go on"
        },
    );
    if !end {
        if !std::io::stdin().is_terminal() {
            println!("--end-links ends them first; `knode share list` shows them.");
            return Ok(());
        }
        let answer = ask("End them first? [y/N] ")?;
        if !["y", "yes"].contains(&answer.to_lowercase().as_str()) {
            return Ok(());
        }
    }
    for carrier in &carriers {
        let id = Some(carrier.id.as_str());
        for link in client.shared_notes(id)? {
            // Only those made here have a title.
            if link.title.is_none() || link.over == Some(LinkOver::Ended) {
                continue;
            }
            client.unshare_note(&link.id, id).with_context(|| {
                format!(
                    "the link {} could not be ended, so sync goes on as it was",
                    link.id
                )
            })?;
        }
    }
    println!("Nobody can open them any more. Whoever had opened one may have kept the text.");
    Ok(())
}

fn say_links_left(links: usize) {
    if links > 0 {
        println!(
            "{} working and cannot be ended from here any more. Joining the same server again \
             with your recovery phrase lists them.",
            crate::team::count(links, "read-only link goes on", "read-only links go on")
        );
    }
}

/// The id of the carrier someone means by its id, its address or its folder.
pub fn carrier_id(client: &Client, wanted: Option<String>) -> Result<Option<String>> {
    let Some(wanted) = wanted else {
        return Ok(None);
    };
    let is_it = |c: &SyncCarrier| {
        c.id.eq_ignore_ascii_case(&wanted)
            || match &c.carrier {
                Carrier::Folder { path } => path == Path::new(&wanted),
                Carrier::Cloud { url } => *url == wanted.trim_end_matches('/').to_lowercase(),
            }
    };
    match client.sync_status()?.carriers.into_iter().find(is_it) {
        Some(found) => Ok(Some(found.id)),
        None => bail!("no carrier is {wanted:?}: see `knode sync status`"),
    }
}

/// The server someone means, or the only one there is.
fn one_server(client: &Client, wanted: Option<String>) -> Result<SyncCarrier> {
    let id = carrier_id(client, wanted)?;
    let mut servers: Vec<SyncCarrier> = client.sync_status()?.carriers;
    servers.retain(|c| match &id {
        Some(id) => c.id == *id,
        None => matches!(c.carrier, Carrier::Cloud { .. }),
    });
    match servers.len() {
        1 => Ok(servers.remove(0)),
        0 => bail!("this device does not sync through a server"),
        _ => bail!("this device has several servers: say which with --carrier"),
    }
}

/// What a carrier has or, without one, what they all have. One that does not answer is only said.
fn all_spaces(client: &Client, carrier: Option<String>) -> Result<Vec<CarriedSpace>> {
    if let Some(id) = carrier_id(client, carrier)? {
        return Ok(client.sync_spaces(Some(&id))?);
    }
    let carriers = client.sync_status()?.carriers;
    if carriers.len() < 2 {
        return Ok(client.sync_spaces(None)?);
    }
    let mut found = Vec::new();
    for carrier in carriers {
        match client.sync_spaces(Some(&carrier.id)) {
            Ok(spaces) => found.extend(spaces),
            Err(e) => eprintln!("{}: {e}", carrier.carrier),
        }
    }
    Ok(found)
}

/// Asks a person something that is not a secret.
/// Says how to go on when something would be lost.
fn or_anyway(e: knode_service::Error) -> anyhow::Error {
    let lost = match &e {
        knode_service::Error::Rpc(e) => {
            matches!(e.kind(), Some("team_files_missing" | "team_spaces_missing"))
        }
        _ => false,
    };
    let e = anyhow::Error::from(e);
    match lost {
        true => anyhow::anyhow!("{e} (with `--anyway`)"),
        false => e,
    }
}

fn ask(question: &str) -> Result<String> {
    let stdin = std::io::stdin();
    if !stdin.is_terminal() {
        bail!("this cannot be undone, so it is only done in a terminal");
    }
    print!("{question}");
    std::io::stdout().flush()?;
    let mut answer = String::new();
    stdin.lock().read_line(&mut answer)?;
    Ok(answer.trim().to_owned())
}

/// A space may be listed with a path that is not there any more: it can still stop syncing.
fn find_synced(client: &Client, paths: &Paths, target: &str) -> Result<PathBuf> {
    let synced = client.sync_status()?.spaces;
    if let Some(space) = synced.iter().find(|s| s.space == Path::new(target)) {
        return Ok(space.space.clone());
    }
    spaces::find(paths, target)
}

/// The phrase of an account that was made just now. What another program reads may be kept in a
/// log or sent to a model, so it is not told there.
pub fn show_new_phrase(phrase: &str) {
    if !std::io::stdout().is_terminal() {
        println!(
            "Your recovery phrase is only shown in a terminal: run `knode sync phrase` in one and \
             write it down. Another device needs it, and nobody can give it back to you."
        );
        return;
    }
    println!("This is your recovery phrase:\n");
    show_phrase(phrase);
    println!(
        "\nWrite it down and keep it safe. Another device needs it, whoever has it reads all that \
         syncs, and nobody can give it back to you."
    );
}

fn show_phrase(phrase: &str) {
    let words: Vec<&str> = phrase.split(' ').collect();
    for (row, line) in words.chunks(6).enumerate() {
        let first = row * 6 + 1;
        let cells: Vec<String> = (first..)
            .zip(line)
            .map(|(n, word)| format!("{n:>2} {word:<9}"))
            .collect();
        println!("  {}", cells.join(" "));
    }
    let _ = std::io::stdout().flush();
}

fn list(spaces: &[CarriedSpace]) {
    if spaces.is_empty() {
        println!("No space syncs yet.");
    }
    for space in spaces {
        if space.refused {
            println!("{}  they did not let you in", space.id);
            continue;
        }
        if space.waiting {
            println!(
                "{}  you accepted an invitation and wait to be let in",
                space.id
            );
            continue;
        }
        let place = match (&space.error, &space.space) {
            (Some(error), _) => error.clone(),
            (None, Some(path)) => path.display().to_string(),
            (None, None) => "not on this device".into(),
        };
        println!("{}  {}  {}  {place}", space.id, space.name, space.role);
    }
}

fn show(status: &SyncStatus) {
    if let Some(error) = &status.error {
        println!("Nothing syncs: {error}");
        return;
    }
    if status.carriers.is_empty() {
        println!("Sync is off. Set it up with `knode sync setup`.");
        return;
    }
    if let Some(code) = &status.code {
        println!("Your account is {code}");
    }
    for carrier in &status.carriers {
        println!("\nThrough {}  {}", carrier.carrier, carrier.id);
        if let Some(error) = &carrier.error {
            println!("Nothing syncs through it: {error}");
        }
        let mut spaces = status.spaces.iter().filter(|s| s.carrier == carrier.id);
        let Some(first) = spaces.next() else {
            println!("No space of this device syncs through it yet: `knode sync add <space>`.");
            continue;
        };
        show_spaces(std::iter::once(first).chain(spaces));
    }
}

fn show_spaces<'a>(spaces: impl Iterator<Item = &'a SyncedSpace>) {
    for space in spaces {
        let state = match space.state {
            SyncState::Waiting => "waiting",
            SyncState::Syncing => "syncing",
            SyncState::UpToDate => "up to date",
            SyncState::Incomplete => "waiting for changes of other devices",
            SyncState::Offline => "offline, will try again",
            SyncState::Failed => "needs attention",
            SyncState::Gone => "not on the server any more",
        };
        println!("{}  {state}", space.space.display());
        if let Some(at) = space.synced_at {
            println!("  last synced {}", Timestamp(at));
        }
        if space.role.as_deref() == Some("reader") {
            println!("  you can read it, not change it");
        }
        if let Some(error) = &space.error {
            println!("  {error}");
        }
        for (count, what) in [
            (space.to_send, "updates to send"),
            (space.waiting, "updates wait for an earlier one"),
            (space.missing, "updates of other devices have not arrived"),
            (
                space.lost,
                "updates of this device are gone from the carrier and are sent again in a while",
            ),
            (space.missing_files, "files are not on this device yet"),
            (
                space.kept_here,
                "updates stay only here, because you can only read this space now",
            ),
            (
                space.people_waiting,
                "people wait to be let in: see `knode team people`",
            ),
        ] {
            if count > 0 {
                println!("  {count} {what}");
            }
        }
        if space.left_out > 0 {
            println!(
                "  {} things do not travel: another program wrote in them something Knode cannot send",
                space.left_out
            );
        }
        if let Some(reason) = &space.snapshot_refused {
            println!("  the server keeps no snapshot: {reason}");
        }
        for note in &space.kept_notes {
            println!(
                "  \"{}\" was erased for good on another device. What this one had of it is deleted \
                 here, for 30 days: `knode history {1}` shows it, and `knode restore {1}` makes it a \
                 new note",
                note.title, note.id
            );
        }
        for key in &space.keys_missing {
            let who = match key.name.as_str() {
                "" => &key.made_by,
                name => name,
            };
            println!(
                "  key {} of this space is missing or wrong: it was made by {who}, and what is \
                 locked with it waits. An owner or an admin can change it with `knode team new-key`",
                key.epoch
            );
        }
        for refused in &space.refused {
            println!("  refused: {refused}");
        }
    }
}
