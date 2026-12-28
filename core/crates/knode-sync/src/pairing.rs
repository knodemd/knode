//! Connecting another device of the same person with a QR.
//!
//! The device that is in shows a [`PairingLink`]: the address of the server, the account and a
//! secret made for this one time, which never goes to the server. The new device asks to come in
//! through the server, both show the same six digits, the person compares them and approves, and
//! the person's secret goes sealed to the key the new device made. `PROTOCOL.md` of Knode Cloud
//! has the exact bytes.
//!
//! What the server could do is refuse or lose things. It has no secret, so it cannot read what
//! goes through it, change it, or ask to come in itself.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD as BASE64;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use crypto_box::aead::OsRng;
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::http::{HttpTransport, PairingPhase, server_address};
use crate::keys::{Person, is_box_key, plain_text, put, random};
use crate::transport::TransportError;
use knode_format::NodeId;

const ID_LABEL: &[u8] = b"knode-pair-id-v1";
const NAME_LABEL: &[u8] = b"knode-pair-name-v1";
const PROOF_LABEL: &[u8] = b"knode-pair-proof-v1";
const NUMBER_LABEL: &[u8] = b"knode-pair-number-v1";
const ANSWER_LABEL: &[u8] = b"knode-pair-answer-v1";

/// What a link starts with, before the part that says it all.
const START: &str = "knode://pair#";
const VERSION: &str = "v1";
const NONCE: usize = 24;
/// The longest name of a device or a person, in letters.
const NAME: usize = 60;
/// How many times a request whose reply was lost is sent, and how long it waits in between.
const TRIES: u32 = 3;
const PAUSE: Duration = Duration::from_secs(1);
/// The most spaces one answer names: the server takes no larger one.
pub const MAX_SPACES: usize = 300;

/// Why a device was not connected.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PairingError {
    /// It is not the text of a QR of Knode, or a part is missing.
    #[error("this is not a code to connect a device: scan the QR again, or copy the whole code")]
    NotALink,
    /// It was made by a later version of Knode.
    #[error("this code is of a newer version of Knode: update Knode on this device and try again")]
    Newer,
    /// The new device syncs already, as someone else.
    #[error(
        "this device already syncs with another account: stop sync here first, with its recovery \
         phrase written down, and try again"
    )]
    OtherAccount,
    /// Nobody finished in time.
    #[error("the code is over: make a new one on the other device")]
    Expired,
    /// The other device said no, or closed it.
    #[error("the other device did not let this one in: make a new code there and try again")]
    Refused,
    /// Two devices used the same code.
    #[error(
        "another device used the same code, so neither came in: make a new code, and let nobody \
         else see it"
    )]
    Contested,
    /// Who asks does not have the secret of the QR.
    #[error("something without the code tried to come in, so it was closed: make a new one")]
    Forged,
    /// The answer of the other device is damaged, or not from it.
    #[error("the answer did not come from the other device: make a new code and try again")]
    BadAnswer,
    /// More spaces than an answer can name.
    #[error("too many spaces at once: choose up to {MAX_SPACES}, and bring the others later")]
    TooManySpaces,
    /// The server is of a version that does not know how to do this.
    #[error("the server is too old to connect devices with a code: update Knode Cloud there")]
    OldServer,
    /// The server could not be asked, or said no.
    #[error(transparent)]
    Server(#[from] TransportError),
}

impl PairingError {
    /// A short code for programs.
    pub fn code(&self) -> &str {
        match self {
            PairingError::NotALink => "not_a_link",
            PairingError::Newer => "newer",
            PairingError::OtherAccount => "other_account",
            PairingError::Expired => "expired",
            PairingError::Refused => "refused",
            PairingError::Contested => "contested",
            PairingError::Forged => "forged",
            PairingError::BadAnswer => "bad_answer",
            PairingError::TooManySpaces => "too_many_spaces",
            PairingError::OldServer => "old_server",
            PairingError::Server(TransportError::Unreachable(_)) => "unreachable",
            PairingError::Server(TransportError::Wait { .. }) => "wait",
            PairingError::Server(TransportError::Refused { code, .. }) => code,
            PairingError::Server(_) => "server",
        }
    }
}

type Result<T> = std::result::Result<T, PairingError>;

