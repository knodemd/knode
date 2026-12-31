//! Finds in a long text the place some words are about, in one pass over the text.
//!
//! Words are compared as search does: without case or accents, and without what is not a letter
//! or a number. So the snippet of a search, plain text with `**` and `…`, is found in the
//! Markdown it came from.
use std::collections::HashSet;

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

/// The words looked for are the bits of a `u64`. A snippet has fewer.
const MAX_WORDS: usize = 64;
/// From this length a word also finds those it starts: `invoice`, `invoices`.
const PREFIX_CHARS: usize = 3;

/// A passage that matches, in characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Place {
    pub start: usize,
    pub end: usize,
}

/// The places that match best, all equally, in the order of the text.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Found {
    /// Without overlaps. Empty if no word is in the text.
    pub places: Vec<Place>,
    /// How many different words each place has.
    pub words: usize,
    /// How many different words were looked for.
    pub of: usize,
    /// Whether the places have all the words, in order and with no other between them.
    pub phrase: bool,
}

/// A word of the text that is one of those looked for: a bit for each it matches.
struct Hit {
    place: Place,
    mask: u64,
}

pub(super) fn find(text: &str, find: &str) -> Found {
    let mut sought: Vec<String> = Vec::new();
    words(find, |word, _| {
        if sought.len() < MAX_WORDS {
            sought.push(word.to_owned());
        }
    });
    let mut seen = HashSet::new();
    // The first time each word appears: a repeated word counts once, except in the phrase.
    let distinct = bits(&sought, |word| seen.insert(word.to_owned()));
    let of = distinct.count_ones() as usize;
    let mut found = Found {
        places: Vec::new(),
        words: of,
        of,
        phrase: true,
    };
    if sought.is_empty() {
        return found;
    }
    let prefixes = bits(&sought, |word| word.chars().count() >= PREFIX_CHARS);

    let last = 1_u64 << (sought.len() - 1);
    let mut total = 0_usize;
    let mut hits: Vec<Hit> = Vec::new();
    // Bit i: the words up to here are the first i + 1 looked for.
    let mut run = 0_u64;
    words(text, |word, place| {
        total += 1;
        let mut mask = 0;
        for (i, wanted) in sought.iter().enumerate() {
            if word.starts_with(wanted.as_str())
                && (word.len() == wanted.len() || prefixes & (1 << i) != 0)
            {
                mask |= 1 << i;
            }
        }
        run = ((run << 1) | 1) & mask;
        if mask != 0 {
            hits.push(Hit { place, mask });
        }
        if run & last != 0 {
            // Every word of the phrase is a hit, so it starts that many hits back.
            let start = hits[hits.len() - sought.len()].place.start;
            push(&mut found.places, Place { start, ..place });
        }
    });
    if !found.places.is_empty() {
        return found;
    }

    found.phrase = false;
    let (places, mask) = closest(&hits, distinct, total, sought.len());
    found.places = places;
    found.words = mask.count_ones() as usize;
    found
}

/// The passages with most of the words close together, and the words of the first. A word that is
/// rare in the text counts more than one that is everywhere.
fn closest(hits: &[Hit], distinct: u64, total: usize, sought: usize) -> (Vec<Place>, u64) {
    let span = (sought * 40).clamp(200, 1_000);
    let mut counts = [0_usize; MAX_WORDS];
    for hit in hits {
        each(hit.mask & distinct, |i| counts[i] += 1);
    }
    #[allow(clippy::cast_precision_loss)]
    let weights = counts.map(|n| (total as f64 / n.max(1) as f64).ln_1p());

    let mut places = Vec::new();
    let (mut best, mut best_mask) = (0.0, 0);
    let mut inside = [0_usize; MAX_WORDS];
    let (mut left, mut mask) = (0, 0_u64);
    for hit in hits {
        each(hit.mask & distinct, |i| inside[i] += 1);
        mask |= hit.mask & distinct;
        // Leave behind what is too far, and what the passage has again further on.
        loop {
            let first = &hits[left];
            let mut lost = 0;
            each(first.mask & distinct, |i| {
                if inside[i] == 1 {
                    lost |= 1 << i;
                }
            });
            if hit.place.end - first.place.start <= span && lost != 0 {
                break;
            }
            if std::ptr::eq(first, hit) {
                break;
            }
            each(first.mask & distinct, |i| inside[i] -= 1);
            mask &= !lost;
            left += 1;
        }
        let mut score = 0.0;
        each(mask, |i| score += weights[i]);
        if score > best {
            (best, best_mask) = (score, mask);
            places.clear();
        }
        if score >= best {
            let start = hits[left].place.start;
            push(&mut places, Place { start, ..hit.place });
        }
    }
    (places, best_mask)
}

