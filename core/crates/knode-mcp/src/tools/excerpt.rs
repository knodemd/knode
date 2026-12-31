//! Bounded body retrieval, without unbounded links, attachments or duplicate-title lists.
use knode_format::NodeId;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Outcome, ToolDefinition, ToolOutput};
use crate::backend::Backend;

mod find;

const DEFAULT_CHARS: usize = 2_000;
const MAX_CHARS: usize = 8_000;
/// How much of the text before a place found is shown, at most.
const LEAD_CHARS: usize = 200;

pub(super) fn definition() -> ToolDefinition {
    ToolDefinition {
        name: "read_excerpt",
        title: "Read part of a node",
        description: "Read a bounded range of a note's Markdown body by node id. Start with the id from search and start=0, or with find to go straight to the place some words are about; continue with next_start and the returned snapshot. Offsets count Unicode scalar values, not bytes or tokens. A changed snapshot is rejected: restart at zero. The excerpt omits links and other metadata; use read_node when you need the complete note or before rewriting it. Partial text may omit qualifications: read surrounding ranges as needed. This is not a token or billing guarantee.",
        input_schema: json!({
            "type": "object", "properties": {
                "id": {"type":"string"},
                "start": {"type":"integer", "minimum":0, "default":0},
                "max_chars": {"type":"integer", "minimum":1, "maximum":MAX_CHARS, "default":DEFAULT_CHARS},
                "find": {"type":"string", "description":"Words to look for, or the snippet from search. The excerpt starts a little before the first place at or after start that matches best: the exact words, or else most of them close together. For the next place, repeat with start=match.next and the snapshot."},
                "snapshot": {"type":"string", "description":"Required when start is nonzero; use the previous read_excerpt snapshot, not a write_node version."}
            }, "required":["id"], "additionalProperties":false
        }),
        output_schema: json!({
            "type":"object", "properties": {
                "id":{"type":"string"}, "title":{"type":"string"},
                "text":{"type":"string"}, "snapshot":{"type":"string"},
                "start":{"type":"integer"}, "end":{"type":"integer"},
                "total_chars":{"type":"integer"}, "next_start":{"type":["integer","null"]},
                "partial":{"type":"boolean"},
                "match": {
                    "type":["object","null"],
                    "description":"With find: the place found, or null if there is none at or after start (text is then empty).",
                    "properties": {
                        "start":{"type":"integer"}, "end":{"type":"integer"},
                        "exact":{"type":"boolean", "description":"The words are there as given, in order."},
                        "words":{"type":"integer", "description":"How many of the words looked for are there."},
                        "of":{"type":"integer", "description":"How many different words were looked for."},
                        "others":{"type":"integer", "description":"How many other places of the note match as well."},
                        "next":{"type":["integer","null"], "description":"Where the next one after this excerpt starts."}
                    },
                    "required":["start","end","exact","words","of","others","next"]
                }
            }, "required":["id","title","text","snapshot","start","end","total_chars","next_start","partial"]
        }),
        read_only: true,
        idempotent: true,
        destructive: false,
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Args {
    id: String,
    #[serde(default)]
    start: usize,
    max_chars: Option<usize>,
    snapshot: Option<String>,
    find: Option<String>,
}

pub(super) fn read<B: Backend + ?Sized>(backend: &B, args: Args) -> Outcome {
    let limit = args.max_chars.unwrap_or(DEFAULT_CHARS);
    if !(1..=MAX_CHARS).contains(&limit) {
        return Err(ToolOutput::error("max_chars must be between 1 and 8000."));
    }
    if args.start > 0 && args.snapshot.is_none() {
        return Err(ToolOutput::error(
            "Pass the previous snapshot to continue, or restart at start=0.",
        ));
    }
    let id = NodeId::parse(&args.id)
        .map_err(|_| ToolOutput::error("Pass a valid node id from search."))?;
    let node = backend
        .get_node(&id)?
        .ok_or_else(|| ToolOutput::error("Node not found. Use search to find it."))?;
    let doc = backend.open_body(&id)?.ok_or_else(|| {
        ToolOutput::error("This backend cannot provide a versioned excerpt. Use read_node.")
    })?;
    if args.snapshot.as_ref().is_some_and(|v| v != &doc.version) {
        return Err(ToolOutput::error(
            "The note changed since that snapshot. Restart at start=0; do not concatenate ranges from different snapshots.",
        ));
    }
    let total = doc.text.chars().count();
    if args.start > total {
        return Err(ToolOutput::error(
            "start is beyond the end of the note. Restart at start=0.",
        ));
    }
    // Titles are user data too; do not let an oversized title defeat the response bound.
    let title: String = node.title.chars().take(160).collect();
    let sought = args.find.filter(|words| !words.trim().is_empty());
    let found = sought.map(|words| find::find(&doc.text, &words));
    let place = found.as_ref().and_then(|found| {
        let at = found.places.iter().position(|p| p.start >= args.start)?;
        Some((found, at))
    });
    let (start, limit) = match (&found, place) {
        (None, _) => (args.start, limit),
        (Some(found), Some((_, at))) => (before(&doc.text, found.places[at].start, limit), limit),
        (Some(_), None) => (args.start, 0),
    };
    let text: String = doc.text.chars().skip(start).take(limit).collect();
    let end = start + text.chars().count();
    let next = (end < total).then_some(end);
    let partial = start > 0 || end < total;

    let mut structured = json!({
        "id":id.to_string(), "title":title, "text":text, "snapshot":doc.version,
        "start":start, "end":end, "total_chars":total, "next_start":next, "partial":partial
    });
    if let (Some(found), None) = (&found, place) {
        structured["match"] = Value::Null;
        let why = not_found(found, args.start);
        let rendered = format!("# {title}\n\n{why}\n\n---\nSnapshot: {}\n", doc.version);
        return Ok(ToolOutput::ok(rendered, structured));
    }
    let mut matched = String::new();
    if let Some((found, at)) = place {
        let here = found.places[at];
        let others = found.places.len() - 1;
        // Places this excerpt already shows are not worth another call.
        let onward = found.places[at + 1..]
            .iter()
            .find(|p| p.end > end)
            .map(|p| p.start);
        structured["match"] = json!({
            "start":here.start, "end":here.end, "exact":found.phrase,
            "words":found.words, "of":found.of, "others":others, "next":onward
        });
        let what = if found.phrase {
            "The words looked for are".to_owned()
        } else {
            format!(
                "Not there as given. The closest place has {} of the {} words,",
                found.words, found.of
            )
        };
        matched = format!(
            "{what} at {}..{}. Other places that match as well: {others}; next after this excerpt: {}.\n",
            here.start,
            here.end,
            onward.map_or_else(
                || "none".into(),
                |n| format!("{n} (repeat find with start={n} and the snapshot)")
            )
        );
    }
    let rendered = format!(
        "# {title}\n\n{text}\n\n---\n{matched}Range {start}..{end} of {total} characters; partial: {partial}. Next start: {}.\nSnapshot: {}\nUse the same snapshot to continue. This is a body excerpt, not a complete note; read_node includes links and is required before a full rewrite.\n",
        next.map_or_else(|| "none".into(), |n| n.to_string()),
        doc.version
    );
    Ok(ToolOutput::ok(rendered, structured))
}

/// Where an excerpt that shows the place at `at` starts: a little before, at the start of a line
/// or of a word if there is one.
fn before(text: &str, at: usize, limit: usize) -> usize {
    let from = at.saturating_sub(LEAD_CHARS.min(limit / 4));
    if from == 0 {
        return 0;
    }
    // From the character before, which may be the end of a line.
    let lead: Vec<char> = text.chars().skip(from - 1).take(at + 1 - from).collect();
    let cut = lead
        .iter()
        .position(|c| *c == '\n')
        .or_else(|| lead.iter().position(|c| c.is_whitespace()));
    from + cut.unwrap_or(0)
}

fn not_found(found: &find::Found, start: usize) -> String {
    if found.of == 0 {
        "find has no letters or numbers to look for. Pass some words.".into()
    } else if found.places.is_empty() {
        "None of the words is in the text of this note. Search may have found it by its title or by its meaning: try other words, or read it from start=0 without find.".into()
    } else {
        format!(
            "No place at or after {start} matches. Before it: {}, the first at {}.",
            found.places.len(),
            found.places[0].start
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::DirectBackend;
    use crate::tools::{call, definitions};
    use knode_format::{NewNode, Provenance, Space};

    fn invoke(backend: &DirectBackend, args: Value) -> ToolOutput {
        call(
            backend,
            "excerpt-test",
            "read_excerpt",
            args.as_object().unwrap().clone(),
        )
        .unwrap()
    }
    #[test]
    fn unicode_pages_reassemble_exactly_and_stale_snapshots_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let mut space = Space::create(dir.path().join("Test.knode"), "Test").unwrap();
        let body =
            "á🦀e\u{301}\r\n# Context\nOriginal decision.\n# Qualification\nOnly for a demo.";
        let node = space
            .create_node(NewNode::note("Demo", body), &Provenance::person("Tester"))
            .unwrap();
        let backend = DirectBackend::from_space(space);
        let mut start = 0;
        let mut snapshot = None;
        let mut restored = String::new();
        loop {
            let result = invoke(
                &backend,
                json!({"id":node.id.to_string(),"start":start,"max_chars":3,"snapshot":snapshot}),
            );
            assert!(!result.is_error, "{}", result.text);
            let data = result.structured.unwrap();
            restored.push_str(data["text"].as_str().unwrap());
            snapshot = Some(data["snapshot"].as_str().unwrap().to_owned());
            if data["next_start"].is_null() {
                break;
            }
            start = data["next_start"].as_u64().unwrap();
        }
        assert_eq!(restored, body);
        let write = call(
            &backend,
            "excerpt-test",
            "write_node",
            json!({"id":node.id.to_string(),"body":"changed"})
                .as_object()
                .unwrap()
                .clone(),
        )
        .unwrap();
        assert!(!write.is_error);
        let stale = invoke(
            &backend,
            json!({"id":node.id.to_string(),"start":1,"snapshot":snapshot}),
        );
        assert!(stale.is_error);
        assert!(stale.text.contains("changed"));
    }
    fn note(body: &str) -> (tempfile::TempDir, DirectBackend, String) {
        let dir = tempfile::tempdir().unwrap();
        let mut space = Space::create(dir.path().join("Test.knode"), "Test").unwrap();
        let node = space
            .create_node(NewNode::note("Chat", body), &Provenance::person("Tester"))
            .unwrap();
        (dir, DirectBackend::from_space(space), node.id.to_string())
    }

    fn slice(text: &str, range: &Value) -> String {
        let at = |key: &str| usize::try_from(range[key].as_u64().unwrap()).unwrap();
        let (start, end) = (at("start"), at("end"));
        text.chars().skip(start).take(end - start).collect()
    }

    #[test]
    fn the_snippet_of_a_search_leads_to_its_place_in_a_long_conversation() {
        let filler = "## Agent\n\nAnother día 🦀 of work on the thing.\n\n".repeat(8_000);
        let place = "We **agreed** with [the supplier](https://example.com/a) that *cancelación* takes `30` days";
        let body = format!("{filler}## Person\n\n{place}.\n\n{filler}");
        let (_dir, backend, id) = note(&body);
        let search = call(
            &backend,
            "excerpt-test",
            "search",
            json!({"query":"supplier cancelacion","mode":"words"})
                .as_object()
                .unwrap()
                .clone(),
        )
        .unwrap();
        let snippet = search.structured.unwrap()["hits"][0]["snippet"].clone();
        assert!(snippet.as_str().unwrap().contains("**"), "{snippet}");

        let started = std::time::Instant::now();
        let out = invoke(&backend, json!({"id":id,"find":snippet}));
        assert!(started.elapsed().as_secs() < 10);
        assert!(!out.is_error, "{}", out.text);
        assert!(out.text.len() < 4_000);
        let data = out.structured.unwrap();
        let schema = definition().output_schema;
        assert!(crate::tools::tests::conforms(&schema, &data), "{data:#}");
        assert!(data["text"].as_str().unwrap().contains(place), "{data:#}");
        assert_eq!(slice(&body, &data), data["text"].as_str().unwrap());
        assert!(data["match"]["start"].as_u64() >= data["start"].as_u64());

        // It goes on from there as from any other excerpt.
        let on = invoke(
            &backend,
            json!({"id":id,"start":data["next_start"],"snapshot":data["snapshot"]}),
        );
        assert!(!on.is_error, "{}", on.text);
        assert!(on.structured.unwrap().get("match").is_none());
    }

    #[test]
    fn find_jumps_from_place_to_place_and_says_when_there_are_no_more() {
        let gap = "nothing here\n".repeat(300);
        let body = format!("{gap}The Budget is 10.\n{gap}budget again, budget twice\n{gap}");
        let (_dir, backend, id) = note(&body);
        let first = invoke(&backend, json!({"id":id,"find":"búdget"}));
        let data = first.structured.unwrap();
        assert_eq!(slice(&body, &data["match"]), "Budget");
        assert_eq!(data["match"]["others"], 2);
        assert_eq!(data["match"]["exact"], true);
        let next = &data["match"]["next"];
        assert!(
            first.text.contains(&format!("start={next}")),
            "{}",
            first.text
        );

        let again = |start: &Value| {
            let args = json!({"id":id,"find":"búdget","start":start,"snapshot":data["snapshot"]});
            invoke(&backend, args)
        };
        let second = again(next).structured.unwrap();
        assert_eq!(second["match"]["start"], *next);
        // The third is already in this excerpt.
        assert_eq!(second["match"]["next"], Value::Null);

        let none = again(&second["end"]);
        assert!(!none.is_error);
        assert!(none.text.contains("Before it: 3"), "{}", none.text);
        assert_eq!(none.structured.unwrap()["match"], Value::Null);
        // Going on still needs the snapshot.
        assert!(invoke(&backend, json!({"id":id,"find":"budget","start":next})).is_error);
    }

    #[test]
    fn words_that_are_not_there_are_an_answer() {
        let (_dir, backend, id) = note("Some text.");
        for (find, says) in [("zebra", "None of the words"), ("… ** …", "no letters")] {
            let out = invoke(&backend, json!({"id":id,"find":find}));
            assert!(!out.is_error);
            assert!(out.text.contains(says), "{}", out.text);
            let data = out.structured.unwrap();
            let schema = definition().output_schema;
            assert!(crate::tools::tests::conforms(&schema, &data), "{data:#}");
            assert_eq!(data["match"], Value::Null);
            assert_eq!(data["text"], "");
        }
        let out = invoke(&backend, json!({"id":id,"find":"  "}));
        assert_eq!(out.structured.unwrap()["text"], "Some text.");
        // A small excerpt still shows the place.
        let out = invoke(&backend, json!({"id":id,"find":"text","max_chars":5}));
        assert_eq!(out.structured.unwrap()["text"], "text.");
    }

    #[test]
    fn bounds_empty_notes_and_missing_continuation_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let mut space = Space::create(dir.path().join("Test.knode"), "Test").unwrap();
        let empty = space
            .create_node(NewNode::note("Empty", ""), &Provenance::person("Tester"))
            .unwrap();
        let long = space
            .create_node(
                NewNode::note("Long", "x".repeat(100_000)),
                &Provenance::person("Tester"),
            )
            .unwrap();
        let backend = DirectBackend::from_space(space);
        let r = invoke(&backend, json!({"id":empty.id.to_string()}));
        assert!(!r.is_error, "{}", r.text);
        assert_eq!(r.structured.unwrap()["next_start"], Value::Null);
        for args in [
            json!({"id":long.id.to_string(),"max_chars":0}),
            json!({"id":long.id.to_string(),"max_chars":8001}),
            json!({"id":long.id.to_string(),"start":1}),
        ] {
            assert!(invoke(&backend, args).is_error);
        }
        let r = invoke(&backend, json!({"id":long.id.to_string()}));
        assert_eq!(
            r.structured.as_ref().unwrap()["text"]
                .as_str()
                .unwrap()
                .len(),
            2000
        );
        assert!(r.text.len() < 4000);
        let excerpt_bytes = r.text.len()
            + serde_json::to_vec(r.structured.as_ref().unwrap())
                .unwrap()
                .len();
        let full = call(
            &backend,
            "excerpt-test",
            "read_node",
            json!({"id":long.id.to_string()})
                .as_object()
                .unwrap()
                .clone(),
        )
        .unwrap();
        let full_bytes = full.text.len()
            + serde_json::to_vec(full.structured.as_ref().unwrap())
                .unwrap()
                .len();
        assert!(excerpt_bytes < 8_000);
        assert!(full_bytes > 200_000);
        // ASCII fixture: transport bytes only, not provider tokens or measured billing.
        eprintln!(
            "100k-character fixture: full response {full_bytes} bytes; excerpt {excerpt_bytes} bytes (text + structured content)"
        );

        assert!(
            definitions()
                .iter()
                .any(|d| d.name == "read_excerpt" && d.read_only)
        );
    }
}
