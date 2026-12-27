//! Who a person is and how what they sync is locked.
//!
//! A person is 32 random bytes, written down as the 24 words of a BIP39 recovery phrase. Two
//! keys come from them: one signs (Ed25519), one opens what is sealed to the person (X25519).
//! Each space has a random key of its own, sealed to everyone who may read it. Carriers only
//! ever see ciphertext and signatures.

use std::fmt;

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use crypto_box::aead::OsRng;
use crypto_box::aead::rand_core::RngCore;
use curve25519_dalek::montgomery::MontgomeryPoint;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

const SIGN_LABEL: &[u8] = b"knode-sign-key-v1";
const BOX_LABEL: &[u8] = b"knode-box-key-v1";
const UPDATE_LABEL: &[u8] = b"knode-update-v1";
const SNAPSHOT_LABEL: &[u8] = b"knode-snapshot-v1";
const BLOB_LABEL: &[u8] = b"knode-blob-v1";
const NAME_LABEL: &[u8] = b"knode-name-v1";
const ACCOUNT_LABEL: &[u8] = b"knode-account-v1";
const SESSION_LABEL: &[u8] = b"knode-session-v1";

const RECORD_LABEL: &[u8] = b"knode-record-key-v1";
const INVITE_LABEL: &[u8] = b"knode-invite-record-v1";
const PROOF_LABEL: &[u8] = b"knode-invite-proof-v1";

const NONCE: usize = 24;

/// Why something could not be opened.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum KeyError {
    /// The words are not a recovery phrase.
    #[error("these words are not a recovery phrase: {0}")]
    Phrase(String),
    /// The signature is not of this account, or the bytes changed since it was made.
    #[error("the signature does not match")]
    Signature,
    /// The bytes were changed, or were locked with another key.
    #[error("it cannot be decrypted with this key")]
    Locked,
    /// A key of another shape.
    #[error("not a valid key")]
    Key,
}

type Result<T> = std::result::Result<T, KeyError>;

/// `n` random bytes from the system.
pub(crate) fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    OsRng.fill_bytes(&mut bytes);
    bytes
}

/// A length as four bytes, big endian, then the bytes.
pub(crate) fn put(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    out.extend_from_slice(bytes);
}

/// Lower-case RFC 4648 base32 without padding.
fn base32(bytes: &[u8]) -> String {
    const LETTERS: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
    let (mut out, mut held, mut bits) = (String::new(), 0u32, 0);
    for byte in bytes {
        held = (held << 8) | u32::from(*byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(LETTERS[(held >> bits) as usize & 31] as char);
        }
    }
    if bits > 0 {
        out.push(LETTERS[(held << (5 - bits)) as usize & 31] as char);
    }
    out
}

/// The id of the account with a signing key.
pub fn account_id(sign_key: &[u8; 32]) -> String {
    base32(&Sha256::digest(sign_key)[..16])
}

fn account_message(sign_key: &[u8; 32], box_key: &[u8; 32], name: &str, host: &str) -> Vec<u8> {
    let mut out = ACCOUNT_LABEL.to_vec();
    out.extend_from_slice(sign_key);
    out.extend_from_slice(box_key);
    put(&mut out, name.as_bytes());
    put(&mut out, host.as_bytes());
    out
}

/// Checks that a box key belongs to an account, by the signature the account was made with.
/// Before a space key is sealed to anyone: else a dishonest server could give its own box key.
pub fn verify_account(
    account: &str,
    sign_key: &[u8; 32],
    box_key: &[u8; 32],
    name: &str,
    host: &str,
    signature: &[u8],
) -> Result<()> {
    if account_id(sign_key) != account {
        return Err(KeyError::Key);
    }
    let message = account_message(sign_key, box_key, name, host);
    verify(sign_key, &message, signature)
}

/// A person: the secret their recovery phrase stands for, and the keys made from it.
pub struct Person {
    secret: Zeroizing<[u8; 32]>,
    sign: SigningKey,
    open: crypto_box::SecretKey,
}

impl fmt::Debug for Person {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Person").field(&self.account_id()).finish()
    }
}

impl Person {
    /// A new person.
    pub fn generate() -> Person {
        Self::from_secret(random())
    }

