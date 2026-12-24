//! Gemini Apps activity from Google Takeout.
//!
//! Requested at takeout.google.com by selecting "My Activity" (and in its options, "Gemini
//! Apps"); it arrives as a `.zip` with `Takeout/My Activity/Gemini Apps/MyActivity.html`, or
//! `MyActivity.json` when JSON was chosen as the format. Folder names follow the language of
//! the account, so the file is found by name in any folder whose name has "Gemini" in it.
//!
//! Google documents My Activity in Takeout but not its file structure. The JSON form is the one
//! all My Activity products share, an array of activities:
//!
//! ```json
//! {"header": "Gemini Apps", "title": "Prompted How do tides work?",
//!  "time": "2025-01-02T10:00:00.123Z", "products": ["Gemini Apps"],
//!  "safeHtmlItem": [{"html": "<p>The answer…</p>"}], "attachedFiles": ["photo.png"]}
//! ```
//!
//! The HTML form has one `outer-cell` block per activity, whose first `content-cell` holds the
//! prompt, a line break, the local date and time, a line break and the answer. Prefer the JSON
//! form, which has exact times: the zone of an HTML date is taken as UTC unless it is written as
//! an offset (`GMT+02:00`).
//!
//! Both are written in the language of the account: the names of the files, the dates of the HTML
//! form and the label before each prompt ("Prompted " in English, "Eingegebener Prompt: " in
//! German). Google does not list the labels, so one that is not known is learned from the export
//! itself: it is the start that the titles of the activities with an answer share. With fewer
//! than [`ENOUGH_TITLES`] of them the title is kept whole. A label written after the prompt is
//! not found and stays in the text. None of this has been checked against a real export yet.
//!
//! Takeout keeps no conversation ids: every activity is one prompt and its answer. Activities
//! less than [`GAP_MINUTES`] apart are read as one conversation, whose session id is
//! `takeout-` and the time of its first prompt in milliseconds, so a later export of the same
//! activity finds the same nodes.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Duration, FixedOffset, NaiveDate, TimeZone, Utc};
use serde_json::Value;

use super::html;
use super::{Skipped, file_part};
use crate::model::{Agent, Conversation, Part, Role};
use crate::text::{str_field, timestamp};

/// The longest pause, in minutes, between two prompts of one conversation.
pub(crate) const GAP_MINUTES: i64 = 30;

/// The labels known to come before a prompt in the title of its activity.
const LABELS: [&str; 2] = ["Prompted ", "Eingegebener Prompt: "];

/// How many different titles it takes to learn a label from them.
const ENOUGH_TITLES: usize = 5;

/// How many words a label has at most.
const LABEL_WORDS: usize = 6;

/// One prompt and its answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Activity {
    pub(crate) at: DateTime<Utc>,
    /// The prompt, or the whole title until its label is known.
    pub(crate) prompt: String,
    /// Whether `prompt` is only the prompt.
    pub(crate) label_removed: bool,
    pub(crate) answer: String,
    pub(crate) files: Vec<String>,
}

/// One activity of `MyActivity.json`. `None` for one of another product. One that is not a
/// prompt, such as feedback, is left out by [`conversations`].
pub(crate) fn json_activity(value: &Value) -> Result<Option<Activity>, String> {
    let is_gemini = |text: &str| text.contains("Gemini") || text.contains("Bard");
    let header = str_field(value, "header").unwrap_or("");
    let products = value.get("products").and_then(Value::as_array);
    let gemini = is_gemini(header)
        || products
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .any(is_gemini);
    if !gemini {
        return Ok(None);
    }
    let title = str_field(value, "title").unwrap_or("");
    let answer = value
        .get("safeHtmlItem")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| str_field(item, "html"))
        .map(html::to_markdown)
        .collect::<Vec<_>>()
        .join("\n\n");
    let (prompt, label_removed) = prompt_of(title);
    let at = match timestamp(value.get("time")) {
        Some(at) => at,
        None if label_removed || !answer.is_empty() => {
            return Err(format!("no time for {title:?}"));
        }
        None => return Ok(None),
    };
    let files = value
        .get("attachedFiles")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect();
    Ok(Some(Activity {
        at,
        prompt,
        label_removed,
        answer,
        files,
    }))
}

