//! References to nodes of other spaces: `[[knode:<space id>/<node id>|text]]`.
//!
//! The body holds the two ids and the words the author wrote, never the title of the node or the
//! name of its space. Whoever shows a body decides which references its reader can follow and
//! passes the text through [`hide_references`], which leaves only the author's words of the rest.

use std::borrow::Cow;
use std::ops::Range;

use pulldown_cmark::{Event, LinkType, Parser, Tag, TagEnd};

use crate::{options, unescaped};

/// How the destination of a reference starts.
pub const REFERENCE_SCHEME: &str = "knode:";

/// What a reference without words of its own is shown as.
pub const NO_WORDS: &str = "…";

/// The length of an id: a ULID.
const ID_LEN: usize = 26;

/// A reference as it is written in a text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reference {
    /// The id of the space it points into, in upper case.
    pub space: String,
    /// The id of the node it points at, in upper case.
    pub node: String,
    /// The words the author wrote.
    pub text: String,
    /// Where it is, in bytes, from `[[` (or `![[`) to `]]`.
    pub range: Range<usize>,
}

/// The space id and the node id of a link destination, when it is a reference.
///
/// ```
/// let to = "knode:01JZWORK000000000000000000/01JZN0TE000000000000000000";
/// assert_eq!(
///     knode_md::reference_target(to),
///     Some(("01JZWORK000000000000000000".into(), "01JZN0TE000000000000000000".into()))
/// );
/// assert_eq!(knode_md::reference_target("Work: plan"), None);
/// ```
pub fn reference_target(destination: &str) -> Option<(String, String)> {
    let (space, node, rest) = ids(unescaped(destination.trim()))?;
    rest.trim().is_empty().then_some((space, node))
}

fn ids(text: &str) -> Option<(String, String, &str)> {
    let rest = text.trim_start().strip_prefix(REFERENCE_SCHEME)?;
    let (space, rest) = id(rest)?;
    let (node, rest) = id(rest.strip_prefix('/')?)?;
    Some((space, node, rest))
}

fn id(text: &str) -> Option<(String, &str)> {
    let id = text.get(..ID_LEN)?;
    id.bytes()
        .all(|b| b.is_ascii_alphanumeric())
        .then(|| (id.to_ascii_uppercase(), &text[ID_LEN..]))
}

/// Every reference written in `text`, wherever it is: in Markdown, in code, or inside other text
/// such as the JSON of a canvas. For the links of a body use [`body_references`].
pub fn all_references(text: &str) -> Vec<Reference> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(open) = text[at..].find("[[").map(|i| at + i) {
        // `[[[` opens at its last two brackets.
        at = open + 1;
        let inner = open + 2;
        let Some((space, node, rest)) = ids(&text[inner..]) else {
            continue;
        };
        // The bar of a link in a table is escaped, once or more in quoted text.
        let words = rest.trim_start().trim_start_matches('\\');
        let (shown, end) = if let Some(words) = words.strip_prefix('|') {
            let from = text.len() - words.len();
            let Some(close) = text[from..].find("]]") else {
                continue;
            };
            (text[from..from + close].trim(), from + close + 2)
        } else if let Some(left) = rest.trim_start().strip_prefix("]]") {
            ("", text.len() - left.len())
        } else {
            continue;
        };
        let start = match text[..open].ends_with('!') {
            true => open - 1,
            false => open,
        };
        out.push(Reference {
            space,
            node,
            text: match shown {
                "" => NO_WORDS.to_owned(),
                shown => shown.to_owned(),
            },
            range: start..end,
        });
        at = end;
    }
    out
}

/// The references a body makes: those of [`all_references`] that Markdown reads as links, so not
/// the ones inside code.
pub fn body_references(markdown: &str) -> Vec<Reference> {
    let all = all_references(markdown);
    if all.is_empty() {
        return all;
    }
    let links: Vec<Range<usize>> = wiki_ranges(markdown).map(|(_, range, _)| range).collect();
    all.into_iter()
        .filter(|r| links.iter().any(|l| l.end == r.range.end))
        .collect()
}