    /// The person with this secret.
    pub fn from_secret(secret: [u8; 32]) -> Person {
        let secret = Zeroizing::new(secret);
        let derive = |label: &[u8]| {
            let mut key = Zeroizing::new([0u8; 32]);
            Hkdf::<Sha256>::new(None, secret.as_ref())
                .expand(label, key.as_mut())
                .expect("32 bytes is a valid length");
            key
        };
        Person {
            sign: SigningKey::from_bytes(&derive(SIGN_LABEL)),
            open: crypto_box::SecretKey::from_bytes(*derive(BOX_LABEL)),
            secret,
        }
    }

    /// The person whose recovery phrase this is. Extra spaces and capitals do not matter.
    pub fn from_phrase(phrase: &str) -> Result<Person> {
        let words = Zeroizing::new(
            phrase
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .to_lowercase(),
        );
        let count = words.split(' ').filter(|w| !w.is_empty()).count();
        if count != 24 {
            return Err(KeyError::Phrase(format!("it has {count} words, not 24")));
        }
        let mnemonic = bip39::Mnemonic::parse_in_normalized(bip39::Language::English, &words)
            .map_err(|e| {
                KeyError::Phrase(match e {
                    bip39::Error::UnknownWord(at) => {
                        format!("word {} is not in the list", at + 1)
                    }
                    _ => "a word is wrong or out of order".into(),
                })
            })?;
        let (entropy, length) = mnemonic.to_entropy_array();
        let entropy = Zeroizing::new(entropy);
        let secret = entropy[..length].try_into().map_err(|_| KeyError::Key)?;
        Ok(Self::from_secret(secret))
    }

    /// The 24 words that bring everything back on a new device.
    pub fn phrase(&self) -> Zeroizing<String> {
        let mnemonic = bip39::Mnemonic::from_entropy(self.secret.as_ref())
            .expect("32 bytes make a phrase of 24 words");
        Zeroizing::new(mnemonic.to_string())
    }

    /// The secret itself, only to seal it to another device of the person.
    pub(crate) fn secret(&self) -> &[u8; 32] {
        &self.secret
    }

    /// The public signing key.
    pub fn sign_key(&self) -> [u8; 32] {
        self.sign.verifying_key().to_bytes()
    }

    /// The public key others seal space keys to.
    pub fn box_key(&self) -> [u8; 32] {
        *self.open.public_key().as_bytes()
    }

    /// The account id: public, and the same on every device of the person.
    pub fn account_id(&self) -> String {
        account_id(&self.sign_key())
    }

    /// Signs an update: its header and the hash of its bytes.
    pub fn sign_update(&self, header: &Header<'_>, ct: &[u8]) -> [u8; 64] {
        self.sign.sign(&header.message(ct)).to_bytes()
    }

    pub(crate) fn sign_entry(&self, message: &[u8]) -> [u8; 64] {
        self.sign.sign(message).to_bytes()
    }

    /// Signs the request that opens an account on a server.
    pub fn sign_account(&self, name: &str, host: &str) -> [u8; 64] {
        let message = account_message(&self.sign_key(), &self.box_key(), name, host);
        self.sign.sign(&message).to_bytes()
    }

    /// Signs the answer to a server's challenge.
    pub fn sign_session(&self, nonce: &[u8], device_id: &str, host: &str) -> [u8; 64] {
        let mut out = SESSION_LABEL.to_vec();
        put(&mut out, nonce);
        put(&mut out, device_id.as_bytes());
        put(&mut out, host.as_bytes());
        self.sign.sign(&out).to_bytes()
    }

    /// Opens a space key sealed to this person.
    pub fn unwrap(&self, wrapped: &[u8]) -> Result<SpaceKey> {
        let key = Zeroizing::new(self.open.unseal(wrapped).map_err(|_| KeyError::Locked)?);
        Ok(SpaceKey(Zeroizing::new(
            key.as_slice().try_into().map_err(|_| KeyError::Key)?,
        )))
    }
}

/// What the signature of an update covers besides its bytes, and what its encryption is bound to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header<'a> {
    /// The space.
    pub space: &'a str,
    /// The device that made the update.
    pub device: &'a str,
    /// Its number, from 1.
    pub seq: u64,
    /// The epoch of the space key.
    pub epoch: u32,
}