/// What the QR says. Whoever has it can ask to come in, once, until it is over: never keep it, log
/// it or show it anywhere else.
pub struct PairingLink {
    address: String,
    host: String,
    account: String,
    secret: Zeroizing<[u8; 32]>,
}

impl fmt::Debug for PairingLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PairingLink")
            .field("host", &self.host)
            .finish_non_exhaustive()
    }
}

impl PairingLink {
    /// Reads the text of a QR, or only what goes after its `#`.
    pub fn parse(text: &str) -> Result<PairingLink> {
        let text = text.trim();
        let said = text.strip_prefix(START).unwrap_or(text);
        let mut parts = said.split('.');
        match parts.next() {
            Some(VERSION) => {}
            Some(other) if is_version(other) => return Err(PairingError::Newer),
            _ => return Err(PairingError::NotALink),
        }
        let (Some(address), Some(account), Some(secret), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(PairingError::NotALink);
        };
        let decode = |part: &str| {
            let bytes = Zeroizing::new(BASE64.decode(part).map_err(|_| PairingError::NotALink)?);
            Ok::<_, PairingError>(bytes)
        };
        let written = String::from_utf8(decode(address)?.to_vec());
        let written = written.map_err(|_| PairingError::NotALink)?;
        let (address, host) = server_address(&written).map_err(|_| PairingError::NotALink)?;
        let is_id = account.len() == 26
            && account
                .bytes()
                .all(|b| b.is_ascii_lowercase() || (b'2'..=b'7').contains(&b));
        // In one form only, as it is made.
        if address != written || !is_id {
            return Err(PairingError::NotALink);
        }
        let bytes = decode(secret)?;
        let mut secret = Zeroizing::new([0; 32]);
        if bytes.len() != secret.len() {
            return Err(PairingError::NotALink);
        }
        secret.copy_from_slice(&bytes);
        Ok(PairingLink {
            address,
            host,
            account: account.to_owned(),
            secret,
        })
    }

    /// The text of the QR.
    pub fn text(&self) -> Zeroizing<String> {
        let secret = Zeroizing::new(BASE64.encode(self.secret.as_ref()));
        let address = BASE64.encode(&self.address);
        let mut text = Zeroizing::new(String::with_capacity(
            START.len() + address.len() + self.account.len() + secret.len() + 8,
        ));
        for part in [START, VERSION, ".", &address, ".", &self.account, "."] {
            text.push_str(part);
        }
        text.push_str(&secret);
        text
    }

    /// The address of the server both devices meet at.
    pub fn address(&self) -> &str {
        &self.address
    }

    /// The name of that server, to show a person.
    pub fn host(&self) -> &str {
        &self.host
    }

    /// The account of the device that shows the QR.
    pub fn account(&self) -> &str {
        &self.account
    }

    /// What the server knows the pairing by. It says nothing about the secret.
    fn id(&self) -> [u8; 32] {
        let mut hash = Sha256::new_with_prefix(ID_LABEL);
        hash.update(self.secret.as_ref());
        hash.finalize().into()
    }

    fn key(&self, label: &[u8]) -> Zeroizing<[u8; 32]> {
        let mut key = Zeroizing::new([0; 32]);
        Hkdf::<Sha256>::new(None, self.secret.as_ref())
            .expand(label, key.as_mut())
            .expect("32 bytes is a valid length");
        key
    }

    /// What every sealed or proved byte is bound to: this pairing, server, account and new device.
    fn bound(&self, label: &[u8], box_key: &[u8; 32]) -> Vec<u8> {
        let mut out = label.to_vec();
        out.extend_from_slice(&self.id());
        put(&mut out, self.host.as_bytes());
        put(&mut out, self.account.as_bytes());
        out.extend_from_slice(box_key);
        out
    }

