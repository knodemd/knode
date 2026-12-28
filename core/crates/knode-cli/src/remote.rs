//! `knode remote`: remote access for agents that do not run on this computer, such as
//! claude.ai, Claude on a phone and ChatGPT.

use std::collections::HashMap;
use std::io::{IsTerminal, Write};
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use knode_config::Paths;
use knode_remote::api::{self, Connected, Status};
use knode_remote::door::Pending;
use knode_remote::tailscale::Plan;
use knode_service::{AgentInfo, Client, REMOTE_AGENT_KIND};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::agents::{describe, named_path, space_name};

#[derive(Debug, Subcommand)]
pub enum Action {
    /// Make this Knode reachable from the internet for the agents you approve. Explains what
    /// becomes reachable and asks before it changes anything.
    Setup {
        /// The https address of a proxy or tunnel of your own, instead of Tailscale Funnel.
        #[arg(long, value_name = "ADDRESS")]
        url: Option<String>,
        /// The port on this computer (127.0.0.1 only).
        #[arg(long)]
        port: Option<u16>,
        /// Do it without asking.
        #[arg(long, short = 'y')]
        yes: bool,
    },
    /// Show whether remote access is on, and the address to give an agent.
    Status,
    /// Turn it on again, as it was set up.
    On,
    /// Turn it off: nothing listens, and the public port Knode set up is taken away, which is
    /// checked. The agents stay approved for when it is on again.
    Off,
    /// List the requests waiting for you and the agents connected from elsewhere.
    List,
    /// Let in the agent whose browser page shows this code, and choose the spaces it may use.
    Approve {
        /// The code the browser shows, such as K7F-3QX.
        code: String,
        /// A space it may read: a .knode path, or a name. Can be repeated.
        #[arg(long, value_name = "SPACE")]
        read: Vec<String>,
        /// A space it may read and write. Can be repeated.
        #[arg(long, value_name = "SPACE")]
        write: Vec<String>,
        /// Do not ask, with --read or --write.
        #[arg(long, short = 'y')]
        yes: bool,
    },
    /// Refuse a request, or all that wait.
    Deny {
        /// The code the browser shows, or the id in `knode remote list`.
        #[arg(required_unless_present = "all")]
        request: Option<String>,
        /// Refuse every request that waits.
        #[arg(long, conflicts_with = "request")]
        all: bool,
    },
    /// Remove an agent connected from elsewhere. It is out at once.
    Revoke {
        /// Its name in `knode remote list`, such as remote-claude.
        agent: String,
    },
}

pub fn run(paths: &Paths, action: Action) -> Result<()> {
    let client = crate::service::connect().context("Knode Service could not start")?;
    match action {
        Action::Setup { url, port, yes } => setup(&client, url, port, yes),
        Action::Status => status(&client),
        Action::On => {
            let status: Status = ask(&client, api::TURN_ON, json!({}))?;
            print_status(&status);
            Ok(())
        }
        Action::Off => {
            let status: Status = ask(&client, api::TURN_OFF, json!({}))?;
            println!("Remote access is off. `knode remote on` turns it on again.");
            if status.tailscale {
                println!("Tailscale confirms that nothing public leads to Knode.");
            } else if status.address.is_some() {
                println!(
                    "Your own proxy still leads to port {}: stop it too, or another program that \
                     takes that port gets what your agents send.",
                    status.port
                );
            }
            Ok(())
        }
        Action::List => list(&client),
        Action::Approve {
            code,
            read,
            write,
            yes,
        } => approve(paths, &client, &code, &read, &write, yes),
        Action::Deny { request, .. } => {
            let Some(request) = request else {
                let done: api::Denied = ask(&client, api::DENY_ALL, json!({}))?;
                println!("Refused: {}. Nothing was shared.", done.denied);
                return Ok(());
            };
            let found: Result<Pending> = ask(&client, api::FIND, json!({ "code": request }));
            let id = found.map_or(request, |found| found.id);
            ask::<Value>(&client, api::DENY, json!({ "request": id }))?;
            println!("Refused. Nothing was shared.");
            Ok(())
        }
        Action::Revoke { agent } => {
            ask::<Value>(
                &client,
                api::REVOKE,
                json!({ "connection": agent, "by": crate::person() }),
            )?;
            println!("{agent} is out: it cannot see any space now.");
            Ok(())
        }
    }
}