impl Header<'_> {
    /// The header as bytes.
    pub fn bytes(&self) -> Vec<u8> {
        let mut out = UPDATE_LABEL.to_vec();
        put(&mut out, self.space.as_bytes());
        put(&mut out, self.device.as_bytes());
        out.extend_from_slice(&self.seq.to_be_bytes());
        out.extend_from_slice(&self.epoch.to_be_bytes());
        out
    }

    fn message(&self, ct: &[u8]) -> Vec<u8> {
        signed(self.bytes(), ct)
    }

    /// Checks that an account signed exactly these bytes with this header.
    pub fn verify(&self, sign_key: &[u8; 32], ct: &[u8], signature: &[u8]) -> Result<()> {
        verify(sign_key, &self.message(ct), signature)
    }
}

fn signed(mut header: Vec<u8>, ct: &[u8]) -> Vec<u8> {
    header.extend_from_slice(&Sha256::digest(ct));
    header
}

/// Whether a box key is one that keeps a secret: the few of small order make every shared secret
/// zeros, so anyone could open what is sealed to them.
pub(crate) fn is_box_key(key: &[u8; 32]) -> bool {
    MontgomeryPoint(*key).mul_clamped([1; 32]).to_bytes() != [0; 32]
}

pub(crate) fn verify(sign_key: &[u8; 32], message: &[u8], signature: &[u8]) -> Result<()> {
    let key = VerifyingKey::from_bytes(sign_key).map_err(|_| KeyError::Key)?;
    let signature = Signature::from_slice(signature).map_err(|_| KeyError::Signature)?;
    key.verify_strict(message, &signature)
        .map_err(|_| KeyError::Signature)
}

/// The key of a space in one epoch.
#[derive(Clone, PartialEq, Eq)]
pub struct SpaceKey(Zeroizing<[u8; 32]>);

impl fmt::Debug for SpaceKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SpaceKey(..)")
    }
}

impl SpaceKey {
    /// A new random key.
    pub fn generate() -> SpaceKey {
        SpaceKey(Zeroizing::new(random()))
    }

    /// The key with these bytes.
    pub fn from_bytes(bytes: [u8; 32]) -> SpaceKey {
        SpaceKey(Zeroizing::new(bytes))
    }

    pub(crate) fn bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Seals the key to the person with this public key. Nobody can tell who sealed it.
    pub fn wrap(&self, box_key: &[u8; 32]) -> Result<Vec<u8>> {
        if !is_box_key(box_key) {
            return Err(KeyError::Key);
        }
        crypto_box::PublicKey::from_bytes(*box_key)
            .seal(&mut OsRng, self.0.as_ref())
            .map_err(|_| KeyError::Key)
    }

    fn encrypt(&self, plain: &[u8], bound: &[u8], nonce: [u8; NONCE]) -> Vec<u8> {
        let cipher = XChaCha20Poly1305::new(self.0.as_ref().into());
        let body = cipher
            .encrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: plain,
                    aad: bound,
                },
            )
            .expect("the text fits in memory");
        let mut out = nonce.to_vec();
        out.extend_from_slice(&body);
        out
    }

    fn decrypt(&self, ct: &[u8], bound: &[u8]) -> Result<Vec<u8>> {
        let (nonce, body) = ct.split_at_checked(NONCE).ok_or(KeyError::Locked)?;
        XChaCha20Poly1305::new(self.0.as_ref().into())
            .decrypt(
                XNonce::from_slice(nonce),
                Payload {
                    msg: body,
                    aad: bound,
                },
            )
            .map_err(|_| KeyError::Locked)
    }

    /// Encrypts an update.
    pub fn seal_update(&self, header: &Header<'_>, plain: &[u8]) -> Vec<u8> {
        self.encrypt(plain, &header.bytes(), random())
    }

    /// Decrypts an update.
    pub fn open_update(&self, header: &Header<'_>, ct: &[u8]) -> Result<Vec<u8>> {
        self.decrypt(ct, &header.bytes())
    }

    /// The name a carrier knows a blob by, from the key of epoch 1 and the hash of its content.
    pub fn blob_id(&self, content: &[u8; 32]) -> String {
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(self.0.as_ref())
            .expect("any length is a valid key");
        mac.update(content);
        hex(&mac.finalize().into_bytes())
    }
}

