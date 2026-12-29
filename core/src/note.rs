use std::{
    borrow::Borrow,
    collections::HashSet,
    fmt,
    hash::{DefaultHasher, Hasher},
    num::ParseIntError,
    path::Path,
    str::FromStr,
};

use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, NaiveTime};
use unicode_segmentation::UnicodeSegmentation;
use yaml_serde::{Mapping, Value};

use crate::ProblemKind;

/// The path of a note's file inside the notes folder, without `.md` and always
/// with `/`, such as `Thoughts/Titles in Notes`.
///
/// This is also the note's title, so it changes if the title does.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NoteId(String);

/// The names of notes from before they had titles.
const ID_FORMAT: &str = "%Y-%m-%dT%H-%M-%S-%6f";

impl NoteId {
    pub(crate) fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub(crate) fn in_folder(folder: Option<&str>, name: &str) -> Self {
        Self(folder.map_or_else(|| name.to_owned(), |folder| format!("{folder}/{name}")))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The folder that the note is in, unless it is the notes folder itself.
    pub fn folder(&self) -> Option<&str> {
        self.0.rsplit_once('/').map(|(folder, _)| folder)
    }

    /// What comes after the folder.
    pub fn name(&self) -> &str {
        self.0.rsplit_once('/').map_or(&self.0, |(_, name)| name)
    }

    /// The title, without the folder. Notes from before there were titles are
    /// named after their date, and don't have one.
    pub fn title(&self) -> Option<&str> {
        date_from_id(self).is_none().then(|| self.name())
    }

    /// The path of the file inside the notes folder.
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

/// Identifies the exact content of a note's file.
///
/// An interface keeps the version of the note it showed and gives it back when
/// changing the note, which is refused if the file is different by then. It can
/// be written as text and read back, to go through a form.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Version(u64);

impl Version {
    pub(crate) fn of(content: &[u8]) -> Self {
        let mut hasher = DefaultHasher::new();
        hasher.write(content);
        Self(hasher.finish())
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:016x}", self.0)
    }
}

impl FromStr for Version {
    type Err = ParseIntError;

    fn from_str(version: &str) -> Result<Self, Self::Err> {
        u64::from_str_radix(version, 16).map(Self)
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
    pub version: Version,
}

impl Note {
    /// What to call the note where all of it doesn't fit: its title or, if it
    /// has none, its first words.
    pub fn label(&self) -> String {
        self.id
            .title()
            .map_or_else(|| self.excerpt(), str::to_owned)
    }

    /// The first words of the text, in one line. Markdown stays as it was typed.
    fn excerpt(&self) -> String {
        const LENGTH: usize = 60;
        let line = self.text.split_whitespace().collect::<Vec<_>>().join(" ");
        let Some((end, _)) = line.grapheme_indices(true).nth(LENGTH) else {
            return line;
        };
        let cut = &line[..end];
        // Not in the middle of a word, unless there is only one.
        let cut = match line[end..].starts_with(' ') {
            true => cut,
            false => cut.rsplit_once(' ').map_or(cut, |(words, _)| words),
        };
        format!("{}…", cut.trim_end_matches(['.', ',', ';', ':']))
    }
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
    /// Whether the date is the file's modification time.
    pub dated_by_file: bool,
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
        let date_in_id = date_from_id(&id);
        let fallback_date = || date_in_id.unwrap_or_else(modified);
        let version = Version::of(content);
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
                        version,
                    },
                    parent: None,
                    public: false,
                    dated_by_file: date_in_id.is_none(),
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
        let dated_by_file = date.is_err() && date_in_id.is_none();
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
                version,
            },
            parent: properties.get("parent").and_then(parent),
            public,
            dated_by_file,
            problems,
        }
    }
}

/// The date in the name of a note from before there were titles, such as
/// `2026-12-25T14-30-22-481093`.
fn date_from_id(id: &NoteId) -> Option<NaiveDateTime> {
    let date = NaiveDateTime::parse_from_str(id.name(), ID_FORMAT).ok()?;
    // Parsing is lenient about zeros and spaces.
    (date.format(ID_FORMAT).to_string() == id.name()).then_some(date)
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

/// The parent, from `[[ID]]`, `ID` or `ID.md`. The ID includes the folder.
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

    let value = match value {
        Value::String(value) => value.clone(),
        value => scalar(value),
    };
    if value.trim().is_empty() {
        return None;
    }
    let link = value.trim().strip_prefix("[[");
    let id = match link.and_then(|link| link.strip_suffix("]]")) {
        // An Obsidian link can also have a heading and a label.
        Some(link) => link.split(['|', '#']).next().unwrap_or(link).trim(),
        None => value.as_str(),
    };
    Some(NoteId::new(id.strip_suffix(".md").unwrap_or(id)))
}