/// `text` with each reference for which `hidden` answers true as the author's words alone: no
/// link and no ids.
///
/// ```
/// let md = "See [[knode:01JZWORK000000000000000000/01JZN0TE000000000000000000|the plan]].";
/// assert_eq!(knode_md::hide_references(md, |_| true), "See the plan.");
/// assert_eq!(knode_md::hide_references(md, |_| false), md);
/// ```
pub fn hide_references(text: &str, mut hidden: impl FnMut(&Reference) -> bool) -> Cow<'_, str> {
    if !text.contains(REFERENCE_SCHEME) {
        return Cow::Borrowed(text);
    }
    let mut out = String::new();
    let mut last = 0;
    for reference in all_references(text) {
        if hidden(&reference) {
            out.push_str(&text[last..reference.range.start]);
            out.push_str(&reference.text);
            last = reference.range.end;
        }
    }
    if last == 0 {
        return Cow::Borrowed(text);
    }
    out.push_str(&text[last..]);
    Cow::Owned(out)
}

/// A reference written as `[[knode:<space>/<node>|text]]`.
pub fn reference_to(space: &str, node: &str, text: &str) -> String {
    let text = text
        .replace("]]", "] ]")
        .replace("[[", "[ [")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    format!("[[{REFERENCE_SCHEME}{space}/{node}|{text}]]")
}

/// A `[[link]]` that may name a node of another space: it has a colon and is no reference yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypedReference {
    /// What is before the bar, as typed.
    pub destination: String,
    /// What is after the bar, as typed.
    pub text: Option<String>,
    /// Where the link is, in bytes.
    range: Range<usize>,
    in_table: bool,
}

impl TypedReference {
    /// The ways to read the destination as a space and a title: at each colon, since both names
    /// may have one.
    pub fn readings(&self) -> Vec<(&str, &str)> {
        self.destination
            .match_indices(':')
            .map(|(i, _)| {
                (
                    self.destination[..i].trim(),
                    self.destination[i + 1..].trim(),
                )
            })
            .filter(|(space, title)| !space.is_empty() && !title.is_empty())
            .collect()
    }
}

/// The links of `markdown` that may name a node of another space.
pub fn typed_references(markdown: &str) -> Vec<TypedReference> {
    if !markdown.contains("[[") || !markdown.contains(':') {
        return Vec::new();
    }
    wiki_ranges(markdown)
        .filter_map(|(dest, range, in_table)| {
            let destination = unescaped(&dest).trim().to_owned();
            if !destination.contains(':') || reference_target(&destination).is_some() {
                return None;
            }
            let written = markdown.get(range.clone())?;
            let open = written.find("[[")? + 2;
            let inner = written.get(open..written.len().checked_sub(2)?)?;
            let text = inner
                .get(dest.len()..)?
                .strip_prefix('|')
                .map(|t| t.trim().to_owned())
                .filter(|t| !t.is_empty());
            Some(TypedReference {
                destination,
                text,
                range,
                in_table,
            })
        })
        .collect()
}

/// `markdown` with each typed reference that `resolve` finds stored by id. `resolve` answers the
/// space id, the node id and the part of the destination that is the title as typed, which is the
/// text when the author wrote none.
pub fn store_references(
    markdown: &str,
    mut resolve: impl FnMut(&TypedReference) -> Option<(String, String, String)>,
) -> String {
    let mut out = String::with_capacity(markdown.len());
    let mut last = 0;
    for typed in typed_references(markdown) {
        let Some((space, node, title)) = resolve(&typed) else {
            continue;
        };
        let mut link = reference_to(&space, &node, typed.text.as_deref().unwrap_or(&title));
        if typed.in_table {
            link = link.replacen('|', "\\|", 1);
        }
        out.push_str(&markdown[last..typed.range.start]);
        out.push_str(&link);
        last = typed.range.end;
    }
    out.push_str(&markdown[last..]);
    out
}

/// The `[[links]]` of a body: destination as written, range, and whether it is in a table.
fn wiki_ranges(markdown: &str) -> impl Iterator<Item = (String, Range<usize>, bool)> + '_ {
    let mut table = false;
    Parser::new_ext(markdown, options())
        .into_offset_iter()
        .filter_map(move |(event, range)| match event {
            Event::Start(Tag::Table(_)) => {
                table = true;
                None
            }
            Event::End(TagEnd::Table) => {
                table = false;
                None
            }
            Event::Start(
                Tag::Link {
                    link_type: LinkType::WikiLink { .. },
                    dest_url,
                    ..
                }
                | Tag::Image {
                    link_type: LinkType::WikiLink { .. },
                    dest_url,
                    ..
                },
            ) => Some((dest_url.into_string(), range, table)),
            _ => None,
        })
}

