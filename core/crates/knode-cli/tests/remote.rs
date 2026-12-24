//! `knode remote`: a person sets it up, lets an agent in and removes it, from the terminal.
//! `tailscale` is a fake on the sandbox PATH: the real one is never touched.

#![cfg(unix)]

mod common;

use std::io::{Read, Write};
use std::net::TcpStream;

use common::{Sandbox, write_fake_script};

const HOST: &str = "mac.example.ts.net";

fn fake_tailscale(sb: &Sandbox) {
    let dir = sb.path("bin");
    let body = format!(
        r#"PATH=/bin:/usr/bin
here='{}'
case "$*" in
  "status --json --peers=false")
    echo '{{"BackendState":"Running","Version":"1.104.4","Self":{{"DNSName":"{HOST}."}}}}' ;;
  "funnel status --json") cat "$here/serve.json" 2>/dev/null || echo '{{}}' ;;
  "funnel --bg --https=443 "*)
    echo "$*" >> "$here/calls.log"
    echo "{{\"TCP\":{{\"443\":{{\"HTTPS\":true}}}},\"Web\":{{\"{HOST}:443\":{{\"Handlers\":{{\"/\":{{\"Proxy\":\"$4\"}}}}}}}},\"AllowFunnel\":{{\"{HOST}:443\":true}}}}" > "$here/serve.json" ;;
  "funnel --https=443 off") echo "$*" >> "$here/calls.log"; rm -f "$here/serve.json" ;;
esac
exit 0
"#,
        dir.display()
    );
    write_fake_script(&dir.join("tailscale"), &body);
}

fn send(port: &str, request: &str) -> String {
    let mut stream = TcpStream::connect(format!("127.0.0.1:{port}")).unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    answer
}

fn get(port: &str, path: &str, cookie: &str) -> String {
    send(
        port,
        &format!(
            "GET {path} HTTP/1.1\r\nHost: {HOST}\r\nConnection: close\r\nCookie: {cookie}\r\n\r\n"
        ),
    )
}

fn header<'a>(answer: &'a str, name: &str) -> &'a str {
    answer
        .lines()
        .find_map(|l| l.strip_prefix(name)?.strip_prefix(": "))
        .unwrap_or_else(|| panic!("no {name} in {answer}"))
}

#[test]
fn a_person_sets_it_up_lets_an_agent_in_and_removes_it() {
    let sb = Sandbox::new();
    fake_tailscale(&sb);
    sb.ok(&["init", "Work"]);
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
        .to_string();

    let out = sb.ok(&["remote", "status"]);
    assert!(out.contains("knode remote setup"), "{out}");
    // Explains, and without a yes changes nothing.
    let out = sb.run(&["remote", "setup", "--port", &port]);
    assert!(!out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("Anyone on the internet"), "{text}");
    assert!(text.contains("tailscale funnel --bg --https=443"), "{text}");
    assert!(!sb.path("bin/calls.log").exists());

    let out = sb.ok(&["remote", "setup", "--port", &port, "--yes"]);
    assert!(out.contains("https://mac.example.ts.net/mcp"), "{out}");

    let doc = r#"{"client_name":"Phone","redirect_uris":["https://phone.example/cb"]}"#;
    let answer = send(
        &port,
        &format!(
            "POST /register HTTP/1.1\r\nHost: {HOST}\r\nConnection: close\r\nContent-Type: \
             application/json\r\nContent-Length: {}\r\n\r\n{doc}",
            doc.len()
        ),
    );
    let id = answer.split("\"client_id\":\"").nth(1).unwrap();
    let id = id.split('"').next().unwrap();
    let started = get(
        &port,
        &format!(
            "/authorize?response_type=code&client_id={id}&redirect_uri=https%3A%2F%2Fphone.example\
             %2Fcb&code_challenge=E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM\
             &code_challenge_method=S256"
        ),
        "",
    );
    let wait = header(&started, "location").to_string();
    let cookie = header(&started, "set-cookie").split(';').next().unwrap();
    let page = get(&port, &wait, cookie);
    let code = &page.split("class=\"code\">").nth(1).unwrap()[..7];

    let out = sb.ok(&["remote", "list"]);
    assert!(out.contains("\"Phone\" (it named itself"), "{out}");
    assert!(!out.contains(code), "{out}");
    sb.fails(&["remote", "approve", "AAA-AAA", "--read", "Work", "--yes"]);
    sb.fails(&["remote", "approve", code, "--read", "Work"]);
    let out = sb.ok(&["remote", "approve", code, "--read", "Work", "--yes"]);
    assert!(out.contains("signed phone"), "{out}");
    let back = get(&port, &wait, cookie);
    assert!(header(&back, "location").starts_with("https://phone.example/cb?code="));

    let out = sb.ok(&["remote", "list"]);
    assert!(
        out.contains("phone") && out.contains("can read Work"),
        "{out}"
    );
    assert!(
        sb.ok(&["agents", "list"])
            .contains("phone (remote, has a key)")
    );
    sb.ok(&["remote", "revoke", "phone"]);
    let out = sb.ok(&["remote", "list"]);
    assert!(out.contains("No agent is connected"), "{out}");

    sb.ok(&["remote", "off"]);
    assert!(TcpStream::connect(format!("127.0.0.1:{port}")).is_err());
    let calls = std::fs::read_to_string(sb.path("bin/calls.log")).unwrap();
    assert_eq!(
        calls,
        format!("funnel --bg --https=443 http://127.0.0.1:{port}\nfunnel --https=443 off\n")
    );
}
