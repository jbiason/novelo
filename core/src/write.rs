//! Changing notes.

use std::io;

use chrono::{Duration, Local, NaiveDateTime};

use crate::{
    Library, MAX_LENGTH, NoteId, ProblemKind, Version,
    note::{Changes, ParsedNote, is_valid_tag},
    store::{Journal, Step},
    text_length,
};

/// What the user wrote.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Draft {
    pub text: String,
    /// With or without the `#`.
    pub tags: Vec<String>,
}

/// Why a note wasn't changed. Unless noted, nothing was.
#[derive(Debug, thiserror::Error)]
pub enum WriteError {
    #[error("the note doesn't exist")]
    NotFound,
    /// The file isn't the one that the user was looking at. The library now has
    /// the current one, or none if it was deleted.
    #[error("the note was changed elsewhere")]
    Changed,
    #[error("the note's properties can't be understood, so it can't be changed")]
    ReadOnly,
    #[error("only a top-level note can be made public or private")]
    NotTopLevel,
    /// See [`Library::problems`].
    #[error("the note has a problem that keeps it private")]
    CannotBePublic,
    #[error("the note is empty")]
    Empty,
    #[error("the note has {0} characters, and the limit is {MAX_LENGTH}")]
    TooLong(usize),
    #[error("`{0}` is not a valid tag")]
    InvalidTag(String),
    #[error("can't write the note: {0}")]
    Io(#[from] io::Error),
    /// A deletion started and couldn't be finished. That is tried again before
    /// the next change and the next time that the folder is opened.
    #[error("can't finish deleting: {0}")]
    Unfinished(io::Error),
}

type Result<T, E = WriteError> = std::result::Result<T, E>;

impl Library {
    /// Writes a new top-level note.
    pub fn create(&mut self, draft: &Draft, public: bool) -> Result<NoteId> {
        self.create_at(Local::now().naive_local(), draft, None, public)
    }

    /// Writes a new note below another one, at any depth.
    pub fn follow_up(&mut self, parent: &str, draft: &Draft) -> Result<NoteId> {
        self.finish_interrupted()?;
        let parent = self.parsed(parent)?.note.id.clone();
        if self.folder.read(&parent)?.is_none() {
            self.refresh([parent]);
            return Err(WriteError::Changed);
        }
        self.create_at(Local::now().naive_local(), draft, Some(parent), false)
    }

    /// Changes the text and tags of a note.
    ///
    /// The limit on the length only matters if the text changes. A longer note
    /// written by hand can still get other tags.
    pub fn edit(&mut self, id: &str, version: Version, draft: &Draft) -> Result<()> {
        self.finish_interrupted()?;
        let (old, content) = self.current(id, version)?;

        let text = normalize(&draft.text);
        let text = (text != normalize(&old.note.text)).then_some(text);
        if let Some(text) = &text {
            check_text(text)?;
        }
        let mut tags = check_tags(&draft.tags)?;
        let same_tags = tags == old.note.tags;
        // Those that aren't valid weren't shown to the user as tags, so
        // removing them can't be what they meant.
        tags.extend(old.problems.iter().filter_map(|problem| match problem {
            ProblemKind::InvalidTag(tag) => Some(tag.clone()),
            _ => None,
        }));
        self.rewrite(
            &old,
            &content,
            &Changes {
                text,
                tags: (!same_tags).then_some(tags),
                ..Changes::default()
            },
        )
    }

    /// Makes a whole thread public or private, given its top-level note.
    pub fn set_public(&mut self, id: &str, version: Version, public: bool) -> Result<()> {
        self.finish_interrupted()?;
        let index = *self.by_id.get(id).ok_or(WriteError::NotFound)?;
        if self.notes[index].parent.is_some() {
            return Err(WriteError::NotTopLevel);
        }
        let (old, content) = self.current(id, version)?;
        // It has a parent that is missing or in a loop, or no date.
        let has_problem = old.parent.is_some()
            || old.problems.iter().any(|problem| {
                matches!(
                    problem,
                    ProblemKind::MissingDate | ProblemKind::InvalidDate(_)
                )
            });
        if public && has_problem {
            return Err(WriteError::CannotBePublic);
        }
        if public && old.public {
            return Ok(());
        }
        self.rewrite(
            &old,
            &content,
            &Changes {
                public: Some(public),
                ..Changes::default()
            },
        )
    }

    /// Deletes a note and everything below it.
    pub fn delete_branch(&mut self, id: &str, version: Version) -> Result<()> {
        self.finish_interrupted()?;
        let journal = self.plan_delete_branch(id)?;
        self.delete(id, version, &journal)
    }

    /// Deletes only one note. Its followups move to its parent or, if it was
    /// top-level, start threads as public or private as this one.
    pub fn delete_and_reattach(&mut self, id: &str, version: Version) -> Result<()> {
        self.finish_interrupted()?;
        let journal = self.plan_delete_and_reattach(id)?;
        self.delete(id, version, &journal)
    }

