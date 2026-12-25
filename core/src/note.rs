use std::{borrow::Borrow, collections::HashSet, fmt, path::Path};

use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, NaiveTime};
use yaml_serde::{Mapping, Value};

use crate::ProblemKind;

/// The name of a note's file, without `.md`. It never changes.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NoteId(String);

impl NoteId {
    pub(crate) fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn file_name(&self) -> String {
        format!("{}.md", self.0)
    }
}

impl fmt::Display for NoteId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Borrow<str> for NoteId {
    fn borrow(&self) -> &str {
        &self.0
    }
}

/// One note, as it is in its file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub id: NoteId,
    /// When the note was created, in local time.
    pub date: NaiveDateTime,
    pub tags: Vec<String>,
    /// The Markdown text, without the properties.
    pub text: String,
    /// The properties couldn't be understood, so `text` is the whole file and
    /// the note can't be changed.
    pub read_only: bool,
}

/// A note that isn't connected to the others yet.
#[derive(Debug, Clone)]
pub(crate) struct ParsedNote {
    pub note: Note,
    /// The parent as written in the file. The note may not exist.
    pub parent: Option<NoteId>,
    /// Whether the note asks for its thread to be public. Only matters if it
    /// turns out to be top-level.
    pub public: bool,
    pub problems: Vec<ProblemKind>,
}

impl ParsedNote {
    /// Reads a note from the content of its file. This never fails: what can't
    /// be understood becomes a problem, and leaves the note private if it is a
    /// top-level one.
    ///
    /// Without a valid date, the note gets the one in its filename or, if there
    /// is none there either, `modified`.
    pub fn parse(id: NoteId, content: &[u8], modified: impl FnOnce() -> NaiveDateTime) -> Self {
        let fallback_date = || date_from_id(&id).unwrap_or_else(modified);
        let raw = String::from_utf8_lossy(content);
        let parsed = match std::str::from_utf8(content) {
            Ok(content) => split(content).and_then(|(yaml, text)| Ok((properties(yaml)?, text))),
            Err(error) => Err(error.to_string()),
        };
        let (properties, text) = match parsed {
            Ok(parsed) => parsed,
            Err(reason) => {
                return Self {
                    note: Note {
                        date: fallback_date(),
                        id,
                        tags: Vec::new(),
                        text: raw.into_owned(),
                        read_only: true,
                    },
                    parent: None,
                    public: false,
                    problems: vec![ProblemKind::InvalidProperties(reason)],
                };
            }
        };

        let (tags, mut problems) = tags(properties.get("tags"));
        let date = match properties.get("date") {
            None | Some(Value::Null) => Err(ProblemKind::MissingDate),
            Some(value) => {
                let value = scalar(value);
                parse_date(&value).ok_or(ProblemKind::InvalidDate(value))
            }
        };
        let (date, public) = match date {
            Ok(date) => (date, properties.get("public") == Some(&Value::Bool(true))),
            Err(problem) => {
                problems.push(problem);
                (fallback_date(), false)
            }
        };

        Self {
            note: Note {
                id,
                date,
                tags,
                text: text.trim_matches(['\r', '\n']).to_owned(),
                read_only: false,
            },
            parent: properties.get("parent").and_then(parent),
            public,
            problems,
        }
    }
}

/// The ID of the note in a file, or `None` if the file isn't a note.
pub(crate) fn id_from_file_name(name: &str) -> Option<NoteId> {
    let id = name.strip_suffix(".md")?;
    (!name.starts_with('.')).then(|| NoteId::new(id))
}

/// The date in an ID that Novelo made, such as `2026-12-25T14-30-22-481093`.
fn date_from_id(id: &NoteId) -> Option<NaiveDateTime> {
    const FORMAT: &str = "%Y-%m-%dT%H-%M-%S-%6f";
    let date = NaiveDateTime::parse_from_str(id.as_str(), FORMAT).ok()?;
    // Parsing is lenient about zeros and spaces.
    (date.format(FORMAT).to_string() == id.as_str()).then_some(date)
}

