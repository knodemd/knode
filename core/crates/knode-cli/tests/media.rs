//! `knode import` of photos, audio and video, and `knode spaces photo-location`.

mod common;

use std::fs;

use common::Sandbox;

#[test]
fn photos_recordings_and_videos_are_imported_once() {
    let sb = Sandbox::new();
    sb.ok(&["init", "work"]);
    let camera = sb.path("Camera");
    fs::create_dir_all(&camera).unwrap();
    fs::write(camera.join("board.jpg"), b"jpeg").unwrap();
    fs::write(camera.join("talk.mov"), b"movie").unwrap();

    let photo = camera.join("board.jpg");
    let out = sb.ok(&["import", photo.to_str().unwrap()]);
    assert!(out.contains("(photo): 1 new"), "{out}");
    assert!(out.contains("reads the text in photos"), "{out}");

    let out = sb.ok(&["import", "--from", "media", camera.to_str().unwrap()]);
    assert!(
        out.contains("(folder of media): 1 new, 0 updated, 1 unchanged"),
        "{out}"
    );
    assert!(out.contains("transcribes audio and video"), "{out}");

    let text = sb.path("notes.txt");
    fs::write(&text, b"x").unwrap();
    let err = sb.fails(&["import", "--from", "media", text.to_str().unwrap()]);
    assert!(err.contains("is not a photo"), "{err}");
}

#[test]
fn photo_location_is_turned_off_per_space() {
    let sb = Sandbox::new();
    sb.ok(&["init", "work"]);
    let out = sb.ok(&["spaces", "photo-location", "work", "off"]);
    assert!(
        out.contains("no longer keep where they were taken"),
        "{out}"
    );
    let out = sb.ok(&["spaces", "photo-location", "work", "on"]);
    assert!(
        out.contains("keep where they were taken from now on"),
        "{out}"
    );
}

#[test]
fn storage_shows_the_sizes_and_large_imports_ask_first() {
    let sb = Sandbox::new();
    sb.ok(&["init", "work"]);
    let folder = sb.path("notes");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("plan.md"), "Ship it").unwrap();
    // A file no reader takes, that only counts for the size.
    let big = fs::File::create(folder.join("video.bin")).unwrap();
    big.set_len(2 * 1024 * 1024 * 1024).unwrap();
    let out = sb.ok(&["spaces", "storage", "work", "--warn-at", "1"]);
    assert!(out.contains("Imports ask first past 1 GB"), "{out}");
    let folder = folder.to_str().unwrap();
    let err = sb.fails(&["import", folder]);
    assert!(
        err.contains("--yes") && err.contains("limit of 1 GB"),
        "{err}"
    );
    assert!(!sb.ok(&["search", "Ship"]).contains("plan"));
    fs::remove_file(sb.path("notes").join("video.bin")).unwrap();
    sb.ok(&["import", folder]);

    let out = sb.ok(&["spaces", "storage", "work", "--json"]);
    let json: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(json["limits"]["warn_at"], 1024 * 1024 * 1024);
    assert!(json["kinds"]["notes"].as_u64().unwrap() > 0);
}