    pub(crate) fn plan_delete_branch(&self, id: &str) -> Result<Journal> {
        let index = *self.by_id.get(id).ok_or(WriteError::NotFound)?;
        let branch = self.branch(index).into_iter().rev();
        // From the bottom, so that there is never a note without its parent.
        let ids: Vec<NoteId> = branch
            .map(|(index, _)| self.notes[index].parsed.note.id.clone())
            .collect();
        Ok(Journal {
            steps: self.trash_steps(&ids).collect(),
        })
    }

    pub(crate) fn plan_delete_and_reattach(&self, id: &str) -> Result<Journal> {
        let node = &self.notes[*self.by_id.get(id).ok_or(WriteError::NotFound)?];
        let id_of = |index: usize| self.notes[index].parsed.note.id.to_string();
        let to = node.parent.map(id_of);
        let followups = node.followups.iter().map(|&followup| Step::Reattach {
            note: id_of(followup),
            from: id.to_owned(),
            to: to.clone(),
            public: self.notes[node.root].public,
        });
        let ids = [node.parsed.note.id.clone()];
        Ok(Journal {
            steps: followups.chain(self.trash_steps(&ids)).collect(),
        })
    }

    fn trash_steps(&self, ids: &[NoteId]) -> impl Iterator<Item = Step> {
        let names = self.folder.trash_names(ids).into_iter();
        ids.iter().zip(names).map(|(id, to)| Step::Trash {
            note: id.to_string(),
            to,
        })
    }

    fn delete(&mut self, id: &str, version: Version, journal: &Journal) -> Result<()> {
        // Neither the note nor the others can be different from what was shown.
        let mut changed = Vec::new();
        for note in journal.notes() {
            let expected = match note.as_str() == id {
                true => version,
                false => self.parsed(note.as_str())?.note.version,
            };
            let content = self.folder.read(&note)?;
            if content.map(|content| Version::of(&content)) != Some(expected) {
                changed.push(note);
            }
        }
        if !changed.is_empty() {
            self.refresh(changed);
            return Err(WriteError::Changed);
        }

        self.folder.record(journal)?;
        self.finish_interrupted()
    }

    pub(crate) fn create_at(
        &mut self,
        mut date: NaiveDateTime,
        draft: &Draft,
        parent: Option<NoteId>,
        public: bool,
    ) -> Result<NoteId> {
        let text = normalize(&draft.text);
        check_text(&text)?;
        let tags = check_tags(&draft.tags)?;
        let mut changes = Changes {
            date: None,
            parent: parent.map(Some),
            tags: (!tags.is_empty()).then_some(tags),
            public: public.then_some(true),
            text: Some(text),
        };
        loop {
            let id = NoteId::from_date(date);
            changes.date = Some(date);
            let content = changes.apply("").map_err(io::Error::other)?;
            if self.folder.create(&id, &content)? {
                let parsed = self.folder.parse(&id, content.as_bytes());
                self.update(vec![(id.clone(), Some(parsed))]);
                return Ok(id);
            }
            date += Duration::microseconds(1);
        }
    }

    /// A note as the user saw it, and the content of its file.
    fn current(&mut self, id: &str, version: Version) -> Result<(ParsedNote, String)> {
        let old = self.parsed(id)?.clone();
        let content = self.folder.read(&old.note.id)?;
        let Some(content) = content.filter(|content| Version::of(content) == version) else {
            self.refresh([old.note.id]);
            return Err(WriteError::Changed);
        };
        // The library may still have an older one.
        let current = self.folder.parse(&old.note.id, &content);
        if current.note.read_only {
            return Err(WriteError::ReadOnly);
        }
        let content = String::from_utf8(content).map_err(|_| WriteError::ReadOnly)?;
        Ok((current, content))
    }

    fn rewrite(&mut self, old: &ParsedNote, content: &str, changes: &Changes) -> Result<()> {
        let new = changes.apply(content).map_err(io::Error::other)?;
        if new != content {
            self.folder.replace(old, &new)?;
        }
        let id = old.note.id.clone();
        let parsed = self.folder.parse(&id, new.as_bytes());
        self.update(vec![(id, Some(parsed))]);
        Ok(())
    }

    fn finish_interrupted(&mut self) -> Result<()> {
        match self.folder.finish_interrupted() {
            Ok(None) => Ok(()),
            Ok(Some(journal)) => {
                self.refresh(journal.notes());
                Ok(())
            }
            Err(error) => {
                // Some steps may have been taken.
                self.refresh(self.ids());
                Err(WriteError::Unfinished(error))
            }
        }
    }