/// How much of the text around a reference is compared to find it again.
const CONTEXT: usize = 200;

/// The new text of a writer who was shown `base` without some of its references, with those
/// references put back.
///
/// Such a writer read only the author's words, so its text has them too. Wherever they are still
/// there, by what is around them, they are the reference they were: a rewrite never destroys a
/// link its writer could not see.
pub fn keep_references(
    base: &str,
    new: &str,
    mut hidden: impl FnMut(&Reference) -> bool,
) -> String {
    let kept: Vec<Reference> = all_references(base)
        .into_iter()
        .filter(|r| hidden(r))
        .collect();
    if kept.is_empty() {
        return new.to_owned();
    }
    let is_kept = |r: &Reference| kept.iter().any(|k| k.space == r.space && k.node == r.node);
    // What the writer was shown, and where each hidden reference was in it.
    let mut shown = String::new();
    let mut places = Vec::new();
    let mut last = 0;
    for reference in &kept {
        shown.push_str(&base[last..reference.range.start]);
        places.push(shown.len());
        shown.push_str(&reference.text);
        last = reference.range.end;
    }
    shown.push_str(&base[last..]);
    let new = hide_references(new, is_kept);

    let mut found: Vec<(Range<usize>, &str)> = Vec::new();
    for (reference, &place) in kept.iter().zip(&places) {
        let words = reference.text.as_str();
        let was: Vec<usize> = shown.match_indices(words).map(|(i, _)| i).collect();
        let best = new
            .match_indices(words)
            .map(|(i, _)| i..i + words.len())
            .filter(|at| !inside_link(&new, at) && found.iter().all(|(f, _)| !overlap(f, at)))
            .filter_map(|at| {
                let score = |from: usize| alike(&shown, from, &new, at.start, words.len());
                let here = score(place);
                // The same words elsewhere in the base may be what these are.
                let mine = was.iter().all(|&other| score(other) <= here);
                (mine && here > 0).then_some((here, at))
            })
            .max_by_key(|(score, at)| (*score, std::cmp::Reverse(at.start)));
        if let Some((_, at)) = best {
            found.push((at, &base[reference.range.clone()]));
        }
    }
    found.sort_by_key(|(at, _)| at.start);
    let mut out = String::with_capacity(new.len());
    let mut last = 0;
    for (at, written) in found {
        out.push_str(&new[last..at.start]);
        out.push_str(written);
        last = at.end;
    }
    out.push_str(&new[last..]);
    out
}

fn overlap(a: &Range<usize>, b: &Range<usize>) -> bool {
    a.start < b.end && b.start < a.end
}

/// Whether `at` is within a `[[link]]` of its line.
fn inside_link(text: &str, at: &Range<usize>) -> bool {
    let before = text[..at.start].rsplit('\n').next().unwrap_or("");
    match (before.rfind("[["), before.rfind("]]")) {
        (Some(open), close) if close.is_none_or(|close| close < open) => text[at.end..]
            .split('\n')
            .next()
            .is_some_and(|l| l.contains("]]")),
        _ => false,
    }
}

