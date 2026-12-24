//! Merging two versions of a body that started from the same one, line by line.
//!
//! It is for the writers that hold a whole body for a while, such as the editor of the iPhone app:
//! what was written to the node meanwhile (the link to a transcript, the minutes of a meeting, a
//! change from another device) must not leave with their next save. Where the documents of
//! `knode-sync` are in use they merge better, letter by letter.

use std::ops::Range;

/// Past this many cells the middle of a comparison counts as one change, to bound its time.
const MAX_CELLS: usize = 4_000_000;

/// Lines `base` of the first version became lines `new` of the other.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Hunk {
    base: Range<usize>,
    new: Range<usize>,
}

/// The body with the changes of both `mine` and `theirs` over `base`.
///
/// Where both changed the same lines, both stay: `mine` first and then the lines of `theirs` it
/// does not have. No line with text that either of them wrote is ever left out.
pub(crate) fn merge(base: &str, mine: &str, theirs: &str) -> String {
    if theirs == base || mine == theirs {
        return mine.to_owned();
    }
    if mine == base {
        return theirs.to_owned();
    }
    let (base, mine, theirs) = (lines(base), lines(mine), lines(theirs));
    let ours = hunks(&base, &mine);
    let others = hunks(&base, &theirs);
    let mut out: Vec<&str> = Vec::new();
    let (mut at, mut i, mut j) = (0, 0, 0);
    while i < ours.len() || j < others.len() {
        let start = [ours.get(i), others.get(j)]
            .into_iter()
            .flatten()
            .map(|h| h.base.start)
            .min()
            .unwrap_or(base.len());
        out.extend(&base[at..start]);
        // Changes to the same lines, or additions at the same place, are one stretch.
        let (first_i, first_j, mut end) = (i, j, start);
        let joins = |h: &Hunk, end: usize| {
            h.base.start < end || (h.base.is_empty() && h.base.start == start && end == start)
        };
        loop {
            let first = i == first_i && j == first_j;
            if let Some(h) = ours
                .get(i)
                .filter(|h| joins(h, end) || (first && h.base.start == start))
            {
                end = end.max(h.base.end);
                i += 1;
            } else if let Some(h) = others
                .get(j)
                .filter(|h| joins(h, end) || (first && h.base.start == start))
            {
                end = end.max(h.base.end);
                j += 1;
            } else {
                break;
            }
        }
        let ours = side(&base, &mine, &ours[first_i..i], start..end);
        let others = side(&base, &theirs, &others[first_j..j], start..end);
        if first_j == j {
            out.extend(ours);
        } else if first_i == i {
            out.extend(others);
        } else {
            let known = &base[start..end];
            let mut added = Vec::new();
            let mut gap = false;
            for line in others {
                if line.trim().is_empty() {
                    gap = true;
                } else if !known.contains(&line) && !ours.contains(&line) {
                    if gap {
                        added.push("");
                    }
                    gap = false;
                    added.push(line);
                }
            }
            out.extend(ours);
            out.extend(added);
        }
        at = end;
    }
    out.extend(&base[at..]);
    out.join("\n")
}

fn lines(text: &str) -> Vec<&str> {
    text.split('\n').collect()
}

/// What one version has for the lines `range` of the base.
fn side<'a>(
    base: &[&'a str],
    new: &[&'a str],
    hunks: &[Hunk],
    range: Range<usize>,
) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut at = range.start;
    for hunk in hunks {
        out.extend(&base[at..hunk.base.start]);
        out.extend(&new[hunk.new.clone()]);
        at = hunk.base.end;
    }
    out.extend(&base[at..range.end]);
    out
}

