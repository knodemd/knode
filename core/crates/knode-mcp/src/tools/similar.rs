//! The notes about the same topic as one just created, so the agent that wrote it updates the
//! older one instead of leaving two.

use std::collections::BTreeSet;

use knode_format::{
    DEFAULT_HYBRID_RESULTS, Node, NodeId, NodeSummary, SearchMode, TRANSCRIPT_KINDS, kinds,
    link_kinds,
};

use crate::backend::{Backend, BackendResult};
use crate::reach::Reached;

/// The most notes named.
const MOST: usize = 3;
/// How alike two titles must be, from 0 to 1: see [`alike`].
const ALIKE: f64 = 0.7;
/// Words that say nothing about the topic of a title, in English and Spanish.
const COMMON: &[&str] = &[
    "a", "about", "al", "an", "and", "as", "at", "by", "como", "con", "de", "del", "el", "en",
    "for", "from", "how", "in", "is", "it", "la", "las", "lo", "los", "no", "not", "o", "of", "on",
    "or", "para", "por", "que", "se", "sin", "sobre", "the", "to", "un", "una", "vs", "we", "with",
    "y",
];

/// Whether a node of this kind is a note somebody writes and updates. A transcript, a calendar
/// event, a project or a canvas is not one to merge a note into, and two people of a similar name
/// are two people.
fn is_written(kind: &str) -> bool {
    !TRANSCRIPT_KINDS.contains(&kind)
        && ![
            kinds::PROJECT,
            kinds::CANVAS,
            "event",
            "transcript",
            "person",
        ]
        .contains(&kind)
}

/// At most [`MOST`] notes of `home` on the topic of `node`, which was just created there. None
/// when the search fails: the note is saved, and this is only advice.
///
/// Search finds the candidates, by words and meaning, and the words of the titles decide. A
/// search by meaning always has a nearest note, and how near is near enough depends on the
/// model: without a threshold measured on real notes, distance alone would warn on most writes.
pub(super) fn similar_notes(home: &Reached<'_>, node: &Node) -> Vec<NodeSummary> {
    // An agent may save to a space it may not read: it is not told what is there.
    if !home.readable || !is_written(&node.kind) || words(&node.title).len() < 2 {
        return Vec::new();
    }
    find(home.backend, node).unwrap_or_default()
}

fn find(backend: &dyn Backend, node: &Node) -> BackendResult<Vec<NodeSummary>> {
    let found = backend.search(&node.title, SearchMode::Hybrid, DEFAULT_HYBRID_RESULTS)?;
    let mut close = found
        .hits
        .into_iter()
        .map(|hit| hit.node)
        .filter(|n| n.id != node.id && is_written(&n.kind) && alike(&node.title, &n.title))
        .peekable();
    if close.peek().is_none() {
        return Ok(Vec::new());
    }
    let own = projects_of(backend, &node.id)?;
    let mut similar = Vec::new();
    for other in close {
        // Projects have notes of the same name, such as "Release checklist", each its own.
        let theirs = projects_of(backend, &other.id)?;
        if own.is_empty() || theirs.is_empty() || !own.is_disjoint(&theirs) {
            similar.push(other);
            if similar.len() == MOST {
                break;
            }
        }
    }
    Ok(similar)
}

/// What a node is part of.
fn projects_of(backend: &dyn Backend, id: &NodeId) -> BackendResult<BTreeSet<NodeId>> {
    Ok(backend
        .links_from(id)?
        .into_iter()
        .filter(|l| l.kind == link_kinds::PART_OF)
        .map(|l| l.to)
        .collect())
}

/// Whether two titles name the same topic: they share at least two words, those are [`ALIKE`] of
/// the words of both (the Dice coefficient), and they do not carry different numbers.
///
/// At 0.7, titles of three words that differ in one ("Knode search design", "Knode sync design")
/// are two topics, and titles of four that differ in one, or where one adds a word to the other,
/// are the same.
fn alike(a: &str, b: &str) -> bool {
    let (a, b) = (words(a), words(b));
    // "Week 12" and "Week 13", or the notes of two days or versions, are a series.
    let (in_a, in_b) = (numbers(&a), numbers(&b));
    if !in_a.is_empty() && !in_b.is_empty() && in_a != in_b {
        return false;
    }
    let shared = a.intersection(&b).count();
    shared >= 2 && 2.0 * shared as f64 >= ALIKE * (a.len() + b.len()) as f64
}

/// The words of a title that say what it is about, in lower case, without a plural `s`.
fn words(title: &str) -> BTreeSet<String> {
    title
        .to_lowercase()
        // A point inside a word is part of it: v1.1, knode.md.
        .split(|c: char| !c.is_alphanumeric() && c != '.')
        .map(|w| w.trim_matches('.'))
        .filter(|w| !w.is_empty() && !COMMON.contains(w))
        .map(|w| match w.strip_suffix('s') {
            Some(one) if one.chars().count() > 2 && !one.ends_with('s') => one.to_string(),
            _ => w.to_string(),
        })
        .collect()
}

/// The words with a digit: dates, versions, numbers.
fn numbers(words: &BTreeSet<String>) -> BTreeSet<&String> {
    words
        .iter()
        .filter(|w| w.chars().any(|c| c.is_ascii_digit()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_notes_are_merged() {
        assert!(is_written(kinds::NOTE) && is_written("decision"));
        for kind in [
            "person",
            "event",
            "transcript",
            kinds::PROJECT,
            kinds::CONVERSATION,
        ] {
            assert!(!is_written(kind), "{kind}");
        }
    }

    #[test]
    fn titles_on_the_same_topic_are_alike() {
        for (a, b) in [
            ("Postgres backup plan", "Backup plan for Postgres"),
            (
                "Search ranking across spaces",
                "Search ranking across space",
            ),
            ("Release plan", "Release plan v1.1"),
            ("Release plan 2027", "The release plan for 2027"),
            (
                "Copias de seguridad del servidor",
                "Copia de seguridad: servidor",
            ),
        ] {
            assert!(alike(a, b), "{a} / {b}");
            assert!(alike(b, a), "{b} / {a}");
        }
    }

    #[test]
    fn other_topics_are_not_alike() {
        for (a, b) in [
            // One word in common, however short the titles.
            ("Roadmap", "Roadmap"),
            ("Knode", "Knode roadmap"),
            ("Knode search design", "Knode sync design"),
            (
                "Acme: architecture decisions",
                "Knode: architecture decisions",
            ),
            // A series.
            ("Weekly review 2026-12-01", "Weekly review 2026-12-08"),
            ("Release notes v1.0", "Release notes v1.1"),
            // Only common words.
            ("How to do it", "How to be it"),
            ("", ""),
        ] {
            assert!(!alike(a, b), "{a} / {b}");
        }
    }
}