/// How much two places of two texts are alike: the characters equal before and after them, where
/// the start or the end of both texts counts as one. 0 when the words are part of a longer word
/// in only one of them.
fn alike(a: &str, at_a: usize, b: &str, at_b: usize, len: usize) -> usize {
    let (before_a, before_b) = (&a[..at_a], &b[..at_b]);
    let (after_a, after_b) = (&a[at_a + len..], &b[at_b + len..]);
    let glued = |s: &str, before: bool| {
        let c = if before {
            s.chars().next_back()
        } else {
            s.chars().next()
        };
        c.is_some_and(char::is_alphanumeric)
    };
    if (glued(before_b, true) && !glued(before_a, true))
        || (glued(after_b, false) && !glued(after_a, false))
    {
        return 0;
    }
    let same = |a: &mut dyn Iterator<Item = char>, b: &mut dyn Iterator<Item = char>| {
        let mut count = 0;
        loop {
            match (a.next(), b.next()) {
                (Some(x), Some(y)) if x == y && count < CONTEXT => count += 1,
                (None, None) => return count + 1,
                _ => return count,
            }
        }
    };
    1 + same(&mut before_a.chars().rev(), &mut before_b.chars().rev())
        + same(&mut after_a.chars(), &mut after_b.chars())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{extract, plain_text};

    const S: &str = "01JZWORK000000000000000000";
    const N: &str = "01JZN0TE000000000000000000";

    fn to(text: &str) -> String {
        reference_to(S, N, text)
    }

    #[test]
    fn hides_every_way_of_writing_one() {
        for written in [
            to("my take"),
            to("my take").replace('|', "\\|"),
            to("my take").replace('|', "\\\\|"),
            to("my take").replace('|', " | "),
            to("my take").to_lowercase(),
            format!("!{}", to("my take")),
        ] {
            assert_eq!(
                hide_references(&format!("a {written} b"), |_| true),
                "a my take b"
            );
        }
        let bare = format!("[[knode:{S}/{N}]]");
        assert_eq!(hide_references(&bare, |_| true), NO_WORDS);
        assert_eq!(plain_text(&bare), NO_WORDS);
        let code = format!("`{}`", to("my take"));
        assert_eq!(hide_references(&code, |_| true), "`my take`");
        assert_eq!(plain_text(&code), "my take");
        assert!(body_references(&code).is_empty());
        assert_eq!(all_references(&code).len(), 1);
        assert_eq!(
            hide_references(&format!("[[Plan]] [{}", to("x")), |_| true),
            "[[Plan]] [x"
        );
    }

    #[test]
    fn the_plain_text_has_only_the_words() {
        let read = extract(&format!("# Notes\n\nSee {} and [[Plan]].", to("my take")));
        assert_eq!(read.plain, "Notes\nSee my take and Plan.");
        let table = format!(
            "| a | b |\n|---|---|\n| {} | c |",
            to("x").replace('|', "\\|")
        );
        assert_eq!(plain_text(&table), "a b\nx c");
        assert_eq!(body_references(&table)[0].text, "x");
    }

    #[test]
    fn stores_what_is_typed_by_id() {
        let store = |md: &str| {
            store_references(md, |typed| {
                typed
                    .readings()
                    .into_iter()
                    .find(|(space, _)| *space == "Work")
                    .map(|(_, title)| (S.to_owned(), N.to_owned(), title.to_owned()))
            })
        };
        assert_eq!(
            store("See [[Work: Pricing]]."),
            format!("See {}.", to("Pricing"))
        );
        assert_eq!(store("[[Work:Pricing|that]]"), to("that"));
        assert_eq!(store("[[Work:A: B]]"), to("A: B"));
        assert_eq!(store("`[[Work:Pricing]]`"), "`[[Work:Pricing]]`");
        assert_eq!(store("[[Home:Pricing]]"), "[[Home:Pricing]]");
        assert_eq!(store(&to("Work:Pricing")), to("Work:Pricing"));
        let table = store("| a |\n|---|\n| [[Work:Pricing]] |\n| [[Work:Pricing\\|that]] |");
        assert_eq!(body_references(&table).len(), 2, "{table}");
        assert_eq!(plain_text(&table), "a\nPricing\nthat");
    }

    #[test]
    fn a_rewrite_keeps_what_its_writer_could_not_see() {
        let base = format!("# Plan\n\nWe follow {} here.\n\nThe end.", to("my take"));
        let keep = |new: &str| keep_references(&base, new, |_| true);
        assert_eq!(keep("# Plan\n\nWe follow my take here.\n\nThe end."), base);
        assert_eq!(
            keep("Intro.\n\n# Plan\n\nWe follow my take here, now.\n\nMy take: my take2"),
            format!(
                "Intro.\n\n# Plan\n\nWe follow {} here, now.\n\nMy take: my take2",
                to("my take")
            )
        );
        assert_eq!(keep("# Plan\n\nGone."), "# Plan\n\nGone.");
        // Read when it could still be followed, or linked to something else.
        assert_eq!(keep(&base), base);
        assert_eq!(
            keep("We follow [[my take]] here."),
            "We follow [[my take]] here."
        );

        // The same words, linked and not: only the link comes back.
        let base = format!("one here.\n\n{} there.", to("one"));
        assert_eq!(
            keep_references(&base, "one here.\n\none there.", |_| true),
            base
        );
        assert_eq!(keep_references(&base, "one here.", |_| true), "one here.");
        // Nothing hidden, nothing touched.
        assert_eq!(keep_references(&base, "one", |_| false), "one");
    }
}