    fn seal(&self, label: &[u8], box_key: &[u8; 32], plain: &[u8], nonce: [u8; NONCE]) -> Vec<u8> {
        let key = self.key(label);
        let sealed = XChaCha20Poly1305::new(key.as_ref().into())
            .encrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: plain,
                    aad: &self.bound(label, box_key),
                },
            )
            .expect("the text fits in memory");
        [&nonce[..], &sealed].concat()
    }

    fn open(&self, label: &[u8], box_key: &[u8; 32], ct: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
        let (nonce, sealed) = ct.split_at_checked(NONCE)?;
        let key = self.key(label);
        let plain = XChaCha20Poly1305::new(key.as_ref().into()).decrypt(
            XNonce::from_slice(nonce),
            Payload {
                msg: sealed,
                aad: &self.bound(label, box_key),
            },
        );
        plain.ok().map(Zeroizing::new)
    }

    fn proof(&self, box_key: &[u8; 32], name_ct: &[u8]) -> Hmac<Sha256> {
        let key = self.key(PROOF_LABEL);
        let mut mac =
            <Hmac<Sha256> as Mac>::new_from_slice(key.as_ref()).expect("any key length works");
        mac.update(&self.bound(PROOF_LABEL, box_key));
        mac.update(&(name_ct.len() as u32).to_be_bytes());
        mac.update(name_ct);
        mac
    }

    /// The six digits both devices show.
    fn number(&self, box_key: &[u8; 32]) -> String {
        let mut hash = Sha256::new_with_prefix(NUMBER_LABEL);
        hash.update(self.secret.as_ref());
        // The label is there already: what follows it is the same as everywhere.
        hash.update(self.bound(&[], box_key));
        let hash: [u8; 32] = hash.finalize().into();
        let first = u64::from_be_bytes(hash[..8].try_into().expect("8 bytes"));
        format!("{:06}", first % 1_000_000)
    }
}

fn is_version(text: &str) -> bool {
    let digits = text.strip_prefix('v').unwrap_or_default();
    !digits.is_empty() && digits.len() < 5 && digits.bytes().all(|b| b.is_ascii_digit())
}

/// A name in one line, short, and with nothing that hides.
fn short(name: &str) -> String {
    let name: String = plain_text(name).chars().take(NAME).collect();
    name.trim().to_owned()
}

fn unix_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs() as i64)
}

/// The plain text of an answer. Read and written with nothing in between, so that no copy of the
/// secret is left behind.
#[derive(Serialize, Deserialize)]
struct Contents<'a> {
    version: u32,
    secret: &'a str,
    name: String,
    spaces: Vec<String>,
}

fn seal_answer(
    link: &PairingLink,
    box_key: &[u8; 32],
    person: &Person,
    name: &str,
    spaces: &[String],
    nonce: [u8; NONCE],
    seal: impl FnOnce(&crypto_box::PublicKey, &[u8]) -> Option<Vec<u8>>,
) -> Option<Vec<u8>> {
    let secret = Zeroizing::new(BASE64.encode(person.secret()));
    let contents = Contents {
        version: 1,
        secret: &secret,
        name: short(name),
        spaces: spaces.to_vec(),
    };
    // With room for all of it, so that it is never moved and left behind.
    let mut plain = Zeroizing::new(Vec::with_capacity(1024 + spaces.len() * 32));
    serde_json::to_writer(&mut *plain, &contents).ok()?;
    let sealed = seal(&crypto_box::PublicKey::from_bytes(*box_key), &plain)?;
    Some(link.seal(ANSWER_LABEL, box_key, &sealed, nonce))
}

fn open_answer(link: &PairingLink, key: &crypto_box::SecretKey, ct: &[u8]) -> Result<Approved> {
    let box_key = *key.public_key().as_bytes();
    let sealed = link.open(ANSWER_LABEL, &box_key, ct);
    let sealed = sealed.ok_or(PairingError::BadAnswer)?;
    let plain = key.unseal(&sealed).map_err(|_| PairingError::BadAnswer)?;
    let plain = Zeroizing::new(plain);
    let version: Version = serde_json::from_slice(&plain).map_err(|_| PairingError::BadAnswer)?;
    if version.version != 1 {
        return Err(PairingError::Newer);
    }
    let contents: Contents<'_> =
        serde_json::from_slice(&plain).map_err(|_| PairingError::BadAnswer)?;
    let bytes = BASE64.decode(contents.secret);
    let bytes = Zeroizing::new(bytes.map_err(|_| PairingError::BadAnswer)?);
    let mut secret = Zeroizing::new([0; 32]);
    if bytes.len() != secret.len() {
        return Err(PairingError::BadAnswer);
    }
    secret.copy_from_slice(&bytes);
    let person = Person::from_secret(*secret);
    let are_ids = contents.spaces.iter().all(|id| NodeId::parse(id).is_ok());
    if person.account_id() != link.account || !are_ids {
        return Err(PairingError::BadAnswer);
    }
    Ok(Approved {
        person,
        name: short(&contents.name),
        address: link.address.clone(),
        spaces: contents.spaces,
    })
}