fn hunks(base: &[&str], new: &[&str]) -> Vec<Hunk> {
    let head = base.iter().zip(new).take_while(|(a, b)| a == b).count();
    let tail = base[head..]
        .iter()
        .rev()
        .zip(new[head..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let (a, b) = (&base[head..base.len() - tail], &new[head..new.len() - tail]);
    if a.is_empty() && b.is_empty() {
        return Vec::new();
    }
    if a.is_empty() || b.is_empty() || a.len().saturating_mul(b.len()) > MAX_CELLS {
        return vec![Hunk {
            base: head..head + a.len(),
            new: head..head + b.len(),
        }];
    }
    // The longest common subsequence, from the end so it is read forwards.
    let width = b.len() + 1;
    let mut table = vec![0u32; (a.len() + 1) * width];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            table[i * width + j] = if a[i] == b[j] {
                table[(i + 1) * width + j + 1] + 1
            } else {
                table[(i + 1) * width + j].max(table[i * width + j + 1])
            };
        }
    }
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        let (from_i, from_j) = (i, j);
        while (i < a.len() || j < b.len()) && !(i < a.len() && j < b.len() && a[i] == b[j]) {
            if j == b.len()
                || (i < a.len() && table[(i + 1) * width + j] >= table[i * width + j + 1])
            {
                i += 1;
            } else {
                j += 1;
            }
        }
        if i > from_i || j > from_j {
            out.push(Hunk {
                base: head + from_i..head + i,
                new: head + from_j..head + j,
            });
        }
        while i < a.len() && j < b.len() && a[i] == b[j] {
            i += 1;
            j += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::merge;

    #[test]
    fn one_side_alone_is_taken_as_it_is() {
        assert_eq!(merge("a\nb", "a\nb", "a\nc"), "a\nc");
        assert_eq!(merge("a\nb", "x\nb", "a\nb"), "x\nb");
        assert_eq!(merge("a\nb", "x", "x"), "x");
        assert_eq!(merge("", "", ""), "");
    }

    #[test]
    fn changes_in_different_places_are_both_kept() {
        assert_eq!(
            merge(
                "one\ntwo\nthree\nfour",
                "ONE\ntwo\nthree\nfour",
                "one\ntwo\nthree\nfour\nfive"
            ),
            "ONE\ntwo\nthree\nfour\nfive"
        );
        // A line one side took out stays out when the other did not touch it.
        assert_eq!(
            merge("a\nb\nc\nd", "a\nc\nd", "a\nb\nc\nd\ne"),
            "a\nc\nd\ne"
        );
    }

    #[test]
    fn text_added_at_the_same_place_by_both_stays() {
        assert_eq!(
            merge(
                "![[a.m4a]]",
                "![[a.m4a]]\nmy own words",
                "![[a.m4a]]\n\n[[Transcript: Idea]]"
            ),
            "![[a.m4a]]\nmy own words\n\n[[Transcript: Idea]]"
        );
        assert_eq!(merge("", "mine", "theirs"), "mine\ntheirs");
    }

    #[test]
    fn the_same_line_changed_by_both_keeps_both() {
        assert_eq!(merge("a\nb\nc", "a\nB1\nc", "a\nB2\nc"), "a\nB1\nB2\nc");
        // Lines next to each other are different places.
        assert_eq!(merge("a\nb\nc", "A\nb\nc", "a\nB\nc"), "A\nB\nc");
        assert_eq!(merge("a\nb", "a\nnew\nb", "a\nB"), "a\nnew\nB");
        // The same change made twice is one.
        assert_eq!(merge("a\nb\nc", "a\nB\nc\nd", "a\nB\nc"), "a\nB\nc\nd");
    }

    #[test]
    fn a_line_deleted_by_one_and_changed_by_the_other_stays() {
        assert_eq!(merge("a\nb\nc", "a\nc", "a\nb2\nc"), "a\nb2\nc");
        assert_eq!(merge("a\nb\nc", "a\nb2\nc", "a\nc"), "a\nb2\nc");
    }

    #[test]
    fn no_line_written_by_either_is_ever_left_out() {
        // Every pair of versions of a small text, in place of random ones.
        let versions = [
            "", "a", "a\nb", "b\na", "a\nx\nb", "y\na\nb", "a\nb\nz", "x\ny",
        ];
        for base in versions {
            for mine in versions {
                for theirs in versions {
                    let merged = merge(base, mine, theirs);
                    let has = |line: &str| merged.split('\n').any(|l| l == line);
                    for line in mine
                        .split('\n')
                        .chain(theirs.split('\n'))
                        .filter(|l| !l.is_empty())
                    {
                        assert!(
                            has(line) || base.split('\n').any(|l| l == line),
                            "{line:?} of {mine:?} and {theirs:?} over {base:?} is not in {merged:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn long_texts_are_merged_without_comparing_every_line() {
        let base: String = (0..5_000).map(|n| format!("base {n}\n")).collect();
        let mine: String = (0..5_000).map(|n| format!("mine {n}\n")).collect();
        let theirs = format!("{base}the minutes");
        let merged = merge(&base, &mine, &theirs);
        assert!(merged.contains("mine 4999") && merged.contains("the minutes"));
    }
}