/// A title without its label, or whole, and whether it had a label that is known.
fn prompt_of(title: &str) -> (String, bool) {
    // Takeout writes no-break spaces in some languages.
    let title = title.replace('\u{a0}', " ");
    let title = title.trim();
    for label in LABELS {
        if title == label.trim() {
            return (String::new(), true);
        }
        if let Some(rest) = title.strip_prefix(label) {
            return (rest.trim().to_string(), true);
        }
    }
    (title.to_string(), false)
}

/// The label the titles of activities with an answer start with, when nearly all of them start
/// with the same words. It ends at the first word they do not share, or after a colon.
fn learned_label(activities: &[Activity]) -> Option<String> {
    let titles: BTreeSet<&str> = activities
        .iter()
        .filter(|a| !a.label_removed && !a.answer.is_empty())
        .map(|a| a.prompt.as_str())
        .collect();
    if titles.len() < ENOUGH_TITLES {
        return None;
    }
    let mut label = String::new();
    for _ in 0..LABEL_WORDS {
        let mut next: BTreeMap<&str, usize> = BTreeMap::new();
        for rest in titles.iter().filter_map(|t| t.strip_prefix(label.as_str())) {
            let end = rest.find([' ', '：']).map(|at| {
                let sign = rest[at..].chars().next().map_or(0, char::len_utf8);
                at + sign
            });
            if let Some(end) = end {
                *next.entry(&rest[..end]).or_default() += 1;
            }
        }
        // Nine in ten: a few titles are of other things, such as an extension used.
        let shared = next
            .into_iter()
            .find(|(_, count)| count * 10 >= titles.len() * 9);
        let Some((word, _)) = shared else { break };
        label.push_str(word);
        if word.trim_end().ends_with([':', '：']) {
            break;
        }
    }
    (!label.is_empty()).then_some(label)
}

/// Only the prompts: without the label of the language of the export, and without the
/// activities that are not prompts, which have neither a label nor an answer.
fn only_prompts(mut activities: Vec<Activity>) -> Vec<Activity> {
    if let Some(label) = learned_label(&activities) {
        for activity in activities.iter_mut().filter(|a| !a.label_removed) {
            if let Some(rest) = activity.prompt.strip_prefix(&label) {
                activity.prompt = rest.trim().to_string();
                activity.label_removed = true;
            }
        }
    }
    activities.retain(|a| a.label_removed || !a.answer.is_empty());
    activities
}

/// The activities of `MyActivity.html`, and the ones that could not be read.
pub(crate) fn html_activities(page: &str) -> (Vec<Activity>, Vec<Skipped>) {
    let mut activities = Vec::new();
    let mut skipped = Vec::new();
    for cell in page.split("class=\"outer-cell").skip(1) {
        let header = cell
            .split_once("mdl-typography--title\">")
            .map(|(_, rest)| html::to_text(rest.split("</p>").next().unwrap_or("")))
            .unwrap_or_default();
        if !(header.contains("Gemini") || header.contains("Bard")) {
            continue;
        }
        let Some((_, content)) = cell.split_once("mdl-typography--body-1\">") else {
            continue;
        };
        let content = content
            .split("<div class=\"content-cell")
            .next()
            .unwrap_or("");
        let content = content.trim_end();
        let content = content.strip_suffix("</div>").unwrap_or(content);
        let mut pieces = content.splitn(3, "<br>");
        let prompt_html = pieces.next().unwrap_or("");
        let date = html::to_text(pieces.next().unwrap_or(""));
        let answer = html::to_markdown(pieces.next().unwrap_or(""));
        let (prompt, label_removed) = prompt_of(&html::to_text(prompt_html));
        match parse_html_date(&date) {
            Some(at) => activities.push(Activity {
                at,
                prompt,
                label_removed,
                answer,
                files: Vec::new(),
            }),
            None if !label_removed && answer.is_empty() => {}
            None => skipped.push(Skipped {
                item: shorten(&prompt),
                reason: format!("the date {date:?} could not be read"),
            }),
        }
    }
    (activities, skipped)
}

