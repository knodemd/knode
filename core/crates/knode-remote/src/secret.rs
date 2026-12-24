//! Random secrets, and the only form in which they are kept: their SHA-256.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::digest::{SHA256, digest};
use ring::rand::{SecureRandom, SystemRandom};

/// The letters and digits of the code a person types: none that look alike.
const CODE_LETTERS: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
/// How many characters the code has.
const CODE_LEN: usize = 6;

fn random<const N: usize>() -> std::io::Result<[u8; N]> {
    let mut bytes = [0; N];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| std::io::Error::other("this machine gave no random numbers"))?;
    Ok(bytes)
}

/// A new secret of 256 random bits after `prefix`.
pub fn token(prefix: &str) -> std::io::Result<String> {
    Ok(format!(
        "{prefix}{}",
        URL_SAFE_NO_PAD.encode(random::<32>()?)
    ))
}

/// A new name that is not a secret, of 96 random bits.
pub fn id() -> std::io::Result<String> {
    Ok(URL_SAFE_NO_PAD.encode(random::<12>()?))
}

/// The SHA-256 of a secret, as it is kept and compared.
pub fn hash(secret: &str) -> String {
    URL_SAFE_NO_PAD.encode(digest(&SHA256, secret.as_bytes()))
}

/// A new code to type, such as `K7F-3QX`.
pub fn code() -> std::io::Result<String> {
    let mut text: String = random::<CODE_LEN>()?
        .iter()
        .map(|b| char::from(CODE_LETTERS[usize::from(b % 32)]))
        .collect();
    text.insert(CODE_LEN / 2, '-');
    Ok(text)
}

/// A code as a person typed it, in the form [`code`] makes, or `None` when it is not one.
pub fn read_code(typed: &str) -> Option<String> {
    let mut text: String = typed
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| c.to_ascii_uppercase())
        .collect();
    if text.len() != CODE_LEN || !text.bytes().all(|b| CODE_LETTERS.contains(&b)) {
        return None;
    }
    text.insert(CODE_LEN / 2, '-');
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_read_back_however_they_are_typed() {
        let made = code().unwrap();
        assert_eq!(made.len(), 7);
        assert_eq!(read_code(&made).unwrap(), made);
        assert_eq!(
            read_code(&format!(" {} ", made.replace('-', " ").to_lowercase())).unwrap(),
            made
        );
        assert_eq!(read_code("K7F-3Q"), None);
        assert_eq!(read_code("K7F-3Q0"), None);
        assert_eq!(read_code(""), None);
    }

    #[test]
    fn the_hash_is_the_s256_of_pkce() {
        // The example of RFC 7636, appendix B.
        assert_eq!(
            hash("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }
}
