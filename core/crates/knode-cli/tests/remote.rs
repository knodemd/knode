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

fn free_port() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port().to_string()
}

/// A program that calls itself `name` registers and starts to sign in. Returns the code its page
/// shows, the page and its cookie.
fn ask(port: &str, name: &str) -> (String, String, String) {
    let doc = format!(r#"{{"client_name":"{name}","redirect_uris":["https://phone.example/cb"]}}"#);
    let answer = send(
        port,
        &format!(
            "POST /register HTTP/1.1\r\nHost: {HOST}\r\nConnection: close\r\nContent-Type: \
             application/json\r\nContent-Length: {}\r\n\r\n{doc}",
            doc.len()
        ),
    );
    let id = answer.split("\"client_id\":\"").nth(1).unwrap();
    let id = id.split('"').next().unwrap();
    let started = get(
        port,
        &format!(
            "/authorize?response_type=code&client_id={id}&redirect_uri=https%3A%2F%2Fphone.example\
             %2Fcb&code_challenge=E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM\
             &code_challenge_method=S256"
        ),
        "",
    );
    let wait = header(&started, "location").to_string();
    let cookie = header(&started, "set-cookie").split(';').next().unwrap();
    let page = get(port, &wait, cookie);
    let code = &page.split("class=\"code\">").nth(1).unwrap()[..7];
    (code.to_string(), wait, cookie.to_string())
}

/// A program elsewhere calls itself Cursor, before and after the person connects the Cursor of
/// this computer with the real command. They never share a name, a key or a space.
#[test]
fn connecting_a_local_agent_never_meets_a_remote_one_of_that_name() {
    let sb = Sandbox::new();
    fake_tailscale(&sb);
    sb.ok(&["init", "Work"]);
    sb.ok(&["init", "Personal"]);
    let port = free_port();
    sb.ok(&["remote", "setup", "--port", &port, "--yes"]);
    let let_in = || {
        let (code, ..) = ask(&port, "Cursor");
        sb.ok(&["remote", "approve", &code, "--read", "Work", "--yes"])
    };
    let out = let_in();
    assert!(out.contains("signed remote-cursor."), "{out}");

    let out = sb.ok(&["connect", "cursor"]);
    assert!(out.contains("Gave cursor its own key"), "{out}");
    let out = let_in();
    assert!(out.contains("signed remote-cursor-2."), "{out}");
    sb.ok(&["agents", "grant", "cursor", "Personal", "write"]);

    let keys = sb.knode_home().join("agent-keys");
    let key = |name: &str| std::fs::read_to_string(keys.join(format!("{name}.key"))).unwrap();
    let local = key("cursor");
    assert_ne!(local, key("remote-cursor"));
    assert_ne!(local, key("remote-cursor-2"));
    assert_ne!(key("remote-cursor"), key("remote-cursor-2"));
    let out = sb.ok(&["remote", "list"]);
    assert!(!out.contains("Personal"), "{out}");
    let out = sb.ok(&["agents", "list"]);
    assert!(out.contains("\ncursor (cursor, has a key)\n"), "{out}");
    assert!(
        out.contains("remote-cursor (remote, has a key), from elsewhere: calls itself \"Cursor\""),
        "{out}"
    );

    // One goes, and the others stay.
    sb.ok(&["remote", "revoke", "remote-cursor"]);
    assert_eq!(key("cursor"), local);
    assert!(!keys.join("remote-cursor.key").exists());
    // Connecting it again finds its own key.
    let out = sb.ok(&["connect", "cursor"]);
    assert!(!out.contains("Gave cursor its own key"), "{out}");
}

/// A service that was killed could not take the public port away: stopping it does, and says
/// so when it cannot.
#[test]
fn stopping_after_a_crash_takes_the_public_port_away() {
    let sb = Sandbox::new();
    fake_tailscale(&sb);
    sb.ok(&["init", "Work"]);
    sb.ok(&["remote", "setup", "--port", &free_port(), "--yes"]);
    let out = sb.ok(&["service", "status"]);
    let pid = out.split("pid ").nth(1).unwrap();
    let pid: String = pid.chars().take_while(char::is_ascii_digit).collect();
    let killed = std::process::Command::new("/bin/kill")
        .args(["-9", &pid])
        .status();
    assert!(killed.unwrap().success());
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(sb.path("bin/serve.json").exists());

    std::fs::rename(sb.path("bin/tailscale"), sb.path("bin/kept")).unwrap();
    write_fake_script(&sb.path("bin/tailscale"), "exit 1\n");
    let error = sb.fails(&["service", "stop"]);
    assert!(error.contains("may still be there"), "{error}");
    std::fs::rename(sb.path("bin/kept"), sb.path("bin/tailscale")).unwrap();
    let out = sb.ok(&["service", "stop"]);
    assert!(out.contains("Took away the public port"), "{out}");
    assert!(!sb.path("bin/serve.json").exists());
}

/// What is public goes away also when something else could not be.
#[test]
fn one_thing_that_fails_does_not_leave_the_other_public() {
    let sb = Sandbox::new();
    fake_tailscale(&sb);
    let port = free_port();
    sb.ok(&["remote", "setup", "--yes", "--port", &port]);
    let settings = sb.knode_home().join("remote.json");
    let public = [
        std::fs::read(&settings).unwrap(),
        std::fs::read(sb.path("bin/serve.json")).unwrap(),
    ];
    sb.ok(&["service", "stop"]);
    // As a service that was killed leaves it.
    std::fs::write(&settings, &public[0]).unwrap();
    std::fs::write(sb.path("bin/serve.json"), &public[1]).unwrap();
    std::fs::write(sb.knode_home().join("devices-host.json"), "damaged").unwrap();
    let error = sb.fails(&["service", "stop"]);
    assert!(error.contains("Knode Cloud"), "{error}");
    assert!(!sb.path("bin/serve.json").exists(), "it is still public");
}

#[test]
fn a_person_sets_it_up_lets_an_agent_in_and_removes_it() {
    let sb = Sandbox::new();
    fake_tailscale(&sb);
    sb.ok(&["init", "Work"]);
    let port = free_port();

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

    let (code, wait, cookie) = ask(&port, "Phone");
    let (code, cookie) = (code.as_str(), cookie.as_str());

    let out = sb.ok(&["remote", "list"]);
    assert!(
        out.contains("calls itself \"Phone\" (nothing backs that"),
        "{out}"
    );
    assert!(!out.contains(code), "{out}");
    sb.fails(&["remote", "approve", "AAA-AAA", "--read", "Work", "--yes"]);
    sb.fails(&["remote", "approve", code, "--read", "Work"]);
    let out = sb.ok(&["remote", "approve", code, "--read", "Work", "--yes"]);
    assert!(out.contains("signed remote-phone"), "{out}");
    let back = get(&port, &wait, cookie);
    assert!(header(&back, "location").starts_with("https://phone.example/cb?code="));

    let out = sb.ok(&["remote", "list"]);
    assert!(
        out.contains("remote-phone") && out.contains("can read Work"),
        "{out}"
    );
    assert!(
        sb.ok(&["agents", "list"])
            .contains("remote-phone (remote, has a key), from elsewhere: calls itself \"Phone\"")
    );
    sb.ok(&["remote", "revoke", "remote-phone"]);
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