/// Splits a file into its properties, as YAML, and its text.
fn split(content: &str) -> Result<(&str, &str), String> {
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    let mut lines = content.split_inclusive('\n');
    let is_fence = |line: &str| line.trim_end() == "---";

    let Some(first) = lines.next().filter(|line| is_fence(line)) else {
        return Ok(("", content));
    };
    let mut end = first.len();
    for line in lines {
        if is_fence(line) {
            return Ok((&content[first.len()..end], &content[end + line.len()..]));
        }
        end += line.len();
    }
    Err("the closing `---` is missing".to_owned())
}

fn properties(yaml: &str) -> Result<Mapping, String> {
    match yaml_serde::from_str(yaml) {
        Ok(Value::Mapping(properties)) => Ok(properties),
        Ok(Value::Null) => Ok(Mapping::new()),
        Ok(_) => Err("they are not a list of names and values".to_owned()),
        Err(error) => Err(error.to_string()),
    }
}

/// A value as text, for reading it leniently or showing it in a problem.
fn scalar(value: &Value) -> String {
    match value {
        Value::String(value) => value.trim().to_owned(),
        value => yaml_serde::to_string(value)
            .unwrap_or_default()
            .trim()
            .to_owned(),
    }
}

fn parse_date(value: &str) -> Option<NaiveDateTime> {
    if let Ok(date) = DateTime::parse_from_rfc3339(value) {
        return Some(date.with_timezone(&Local).naive_local());
    }
    [
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%d %H:%M",
    ]
    .iter()
    .find_map(|format| NaiveDateTime::parse_from_str(value, format).ok())
    .or_else(|| {
        let date = NaiveDate::parse_from_str(value, "%Y-%m-%d").ok()?;
        Some(date.and_time(NaiveTime::MIN))
    })
}

/// The parent, from `[[ID]]`, `ID` or `ID.md`.
///
/// Any value that isn't empty gives a parent, even if it makes no sense. The
/// parent then doesn't exist, which keeps the note private.
fn parent(value: &Value) -> Option<NoteId> {
    // Without quotes, YAML reads [[ID]] as a list inside a list.
    let mut value = value;
    while let Value::Sequence(items) = value {
        match items.as_slice() {
            [] => return None,
            [item] => value = item,
            _ => break,
        }
    }
    if value.is_null() {
        return None;
    }

    let value = scalar(value);
    let id = match value
        .strip_prefix("[[")
        .and_then(|link| link.strip_suffix("]]"))
    {
        // An Obsidian link can also have a heading and a label.
        Some(link) => link.split(['|', '#']).next().unwrap_or(link).trim(),
        None => value.as_str(),
    };
    let id = id.strip_suffix(".md").unwrap_or(id);
    (!value.is_empty()).then(|| NoteId::new(id))
}

fn tags(value: Option<&Value>) -> (Vec<String>, Vec<ProblemKind>) {
    let values: Vec<String> = match value {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Sequence(items)) => items.iter().map(scalar).collect(),
        // Obsidian also reads `tags: one, two`.
        Some(value) => scalar(value)
            .split([',', ' '])
            .map(str::to_owned)
            .filter(|tag| !tag.is_empty())
            .collect(),
    };

    let mut tags = Vec::new();
    let mut problems = Vec::new();
    let mut seen = HashSet::new();
    for value in values {
        let tag = value.strip_prefix('#').unwrap_or(&value);
        if !is_valid_tag(tag) {
            problems.push(ProblemKind::InvalidTag(value));
        } else if seen.insert(tag.to_lowercase()) {
            tags.push(tag.to_owned());
        }
    }
    (tags, problems)
}

/// Obsidian's rules: letters, digits, `_`, `-` and `/`, and not only digits.
fn is_valid_tag(tag: &str) -> bool {
    // Combining marks and emoji are fine too, so rule out rather than in.
    let allowed = |c: char| {
        !c.is_whitespace()
            && !c.is_control()
            && (!c.is_ascii_punctuation() || matches!(c, '_' | '-' | '/'))
    };
    !tag.is_empty() && tag.chars().all(allowed) && !tag.chars().all(|c| c.is_ascii_digit())
}

/// When a file was last modified, in local time.
pub(crate) fn modified(path: &Path) -> std::io::Result<NaiveDateTime> {
    let modified = std::fs::metadata(path)?.modified()?;
    Ok(DateTime::<Local>::from(modified).naive_local())
}