fn shorten(text: &str) -> String {
    crate::text::one_line(text, 60)
}

/// The first letters of each month in the languages whose dates name it: English, Spanish,
/// French, German, Italian, Portuguese and Dutch.
const MONTHS: [&[&str]; 12] = [
    &["jan", "ene", "gen"],
    &["feb", "fév", "fev"],
    &["mar", "mär", "maa", "mrt"],
    &["apr", "abr", "avr"],
    &["may", "mai", "mag", "mei"],
    &["jun", "juin", "giu"],
    &["jul", "juil", "lug"],
    &["aug", "ago", "aoû"],
    &["sep", "set"],
    &["oct", "okt", "ott", "out"],
    &["nov"],
    &["dec", "dic", "déc", "dez"],
];

fn month(word: &str) -> Option<u32> {
    let word = word.to_lowercase();
    let at = MONTHS
        .iter()
        .position(|names| names.iter().any(|name| word.starts_with(name)))?;
    Some(at as u32 + 1)
}

/// A date as Takeout writes it: `Jan 2, 2025, 10:00:00 AM CET`, `2 ene 2025, 10:00:00 CET`,
/// `2 de jan. de 2025`, `02.01.2025` or `2025/01/02`. Numbers alone are day, month and year, or
/// the year first. A zone written as an offset (`GMT+02:00`, `UTC-5`) is applied; a named zone
/// is taken as UTC.
fn parse_html_date(text: &str) -> Option<DateTime<Utc>> {
    let colon = text.find(':')?;
    let clock_at = text[..colon]
        .rfind(|c: char| !c.is_ascii_digit())
        .map_or(0, |at| {
            at + text[at..].chars().next().map_or(1, char::len_utf8)
        });
    let (date, clock) = text.split_at(clock_at);

    let words: Vec<&str> = date
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let numbers: Vec<u32> = words.iter().filter_map(|w| w.parse().ok()).collect();
    let named = words.iter().find_map(|w| month(w));
    let (year, month, day) = match (named, numbers.as_slice()) {
        (Some(month), [day, year]) => (*year, month, *day),
        (None, [year, month, day]) if *year > 31 => (*year, *month, *day),
        (None, [day, month, year]) => (*year, *month, *day),
        _ => return None,
    };
    let day = NaiveDate::from_ymd_opt(i32::try_from(year).ok()?, month, day)?;

    let clock_end = clock
        .find(|c: char| !c.is_ascii_digit() && c != ':')
        .unwrap_or(clock.len());
    let (time, rest) = clock.split_at(clock_end);
    let mut time = time.split(':').map(str::parse::<u32>);
    let (mut hour, minute) = (time.next()?.ok()?, time.next()?.ok()?);
    let second = time.next().unwrap_or(Ok(0)).ok()?;
    // `AM`, `a.m.` and `a. m.`, then the zone.
    let rest: String = rest
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '.')
        .collect();
    let half = rest.get(..2).map(str::to_ascii_lowercase);
    let zone = match half.as_deref() {
        Some(half @ ("am" | "pm")) if (1..=12).contains(&hour) => {
            hour = hour % 12 + if half == "pm" { 12 } else { 0 };
            &rest[2..]
        }
        _ => &rest[..],
    };
    let offset = parse_offset(zone).or(FixedOffset::east_opt(0))?;
    offset
        .from_local_datetime(&day.and_hms_opt(hour, minute, second)?)
        .single()
        .map(|at| at.with_timezone(&Utc))
}

/// `GMT+02:00`, `UTC-5` or `GMT` as an offset.
fn parse_offset(zone: &str) -> Option<FixedOffset> {
    let rest = zone
        .strip_prefix("GMT")
        .or_else(|| zone.strip_prefix("UTC"))?;
    if rest.is_empty() {
        return FixedOffset::east_opt(0);
    }
    let sign = match rest.chars().next()? {
        '+' => 1,
        '-' => -1,
        _ => return None,
    };
    let (hours, minutes) = rest[1..].split_once(':').unwrap_or((&rest[1..], "0"));
    let seconds = hours.parse::<i32>().ok()? * 3600 + minutes.parse::<i32>().ok()? * 60;
    FixedOffset::east_opt(sign * seconds)
}

