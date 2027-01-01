//! Signing a connector in to the account it reads, step by step through Knode Service: the
//! phone number, the code the service sent, and the password if the account has one. The
//! session stays in the service, which keeps it only in the system keychain.

use std::io::{BufRead, IsTerminal, Write};
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use knode_service::Client;
use knode_service::sources::{SignInState, SignInStep};

/// Signs `source` in unless it already is.
pub fn if_needed(client: &Client, source: &str) -> Result<()> {
    if let SignInState::SignedIn { account } = client.sources_account(source)? {
        println!("{source} is signed in as {account}.");
        return Ok(());
    }
    run(client, source)
}

/// Signs `source` in, asking for each step.
pub fn run(client: &Client, source: &str) -> Result<()> {
    let mut state = client.sources_account(source)?;
    if matches!(state, SignInState::SignedIn { .. }) {
        state = SignInState::SignedOut;
    }
    loop {
        let step = match &state {
            SignInState::SignedIn { account } => {
                println!("Signed {source} in as {account}. The session is kept in the keychain.");
                return Ok(());
            }
            SignInState::SignedOut => SignInStep::Start {
                account: match source {
                    // The workspace is picked on Slack's page.
                    "slack" | "granola" => String::new(),
                    "gmail" => {
                        ask_optional("Your Gmail address (Return to choose it on Google's page)")?
                    }
                    "imap" => ask(
                        "Your mail address, then the IMAP server unless it is Gmail, iCloud, \
                         Outlook, Yahoo or Fastmail (you@example.com imap.example.com)",
                    )?,
                    _ => ask("Phone number of the account, in international format (+34...)")?,
                },
            },
            SignInState::OpenBrowser { url } => {
                println!("Sign in on this page, in a browser of this computer:\n\n  {url}\n");
                let mut by_hand = false;
                if comes_back_by_address(url) {
                    let far = std::env::var_os("SSH_CONNECTION").is_some();
                    match crate::links::register() {
                        Err(e) if e.is::<crate::links::OldApp>() => return Err(e),
                        Err(e) => {
                            eprintln!(
                                "The browser cannot come back to Knode by itself here: {e:#}."
                            );
                            by_hand = true;
                        }
                        Ok(()) => by_hand = far,
                    }
                }
                open_in_browser(url);
                if by_hand {
                    hand_over_by_hand()?;
                } else {
                    println!("Waiting for the browser. Ctrl-C stops.");
                }
                state = wait_for_browser(client, source)?;
                continue;
            }
            SignInState::CodeSent { via } => SignInStep::Code {
                code: ask(&match via {
                    Some(via) => format!("The code sent to {via}"),
                    None => "The code Telegram sent".to_string(),
                })?,
            },
            SignInState::PasswordNeeded { hint } => SignInStep::Password {
                password: ask_hidden(&match hint {
                    Some(hint) if source == "imap" => format!("App password ({hint})"),
                    _ if source == "granola" => {
                        "API key, made in Granola under Connect > Personal API keys \
                                             (Business or Enterprise plan)"
                            .to_string()
                    }
                    Some(hint) if !hint.is_empty() => format!("Password (hint: {hint})"),
                    _ => "Password".to_string(),
                })?,
            },
        };
        state = client.sources_sign_in(source, step)?;
    }
}

/// Whether the page comes back with a `knode:` address, which something here has to open.
fn comes_back_by_address(url: &str) -> bool {
    url.contains("redirect_uri=knode%3A")
}

/// Takes the address the browser ended at from the person, for a browser on another computer or a
/// system that opens no `knode:` address, and passes it on while the sign-in waits for it.
fn hand_over_by_hand() -> Result<()> {
    println!(
        "Once you allow Knode, the browser tries to open an address that starts with\n\
         knode://slack/callback. Copy it from the browser: some show it in a page that says it cannot\n\
         be opened, and all of them in the network tab of their developer tools."
    );
    let address = ask("That address")?;
    if knode_ingest::slack::oauth::local_callback(&address).is_none() {
        bail!("this is not the address of Slack's page: copy all of it, also what follows the ?");
    }
    std::thread::spawn(move || knode_ingest::slack::oauth::hand_over(&address));
    Ok(())
}

/// How long the person has to sign in on the page.
const PATIENCE: Duration = Duration::from_secs(10 * 60);

/// Goes on once the person signed in on the page. The service waits a while in each call, and then
/// says to finish there first: that one is asked again, and any other error ends it.
fn wait_for_browser(client: &Client, source: &str) -> Result<SignInState> {
    let until = Instant::now() + PATIENCE;
    loop {
        match client.sources_sign_in(source, SignInStep::Browser) {
            Err(e) if Instant::now() < until && e.to_string().contains("then go on") => {
                std::thread::sleep(Duration::from_millis(200));
            }
            done => return Ok(done?),
        }
    }
}

/// Asks for a line that may be empty.
fn ask_optional(prompt: &str) -> Result<String> {
    eprint!("{prompt}: ");
    std::io::stderr().flush()?;
    let mut line = String::new();
    if std::io::stdin().lock().read_line(&mut line)? == 0 {
        bail!("signing in stopped: nothing was given");
    }
    Ok(line.trim().to_string())
}

/// Opens `url` in the browser of this machine, when the command runs in a terminal.
fn open_in_browser(url: &str) {
    if !std::io::stdout().is_terminal() {
        return;
    }
    let program = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let _ = std::process::Command::new(program)
        .arg(url)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

fn ask(prompt: &str) -> Result<String> {
    eprint!("{prompt}: ");
    std::io::stderr().flush()?;
    let mut line = String::new();
    if std::io::stdin().lock().read_line(&mut line)? == 0 {
        bail!("signing in stopped: nothing was given");
    }
    let line = line.trim().to_string();
    if line.is_empty() {
        bail!("signing in stopped: nothing was given");
    }
    Ok(line)
}

/// Asks without showing what is typed, on a terminal.
pub fn ask_hidden(prompt: &str) -> Result<String> {
    hidden(|| ask(prompt))
}

/// [`ask_hidden`] for what may be left empty.
pub fn ask_hidden_optional(prompt: &str) -> Result<String> {
    hidden(|| ask_optional(prompt))
}

fn hidden(ask: impl FnOnce() -> Result<String>) -> Result<String> {
    let terminal = std::io::stdin().is_terminal();
    let echo = |on: bool| {
        if terminal {
            let _ = std::process::Command::new("stty")
                .arg(if on { "echo" } else { "-echo" })
                .stdin(std::process::Stdio::inherit())
                .status();
        }
    };
    echo(false);
    let answer = ask();
    echo(true);
    if terminal {
        eprintln!();
    }
    answer
}