/// Adds a place, unless it overlaps the last one.
fn push(places: &mut Vec<Place>, place: Place) {
    if places.last().is_none_or(|last| place.start >= last.end) {
        places.push(place);
    }
}

fn bits(words: &[String], mut is: impl FnMut(&str) -> bool) -> u64 {
    words
        .iter()
        .enumerate()
        .fold(0, |mask, (i, word)| mask | (u64::from(is(word)) << i))
}

fn each(mut mask: u64, mut run: impl FnMut(usize)) {
    while mask != 0 {
        run(mask.trailing_zeros() as usize);
        mask &= mask - 1;
    }
}

/// Runs `each` on every word of a text, without case or accents, and where it is.
fn words(text: &str, mut each: impl FnMut(&str, Place)) {
    let mut word = String::new();
    let mut place = Place { start: 0, end: 0 };
    // Chinese and Japanese put no spaces between words: each character is one.
    let mut alone = false;
    for (at, c) in text.chars().enumerate() {
        let mark = !c.is_ascii() && is_combining_mark(c);
        if !mark || word.is_empty() {
            let ideograph = is_ideograph(c);
            let letter = c.is_alphanumeric();
            if !word.is_empty() && (!letter || ideograph || alone) {
                each(&word, place);
                word.clear();
            }
            if !letter {
                continue;
            }
            alone = ideograph;
        }
        if word.is_empty() {
            place.start = at;
        }
        place.end = at + 1;
        if c.is_ascii() {
            word.push(c.to_ascii_lowercase());
        } else {
            word.extend(
                c.to_lowercase()
                    .nfd()
                    .filter(|c| !('\u{300}'..='\u{36f}').contains(c)),
            );
        }
    }
    if !word.is_empty() {
        each(&word, place);
    }
}

fn is_ideograph(c: char) -> bool {
    matches!(c, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}'
        | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{3ffff}')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(text: &str, sought: &str) -> Vec<String> {
        find(text, sought)
            .places
            .iter()
            .map(|p| text.chars().skip(p.start).take(p.end - p.start).collect())
            .collect()
    }

    #[test]
    fn a_phrase_ignores_case_accents_and_markup() {
        let text = "🦀 Un **Café\u{301}** con\nLECHE, y otro cafe con leche.";
        assert_eq!(
            texts(text, "…café **con** leche…"),
            ["Café\u{301}** con\nLECHE", "cafe con leche"]
        );
        assert!(find(text, "cafe con leche").phrase);
        assert_eq!(texts("the the plan", "the plan"), ["the plan"]);
        assert_eq!(texts("東京都の計画", "都の計"), ["都の計"]);
    }

    #[test]
    fn longer_words_find_those_they_start_and_short_ones_do_not() {
        assert_eq!(texts("ideas, id and invoices", "id"), ["id"]);
        assert_eq!(texts("ideas, id and invoices", "invoice"), ["invoices"]);
    }

    #[test]
    fn without_the_phrase_the_closest_words_win() {
        let far = "filler ".repeat(300);
        let text = format!(
            "The price of the plan. {far} The [price](https://example.com/a/b) we agreed was ten. {far} agreed"
        );
        let found = find(&text, "the price we agreed was ten");
        assert_eq!((found.words, found.of, found.phrase), (6, 6, false));
        assert_eq!(
            texts(&text, "the price we agreed was ten"),
            ["The [price](https://example.com/a/b) we agreed was ten"]
        );
        // A rare word counts more than several common ones.
        let text = format!("{}{far} zebra {far}", "it is what it is. ".repeat(50));
        assert_eq!(texts(&text, "what it zebra unicorn"), ["zebra"]);
    }

    #[test]
    fn nothing_to_find() {
        assert!(find("some text", "other words").places.is_empty());
        assert!(find("some text", "… ** …").places.is_empty());
        assert!(find("", "text").places.is_empty());
        assert_eq!(find("some text", "…").of, 0);
    }
}