#[derive(Deserialize)]
struct Version {
    version: u32,
}

/// A device that asks to come in, with the number to compare.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asking {
    /// What it calls itself. Only to tell which one it is: the number is what counts.
    pub name: String,
    /// Six digits, the same that the new device shows.
    pub number: String,
    box_key: [u8; 32],
}

/// What became of a device that asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// It waits for the person.
    Asking,
    /// It has been let in.
    Approved,
}

/// The side of the device that is in: it shows the QR and lets the other one in.
pub struct Offer {
    server: Arc<HttpTransport>,
    link: PairingLink,
    id: String,
    expires_at: i64,
    /// Whether an answer was sent. Its reply may have been lost, and then the server says whether
    /// it arrived.
    answered: AtomicBool,
}

impl fmt::Debug for Offer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Offer")
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

impl Offer {
    /// Opens a pairing on a server where this person has an account.
    pub fn open(server: Arc<HttpTransport>) -> Result<Offer> {
        let link = PairingLink {
            address: server.url().to_owned(),
            host: server.host().to_owned(),
            account: server.person().account_id(),
            secret: Zeroizing::new(random()),
        };
        let id = BASE64.encode(link.id());
        let lasts = server.open_pairing(&id).map_err(|e| match e {
            TransportError::NotFound => PairingError::OldServer,
            other => other.into(),
        })?;
        Ok(Offer {
            server,
            link,
            id,
            expires_at: unix_seconds() + lasts,
            answered: AtomicBool::new(false),
        })
    }

    /// The text of the QR.
    pub fn link(&self) -> Zeroizing<String> {
        self.link.text()
    }

    /// When it is over, in seconds since 1970 by the clock of this device.
    pub fn expires_at(&self) -> i64 {
        self.expires_at
    }

    fn gone(&self, e: TransportError) -> PairingError {
        match e {
            // It was closed from here, it is over, or the server started again.
            TransportError::NotFound => PairingError::Expired,
            other => other.into(),
        }
    }

    /// Waits for a device to ask, for up to `wait`, which the server cuts at 25 seconds. A proof
    /// that is wrong closes the pairing.
    pub fn wait(&self, wait: Duration) -> Result<Option<Asking>> {
        match self
            .server
            .pairing(&self.id, wait)
            .map_err(|e| self.gone(e))?
        {
            PairingPhase::Waiting => Ok(None),
            PairingPhase::Contested => Err(PairingError::Contested),
            PairingPhase::Answered | PairingPhase::Taken => Err(PairingError::Expired),
            PairingPhase::Asking {
                box_key,
                name_ct,
                proof,
            } => match self.read(box_key, &name_ct, &proof) {
                Some(asking) => Ok(Some(asking)),
                None => {
                    let _ = self.close();
                    Err(PairingError::Forged)
                }
            },
        }
    }

    fn read(&self, box_key: [u8; 32], name_ct: &[u8], proof: &[u8]) -> Option<Asking> {
        // In the same time whatever it holds.
        let right = self.link.proof(&box_key, name_ct).verify_slice(proof);
        if right.is_err() || !is_box_key(&box_key) {
            return None;
        }
        let name = self.link.open(NAME_LABEL, &box_key, name_ct)?;
        let name = short(std::str::from_utf8(&name).ok()?);
        Some(Asking {
            number: self.link.number(&box_key),
            name,
            box_key,
        })
    }

    /// Whether the device that asked is still the one that waits, or was let in by an answer whose
    /// reply was lost. The server only keeps one, so another that came later ended the pairing.
    pub fn still_asking(&self, asking: &Asking) -> Result<Standing> {
        if self.is_answered()? {
            return Ok(Standing::Approved);
        }
        match self.wait(Duration::ZERO)? {
            Some(now) if now == *asking => Ok(Standing::Asking),
            _ => Err(PairingError::Contested),
        }
    }