fn mac(key: &[u8], message: &[u8]) -> [u8; 32] {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("any length is a valid key");
    mac.update(message);
    mac.finalize().into_bytes().into()
}

/// How an invitation is named: the server does not keep its code.
pub fn invite_id(code: &str) -> [u8; 32] {
    Sha256::digest(code).into()
}

/// The code of a new invitation.
pub fn invite_code() -> String {
    base32(&random::<20>())
}

/// What whoever made an invitation notes about it. Only their own devices can read it or make one:
/// it is locked with a key that comes from their secret, for one invitation to one space.
#[derive(Clone, PartialEq, Eq)]
pub struct InviteRecord {
    /// The secret of its link: random, and nowhere else.
    pub secret: [u8; 32],
    /// What it is for: `reader`, `editor` or `admin`.
    pub role: String,
    /// When it was made and when it ends, by the clock of the device that made it.
    pub made_at: i64,
    /// See `made_at`.
    pub expires_at: i64,
    /// How long the log of the space was then.
    pub position: u64,
}

impl fmt::Debug for InviteRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InviteRecord")
            .field("role", &self.role)
            .finish_non_exhaustive()
    }
}

impl InviteRecord {
    /// With a new secret.
    pub fn new(role: &str, made_at: i64, expires_at: i64, position: u64) -> InviteRecord {
        InviteRecord {
            secret: random(),
            role: role.to_owned(),
            made_at,
            expires_at,
            position,
        }
    }
}

fn invite_bound(space: &str, invite: &[u8; 32]) -> Vec<u8> {
    let mut out = INVITE_LABEL.to_vec();
    put(&mut out, space.as_bytes());
    out.extend_from_slice(invite);
    out
}

impl Person {
    fn record_key(&self) -> SpaceKey {
        let mut key = Zeroizing::new([0u8; 32]);
        Hkdf::<Sha256>::new(None, self.secret.as_ref())
            .expand(RECORD_LABEL, key.as_mut())
            .expect("32 bytes is a valid length");
        SpaceKey(key)
    }

    /// Locks the record of an invitation for the other devices of this person.
    pub fn seal_invite(&self, space: &str, invite: &[u8; 32], record: &InviteRecord) -> Vec<u8> {
        let plain = json!({
            "secret": hex(&record.secret),
            "role": record.role,
            "made_at": record.made_at,
            "expires_at": record.expires_at,
            "position": record.position,
        });
        let plain = Zeroizing::new(plain.to_string());
        let bound = invite_bound(space, invite);
        self.record_key()
            .encrypt(plain.as_bytes(), &bound, random())
    }

    /// Opens a record one of this person's devices made for this very invitation.
    pub fn open_invite(&self, space: &str, invite: &[u8; 32], ct: &[u8]) -> Result<InviteRecord> {
        let bound = invite_bound(space, invite);
        let plain = Zeroizing::new(self.record_key().decrypt(ct, &bound)?);
        let read = || -> Option<InviteRecord> {
            let value: Value = serde_json::from_slice(&plain).ok()?;
            let secret = value["secret"].as_str().filter(|text| text.len() == 64)?;
            let byte = |i: usize| u8::from_str_radix(secret.get(i * 2..i * 2 + 2)?, 16).ok();
            let secret: Vec<u8> = (0..32).map(byte).collect::<Option<_>>()?;
            Some(InviteRecord {
                secret: secret.try_into().ok()?,
                role: value["role"].as_str()?.to_owned(),
                made_at: value["made_at"].as_i64()?,
                expires_at: value["expires_at"].as_i64()?,
                position: value["position"].as_u64()?,
            })
        };
        read().ok_or(KeyError::Locked)
    }

    /// Locks what waits on this device for a key of the space that is not here.
    pub(crate) fn hold(&self, header: &Header<'_>, plain: &[u8]) -> Vec<u8> {
        self.record_key().seal_update(header, plain)
    }

    /// Opens what [`hold`](Self::hold) locked.
    pub(crate) fn open_held(&self, header: &Header<'_>, ct: &[u8]) -> Result<Vec<u8>> {
        self.record_key().open_update(header, ct)
    }
}

