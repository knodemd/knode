//! Web addresses, read strictly: anything unusual is refused rather than interpreted, so what
//! Knode checks is what a browser opens.

/// An `http` or `https` address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebUrl<'a> {
    /// Whether it is `https`.
    pub https: bool,
    /// The host, in lower case; `[::1]` with its brackets.
    pub host: &'a str,
    /// The port, when written.
    pub port: Option<u16>,
    /// Everything after the host and port: empty, or the path and query.
    pub path: &'a str,
}

/// The longest address accepted.
const MAX: usize = 2048;

impl<'a> WebUrl<'a> {
    /// Reads an absolute address with no user name, no fragment, and only the characters an
    /// address may hold. The scheme and host must be in lower case.
    pub fn parse(text: &'a str) -> Result<Self, String> {
        let bad = |why: &str| Err(format!("this is not a web address Knode accepts: {why}"));
        if text.len() > MAX {
            return bad("it is too long");
        }
        if !text
            .bytes()
            .all(|b| b.is_ascii_graphic() && !b"\\\"<>^`{|}#".contains(&b))
        {
            return bad("it has characters an address cannot hold, or a fragment");
        }
        let (https, rest) = if let Some(rest) = text.strip_prefix("https://") {
            (true, rest)
        } else if let Some(rest) = text.strip_prefix("http://") {
            (false, rest)
        } else {
            return bad("it must start with https://");
        };
        let end = rest.find(['/', '?']).unwrap_or(rest.len());
        let (authority, path) = rest.split_at(end);
        let (host, port) = if let Some(v6) = authority.strip_prefix('[') {
            if !v6.starts_with("::1]") {
                return bad("its host is an IP address");
            }
            (&authority[..5], &authority[5..])
        } else {
            authority.split_at(authority.find(':').unwrap_or(authority.len()))
        };
        let port = match port.strip_prefix(':') {
            Some(digits) if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) => {
                match digits.parse::<u16>() {
                    Ok(port) if port > 0 => Some(port),
                    _ => return bad("its port is not valid"),
                }
            }
            None if port.is_empty() => None,
            _ => return bad("its port is not valid"),
        };
        let name = host.starts_with('[')
            || (!host.is_empty()
                && host.split('.').all(|label| {
                    !label.is_empty()
                        && !label.starts_with('-')
                        && !label.ends_with('-')
                        && label
                            .bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                }));
        if !name {
            return bad("its host is not a name in lower case");
        }
        Ok(WebUrl {
            https,
            host,
            port,
            path,
        })
    }

    /// Whether the host is this machine, as native apps use for their callback.
    pub fn is_loopback(&self) -> bool {
        matches!(self.host, "localhost" | "127.0.0.1" | "[::1]")
    }

    /// Whether the last label of the host is a number: an IP address, in any of the ways a
    /// browser reads one.
    pub fn is_ip(&self) -> bool {
        self.host.starts_with('[')
            || self
                .host
                .rsplit('.')
                .next()
                .is_some_and(|last| last.starts_with(|c: char| c.is_ascii_digit()))
    }
}

/// Checks an address a client asks to be sent back to: `https` with a name, or `http` on this
/// machine.
pub fn check_redirect(uri: &str) -> Result<(), String> {
    let url = WebUrl::parse(uri)?;
    if url.is_loopback() || (url.https && !url.is_ip()) {
        Ok(())
    } else {
        Err("a redirect address must be https, or http on localhost".into())
    }
}

/// Whether `asked` is the registered address `known`: the same text, except that the port of
/// an `http` address on this machine may differ (RFC 8252, section 7.3).
pub fn same_redirect(known: &str, asked: &str) -> bool {
    if known == asked {
        return true;
    }
    match (WebUrl::parse(known), WebUrl::parse(asked)) {
        (Ok(a), Ok(b)) => {
            !a.https && !b.https && a.is_loopback() && a.host == b.host && a.path == b.path
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirects_match_exactly_but_for_the_port_of_this_machine() {
        let web = "https://claude.ai/api/mcp/auth_callback";
        assert!(same_redirect(web, web));
        for other in [
            "https://claude.ai/api/mcp/auth_callback/",
            "https://claude.ai/api/mcp/auth_callback?x=1",
            "https://claude.ai:444/api/mcp/auth_callback",
            "http://claude.ai/api/mcp/auth_callback",
            "https://claude.ai.example.com/api/mcp/auth_callback",
            "https://claude.ai/api/mcp/../mcp/auth_callback",
        ] {
            assert!(!same_redirect(web, other), "{other}");
        }
        let native = "http://localhost/callback";
        assert!(same_redirect(native, "http://localhost:3118/callback"));
        assert!(!same_redirect(native, "http://127.0.0.1:3118/callback"));
        assert!(!same_redirect(native, "http://localhost:3118/other"));
        assert!(!same_redirect(native, "https://localhost:3118/callback"));
    }

    #[test]
    fn odd_addresses_are_refused() {
        for bad in [
            "javascript:alert(1)",
            "cursor://callback",
            "http://example.com/cb",
            "https://ada@example.com/cb",
            "https://example.com\\@evil.example/cb",
            "https://example.com/cb#x",
            "https://example.com/c b",
            "https://example.com/cb\r\nX: 1",
            "https://10.0.0.1/cb",
            "https://0x7f.1/cb",
            "https:///cb",
            "https://example.com:0/cb",
            "https://example.com:x/cb",
            "https://[fe80::1]/cb",
        ] {
            assert!(check_redirect(bad).is_err(), "{bad}");
        }
        for good in [
            "https://example.com/cb?a=b",
            "http://localhost:9/cb",
            "http://127.0.0.1/cb",
            "http://[::1]:80/cb",
        ] {
            assert!(check_redirect(good).is_ok(), "{good}");
        }
    }
}