fn ask<T: DeserializeOwned>(client: &Client, method: &str, params: Value) -> Result<T> {
    let value = match client.call(method, params) {
        Err(knode_service::Error::Rpc(e))
            if e.code == knode_service::protocol::codes::METHOD_NOT_FOUND =>
        {
            bail!(
                "the Knode Service that is running has no remote access: it is an older version. \
                 Restart it with `knode service stop` and `knode service start`"
            )
        }
        Err(knode_service::Error::Rpc(e)) => bail!("{}", e.message),
        other => other?,
    };
    Ok(serde_json::from_value(value)?)
}

/// Asks a yes or no question; no terminal, or no answer, is no.
fn confirm(question: &str) -> Result<bool> {
    Ok(matches!(
        answer(&format!("{question} [y/N] "))?.as_str(),
        "y" | "yes"
    ))
}

fn answer(prompt: &str) -> Result<String> {
    if !std::io::stdin().is_terminal() {
        return Ok(String::new());
    }
    print!("{prompt}");
    std::io::stdout().flush()?;
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(line.trim().to_lowercase())
}

const WHAT_IT_MEANS: &str = "\
Anyone on the internet will be able to reach this address, and only it:
  - It answers with a sign-in page and nothing about your notes until you approve an agent here.
  - You approve each agent by typing a code in Knode, and choose its spaces and whether it writes.
  - The connection is encrypted up to this computer. Knode has no server in the middle.
  - What an approved agent reads goes to its provider, such as Anthropic or OpenAI.
  - It works while this computer is on, awake and connected.
";

fn setup(client: &Client, url: Option<String>, port: Option<u16>, yes: bool) -> Result<()> {
    let mut on = json!({ "port": port });
    if let Some(url) = url {
        println!("Remote access through your own proxy, at {url}.\n\n{WHAT_IT_MEANS}");
        on["public_url"] = json!(url);
    } else {
        let plan: Plan = ask(client, api::PLAN, json!({ "port": port }))?;
        let (Some(url), Some(command)) = (&plan.public_url, &plan.command) else {
            bail!(
                "{}\nOr use another https proxy or tunnel: `knode remote setup --url \
                 https://knode.example.com`.",
                plan.advice.unwrap_or_default()
            );
        };
        println!(
            "Remote access with Tailscale Funnel, at {url}.\n\n{WHAT_IT_MEANS}\n\
             Knode will run this, and nothing else in Tailscale changes:\n  {command}\n\
             `knode remote off` undoes it."
        );
        on["tailscale"] = json!(url);
    }
    if !yes && !confirm("\nTurn on remote access?")? {
        bail!("nothing was changed; run it again and answer y, or add --yes");
    }
    let status: Status = ask(client, api::TURN_ON, on)?;
    println!();
    print_status(&status);
    if !status.tailscale {
        println!(
            "Point your proxy to http://127.0.0.1:{} and make it keep the Host header \
             and set X-Forwarded-For to the caller. Without the second, all callers share one \
             limit.",
            status.port
        );
    }
    println!(
        "\nIn claude.ai: Settings, Connectors, Add custom connector, and paste the address.\n\
         In ChatGPT: turn on Developer mode in Settings, then create an app with the address.\n\
         A page with a code opens; type it here with `knode remote approve <code>`."
    );
    Ok(())
}

fn print_status(status: &Status) {
    match &status.address {
        Some(address) if status.enabled && status.listening && status.problem.is_none() => {
            println!("Remote access is on.\nAddress for your agents: {address}");
        }
        Some(_) if status.enabled => println!("Remote access is on, but it is not working."),
        Some(address) => {
            println!("Remote access is off. `knode remote on` turns it on at {address}.");
        }
        None => println!("Remote access is off. `knode remote setup` sets it up."),
    }
    if let Some(problem) = &status.problem {
        println!("{problem}");
    }
    if status.waiting > 0 {
        println!(
            "Waiting for you: {}. See `knode remote list`.",
            status.waiting
        );
    }
}

fn status(client: &Client) -> Result<()> {
    print_status(&ask(client, api::STATUS, json!({}))?);
    Ok(())
}

/// Who asks, as far as Knode can tell. The name is always what the program says of itself.
fn who(name: &str, site: Option<&str>, returns_to: &str) -> String {
    match site {
        Some(site) => {
            format!("calls itself {name:?} (an app of {site}, goes back to {returns_to})")
        }
        None => format!("calls itself {name:?} (nothing backs that; goes back to {returns_to})"),
    }
}

