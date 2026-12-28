//! Connecting this device with the QR that another device of the person shows. Letting others in
//! is for a computer.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use knode_sync::keys::Person;
use knode_sync::pairing::{Approved, Join, PairingError, PairingLink};

use crate::KnodeError;
use crate::sync::wrong;

/// How long one request waits for the person.
const WAIT: Duration = Duration::from_secs(20);
/// How long a server that does not answer is left alone.
const PAUSE: Duration = Duration::from_secs(2);

/// What a scanned QR says, without what makes it work.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DeviceCode {
    /// The address of the server both devices meet at.
    pub server: String,
    /// Its name, to show.
    pub host: String,
    /// The account of the device that shows the QR.
    pub account: String,
}

/// What this device gets once the person approves it on the other one.
#[derive(Clone, uniffi::Record)]
pub struct ConnectedPerson {
    /// The recovery phrase, for the Keychain and [`KnodeSync::through_server`]. The person needs
    /// not see it.
    ///
    /// [`KnodeSync::through_server`]: crate::sync::KnodeSync::through_server
    pub phrase: String,
    /// The name others see the person with. Anyone can show a QR of their own, so ask whether it is
    /// them before the phrase is kept or used, with [`DeviceCode::account`] next to it.
    pub name: String,
    /// The address of the server. The account is there already: do not register.
    pub server: String,
    /// The ids of the spaces the person chose to bring. One that is on this device already, by its
    /// id, is added to sync where it is: a new package would leave what was written there alone.
    pub spaces: Vec<String>,
}

fn pairing_error(e: PairingError) -> KnodeError {
    match e {
        PairingError::Server(e) if matches!(e, knode_sync::TransportError::Unreachable(_)) => {
            crate::sync::sync_error(e.into())
        }
        e => wrong(&format!("devices_{}", e.code()), &e.to_string()),
    }
}

/// Reads the text of a QR, or a pasted code, before asking anything. Fails with the code
/// `devices_not_a_link`, or `devices_newer` when this app needs an update.
#[uniffi::export]
pub fn read_device_code(code: String) -> Result<DeviceCode, KnodeError> {
    let link = PairingLink::parse(&code).map_err(pairing_error)?;
    Ok(DeviceCode {
        server: link.address().to_owned(),
        host: link.host().to_owned(),
        account: link.account().to_owned(),
    })
}

#[derive(Default)]
enum State {
    #[default]
    Waiting,
    Approved(Box<Approved>),
    Failed(PairingError),
    Cancelled,
    /// The answer was given.
    Over,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_waiting(&self) -> bool {
        matches!(*self.lock(), State::Waiting)
    }

    fn end(&self, how: State) {
        let mut state = self.lock();
        if matches!(*state, State::Waiting) {
            *state = how;
        }
        self.changed.notify_all();
    }
}

/// This device asking to come in. The app shows [`number`](Self::number) and calls
/// [`wait`](Self::wait).
#[derive(uniffi::Object)]
pub struct DeviceConnection {
    number: String,
    host: String,
    expires_at: i64,
    shared: Arc<Shared>,
}

#[uniffi::export]
impl DeviceConnection {
    /// Asks to come in with the text of a QR or a pasted code, as a device called `device_name`.
    /// `current_phrase` is the recovery phrase this device syncs with already, if any: the QR of
    /// another person fails with `devices_other_account` before anything is asked. It waits for
    /// the server, so call it outside the main thread.
    #[uniffi::constructor]
    pub fn ask(
        code: String,
        device_name: String,
        current_phrase: Option<String>,
    ) -> Result<Arc<Self>, KnodeError> {
        let link = PairingLink::parse(&code).map_err(pairing_error)?;
        let current = match &current_phrase {
            Some(phrase) => {
                let person = Person::from_phrase(phrase);
                Some(
                    person
                        .map_err(|e| crate::sync::sync_error(e.into()))?
                        .account_id(),
                )
            }
            None => None,
        };
        let join = Join::ask(link, &device_name, current.as_deref()).map_err(pairing_error)?;
        let shared = Arc::new(Shared::default());
        let made = DeviceConnection {
            number: join.number(),
            host: join.host().to_owned(),
            expires_at: join.expires_at(),
            shared: shared.clone(),
        };
        std::thread::Builder::new()
            .name("knode-connect".into())
            .spawn(move || wait_for(&join, &shared))
            .map_err(|e| wrong("devices_failed", &e.to_string()))?;
        Ok(Arc::new(made))
    }

    /// Six digits. The person checks that the other device shows the same ones before they say yes
    /// there.
    pub fn number(&self) -> String {
        self.number.clone()
    }

    /// The name of the server both devices meet at.
    pub fn host(&self) -> String {
        self.host.clone()
    }

    /// When it is over, in seconds since 1970.
    pub fn expires_at(&self) -> i64 {
        self.expires_at
    }