    /// Whether an answer was sent from here, also when nobody knows if it arrived.
    pub fn was_answered(&self) -> bool {
        self.answered.load(Ordering::Acquire)
    }

    /// Whether an answer that was sent from here is on the server, or with the new device.
    fn is_answered(&self) -> Result<bool> {
        if !self.was_answered() {
            return Ok(false);
        }
        let phase = self.server.pairing(&self.id, Duration::ZERO);
        Ok(matches!(
            phase.map_err(|e| self.gone(e))?,
            PairingPhase::Answered | PairingPhase::Taken
        ))
    }

    /// Lets the device in: it gets the person's secret, their name and which spaces to bring.
    /// Only after the person said that the numbers are the same. After an error it may be called
    /// again: an answer that arrived is not sent twice.
    pub fn approve(&self, asking: &Asking, name: &str, spaces: &[String]) -> Result<()> {
        if spaces.len() > MAX_SPACES {
            return Err(PairingError::TooManySpaces);
        }
        if self.is_answered()? {
            return Ok(());
        }
        let ct = seal_answer(
            &self.link,
            &asking.box_key,
            self.server.person(),
            name,
            spaces,
            random(),
            |key, plain| key.seal(&mut OsRng, plain).ok(),
        )
        .ok_or(PairingError::BadAnswer)?;
        self.answered.store(true, Ordering::Release);
        let Err(e) = self.server.answer_pairing(&self.id, &ct) else {
            return Ok(());
        };
        // The reply may be what was lost, not the answer.
        if self.is_answered().unwrap_or(false) {
            return Ok(());
        }
        Err(match e {
            TransportError::Refused { code, .. } if code == "pairing_not_asking" => {
                PairingError::Contested
            }
            other => self.gone(other),
        })
    }

    /// After approving: whether the new device has the answer. Waits for up to `wait`.
    pub fn taken(&self, wait: Duration) -> Result<bool> {
        match self
            .server
            .pairing(&self.id, wait)
            .map_err(|e| self.gone(e))?
        {
            PairingPhase::Taken => Ok(true),
            PairingPhase::Contested => Err(PairingError::Contested),
            _ => Ok(false),
        }
    }