/// The activities as conversations: sorted by time, a new conversation after every pause of
/// more than [`GAP_MINUTES`].
pub(crate) fn conversations(activities: Vec<Activity>) -> Vec<Conversation> {
    let mut activities = only_prompts(activities);
    activities.sort_by_key(|activity| activity.at);
    activities.dedup();
    let mut conversations: Vec<Conversation> = Vec::new();
    let mut last: Option<DateTime<Utc>> = None;
    for activity in activities {
        let starts = last.is_none_or(|last| activity.at - last > Duration::minutes(GAP_MINUTES));
        if starts {
            conversations.push(Conversation::new(
                Agent::GeminiWeb,
                format!("takeout-{}", activity.at.timestamp_millis()),
            ));
        }
        last = Some(activity.at);
        let Some(conversation) = conversations.last_mut() else {
            continue;
        };
        conversation.saw_time(activity.at);
        let at = Some(activity.at);
        if !activity.prompt.is_empty() {
            conversation.push_part(
                Role::User,
                at,
                Part::Text {
                    text: activity.prompt,
                },
            );
        }
        for file in &activity.files {
            conversation.push_part(Role::User, at, file_part(file));
        }
        if !activity.answer.is_empty() {
            conversation.push_part(
                Role::Assistant,
                at,
                Part::Text {
                    text: activity.answer,
                },
            );
        }
    }
    conversations
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_json_prompts_and_skips_other_activity() {
        let prompt = json!({"header": "Gemini Apps", "title": "Prompted What is <b>?",
            "time": "2025-01-02T10:00:00.000Z", "products": ["Gemini Apps"],
            "safeHtmlItem": [{"html": "<p>A <b>tag</b>.</p>"}], "attachedFiles": ["a.png"]});
        let activity = json_activity(&prompt).unwrap().unwrap();
        assert_eq!(activity.prompt, "What is <b>?");
        assert_eq!(activity.answer, "A **tag**.");
        assert_eq!(activity.files, ["a.png"]);
        let feedback = json!({"header": "Gemini Apps", "title": "Gave feedback: good",
            "time": "2025-01-02T10:00:00Z"});
        let feedback = json_activity(&feedback).unwrap().unwrap();
        assert!(conversations(vec![feedback]).is_empty());
        let other =
            json!({"header": "Search", "title": "Searched for x", "time": "2025-01-02T10:00:00Z"});
        assert!(json_activity(&other).unwrap().is_none());
        let no_time = json!({"header": "Gemini Apps", "title": "Prompted hi"});
        assert!(json_activity(&no_time).is_err());
    }

    #[test]
    fn groups_activities_by_pauses() {
        let at = |minutes: i64| {
            DateTime::parse_from_rfc3339("2025-01-02T10:00:00Z")
                .unwrap()
                .with_timezone(&Utc)
                + Duration::minutes(minutes)
        };
        let activity = |minutes, prompt: &str| Activity {
            at: at(minutes),
            prompt: prompt.into(),
            label_removed: true,
            answer: format!("re {prompt}"),
            files: Vec::new(),
        };
        let conversations = conversations(vec![
            activity(100, "third"),
            activity(0, "first"),
            activity(20, "second"),
        ]);
        assert_eq!(conversations.len(), 2);
        assert_eq!(
            conversations[0].session_id,
            format!("takeout-{}", at(0).timestamp_millis())
        );
        assert_eq!(conversations[0].messages.len(), 4);
        assert_eq!(conversations[0].ended_at, Some(at(20)));
        assert_eq!(conversations[1].messages[0].text(), "third");
    }

    #[test]
    fn reads_html_dates() {
        let utc = |text: &str| parse_html_date(text).map(|at| at.to_rfc3339());
        assert_eq!(
            utc("Jan 2, 2025, 10:00:00\u{202f}AM CET").as_deref(),
            Some("2025-01-02T10:00:00+00:00")
        );
        assert_eq!(
            utc("Jan 2, 2025, 10:00:00 PM GMT+02:00").as_deref(),
            Some("2025-01-02T20:00:00+00:00")
        );
        assert_eq!(utc("not a date"), None);
        assert_eq!(utc("31 feb 2025, 10:00:00 CET"), None);
        for text in [
            "2 ene 2025, 22:00:00 CET",
            "2 ene 2025, 10:00:00\u{a0}p.\u{a0}m. GMT",
            "02.01.2025, 22:00:00 MEZ",
            "2 janv. 2025, 22:00:00 CET",
            "2 gen 2025, 22:00:00 CET",
            "2 de jan. de 2025, 22:00:00 WET",
            "2 jan 2025, 22:00:00 CET",
            "2025/01/02 22:00:00 JST",
            "2 ene 2025, 16:00:00 GMT-06:00",
        ] {
            assert_eq!(
                utc(text).as_deref(),
                Some("2025-01-02T22:00:00+00:00"),
                "{text}"
            );
        }
        assert_eq!(
            utc("2 dic 2025, 12:05:00 a.m. GMT").as_deref(),
            Some("2025-12-02T00:05:00+00:00")
        );
    }

    /// The prompts of an export whose titles are these; an empty answer is no answer.
    fn prompts(titles: &[(&str, &str)]) -> Vec<String> {
        let activities = titles
            .iter()
            .enumerate()
            .map(|(n, (title, answer))| {
                let items: Vec<Value> = match *answer {
                    "" => Vec::new(),
                    answer => vec![json!({ "html": answer })],
                };
                let value = json!({"header": "Aplicaciones de Gemini", "title": title,
                    "time": format!("2025-01-02T10:{n:02}:00Z"), "safeHtmlItem": items});
                json_activity(&value).unwrap().unwrap()
            })
            .collect();
        conversations(activities)
            .iter()
            .flat_map(|c| &c.messages)
            .filter(|m| m.role == Role::User)
            .map(|m| m.text())
            .collect()
    }

    #[test]
    fn learns_the_label_of_another_language() {
        // The wording is made up: what matters is that it is the same in every title.
        let read = prompts(&[
            (
                "Has escrito la petición ¿Cómo funcionan las mareas?",
                "Con la luna.",
            ),
            ("Has escrito la petición Una receta de lentejas", "Claro."),
            ("Has escrito la petición Traduce esto: hola", "Hello."),
            ("Has escrito la petición Resume el libro", "Es largo."),
            ("Has escrito la petición Qué tiempo hace", "Sol."),
            // No answer, but the same label.
            ("Has escrito la petición Dibuja un gato", ""),
            ("Has enviado comentarios", ""),
        ]);
        assert_eq!(
            read,
            [
                "¿Cómo funcionan las mareas?",
                "Una receta de lentejas",
                "Traduce esto: hola",
                "Resume el libro",
                "Qué tiempo hace",
                "Dibuja un gato"
            ]
        );
        // A label ends at its colon, even when the prompts go on the same way.
        let read = prompts(&[
            ("Petición: Dime uno", "1"),
            ("Petición: Dime dos", "2"),
            ("Petición: Dime tres", "3"),
            ("Petición: Dime cuatro", "4"),
            ("Petición: Dime cinco", "5"),
        ]);
        assert_eq!(read[0], "Dime uno");
        assert_eq!(prompts(&[("Eingegebener Prompt: Hallo", "Hi")]), ["Hallo"]);
    }

    #[test]
    fn keeps_whole_titles_with_no_label_to_learn() {
        assert_eq!(
            prompts(&[("Petición: uno", "1"), ("Petición: dos", "2")]),
            ["Petición: uno", "Petición: dos"]
        );
        let different = [
            ("Uno a", "1"),
            ("Dos b", "2"),
            ("Tres c", "3"),
            ("Cuatro d", "4"),
            ("Cinco e", "5"),
        ];
        assert_eq!(prompts(&different)[0], "Uno a");
        // In an export with known labels, prompts that start the same stay whole.
        let english = ["one", "two", "three", "four", "five"].map(|n| format!("Prompted Say {n}"));
        let english: Vec<_> = english.iter().map(|t| (t.as_str(), "x")).collect();
        assert_eq!(prompts(&english)[4], "Say five");
    }
}