/// How to write a parent so that [`parent`] finds it again. It is a link if
/// possible, as Obsidian only connects the notes then.
fn parent_value(id: &NoteId) -> Value {
    // The second one is for names that already end in `.md`.
    let links = [format!("[[{id}]]"), format!("[[{}]]", id.file_name())];
    let mut links = links.into_iter().map(Value::from);
    let link = links.find(|link| parent(link).as_ref() == Some(id));
    // Files added by hand can have names that can't be in a link, such as those
    // with `#`.
    link.unwrap_or_else(|| Value::from(id.file_name()))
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
pub(crate) fn is_valid_tag(tag: &str) -> bool {
    // Combining marks and emoji are fine too, so rule out rather than in.
    let allowed = |c: char| {
        !c.is_whitespace()
            && !c.is_control()
            && (!c.is_ascii_punctuation() || matches!(c, '_' | '-' | '/'))
    };
    !tag.is_empty() && tag.chars().all(allowed) && !tag.chars().all(|c| c.is_ascii_digit())
}

/// What to change in a note's file. Everything that is `None` stays as it is.
#[derive(Debug, Default)]
pub(crate) struct Changes {
    pub date: Option<NaiveDateTime>,
    pub parent: Option<Option<NoteId>>,
    pub tags: Option<Vec<String>>,
    pub public: Option<bool>,
    pub text: Option<String>,
}

impl Changes {
    /// The new content of a file.
    ///
    /// The properties are only written again if one of them changes. Those that
    /// Novelo doesn't know are kept, and so is the order.
    pub fn apply(&self, content: &str) -> Result<String, String> {
        let (yaml, text) = split(content)?;
        let mut head = content[..content.len() - text.len()].to_owned();

        let mut updates = Vec::new();
        if let Some(date) = self.date {
            let date = date.format("%Y-%m-%dT%H:%M:%S").to_string();
            updates.push(("date", Some(Value::from(date))));
        }
        if let Some(parent) = &self.parent {
            updates.push(("parent", parent.as_ref().map(parent_value)));
        }
        if let Some(tags) = &self.tags {
            let value = Value::from(tags.iter().cloned().map(Value::from).collect::<Vec<_>>());
            updates.push(("tags", (!tags.is_empty()).then_some(value)));
        }
        if let Some(public) = self.public {
            updates.push(("public", public.then_some(Value::Bool(true))));
        }
        if !updates.is_empty() {
            let mut properties = properties(yaml)?;
            for (name, value) in updates {
                match value {
                    Some(value) => properties.insert(name.into(), value),
                    None => properties.shift_remove(name),
                };
            }
            head = format!("---\n{}---\n", write_properties(&properties)?);
        }

        let Some(new_text) = &self.text else {
            return Ok(head + text);
        };
        if head.trim_start_matches('\u{feff}').is_empty() && new_text.starts_with("---") {
            // Or the text would be taken for properties.
            head = "---\n---\n".to_owned();
        } else if !head.is_empty() && !head.ends_with('\n') {
            head.push('\n');
        }
        Ok(format!("{head}{new_text}\n"))
    }
}

fn write_properties(properties: &Mapping) -> Result<String, String> {
    let mut yaml = String::new();
    for (name, value) in properties {
        match (name.as_str(), value) {
            // Quoted and indented the way Obsidian does it.
            (Some("parent"), Value::String(parent)) if !parent.contains(needs_escape) => {
                yaml += &format!("parent: \"{parent}\"\n");
            }
            (Some("tags"), Value::Sequence(tags)) if tags.iter().all(Value::is_string) => {
                yaml += "tags:\n";
                for tag in tags {
                    let tag = yaml_serde::to_string(tag).map_err(|error| error.to_string())?;
                    yaml += &format!("  - {}\n", tag.trim_end());
                }
            }
            _ => {
                let property = Mapping::from_iter([(name.clone(), value.clone())]);
                yaml += &yaml_serde::to_string(&property).map_err(|error| error.to_string())?;
            }
        }
    }
    Ok(yaml)
}

fn needs_escape(c: char) -> bool {
    !c.is_alphanumeric() && !" -_.[]|#/',;!()&+=%@".contains(c)
}

/// When a file was last modified, in local time.
pub(crate) fn modified(path: &Path) -> std::io::Result<NaiveDateTime> {
    let modified = std::fs::metadata(path)?.modified()?;
    Ok(DateTime::<Local>::from(modified).naive_local())
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn parse(content: &str) -> ParsedNote {
        ParsedNote::parse(
            NoteId::new("note"),
            content.as_bytes(),
            NaiveDateTime::default,
        )
    }

    proptest! {
        #[test]
        fn any_parent_can_be_written_and_read_back(id in "[a-c .|#'\"\\[\\]:/%&@\\\\\n\té-]{1,8}(\\.md)?") {
            let id = NoteId::new(id);
            let changes = Changes { parent: Some(Some(id.clone())), ..Changes::default() };
            let content = changes.apply("text").unwrap();
            prop_assert_eq!(parse(&content).parent, Some(id), "{}", content);
        }

        #[test]
        fn any_tag_can_be_written_and_read_back(tag in "[a-fxXoe0-9~é/_-]{1,6}|true|null|no|~") {
            prop_assume!(is_valid_tag(&tag));
            let changes = Changes { tags: Some(vec![tag.clone()]), ..Changes::default() };
            let content = changes.apply("text").unwrap();
            prop_assert_eq!(parse(&content).note.tags, vec![tag], "{}", content);
        }

        #[test]
        fn any_text_can_be_written_and_read_back(
            text in "[a-]{1,4}[ a:#\n-]{0,12}[a-]",
            before in prop::sample::select(vec![
                "", "old", "---\n---\n", "---\n---", "---\ndate: 2026-01-01\n---\n\nold\n",
                "---\r\nother: 1\r\n---\r\nold", "\u{feff}old",
            ]),
        ) {
            let changes = Changes { text: Some(text.clone()), ..Changes::default() };
            let content = changes.apply(before).unwrap();
            let (old, new) = (parse(before), parse(&content));
            prop_assert_eq!(new.note.text, text, "{}", content);
            prop_assert_eq!(new.note.date, old.note.date);
            prop_assert!(!new.note.read_only);
        }
    }

    #[test]
    fn the_parent_is_a_link_for_any_title() {
        for title in [
            "a",
            "a/b c",
            "v1.2",
            "a^b",
            "a [b]",
            "[a] b",
            "notes.md",
            "a's & b, 100%",
        ] {
            let id = crate::title::top_level_id(title).unwrap();
            let link = parent_value(&id);
            let text = link.as_str().unwrap();
            assert!(text.starts_with("[[") && text.ends_with("]]"), "{text}");
            assert_eq!(parent(&link), Some(id));
        }
        // Only possible by hand.
        assert_eq!(parent_value(&NoteId::new("C#")), Value::from("C#.md"));
    }

    #[test]
    fn unknown_properties_keep_their_values_and_order() {
        let before = "---\nzebra: [1, two, {three: 3.50}]\ndate: 2026-01-01\naliases:\n- A: b\n\
                      parent: \"[[old]]\"\nempty:\nnote: \"yes\"\n---\n\n  text\n\n";
        let changes = Changes {
            parent: Some(None),
            tags: Some(vec!["new".to_owned()]),
            ..Changes::default()
        };
        let after = changes.apply(before).unwrap();
        assert!(after.ends_with("---\n\n  text\n\n"), "{after}");

        let mut expected = properties(split(before).unwrap().0).unwrap();
        expected.shift_remove("parent");
        expected.insert("tags".into(), Value::from(vec![Value::from("new")]));
        let written = properties(split(&after).unwrap().0).unwrap();
        assert_eq!(written, expected);
        assert!(written.keys().eq(expected.keys()));
    }

    #[test]
    fn an_excerpt_has_whole_words_in_one_line() {
        let excerpt = |text: &str| parse(text).note.excerpt();
        assert_eq!(excerpt("Short\n\n  note"), "Short note");
        assert_eq!(excerpt(&"é".repeat(60)), "é".repeat(60));
        assert_eq!(excerpt(&"é".repeat(61)), "é".repeat(60) + "…");
        let words = "ten chars ".repeat(7);
        assert_eq!(
            excerpt(&words),
            "ten chars ".repeat(6).trim_end().to_owned() + "…"
        );
        assert_eq!(excerpt(&("x".repeat(58) + "., more")), "x".repeat(58) + "…");
        // This one would end in the middle of "chars".
        let expected = "xxx".to_owned() + &"ten chars ".repeat(5) + "ten…";
        assert_eq!(excerpt(&("xxx".to_owned() + &words)), expected);
    }

    #[test]
    fn notes_named_after_their_date_have_no_title() {
        let untitled = NoteId::new("2026-12-25T14-30-22-481093");
        assert_eq!(untitled.title(), None);
        assert_eq!(NoteId::new("a/b").title(), Some("b"));
        assert_eq!(NoteId::new("2026-12-25").title(), Some("2026-12-25"));

        let mut note = parse("Some text").note;
        assert_eq!(note.label(), "note");
        note.id = untitled;
        assert_eq!(note.label(), "Some text");
    }

    #[test]
    fn versions_can_go_through_text() {
        let version = Version::of(b"content");
        assert_eq!(version.to_string().parse(), Ok(version));
        assert_ne!(version, Version::of(b"other"));
    }
}