/// Whether it is on, and how many agents from elsewhere can use it.
pub fn state(client: &Client) -> Result<(Status, usize)> {
    let status = ask(client, api::STATUS, json!({}))?;
    let connected: Vec<Connected> = ask(client, api::CONNECTIONS, json!({}))?;
    Ok((status, connected.len()))
}

/// What each remote agent calls itself, by the name of its agent.
pub fn claims(client: &Client, agents: &[AgentInfo]) -> HashMap<String, String> {
    if !agents.iter().any(|a| a.kind == REMOTE_AGENT_KIND) {
        return HashMap::new();
    }
    let connected: Vec<Connected> = ask(client, api::CONNECTIONS, json!({})).unwrap_or_default();
    connected
        .into_iter()
        .map(|c| {
            let claim = who(&c.name, c.site.as_deref(), &c.returns_to);
            (c.agent, claim)
        })
        .collect()
}

fn day(ms: i64) -> String {
    crate::local_time(knode_format::Timestamp(ms))
}

fn list(client: &Client) -> Result<()> {
    let waiting: Vec<Pending> = ask(client, api::REQUESTS, json!({}))?;
    let connected: Vec<Connected> = ask(client, api::CONNECTIONS, json!({}))?;
    if !waiting.is_empty() {
        println!("Waiting for you:");
        for request in &waiting {
            println!(
                "  {}  since {}, id {}",
                who(&request.name, request.site.as_deref(), &request.returns_to),
                day(request.created_at),
                request.id
            );
        }
        println!(
            "Approve one only if you started it: `knode remote approve <code>`, with the code \
             your browser shows.\n"
        );
    }
    if connected.is_empty() {
        println!("No agent is connected from elsewhere.");
        return Ok(());
    }
    println!("Connected from elsewhere:");
    for c in &connected {
        let used = match c.last_used_at {
            Some(at) => format!("last used {}", day(at)),
            None if !c.finished => "has not finished signing in".into(),
            None => "never used".into(),
        };
        println!(
            "  {}  {}, {used}",
            c.agent,
            who(&c.name, c.site.as_deref(), &c.returns_to)
        );
        for grant in &c.spaces {
            if let Some(level) = grant.level {
                println!("    {} {}", describe(level), space_name(&grant.space));
            }
        }
    }
    println!("`knode remote revoke <name>` removes one.");
    Ok(())
}

fn approve(
    paths: &Paths,
    client: &Client,
    code: &str,
    read: &[String],
    write: &[String],
    yes: bool,
) -> Result<()> {
    let request: Pending = ask(client, api::FIND, json!({ "code": code }))?;
    println!(
        "An agent from elsewhere asks to use your Knode. It {}.",
        who(&request.name, request.site.as_deref(), &request.returns_to)
    );
    if request.returns_to_this_computer {
        println!(
            "It goes back to a program on the computer where the browser is. Go on only if you \
             have just started that program."
        );
    }
    let mut spaces: Vec<(PathBuf, &str)> = Vec::new();
    for (names, level) in [(read, "read"), (write, "write")] {
        for name in names {
            spaces.push((named_path(paths, name)?, level));
        }
    }
    if spaces.is_empty() {
        println!("Choose what it may do in each space: r to read, w to read and write.");
        for space in crate::spaces::known_spaces(paths)? {
            let level = match answer(&format!("  {} [r/w/N] ", space_name(&space)))?.as_str() {
                "r" | "read" => "read",
                "w" | "write" => "write",
                _ => continue,
            };
            spaces.push((space, level));
        }
        if spaces.is_empty() {
            bail!("no space was chosen, so nothing was shared. Use --read or --write");
        }
    } else if !yes {
        for (space, level) in &spaces {
            println!("  {}: {level}", space_name(space));
        }
        if !confirm("Did you start this, and may it use these spaces?")? {
            bail!("nothing was shared; run it again and answer y, or add --yes");
        }
    }
    let spaces: Vec<Value> = spaces
        .iter()
        .map(|(space, level)| json!({ "space": space, "level": level }))
        .collect();
    let made: Connected = ask(
        client,
        api::APPROVE,
        json!({ "code": code, "spaces": spaces, "by": crate::person() }),
    )?;
    println!(
        "Approved. Its changes are signed {}. Go back to the browser to finish.\n\
         `knode remote revoke {}` removes it at any time.",
        made.agent, made.agent
    );
    Ok(())
}
