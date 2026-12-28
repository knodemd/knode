//! `knode devices`: connecting another device with a QR, and the devices there are.

use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use knode_config::{Config, Paths};
use knode_service::{
    Client, Connecting, ConnectingState, DevicesHost, DevicesHostStarted, Error, HostReadiness,
    PersonDevice, PersonDevices, plain_text,
};

use crate::{service, sign_in, spaces, sync};

#[derive(Debug, Subcommand)]
pub enum Action {
    /// List your devices (the default).
    List,
    /// Connect a phone or another computer: shows a QR, and asks you before it lets it in.
    Connect {
        /// The spaces that go to it: .knode paths, or names. Also with --space. Without them, the
        /// ones that sync already, or your default space.
        #[arg(value_name = "SPACE")]
        spaces: Vec<String>,
        /// The name others see you with, the first time.
        #[arg(long)]
        name: Option<String>,
    },
    /// Connect this computer to the one that shows a QR. Asks for its code, which is never an
    /// argument, and brings the spaces chosen there.
    Join {
        /// What to call this computer in the list.
        #[arg(long)]
        name: Option<String>,
        /// The folder the spaces come to, instead of the usual one.
        #[arg(long, value_name = "FOLDER")]
        to: Option<PathBuf>,
    },
    /// Sign a device out. What it has stays on it.
    Remove {
        /// Its name, or its id in `knode devices`.
        device: String,
    },
    /// Give a device another name.
    Rename {
        /// Its name, or its id in `knode devices`.
        device: String,
        /// The new one.
        name: String,
    },
    /// Stop the Knode Cloud of this computer. Your devices keep what they have and do not sync
    /// until it runs again, with `knode devices connect`.
    Stop,
}

pub fn run(paths: &Paths, action: Action, space: Option<&Path>) -> Result<()> {
    let client = service::connect()?;
    match action {
        Action::List => {
            show(&client.devices_list()?);
            Ok(())
        }
        Action::Connect { mut spaces, name } => {
            spaces.extend(space.map(|space| space.to_string_lossy().into_owned()));
            connect(&client, paths, &spaces, name.as_deref())
        }
        Action::Join { name, to } => {
            let to = to.map(std::path::absolute).transpose()?;
            let code = sign_in::ask_hidden("Code of the other device")?;
            join(&client, &code, name.as_deref(), to)
        }
        Action::Remove { device } => {
            let device = find(&client, &device)?;
            let left = client.devices_remove(&device.id)?;
            println!(
                "{} is signed out. What it has stays on it, and whoever has your recovery phrase \
                 can come in again.",
                plain_text(&device.name)
            );
            show(&left);
            Ok(())
        }
        Action::Rename { device, name } => {
            let device = find(&client, &device)?;
            show(&client.devices_rename(&device.id, &name)?);
            Ok(())
        }
        Action::Stop => {
            client.devices_host_stop()?;
            println!(
                "Knode Cloud does not run on this computer. What it holds stays, and your devices \
                 keep their copies."
            );
            Ok(())
        }
    }
}

fn find(client: &Client, wanted: &str) -> Result<PersonDevice> {
    let list = client.devices_list()?;
    let mut found = list.devices.into_iter().filter(|d| {
        d.servers.iter().any(|s| s.id == wanted) || d.name.to_lowercase() == wanted.to_lowercase()
    });
    match (found.next(), found.next()) {
        (Some(device), None) => Ok(device),
        (Some(_), Some(_)) => bail!("more than one device is called {wanted:?}: give its id"),
        (None, _) => bail!("no device is called {wanted:?}: see `knode devices`"),
    }
}

