//! Connecting a device through the real Knode Cloud server:
//! `KNODE_CLOUD_BIN=.../knode-cloud cargo test -p knode-sync --test pairing`.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as BASE64;
use knode_sync::keys::Person;
use knode_sync::pairing::{Join, Offer, PairingError, PairingLink, Standing};
use knode_sync::{HttpTransport, TransportError};
use serde_json::{Value, json};
use ulid::Ulid;

#[path = "common/cloud.rs"]
#[allow(dead_code)]
mod server;
use server::{Server, program};

const NOW: Duration = Duration::ZERO;
const LONG: Duration = Duration::from_secs(20);

fn mac(url: &str, secret: [u8; 32]) -> Arc<HttpTransport> {
    let id = Ulid::generate().to_string();
    let person = Person::from_secret(secret);
    let mac = HttpTransport::new(url, person, &id, "Mac").unwrap();
    mac.register("Ada", None).unwrap();
    Arc::new(mac)
}

fn link(offer: &Offer) -> PairingLink {
    PairingLink::parse(&offer.link()).unwrap()
}

#[test]
fn a_phone_gets_the_person_after_the_numbers_are_compared() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(&program, dir.path());
    let mac = mac(&server.url(), [1; 32]);
    let account = Person::from_secret([1; 32]).account_id();
    let offer = Offer::open(mac.clone()).unwrap();
    assert_eq!(offer.wait(NOW).unwrap(), None);
    let spaces = vec![Ulid::generate().to_string()];

    // The Mac says yes only once the phone has seen that nobody did.
    let (saw, seen) = std::sync::mpsc::channel();
    let phone = std::thread::spawn({
        let link = link(&offer);
        move || {
            let join = Join::ask(link, "Ada's phone", None).unwrap();
            assert!(join.wait(NOW).unwrap().is_none());
            saw.send(()).unwrap();
            (join.number(), join.wait(LONG).unwrap().unwrap())
        }
    });
    let asking = offer.wait(LONG).unwrap().unwrap();
    assert_eq!(asking.name, "Ada's phone");
    assert_eq!(offer.still_asking(&asking), Ok(Standing::Asking));
    seen.recv().unwrap();
    offer.approve(&asking, "Ada", &spaces).unwrap();
    let (number, got) = phone.join().unwrap();
    assert_eq!(number, asking.number);
    assert_eq!(number.len(), 6);
    assert!(offer.taken(LONG).unwrap());
    assert_eq!(got.person.account_id(), account);
    assert_eq!((got.name.as_str(), &got.spaces), ("Ada", &spaces));
    assert_eq!(got.address, server.url());

    // It signs in as any device, and gets a name that it keeps.
    let id = Ulid::generate().to_string();
    let phone = HttpTransport::new(&got.address, got.person, &id, "iPhone").unwrap();
    assert_eq!(phone.devices().unwrap().len(), 2);
    mac.rename_device(&id, "Ada's phone").unwrap();
    let names: Vec<_> = phone
        .devices()
        .unwrap()
        .into_iter()
        .map(|d| d.name)
        .collect();
    assert!(names.contains(&"Ada's phone".to_owned()), "{names:?}");
    assert_eq!(
        phone.rename_device("../me", "x"),
        Err(TransportError::NotFound)
    );
}

#[test]
fn every_other_way_ends_it() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(&program, dir.path());
    let mac = mac(&server.url(), [1; 32]);

    // Said no.
    let offer = Offer::open(mac.clone()).unwrap();
    let join = Join::ask(link(&offer), "Phone", None).unwrap();
    offer.close().unwrap();
    offer.close().unwrap();
    assert_eq!(join.wait(LONG).unwrap_err(), PairingError::Refused);
    assert_eq!(
        Join::ask(link(&offer), "Phone", None).unwrap_err(),
        PairingError::Expired
    );

    // Two with the same QR.
    let offer = Offer::open(mac.clone()).unwrap();
    let join = Join::ask(link(&offer), "Phone", None).unwrap();
    let asking = offer.wait(LONG).unwrap().unwrap();
    assert!(Join::ask(link(&offer), "Thief", None).is_err());
    assert_eq!(offer.still_asking(&asking), Err(PairingError::Contested));
    let approved = offer.approve(&asking, "Ada", &[]);
    assert_eq!(approved, Err(PairingError::Contested));
    assert_eq!(join.wait(LONG).unwrap_err(), PairingError::Refused);

    // A device of someone else does not even ask, and one of the same person does.
    let offer = Offer::open(mac.clone()).unwrap();
    let other = Person::from_secret([2; 32]).account_id();
    let refused = Join::ask(link(&offer), "Phone", Some(&other)).unwrap_err();
    assert_eq!(refused, PairingError::OtherAccount);
    let same = Person::from_secret([1; 32]).account_id();
    Join::ask(link(&offer), "Phone", Some(&same)).unwrap();
    offer.wait(LONG).unwrap().unwrap();
}