/// Text someone else wrote, as it is safe to show: on one line, without what moves the cursor of a
/// terminal, turns the order of the letters round or cannot be seen, and not without end.
pub fn plain_text(text: &str) -> String {
    let hidden = |c: char| {
        c.is_control()
            || matches!(
                c,
                '\u{61c}' | '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{feff}'
            )
            || ('\u{2028}'..='\u{202e}').contains(&c)
            || ('\u{2060}'..='\u{206f}').contains(&c)
    };
    text.chars().filter(|c| !hidden(*c)).take(500).collect()
}

/// The part of an account id people compare: 80 bits, in four groups.
pub fn account_code(account: &str) -> String {
    let letters: Vec<char> = account.chars().take(16).collect();
    let groups: Vec<String> = letters.chunks(4).map(|c| c.iter().collect()).collect();
    groups.join("-")
}

/// Shows that an account and its box key come from someone who had the whole link.
pub fn invite_proof(secret: &[u8; 32], account: &str, box_key: &[u8; 32]) -> [u8; 32] {
    let mut out = PROOF_LABEL.to_vec();
    put(&mut out, account.as_bytes());
    out.extend_from_slice(box_key);
    mac(secret, &out)
}

/// Whether a proof is the one of [`invite_proof`], in the same time whatever it holds.
pub fn is_invite_proof(secret: &[u8; 32], account: &str, box_key: &[u8; 32], proof: &[u8]) -> bool {
    let right = invite_proof(secret, account, box_key);
    proof.len() == right.len() && proof.iter().zip(right).fold(0, |d, (a, b)| d | (a ^ b)) == 0
}

/// Locks the content of a read-only link with a new key, as the page that shows it opens it:
/// AES-256-GCM, its nonce first. Returns the key too, which only goes after the `#`.
pub fn seal_link(content: &[u8]) -> ([u8; 32], Vec<u8>) {
    use aes_gcm::aead::generic_array::GenericArray;
    let (key, nonce) = (random::<32>(), random::<12>());
    let cipher = aes_gcm::Aes256Gcm::new(GenericArray::from_slice(&key));
    let body = cipher
        .encrypt(GenericArray::from_slice(&nonce), content)
        .expect("the text fits in memory");
    (key, [&nonce[..], &body].concat())
}

