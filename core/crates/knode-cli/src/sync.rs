//! `knode sync`: the same spaces on every device of the person, through a folder or a server
//! that can read nothing. Knode Service does the work; people only.

use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use clap::{Args, Subcommand};
use knode_config::{Config, Paths};
use knode_format::Timestamp;
use knode_service::{Carrier, Client, SyncState, SyncStatus};

use crate::{service, sign_in, spaces};

#[derive(Debug, Subcommand)]
pub enum Action {
    /// Set sync up on the first device. Prints the recovery phrase that other devices need.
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
    /// Set sync up on another device. Asks for the recovery phrase; it is never an argument.
    Join {
        #[command(flatten)]
        carrier: CarrierArgs,
    },
    /// Start syncing a space of this device.
    Add {
        /// The space: its name or its .knode path.
        #[arg(value_name = "SPACE")]
        target: String,
    },
    /// Bring a space of another device to this one.
    Get {
        /// The space: its name or its id, as `knode sync spaces` shows them.
        #[arg(value_name = "SPACE")]
        target: String,
        /// Where to put it: a path that ends in .knode. In the folder of spaces if left out.
        #[arg(long, value_name = "PATH")]
        to: Option<PathBuf>,
    },
    /// List the spaces that sync, on this device or not.
    Spaces,
    /// Stop syncing a space on this device. Its content stays.
    Remove {
        /// The space: its name or its .knode path.
        #[arg(value_name = "SPACE")]
        target: String,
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
    Devices,
    /// Sign another of your devices out of the server, such as one you lost. What it already has
    /// stays on it.
    SignOut {
        /// The device, as `knode sync devices` shows it.
        device: String,
    },
    /// Show or change the name others see you with.
    Name {
        /// The new name.
        name: Option<String>,
    },
    /// Stop sync on this device and forget its keys. The spaces keep their content.
    Stop,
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
            println!("Sync is on.");
            show_new_phrase(&done.phrase);
            println!(
                "Choose what syncs with `knode sync add <space>`, and on \
                 another device run `knode sync join`."
            );
        }
        Action::Join { carrier } => {
            let carrier = carrier.carrier()?;
            let phrase = sign_in::ask_hidden("Recovery phrase (24 words)")?;
            client.sync_join(&carrier, &phrase)?;
            println!("Sync is on.");
            list(&client)?;
            println!("Bring one here with `knode sync get <space>`.");
        }
        Action::Add { target } => {
            let space = spaces::find(paths, &target)?;
            client.sync_add(&space)?;
            println!("{} syncs now.", space.display());
        }
        Action::Get { target, to } => {
            let there = client.sync_spaces()?;
            let mut found = there
                .iter()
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
            client.sync_bring(&space.id, &to)?;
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
        Action::Spaces => list(&client)?,
        Action::Remove { target } => {
            let space = find_synced(&client, paths, &target)?;
            client.sync_remove(&space)?;
            println!("{} stays here and does not sync any more.", space.display());
        }
        Action::Status { json } => {
            let status = client.sync_status()?;
            if json {
                println!("{}", serde_json::to_string_pretty(&status)?);
            } else {
                show(&status);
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
        Action::Devices => {
            for device in client.sync_devices()? {
                let seen = Timestamp(device.last_seen_at.saturating_mul(1000));
                let this = if device.current { "  this one" } else { "" };
                println!("{}  {}  last seen {seen}{this}", device.id, device.name);
            }
        }
        Action::SignOut { device } => {
            client.sync_sign_out(&device)?;
            println!(
                "It is signed out of the server. The key of your account is still on it: whoever \
                 can unlock that device can use your account and read your spaces. If that may \
                 happen, set sync up again as a new account, with your spaces in it, and stop \
                 using this one."
            );
        }
        Action::Name { name } => println!("{}", client.sync_name(name.as_deref())?),
        Action::Stop => {
            client.sync_stop()?;
            println!("Sync is off on this device. Your spaces are as they were.");
        }
    }
    Ok(())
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

fn list(client: &Client) -> Result<()> {
    let spaces = client.sync_spaces()?;
    if spaces.is_empty() {
        println!("No space syncs yet.");
    }
    for space in spaces {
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
    Ok(())
}

fn show(status: &SyncStatus) {
    match &status.carrier {
        None if status.error.is_some() => {}
        None => {
            println!("Sync is off. Set it up with `knode sync setup`.");
            return;
        }
        Some(Carrier::Folder { path }) => println!("Through the folder {}", path.display()),
        Some(Carrier::Cloud { url }) => println!("Through the server {url}"),
    }
    if let Some(error) = &status.error {
        println!("Nothing syncs: {error}");
    }
    if status.carrier.is_none() {
        return;
    }
    if let Some(code) = &status.code {
        println!("Your account is {code}");
    }
    if status.spaces.is_empty() {
        println!("No space of this device syncs yet: `knode sync add <space>`.");
    }
    for space in &status.spaces {
        let state = match space.state {
            SyncState::Waiting => "waiting",
            SyncState::Syncing => "syncing",
            SyncState::UpToDate => "up to date",
            SyncState::Incomplete => "waiting for changes of other devices",
            SyncState::Offline => "offline, will try again",
            SyncState::Failed => "needs attention",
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
                "  \"{}\" was erased by someone who had not seen your last changes: they are in a \
                 new note, {}, only on this device until you change it",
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