    /// Reads notes again.
    fn refresh(&mut self, ids: impl IntoIterator<Item = NoteId>) {
        let read = |id: NoteId| {
            // One that can't be read stays as it was.
            let content = self.folder.read(&id).ok()?;
            let parsed = content.map(|content| self.folder.parse(&id, &content));
            Some((id, parsed))
        };
        let changes = ids.into_iter().filter_map(read).collect();
        self.update(changes);
    }

    fn parsed(&self, id: &str) -> Result<&ParsedNote> {
        let index = self.by_id.get(id).ok_or(WriteError::NotFound)?;
        Ok(&self.notes[*index].parsed)
    }
}

/// A text as it is written. Forms on the web end lines with `\r\n`.
fn normalize(text: &str) -> String {
    let text = text.replace("\r\n", "\n");
    text.trim_start_matches('\n').trim_end().to_owned()
}

fn check_text(text: &str) -> Result<()> {
    if text.trim().is_empty() {
        return Err(WriteError::Empty);
    }
    match text_length(text) {
        length if length > MAX_LENGTH => Err(WriteError::TooLong(length)),
        _ => Ok(()),
    }
}

fn check_tags(tags: &[String]) -> Result<Vec<String>> {
    let mut checked: Vec<String> = Vec::new();
    for tag in tags {
        let name = tag.trim();
        let name = name.strip_prefix('#').unwrap_or(name);
        if !is_valid_tag(name) {
            return Err(WriteError::InvalidTag(tag.clone()));
        }
        if !checked
            .iter()
            .any(|tag| tag.to_lowercase() == name.to_lowercase())
        {
            checked.push(name.to_owned());
        }
    }
    Ok(checked)
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeMap, fs, path::Path};

    use super::*;
    use crate::Reader;

    const FILES: [(&str, &str); 6] = [
        ("top.md", "---\ndate: 2026-01-01\npublic: true\n---\ntop\n"),
        ("note.md", "---\ndate: 2026-01-02\nparent: top\n---\nnote\n"),
        (
            "a.md",
            "---\ndate: 2026-01-03\nparent: note\nother: 1\n---\na\n",
        ),
        ("b.md", "---\ndate: 2026-01-04\nparent: note\n---\nb\n"),
        ("below.md", "---\ndate: 2026-01-05\nparent: a\n---\nbelow\n"),
        ("unrelated.md", "---\ndate: 2026-01-06\n---\nunrelated\n"),
    ];

    fn folder() -> tempfile::TempDir {
        let folder = tempfile::tempdir().unwrap();
        for (name, content) in FILES {
            fs::write(folder.path().join(name), content).unwrap();
        }
        folder
    }