fn show(list: &PersonDevices) {
    if list.devices.is_empty() && list.silent.is_empty() {
        println!("No other device is connected. `knode devices connect` connects one.");
    }
    for device in &list.devices {
        let seen = chrono::DateTime::from_timestamp(device.last_seen_at, 0)
            .map(|at| at.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M"));
        let when = match (device.current, seen) {
            (true, _) => "this one".to_owned(),
            (false, Some(at)) => format!("seen {at}"),
            (false, None) => "not seen".to_owned(),
        };
        println!("{}  {} ({when})", device.id, plain_text(&device.name));
    }
    for server in &list.silent {
        println!("{} does not answer: {}", server.url, server.error);
    }
}

fn confirm(question: &str) -> Result<bool> {
    print!("{question} [y/N] ");
    std::io::stdout().flush()?;
    let mut answer = String::new();
    std::io::stdin().lock().read_line(&mut answer)?;
    let answer = answer.trim().to_lowercase();
    Ok(["y", "yes"].contains(&answer.as_str()))
}

fn connect(client: &Client, paths: &Paths, chosen: &[String], name: Option<&str>) -> Result<()> {
    // The code lets a device ask to come in, so no other program gets it.
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        bail!("a device is only connected in a terminal, where you can compare its number");
    }
    let host = client.devices_host()?;
    if !host.ready && !start(client, &host, name)? {
        return Ok(());
    }
    let chosen = choose(client, paths, chosen)?;
    let offer = client.devices_connect(&chosen, None)?;
    let link = offer.link.as_deref().unwrap_or_default();
    println!("\nIn Knode on the other device, choose to connect it and scan this:\n");
    println!("{}", draw(link)?);
    println!("Or paste this code there:\n\n{link}\n");
    println!("It works once, for ten minutes. Do not show it to anyone else.");
    let asking = wait(client, &offer, |now| now.state != ConnectingState::Waiting)?;
    if asking.state != ConnectingState::Asking {
        return over(&asking);
    }
    let number = asking.number.unwrap_or_default();
    println!(
        "\n{:?} asks to come in, and has to show this number:\n\n    {} {}\n",
        plain_text(asking.name.as_deref().unwrap_or("A device")),
        &number[..3.min(number.len())],
        &number[3.min(number.len())..]
    );
    if !confirm("Does it show the same one? It will read and change all that you have there.")? {
        client.devices_refuse(&offer.id)?;
        println!("It did not come in.");
        return Ok(());
    }
    client.devices_approve(&offer.id, Some(&number))?;
    let done = wait(client, &offer, |now| {
        now.connected || now.state != ConnectingState::Approved
    })?;
    over(&done)
}

/// Runs Knode Cloud here, after the person says yes.
fn start(client: &Client, host: &DevicesHost, name: Option<&str>) -> Result<bool> {
    if host.readiness != HostReadiness::Ready {
        bail!(
            "{}",
            host.advice
                .as_deref()
                .unwrap_or("this computer cannot be where your devices meet")
        );
    }
    println!(
        "Your devices need a place to meet. Knode can run it on this computer (Knode Cloud), at \
         {}. Only the devices of your Tailscale network reach it, and it runs with Knode Service.",
        host.url.as_deref().unwrap_or("an address of its own")
    );
    if !confirm("Set it up?")? {
        return Ok(false);
    }
    println!("It may take a minute the first time.");
    let started = match client.devices_host_start(name) {
        Err(Error::Rpc(e)) if e.kind() == Some("devices_phrase_needed") => {
            match enter_again(client, name)? {
                Some(started) => started,
                None => return Ok(false),
            }
        }
        started => started?,
    };
    if let Some(phrase) = started.phrase {
        sync::show_new_phrase(&phrase);
    }
    Ok(true)
}

/// The server here has the account of the person, and this computer forgot its phrase: with the 24
/// words it goes on, and without them it starts again if the person says so.
fn enter_again(client: &Client, name: Option<&str>) -> Result<Option<DevicesHostStarted>> {
    println!(
        "Your devices met on this computer before, and it forgot your recovery phrase when sync was \
         stopped. Type its 24 words to go on with the same devices and spaces. If you lost them, \
         just press Return."
    );
    let phrase = sign_in::ask_hidden_optional("Recovery phrase (24 words)")?;
    if !phrase.is_empty() {
        return Ok(Some(client.devices_host_start_with(&phrase)?));
    }
    if !client.devices_host()?.ours {
        bail!(
            "something else runs the Knode Cloud of this computer, so Knode does not empty it: \
             without the phrase, start it there with an empty folder"
        );
    }
    println!(
        "Without the phrase you can start again. This deletes the locked copy that Knode Cloud \
         keeps on this computer. No notes on this computer are lost. You will have to stop sync \
         on your other devices and connect them again, and share again what you share with people."
    );
    if !confirm("Start again?")? {
        return Ok(None);
    }
    client.devices_host_clear()?;
    Ok(Some(client.devices_host_start(name)?))
}