#[test]
fn a_server_that_changes_what_goes_through_it_is_found_out() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let (_server, proxy) = Server::behind(&program, dir.path(), &[]);
    let mac = mac(&proxy.url(), [1; 32]);
    let change = |body: &mut Vec<u8>, change: &dyn Fn(&mut Value)| {
        let mut said: Value = serde_json::from_slice(body).unwrap();
        change(&mut said);
        *body = said.to_string().into_bytes();
    };

    // A key of its own in the place of that of the new device.
    let offer = Offer::open(mac.clone()).unwrap();
    let _join = Join::ask(link(&offer), "Phone", None).unwrap();
    proxy.lies(move |what, _, body| {
        if what.starts_with("GET /v1/pairings/") {
            change(body, &|said| {
                said["request"]["box_key"] = BASE64.encode([9; 32]).into()
            });
        }
    });
    assert_eq!(offer.wait(NOW), Err(PairingError::Forged));
    proxy.is_honest();
    assert_eq!(offer.wait(NOW), Err(PairingError::Expired), "it was closed");

    // An answer of its own.
    let offer = Offer::open(mac.clone()).unwrap();
    let join = Join::ask(link(&offer), "Phone", None).unwrap();
    let asking = offer.wait(NOW).unwrap().unwrap();
    offer.approve(&asking, "Ada", &[]).unwrap();
    proxy.lies(move |what, _, body| {
        if what.ends_with("/take") {
            let ct = BASE64.encode([7; 300]);
            *body = json!({ "state": "answered", "ct": ct }).to_string().into();
        }
    });
    assert_eq!(join.wait(NOW).unwrap_err(), PairingError::BadAnswer);

    // The secret of the QR never went through.
    let asked = proxy.asked.lock().unwrap().join("\n");
    let text = offer.link();
    assert!(!asked.contains(text.rsplit('.').next().unwrap()));

    // One of before.
    proxy.lies(|what, status, body| {
        if what == "POST /v1/pairings" {
            *status = 404;
            *body = br#"{"error":{"code":"not_found","message":"no"}}"#.to_vec();
        }
    });
    assert_eq!(Offer::open(mac).unwrap_err(), PairingError::OldServer);
}

/// Loses the replies of what ends so, the first `times`: the server did what was asked.
fn loses(proxy: &server::Proxy, end: &'static str, times: usize) {
    let left = AtomicUsize::new(times);
    proxy.lies(move |what, status, body| {
        let mut left_now = left.load(Ordering::SeqCst);
        if what.starts_with("POST") && what.ends_with(end) && left_now > 0 {
            left_now -= 1;
            left.store(left_now, Ordering::SeqCst);
            *status = 502;
            *body = b"the proxy lost it".to_vec();
        }
    });
}

#[test]
fn a_reply_that_is_lost_leaves_both_sides_agreeing() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let (_server, proxy) = Server::behind(&program, dir.path(), &[]);
    let mac = mac(&proxy.url(), [1; 32]);
    let ready = || {
        let offer = Offer::open(mac.clone()).unwrap();
        let join = Join::ask(link(&offer), "Phone", None).unwrap();
        let asking = offer.wait(NOW).unwrap().unwrap();
        (offer, join, asking)
    };

    // Of the request: the same one goes again.
    let offer = Offer::open(mac.clone()).unwrap();
    loses(&proxy, "/request", 1);
    let join = Join::ask(link(&offer), "Phone", None).unwrap();
    assert_eq!(offer.wait(NOW).unwrap().unwrap().number, join.number());
    offer.close().unwrap();

    // Of the approval.
    let (offer, join, asking) = ready();
    loses(&proxy, "/answer", 1);
    offer.approve(&asking, "Ada", &[]).unwrap();
    assert_eq!(offer.still_asking(&asking), Ok(Standing::Approved));
    offer.approve(&asking, "Ada", &[]).unwrap();

    // Of the answer, that then comes again.
    loses(&proxy, "/take", 1);
    let lost = join.wait(NOW).unwrap_err();
    assert_eq!(lost.code(), "unreachable");
    assert!(offer.taken(NOW).unwrap());
    let got = join.wait(NOW).unwrap().unwrap();
    assert_eq!(got.name, "Ada");
    // And not after it was opened.
    assert_eq!(join.wait(NOW).unwrap_err(), PairingError::Refused);
}

#[test]
fn a_server_says_whether_it_connects_devices() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let (_server, proxy) = Server::behind(&program, dir.path(), &[]);
    let mac = mac(&proxy.url(), [1; 32]);
    assert_eq!(mac.knows_pairings(), Ok(true));
    proxy.lies(|what, status, body| {
        if what == "GET /v1/pairings" {
            *status = 404;
            *body = br#"{"error":{"code":"not_found","message":"no"}}"#.to_vec();
        }
    });
    assert_eq!(mac.knows_pairings(), Ok(false));
}