    /// Every file in the folder and in the trash.
    fn files(folder: &Path) -> BTreeMap<String, String> {
        let mut files = BTreeMap::new();
        for (place, folder) in [("", folder.to_owned()), ("trash/", folder.join(".trash"))] {
            for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
                if entry.path().is_file() {
                    let name = format!("{place}{}", entry.file_name().display());
                    files.insert(name, fs::read_to_string(entry.path()).unwrap());
                }
            }
        }
        files
    }

    fn is_idle(folder: &Path) -> bool {
        let private = fs::read_dir(folder.join(".novelo")).unwrap();
        private.flatten().all(|entry| entry.file_name() == "lock")
    }

    #[test]
    fn an_interrupted_deletion_is_finished_when_opening_the_folder() {
        type Plan = fn(&Library, &str) -> Result<Journal>;
        type Delete = fn(&mut Library, &str, Version) -> Result<()>;
        let operations: [(Plan, Delete); 2] = [
            (Library::plan_delete_branch, Library::delete_branch),
            (
                Library::plan_delete_and_reattach,
                Library::delete_and_reattach,
            ),
        ];
        for (plan, delete) in operations {
            for id in ["top", "note", "a"] {
                let expected = folder();
                let mut library = Library::open(expected.path()).unwrap();
                let version = library.note(Reader::Owner, id).unwrap().version;
                delete(&mut library, id, version).unwrap();
                assert!(is_idle(expected.path()));

                let steps = plan(&Library::open(folder()).unwrap(), id)
                    .unwrap()
                    .steps
                    .len();
                for taken in 0..=steps {
                    let folder = folder();
                    let library = Library::open(folder.path()).unwrap();
                    library
                        .folder
                        .interrupt(&plan(&library, id).unwrap(), taken);
                    drop(library);

                    let library = Library::open(folder.path()).unwrap();
                    assert_eq!(files(folder.path()), files(expected.path()), "{id} {taken}");
                    assert!(library.note(Reader::Owner, id).is_none());
                    assert!(library.problems(Reader::Owner).is_empty());
                    assert!(is_idle(folder.path()));
                }
            }
        }
    }

    #[test]
    fn finishing_a_deletion_keeps_what_was_edited_in_the_meantime() {
        let folder = folder();
        let library = Library::open(folder.path()).unwrap();
        let journal = library.plan_delete_and_reattach("note").unwrap();
        library.folder.interrupt(&journal, 0);
        drop(library);

        let write = |name: &str, content| fs::write(folder.path().join(name), content).unwrap();
        write("a.md", "---\ndate: 2026-01-03\nparent: note\n---\nedited\n");
        write(
            "b.md",
            "---\ndate: 2026-01-04\nparent: unrelated\n---\nmoved\n",
        );

        let library = Library::open(folder.path()).unwrap();
        assert_eq!(library.note(Reader::Owner, "a").unwrap().text, "edited");
        let parent = |id| library.parsed(id).unwrap().parent.clone().unwrap();
        assert_eq!(parent("a").as_str(), "top");
        assert_eq!(parent("b").as_str(), "unrelated");
    }

    #[test]
    fn an_interrupted_deletion_is_finished_before_the_next_change() {
        let folder = folder();
        let mut library = Library::open(folder.path()).unwrap();
        // Something in the way of the trash.
        fs::write(folder.path().join(".trash"), "").unwrap();
        let version = library.note(Reader::Owner, "note").unwrap().version;
        let result = library.delete_and_reattach("note", version);
        assert!(matches!(result, Err(WriteError::Unfinished(_))));
        // The library shows what is in the files, even if it is only half done.
        let thread = library.thread(Reader::Owner, "a").unwrap();
        let entries = thread.entries.iter();
        let outline: Vec<_> = entries.map(|e| (e.note.id.as_str(), e.depth)).collect();
        let expected = [("top", 0), ("note", 1), ("a", 1), ("below", 2), ("b", 1)];
        assert_eq!(outline, expected);

        let draft = Draft {
            text: "new".to_owned(),
            ..Draft::default()
        };
        assert!(matches!(
            library.follow_up("a", &draft),
            Err(WriteError::Unfinished(_))
        ));
        fs::remove_file(folder.path().join(".trash")).unwrap();
        library.follow_up("a", &draft).unwrap();
        assert!(library.note(Reader::Owner, "note").is_none());
        assert!(is_idle(folder.path()));
    }

    #[test]
    fn notes_written_at_the_same_time_get_different_names() {
        let folder = tempfile::tempdir().unwrap();
        let mut library = Library::open(folder.path()).unwrap();
        let now = "2026-12-31T23:59:59.999999".parse().unwrap();
        // Not in the library, but still not to be overwritten.
        let taken = folder.path().join("2026-12-31T23-59-59-999999.md");
        fs::write(&taken, "mine").unwrap();
        for expected in ["2027-01-01T00-00-00-000000", "2027-01-01T00-00-00-000001"] {
            let draft = Draft {
                text: "text".to_owned(),
                ..Draft::default()
            };
            let id = library.create_at(now, &draft, None, false).unwrap();
            assert_eq!(id.as_str(), expected);
            let date = library.note(Reader::Owner, expected).unwrap().date;
            assert_eq!(date, "2027-01-01T00:00:00".parse().unwrap());
        }
        assert_eq!(fs::read_to_string(taken).unwrap(), "mine");
    }

    #[test]
    fn new_notes_follow_the_documented_format() {
        let folder = tempfile::tempdir().unwrap();
        let mut library = Library::open(folder.path()).unwrap();
        let first = Draft {
            text: "\r\nLooking for a motorbike\r\n\r\nfor long trips.  \r\n".to_owned(),
            tags: vec![
                "#motorbike".to_owned(),
                "trips".to_owned(),
                "Trips".to_owned(),
            ],
        };
        let date = "2026-12-25T14:30:22.481093".parse().unwrap();
        let id = library.create_at(date, &first, None, true).unwrap();
        let second = Draft {
            text: "Test ride done.".to_owned(),
            ..Draft::default()
        };
        let date = "2026-12-26T09:12:05.730218".parse().unwrap();
        library.create_at(date, &second, Some(id), false).unwrap();

        let expected = [
            (
                "2026-12-25T14-30-22-481093.md",
                "---\ndate: 2026-12-25T14:30:22\ntags:\n  - motorbike\n  - trips\npublic: true\n---\n\
                 Looking for a motorbike\n\nfor long trips.\n",
            ),
            (
                "2026-12-26T09-12-05-730218.md",
                "---\ndate: 2026-12-26T09:12:05\nparent: \"[[2026-12-25T14-30-22-481093]]\"\n---\n\
                 Test ride done.\n",
            ),
        ];
        let expected = expected.map(|(name, content)| (name.to_owned(), content.to_owned()));
        assert_eq!(files(folder.path()), BTreeMap::from(expected));
        assert!(library.problems(Reader::Owner).is_empty());
    }
}
