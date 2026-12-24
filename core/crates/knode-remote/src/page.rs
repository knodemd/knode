//! The page a browser shows while the person approves a request in Knode. It has no scripts, no
//! forms and nothing to press: it shows the code and loads itself again until there is an
//! answer.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ring::digest::{SHA256, digest};

use crate::door::Pending;

const STYLE: &str = "\
:root{color-scheme:light dark}\
body{margin:0;min-height:100vh;display:grid;place-items:center;font:16px/1.5 -apple-system,\
BlinkMacSystemFont,system-ui,sans-serif;background:Canvas;color:CanvasText}\
main{max-width:26rem;padding:2rem 1.5rem}\
h1{font-size:1.4rem;line-height:1.25;margin:0 0 1rem}\
.code{font:600 2.4rem/1.2 ui-monospace,Menlo,monospace;letter-spacing:.08em;margin:1.5rem 0;\
padding:1rem;text-align:center;border:1px solid GrayText;border-radius:12px}\
code{font:.9em ui-monospace,Menlo,monospace}\
.note{font-size:.9rem;opacity:.75}";

/// How often the page loads itself again, in seconds.
const EVERY: u32 = 3;

/// The `Content-Security-Policy` of every page: its own style, and nothing else.
pub fn policy() -> String {
    format!(
        "default-src 'none'; style-src 'sha256-{}'; base-uri 'none'; form-action 'none'; \
         frame-ancestors 'none'",
        STANDARD.encode(digest(&SHA256, STYLE.as_bytes()))
    )
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

fn html(title: &str, refresh: bool, body: &str) -> String {
    let refresh = if refresh {
        format!("<meta http-equiv=\"refresh\" content=\"{EVERY}\">")
    } else {
        String::new()
    };
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <meta name=\"robots\" content=\"noindex\">{refresh}<title>{title}</title>\
         <style>{STYLE}</style></head><body><main>{body}</main></body></html>"
    )
}

/// The page with the code of a request.
pub fn waiting(code: &str, pending: &Pending) -> String {
    let name = escape(&pending.name);
    let host = escape(&pending.returns_to);
    let who = match &pending.site {
        Some(site) => format!("<b>{name}</b> is an app of <b>{}</b>.", escape(site)),
        None => format!("This app calls itself <b>{name}</b>. Knode cannot check that name."),
    };
    let back = if pending.returns_to_this_computer {
        format!(
            "When you approve it, this browser goes back to a program on this computer (<b>{host}</b>). Go on \
             only if you have just started it here."
        )
    } else {
        format!("When you approve it, this browser goes back to <b>{host}</b>.")
    };
    let body = format!(
        "<h1>{name} wants to use your Knode</h1>\
         <p>Type this code in Knode, on your computer:</p>\
         <p class=\"code\">{code}</p>\
         <p>In the app, open Settings, then Remote access. In a terminal, run \
         <code>knode remote approve {code}</code>. There you choose the spaces it may use.</p>\
         <p>{who} {back}</p>\
         <p class=\"note\">Did you not ask for this? Close this page: nothing happens without \
         the code. Do not give the code to anybody, and do not type one somebody sends you.</p>"
    );
    html("Connect to Knode", true, &body)
}

/// A page that says something went wrong.
pub fn problem(text: &str) -> String {
    html(
        "Knode",
        false,
        &format!("<h1>This did not work</h1><p>{}</p>", escape(text)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_program_says_of_itself_stays_text() {
        let pending = Pending {
            id: "x".into(),
            name: "<script>alert(1)</script>".into(),
            site: None,
            returns_to: "example.com".into(),
            returns_to_this_computer: false,
            created_at: 0,
            expires_at: 1,
        };
        let page = waiting("K7F-3QX", &pending);
        assert!(!page.contains("<script"), "{page}");
        assert!(page.contains("&lt;script&gt;"));
        assert!(page.contains("K7F-3QX"));
        assert!(page.contains("Knode cannot check that name"));
        assert!(!problem("<b>").contains("<b>"));
    }
}