    /// Waits until the person approves, says no, or ten minutes go by. Call it outside the main
    /// thread. It goes on through moments without network. The answer is given once. Fails with
    /// `devices_refused`, `devices_expired`, `devices_bad_answer` or `devices_cancelled`.
    pub fn wait(&self) -> Result<ConnectedPerson, KnodeError> {
        let mut state = self.shared.lock();
        while matches!(*state, State::Waiting) {
            state = self
                .shared
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        match std::mem::replace(&mut *state, State::Over) {
            State::Approved(approved) => Ok(ConnectedPerson {
                phrase: approved.person.phrase().to_string(),
                name: approved.name,
                server: approved.address,
                spaces: approved.spaces,
            }),
            State::Failed(e) => Err(pairing_error(e)),
            _ => Err(wrong("devices_cancelled", "it was stopped on this device")),
        }
    }

    /// Stops waiting, at once: [`wait`](Self::wait) fails with `devices_cancelled`, and an answer
    /// that comes later is thrown away.
    pub fn cancel(&self) {
        self.shared.end(State::Cancelled);
    }
}

impl Drop for DeviceConnection {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn wait_for(join: &Join, shared: &Shared) {
    let now = || {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        now.map_or(0, |time| time.as_secs() as i64)
    };
    while shared.is_waiting() {
        match join.wait(WAIT) {
            Ok(None) => {}
            Ok(Some(approved)) => shared.end(State::Approved(Box::new(approved))),
            Err(e) if matches!(e.code(), "unreachable" | "wait") => {
                if now() >= join.expires_at() {
                    shared.end(State::Failed(PairingError::Expired));
                }
                std::thread::sleep(PAUSE);
            }
            Err(e) => shared.end(State::Failed(e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code_of(e: KnodeError) -> String {
        match e {
            KnodeError::Sync { code, .. } => code,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_code_is_read_before_anything_is_asked() {
        let phrase = Person::generate().phrase().to_string();
        let account = Person::from_phrase(&phrase).unwrap().account_id();
        // "http://127.0.0.1:1", where nothing answers, and 32 times the same byte.
        let address = "aHR0cDovLzEyNy4wLjAuMTox";
        let secret = format!("{}d3c", "d3d3".repeat(10));
        let code = format!("knode://pair#v1.{address}.{account}.{secret}");
        let read = read_device_code(code.clone()).unwrap();
        assert_eq!(read.server, "http://127.0.0.1:1");
        assert_eq!((read.host.as_str(), read.account), ("127.0.0.1:1", account));
        let error = |code: &str| code_of(read_device_code(code.into()).unwrap_err());
        assert_eq!(error("hello"), "devices_not_a_link");
        assert_eq!(error("v2.a.b.c"), "devices_newer");

        let other = Person::generate().phrase().to_string();
        let asked = DeviceConnection::ask(code.clone(), "iPhone".into(), Some(other));
        assert_eq!(code_of(asked.err().unwrap()), "devices_other_account");
        let asked = DeviceConnection::ask(code, "iPhone".into(), Some(phrase));
        assert!(matches!(asked.err(), Some(KnodeError::SyncOffline { .. })));
    }

    /// With the real server: `KNODE_CLOUD_BIN=.../knode-cloud`. Skipped without it.
    #[test]
    fn a_phone_waits_gets_the_person_or_stops() {
        let Some(program) = std::env::var_os("KNODE_CLOUD_BIN") else {
            eprintln!("SKIPPED: set KNODE_CLOUD_BIN to the knode-cloud program to run this");
            return;
        };
        struct Server(std::process::Child);
        impl Drop for Server {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let mut server = std::process::Command::new(program);
        server.env_clear().arg("--data").arg(dir.path());
        server.args(["serve", "--listen", "127.0.0.1:0"]);
        let server = server.stdout(std::process::Stdio::null());
        let _server = Server(server.spawn().unwrap());
        let running = dir.path().join("running.json");
        for _ in 0..400 {
            if running.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let said: serde_json::Value =
            serde_json::from_slice(&std::fs::read(running).unwrap()).unwrap();
        let url = format!("http://{}", said["listen"].as_str().unwrap());

        let person = Person::generate();
        let (phrase, account) = (person.phrase().to_string(), person.account_id());
        let device = crate::sync::new_sync_device();
        let mac = knode_sync::HttpTransport::new(&url, person, &device, "Mac").unwrap();
        mac.register("Ada", None).unwrap();
        let mac = Arc::new(mac);
        let offer = || knode_sync::pairing::Offer::open(mac.clone()).unwrap();

        let first = offer();
        let phone = DeviceConnection::ask(first.link().to_string(), "iPhone".into(), None).unwrap();
        let asking = first.wait(WAIT).unwrap().unwrap();
        assert_eq!(asking.number, phone.number());
        first
            .approve(&asking, "Ada", std::slice::from_ref(&device))
            .unwrap();
        let got = phone.wait().unwrap();
        assert_eq!((got.phrase, got.name.as_str()), (phrase, "Ada"));
        assert_eq!((got.server, got.spaces), (url, vec![device]));
        assert_eq!(code_of(phone.wait().err().unwrap()), "devices_cancelled");
        assert_eq!(
            read_device_code(first.link().to_string()).unwrap().account,
            account
        );

        let second = offer();
        let phone =
            DeviceConnection::ask(second.link().to_string(), "iPhone".into(), None).unwrap();
        let waiting = std::thread::spawn({
            let phone = phone.clone();
            move || phone.wait()
        });
        std::thread::sleep(Duration::from_millis(200));
        phone.cancel();
        let stopped = waiting.join().unwrap();
        assert_eq!(code_of(stopped.err().unwrap()), "devices_cancelled");
    }
}