    /// Ends it. The device that waits is told that it may not come in.
    pub fn close(&self) -> Result<()> {
        match self.server.close_pairing(&self.id) {
            Ok(()) | Err(TransportError::NotFound) => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
}

/// What the new device gets once it is let in.
#[derive(Debug)]
pub struct Approved {
    /// The person, with their secret.
    pub person: Person,
    /// The name others see them with.
    pub name: String,
    /// The address of the server.
    pub address: String,
    /// The ids of the spaces the person chose to bring.
    pub spaces: Vec<String>,
}

/// The side of the new device: it asks to come in and waits.
pub struct Join {
    server: HttpTransport,
    link: PairingLink,
    key: crypto_box::SecretKey,
    id: String,
    expires_at: i64,
}

impl fmt::Debug for Join {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Join")
            .field("host", &self.link.host)
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

impl Join {
    /// Asks to come in, as a device with this name. `current` is the account this device syncs
    /// with already, if any: with another one nothing is asked.
    pub fn ask(link: PairingLink, device_name: &str, current: Option<&str>) -> Result<Join> {
        if current.is_some_and(|current| current != link.account) {
            return Err(PairingError::OtherAccount);
        }
        // It has no account yet, and what it asks needs none.
        let server = HttpTransport::new(&link.address, Person::generate(), "", "")?;
        let key = crypto_box::SecretKey::generate(&mut OsRng);
        let box_key = *key.public_key().as_bytes();
        let name = short(device_name);
        let name_ct = link.seal(NAME_LABEL, &box_key, name.as_bytes(), random());
        let proof = link.proof(&box_key, &name_ct).finalize().into_bytes();
        let id = BASE64.encode(link.id());
        let mut tries = 1;
        let lasts = loop {
            // The same bytes each time: another request would be another device.
            match server.ask_pairing(&id, &box_key, &name_ct, &proof) {
                Ok(lasts) => break lasts,
                Err(TransportError::Unreachable(_)) if tries < TRIES => {
                    tries += 1;
                    std::thread::sleep(PAUSE);
                }
                Err(TransportError::NotFound) => return Err(PairingError::Expired),
                Err(e) => return Err(e.into()),
            }
        };
        Ok(Join {
            server,
            link,
            key,
            id,
            expires_at: unix_seconds() + lasts,
        })
    }

    /// The six digits the other device has to show too.
    pub fn number(&self) -> String {
        self.link.number(self.key.public_key().as_bytes())
    }

    /// The name of the server both devices meet at.
    pub fn host(&self) -> &str {
        &self.link.host
    }

    /// The account of the person who shows the QR.
    pub fn account(&self) -> &str {
        &self.link.account
    }

    /// When it is over, in seconds since 1970 by the clock of this device.
    pub fn expires_at(&self) -> i64 {
        self.expires_at
    }

    /// Waits for the person to approve, for up to `wait`, which the server cuts at 25 seconds. After
    /// [`TransportError::Unreachable`] call it again: the server gives the same answer until it
    /// knows that it came.
    pub fn wait(&self, wait: Duration) -> Result<Option<Approved>> {
        let box_key = self.key.public_key();
        match self.server.take_pairing(&self.id, box_key.as_bytes(), wait) {
            Ok(Some(ct)) => {
                let approved = open_answer(&self.link, &self.key, &ct)?;
                // Without it the server forgets the answer when the time is over.
                let _ = self.server.end_pairing(&self.id, box_key.as_bytes());
                Ok(Some(approved))
            }
            Ok(None) => Ok(None),
            // The server does not say why, to someone without an account.
            Err(TransportError::NotFound) if unix_seconds() >= self.expires_at => {
                Err(PairingError::Expired)
            }
            Err(TransportError::NotFound) => Err(PairingError::Refused),
            Err(e) => Err(e.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn link() -> PairingLink {
        PairingLink {
            address: "https://mac.example.ts.net:8443".into(),
            host: "mac.example.ts.net:8443".into(),
            account: Person::from_secret([0x88; 32]).account_id(),
            secret: Zeroizing::new([0x77; 32]),
        }
    }

    fn new_device() -> crypto_box::SecretKey {
        crypto_box::SecretKey::from_bytes([0x99; 32])
    }

    fn hex(bytes: impl AsRef<[u8]>) -> String {
        bytes.as_ref().iter().map(|b| format!("{b:02x}")).collect()
    }

    fn unhex(value: &Value) -> Vec<u8> {
        let text = value.as_str().unwrap().as_bytes();
        let digit = |b: u8| (b as char).to_digit(16).unwrap() as u8;
        text.chunks(2)
            .map(|c| digit(c[0]) << 4 | digit(c[1]))
            .collect()
    }

    #[test]
    fn the_text_of_a_qr_has_one_form() {
        let text = link().text();
        assert!(text.starts_with("knode://pair#v1."));
        for given in [
            &text[..],
            &text["knode://pair#".len()..],
            &format!(" {}\n", *text),
        ] {
            let read = PairingLink::parse(given).unwrap();
            assert_eq!(read.text(), text);
            assert_eq!(read.host(), "mac.example.ts.net:8443");
        }
        let with = |address: &str| {
            let text = text.replace(&BASE64.encode(&link().address), &BASE64.encode(address));
            PairingLink::parse(&text).unwrap_err()
        };
        // The rules of any other server, and written as Knode writes it.
        for address in [
            "http://mac.example.ts.net",
            "ftp://a.example",
            "https://A.example",
            "https://a.example/",
            "https://a.example:443",
            "https://me@a.example",
            "",
            "x",
        ] {
            assert_eq!(with(address), PairingError::NotALink, "{address}");
        }
        for (text, why) in [
            (text.replace("#v1.", "#v2."), PairingError::Newer),
            ("v12.anything.at.all.of.it".into(), PairingError::Newer),
            (text.replace("#v1.", "#."), PairingError::NotALink),
            (
                text.replace("knode://pair#", "https://pair#"),
                PairingError::NotALink,
            ),
            (format!("{}.more", *text), PairingError::NotALink),
            (format!("{}=", *text), PairingError::NotALink),
            (text[..text.len() - 2].into(), PairingError::NotALink),
            (String::new(), PairingError::NotALink),
        ] {
            assert_eq!(PairingLink::parse(&text).unwrap_err(), why, "{text}");
        }
    }

    #[test]
    fn nothing_that_is_printed_has_the_secret() {
        let link = link();
        let secret = BASE64.encode([0x77; 32]);
        assert!(!format!("{link:?}").contains(&secret));
        assert!(!format!("{link:?}").contains("119"));
        let wrong = format!("{}x", *link.text());
        let error = PairingLink::parse(&wrong).unwrap_err();
        assert!(!format!("{error:?} {error}").contains(&secret));
    }

    #[test]
    fn the_answer_opens_for_the_device_that_asked_in_this_pairing_only() {
        let (link, key) = (link(), new_device());
        let box_key = *key.public_key().as_bytes();
        let spaces = vec![ulid::Ulid::generate().to_string()];
        let make = |link: &PairingLink, person: [u8; 32]| {
            let seal = |key: &crypto_box::PublicKey, plain: &[u8]| key.seal(&mut OsRng, plain).ok();
            let person = Person::from_secret(person);
            seal_answer(link, &box_key, &person, "Ada", &spaces, random(), seal).unwrap()
        };
        let ct = make(&link, [0x88; 32]);
        let got = open_answer(&link, &key, &ct).unwrap();
        assert_eq!((got.name.as_str(), &got.spaces), ("Ada", &spaces));
        assert_eq!(got.person.account_id(), link.account);

        let bad = |link: &PairingLink, key: &crypto_box::SecretKey, ct: &[u8]| {
            assert_eq!(
                open_answer(link, key, ct).unwrap_err(),
                PairingError::BadAnswer
            );
        };
        bad(&link, &crypto_box::SecretKey::from_bytes([1; 32]), &ct);
        for at in [0, 30, ct.len() - 1] {
            let mut changed = ct.clone();
            changed[at] ^= 1;
            bad(&link, &key, &changed);
        }
        bad(&link, &key, &ct[..10]);
        // Another person than the one of the QR.
        bad(&link, &key, &make(&link, [0x89; 32]));
        let change = |change: fn(&mut PairingLink)| {
            let mut other = super::tests::link();
            change(&mut other);
            other
        };
        for other in [
            change(|l| l.secret[0] ^= 1),
            change(|l| l.host.push('x')),
            change(|l| l.account = Person::from_secret([1; 32]).account_id()),
        ] {
            bad(&other, &key, &ct);
            assert_ne!(other.number(&box_key), link.number(&box_key));
        }
        assert_ne!(link.number(&[1; 32]), link.number(&box_key));
    }

    /// The same bytes as `vectors/knode-cloud-v1.json` of the server says.
    #[test]
    fn the_bytes_are_those_of_the_protocol() {
        let file = include_str!("../tests/knode-cloud-v1.json");
        let file: Value = serde_json::from_str(file).unwrap();
        let (link, key) = (link(), new_device());
        let box_key = *key.public_key().as_bytes();
        let name_ct = link.seal(
            NAME_LABEL,
            &box_key,
            "Ada's phone".as_bytes(),
            [0xaa; NONCE],
        );
        let vector = &file["pairing"];
        let made = json!({
            "secret": hex([0x77; 32]),
            "address": link.address,
            "host": link.host,
            "account_id": link.account,
            "link": *link.text(),
            "pairing_id": hex(link.id()),
            "name_key": hex(link.key(NAME_LABEL).as_ref()),
            "proof_key": hex(link.key(PROOF_LABEL).as_ref()),
            "answer_key": hex(link.key(ANSWER_LABEL).as_ref()),
            "box_secret": hex([0x99; 32]),
            "box_key": hex(box_key),
            "name": "Ada's phone",
            "name_nonce": hex([0xaa; NONCE]),
            "name_ct": hex(&name_ct),
            "proof": hex(link.proof(&box_key, &name_ct).finalize().into_bytes()),
            "number": link.number(&box_key),
        });
        for (field, value) in made.as_object().unwrap() {
            assert_eq!(&vector[field], value, "{field}");
        }
        let got = open_answer(&link, &key, &unhex(&vector["ct"])).unwrap();
        assert_eq!(got.person.secret(), &[0x88; 32]);
        assert_eq!(vector["person_secret"], hex([0x88; 32]));
        assert_eq!(got.spaces, ["01JFSPACE0000000000000000A"]);
        assert_eq!(got.name, "Ada ✦");
    }
}