fn hex(bytes: &[u8]) -> String {
    use fmt::Write as _;
    bytes.iter().fold(String::new(), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}

/// The keys of a space, by epoch.
#[derive(Debug, Clone, Default)]
pub struct SpaceKeys(std::collections::BTreeMap<u32, SpaceKey>);

impl SpaceKeys {
    /// The keys of a new space: one, of epoch 1.
    pub fn generate() -> SpaceKeys {
        let mut keys = SpaceKeys::default();
        keys.insert(1, SpaceKey::generate());
        keys
    }

    /// Adds the key of an epoch.
    pub fn insert(&mut self, epoch: u32, key: SpaceKey) {
        self.0.insert(epoch, key);
    }

    /// The key of an epoch.
    pub fn get(&self, epoch: u32) -> Option<&SpaceKey> {
        self.0.get(&epoch)
    }

    /// The newest epoch and its key.
    pub fn newest(&self) -> Option<(u32, &SpaceKey)> {
        self.0.iter().next_back().map(|(e, k)| (*e, k))
    }

    /// Encrypts something that is not an update: the epoch, the nonce and the ciphertext.
    fn seal(&self, label: &[u8], names: &[&str], plain: &[u8]) -> Result<Vec<u8>> {
        let (epoch, key) = self.newest().ok_or(KeyError::Key)?;
        let mut out = epoch.to_be_bytes().to_vec();
        out.extend_from_slice(&key.encrypt(plain, &bound(label, names, epoch), random()));
        Ok(out)
    }

    fn open(&self, label: &[u8], names: &[&str], ct: &[u8]) -> Result<Vec<u8>> {
        let (epoch, ct) = ct.split_first_chunk::<4>().ok_or(KeyError::Locked)?;
        let epoch = u32::from_be_bytes(*epoch);
        let key = self.get(epoch).ok_or(KeyError::Locked)?;
        key.decrypt(ct, &bound(label, names, epoch))
    }

    /// Encrypts the content of a blob.
    pub fn seal_blob(&self, space: &str, id: &str, content: &[u8]) -> Result<Vec<u8>> {
        self.seal(BLOB_LABEL, &[space, id], content)
    }

    /// Decrypts the content of a blob.
    pub fn open_blob(&self, space: &str, id: &str, ct: &[u8]) -> Result<Vec<u8>> {
        self.open(BLOB_LABEL, &[space, id], ct)
    }

    /// Encrypts the name of a space.
    pub fn seal_name(&self, space: &str, name: &str) -> Result<Vec<u8>> {
        self.seal(NAME_LABEL, &[space], name.as_bytes())
    }

    /// Decrypts the name of a space.
    pub fn open_name(&self, space: &str, ct: &[u8]) -> Result<String> {
        String::from_utf8(self.open(NAME_LABEL, &[space], ct)?).map_err(|_| KeyError::Locked)
    }

    /// Encrypts and signs a snapshot: the signature, the epoch, the nonce and the ciphertext.
    pub fn seal_snapshot(&self, space: &str, person: &Person, plain: &[u8]) -> Result<Vec<u8>> {
        let ct = self.seal(SNAPSHOT_LABEL, &[space], plain)?;
        let message = snapshot_message(space, &ct).ok_or(KeyError::Key)?;
        let mut out = person.sign.sign(&message).to_bytes().to_vec();
        out.extend_from_slice(&ct);
        Ok(out)
    }

    /// Checks that an account signed a snapshot, and decrypts it.
    pub fn open_snapshot(&self, space: &str, sign_key: &[u8; 32], bytes: &[u8]) -> Result<Vec<u8>> {
        let (signature, ct) = bytes.split_at_checked(64).ok_or(KeyError::Locked)?;
        let message = snapshot_message(space, ct).ok_or(KeyError::Locked)?;
        verify(sign_key, &message, signature)?;
        self.open(SNAPSHOT_LABEL, &[space], ct)
    }
}

/// What the author of a snapshot signs: the space, the epoch and the hash of the rest.
fn snapshot_message(space: &str, ct: &[u8]) -> Option<Vec<u8>> {
    let (epoch, ct) = ct.split_first_chunk::<4>()?;
    let header = bound(SNAPSHOT_LABEL, &[space], u32::from_be_bytes(*epoch));
    Some(signed(header, ct))
}

fn bound(label: &[u8], names: &[&str], epoch: u32) -> Vec<u8> {
    let mut out = label.to_vec();
    for name in names {
        put(&mut out, name.as_bytes());
    }
    out.extend_from_slice(&epoch.to_be_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: Header<'static> = Header {
        space: "01ARZ3NDEKTSV4RRFFQ69G5FAV",
        device: "01BX5ZZKBKACTAV9WEVGEMMVRZ",
        seq: 7,
        epoch: 2,
    };

    fn ada() -> Person {
        Person::from_secret(std::array::from_fn(|i| i as u8))
    }

    /// Test vectors for other implementations: secret 00 01 .. 1f, space key 20 21 .. 3f, nonce
    /// 40 41 .. 57, plaintext "hello". They must never change.
    #[test]
    fn vectors() {
        let ada = ada();
        let key = SpaceKey::from_bytes(std::array::from_fn(|i| 0x20 + i as u8));
        let nonce = std::array::from_fn(|i| 0x40 + i as u8);
        let ct = key.encrypt(b"hello", &HEADER.bytes(), nonce);
        let found = [
            ("phrase", ada.phrase().to_string()),
            ("sign_key", hex(&ada.sign_key())),
            ("box_key", hex(&ada.box_key())),
            ("account_id", ada.account_id()),
            ("header", hex(&HEADER.bytes())),
            ("ct", hex(&ct)),
            ("signature", hex(&ada.sign_update(&HEADER, &ct))),
            ("blob_id", key.blob_id(&Sha256::digest(b"hello").into())),
        ];
        let expected = include_str!("../tests/vectors.txt");
        let found: String = found.iter().map(|(k, v)| format!("{k}: {v}\n")).collect();
        assert_eq!(found, expected);
    }

    /// The vectors Knode Cloud publishes, copied from its repository.
    #[test]
    fn invitations_are_proved_as_the_server_says() {
        let all: serde_json::Value =
            serde_json::from_str(include_str!("../tests/space-log-v1.json")).unwrap();
        let (invite, grace) = (&all["invite"], &all["people"]["grace"]);
        let array = |v: &serde_json::Value| -> [u8; 32] {
            let hex = v.as_str().unwrap();
            std::array::from_fn(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap())
        };
        let id: [u8; 32] = Sha256::digest(invite["code"].as_str().unwrap()).into();
        assert_eq!(id, array(&invite["invite_id"]));
        let secret = array(&invite["secret"]);
        let account = invite["account_id"].as_str().unwrap();
        let box_key = array(&grace["box_key"]);
        let mut proof = invite_proof(&secret, account, &box_key);
        assert_eq!(proof, array(&invite["proof"]));
        assert!(is_invite_proof(&secret, account, &box_key, &proof));
        assert!(!is_invite_proof(&secret, account, &[9; 32], &proof));
        proof[0] ^= 1;
        assert!(!is_invite_proof(&secret, account, &box_key, &proof));
    }

    #[test]
    fn only_its_maker_opens_the_record_of_an_invitation() {
        let (one, two) = ([1; 32], [2; 32]);
        let record = InviteRecord::new("editor", 5, 9, 3);
        let sealed = ada().seal_invite("space", &one, &record);
        assert_eq!(ada().open_invite("space", &one, &sealed), Ok(record));
        assert!(ada().open_invite("space", &two, &sealed).is_err());
        assert!(ada().open_invite("other", &one, &sealed).is_err());
        let other = Person::generate();
        assert!(other.open_invite("space", &one, &sealed).is_err());
    }

    #[test]
    fn text_of_others_moves_nothing() {
        let odd = "\u{1b}[2JAda\r\n\u{202e}ecarG\u{200b}";
        assert_eq!(plain_text(odd), "[2JAdaecarG");
        assert_eq!(plain_text("Zoë 👩‍👧 Ægir"), "Zoë 👩‍👧 Ægir");
        assert_eq!(plain_text(&"a".repeat(900)).len(), 500);
        assert_eq!(
            account_code("abcdefghijklmnopqrstuvwxyz"),
            "abcd-efgh-ijkl-mnop"
        );
    }

    #[test]
    fn matches_the_server() {
        let all: serde_json::Value =
            serde_json::from_str(include_str!("../tests/knode-cloud-v1.json")).unwrap();
        let text = |v: &serde_json::Value| v.as_str().unwrap().to_owned();
        let raw = |v: &serde_json::Value| -> Vec<u8> {
            let hex = text(v);
            (0..hex.len() / 2)
                .map(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap())
                .collect()
        };
        let key = |v: &serde_json::Value| -> [u8; 32] { raw(v).try_into().unwrap() };
        let account = &all["account"];
        let person = Person {
            secret: Zeroizing::new([0; 32]),
            sign: SigningKey::from_bytes(&key(&account["sign_secret"])),
            open: crypto_box::SecretKey::from_bytes(key(&account["box_secret"])),
        };
        let (name, host) = (text(&account["name"]), text(&account["host"]));
        assert_eq!(person.account_id(), text(&account["account_id"]));
        assert_eq!(person.box_key(), key(&account["box_key"]));
        let signature = person.sign_account(&name, &host);
        assert_eq!(signature.to_vec(), raw(&account["signature"]));
        let check = |box_key: &[u8; 32]| {
            let id = person.account_id();
            verify_account(&id, &person.sign_key(), box_key, &name, &host, &signature)
        };
        assert!(check(&person.box_key()).is_ok());
        assert!(check(&[9; 32]).is_err());

        let session = &all["session"];
        let device = text(&session["device_id"]);
        let signature = person.sign_session(&raw(&session["nonce"]), &device, &host);
        assert_eq!(signature.to_vec(), raw(&session["signature"]));

        let update = &all["update"];
        let (space, device) = (text(&update["space_id"]), text(&update["device_id"]));
        let header = Header {
            space: &space,
            device: &device,
            seq: update["seq"].as_u64().unwrap(),
            epoch: update["epoch"].as_u64().unwrap() as u32,
        };
        assert_eq!(header.bytes(), raw(&update["header"]));
        let ct = raw(&update["ct"]);
        assert_eq!(header.message(&ct), raw(&update["message"]));
        let signature = person.sign_update(&header, &ct);
        assert_eq!(signature.to_vec(), raw(&update["signature"]));
        let space_key = SpaceKey::from_bytes(key(&update["space_key"]));
        let nonce = raw(&update["nonce"]).try_into().unwrap();
        let plain = raw(&update["plaintext"]);
        assert_eq!(space_key.encrypt(&plain, &header.bytes(), nonce), ct);
        assert_eq!(space_key.open_update(&header, &ct).unwrap(), plain);

        let blob = &all["blob"];
        let first = SpaceKey::from_bytes(key(&blob["space_key_of_epoch_1"]));
        let content = Sha256::digest(raw(&blob["content"])).into();
        assert_eq!(first.blob_id(&content), text(&blob["blob_id"]));
    }

    #[test]
    fn the_phrase_brings_the_person_back() {
        let person = Person::generate();
        let phrase = person.phrase();
        assert_eq!(phrase.split(' ').count(), 24);
        let shouted = format!("  {} ", phrase.to_uppercase().replace(' ', "  \n"));
        let again = Person::from_phrase(&shouted).unwrap();
        assert_eq!(again.account_id(), person.account_id());
        assert_eq!(again.box_key(), person.box_key());
        let mut words: Vec<&str> = phrase.split(' ').collect();
        words[3] = "knode";
        let e = Person::from_phrase(&words.join(" ")).unwrap_err();
        assert!(e.to_string().contains("word 4"), "{e}");
        assert!(Person::from_phrase("too few words").is_err());
    }

    #[test]
    fn only_the_right_person_opens_a_space_key() {
        let key = SpaceKey::generate();
        let wrapped = key.wrap(&ada().box_key()).unwrap();
        assert_eq!(ada().unwrap(&wrapped).unwrap(), key);
        assert!(Person::generate().unwrap(&wrapped).is_err());
    }

    #[test]
    fn a_changed_update_is_refused() {
        let key = SpaceKey::generate();
        let ada = ada();
        let ct = key.seal_update(&HEADER, b"hello");
        let signature = ada.sign_update(&HEADER, &ct);
        HEADER.verify(&ada.sign_key(), &ct, &signature).unwrap();
        assert_eq!(key.open_update(&HEADER, &ct).unwrap(), b"hello");
        for at in 0..ct.len() {
            let mut bad = ct.clone();
            bad[at] ^= 1;
            assert!(HEADER.verify(&ada.sign_key(), &bad, &signature).is_err());
            assert!(key.open_update(&HEADER, &bad).is_err());
        }
        for other in [
            Header { seq: 8, ..HEADER },
            Header { epoch: 1, ..HEADER },
            Header {
                space: HEADER.device,
                ..HEADER
            },
            Header {
                device: HEADER.space,
                ..HEADER
            },
        ] {
            assert!(other.verify(&ada.sign_key(), &ct, &signature).is_err());
            assert!(key.open_update(&other, &ct).is_err());
        }
        let grace = Person::generate();
        assert!(HEADER.verify(&grace.sign_key(), &ct, &signature).is_err());
    }

    #[test]
    fn blobs_names_and_snapshots_open_only_in_their_place() {
        let mut keys = SpaceKeys::generate();
        let old = keys.seal_blob("A", "b", b"file").unwrap();
        keys.insert(2, SpaceKey::generate());
        assert_eq!(keys.open_blob("A", "b", &old).unwrap(), b"file");
        assert!(keys.open_blob("A", "c", &old).is_err());
        assert!(keys.open_blob("B", "b", &old).is_err());
        let name = keys.seal_name("A", "Garden").unwrap();
        assert_eq!(keys.open_name("A", &name).unwrap(), "Garden");
        assert!(keys.open_blob("A", "b", &name).is_err());
        let ada = ada();
        let snapshot = keys.seal_snapshot("A", &ada, b"all").unwrap();
        assert_eq!(
            keys.open_snapshot("A", &ada.sign_key(), &snapshot).unwrap(),
            b"all"
        );
        let grace = Person::generate();
        assert!(
            keys.open_snapshot("A", &grace.sign_key(), &snapshot)
                .is_err()
        );
    }
}