/// The spaces that go to the new device.
fn choose(client: &Client, paths: &Paths, chosen: &[String]) -> Result<Vec<PathBuf>> {
    if !chosen.is_empty() {
        let chosen = chosen.iter().map(|space| spaces::find(paths, space));
        return chosen.collect();
    }
    let carrier = client.devices_host()?.carrier;
    let synced = client.sync_status()?.spaces;
    let synced: Vec<PathBuf> = synced
        .into_iter()
        .filter(|space| Some(&space.carrier) == carrier.as_ref())
        .map(|space| space.space)
        .collect();
    if !synced.is_empty() {
        return Ok(synced);
    }
    match Config::load(paths)?.default_space {
        Some(space) => Ok(vec![space]),
        None => bail!("say which space goes to it, such as `knode devices connect Work`"),
    }
}

fn join(client: &Client, code: &str, name: Option<&str>, to: Option<PathBuf>) -> Result<()> {
    let asked = client.devices_join(code, name, to.as_deref())?;
    let number = asked.number.clone().unwrap_or_default();
    println!("Say yes on the other device if it shows this number: {number}");
    let is_over = |now: &Connecting| {
        now.connected
            || !matches!(
                now.state,
                ConnectingState::Asking | ConnectingState::Approved
            )
    };
    let mut done = wait(client, &asked, is_over)?;
    if done.state == ConnectingState::Confirming {
        let question = format!(
            "These are the notes of {:?}, account {}. Is it you? This computer will send there \
             what you add to sync.",
            plain_text(done.person.as_deref().unwrap_or("someone")),
            done.person_code.as_deref().unwrap_or("unknown")
        );
        if !confirm(&question)? {
            client.devices_refuse(&asked.id)?;
            println!("Nothing changed on this computer.");
            return Ok(());
        }
        client.devices_accept(&asked.id)?;
        done = wait(client, &asked, is_over)?;
    }
    for space in &done.spaces {
        match (&space.space, &space.error) {
            (Some(path), _) => println!("{} is coming.", path.display()),
            (None, error) => println!(
                "{} did not come: {}. `knode sync get` tries again.",
                space.id,
                error.as_deref().unwrap_or("it was stopped")
            ),
        }
    }
    over(&done)
}

fn wait(
    client: &Client,
    of: &Connecting,
    done: impl Fn(&Connecting) -> bool,
) -> Result<Connecting> {
    loop {
        let now = client.devices_connecting(&of.id)?;
        if done(&now) {
            return Ok(now);
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// Says how it ended.
fn over(done: &Connecting) -> Result<()> {
    match done.state {
        ConnectingState::Approved => {
            println!("Connected. `knode devices` lists your devices.");
            Ok(())
        }
        ConnectingState::Refused => bail!("the other device was not let in"),
        ConnectingState::Expired => bail!("ten minutes went by: start again"),
        _ => bail!(
            "{}",
            done.error
                .as_deref()
                .unwrap_or("the device was not connected")
        ),
    }
}

/// A QR with two rows in each line. Its colors are its own: many cameras read none that is light
/// on dark.
fn draw(text: &str) -> Result<String> {
    const EDGE: usize = 3;
    let code = qrcode::QrCode::with_error_correction_level(text, qrcode::EcLevel::L)
        .context("the code does not fit in a QR")?;
    let (width, colors) = (code.width(), code.to_colors());
    let is_light = |x: usize, y: usize| {
        let inside = (EDGE..EDGE + width).contains(&x) && (EDGE..EDGE + width).contains(&y);
        !inside || colors[(y - EDGE) * width + x - EDGE] == qrcode::Color::Light
    };
    let side = width + EDGE * 2;
    let mut out = String::new();
    for y in (0..side).step_by(2) {
        out.push_str("\x1b[97;40m");
        for x in 0..side {
            out.push(match (is_light(x, y), is_light(x, y + 1)) {
                (true, true) => '█',
                (true, false) => '▀',
                (false, true) => '▄',
                (false, false) => ' ',
            });
        }
        out.push_str("\x1b[0m\n");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_qr_is_a_square_with_a_light_edge() {
        let drawn = draw("knode://pair#v1.a.b.c").unwrap();
        let lines: Vec<String> = drawn
            .lines()
            .map(|l| l.replace("\x1b[97;40m", "").replace("\x1b[0m", ""))
            .collect();
        let width = lines[0].chars().count();
        assert_eq!(lines.len(), width.div_ceil(2));
        assert!(lines.iter().all(|l| l.chars().count() == width));
        assert!(lines[0].chars().all(|c| c == '█'));
        // The corner that every QR has: seven dark ones under the last light row.
        let corner: String = lines[1].chars().skip(3).take(7).collect();
        assert_eq!(corner, "▀".repeat(7));
    }
}
