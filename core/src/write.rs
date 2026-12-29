//! Changing notes.

use std::{
    collections::{HashMap, HashSet},
    io,
};

use chrono::{Duration, Local, NaiveDateTime, Timelike};

use crate::{
    Library, MAX_LENGTH, NoteId, ProblemKind, Reader, TitleError, Version,
    note::{Changes, ParsedNote, is_valid_tag},
    store::{Journal, Step},
    text_length,
    title::{self, followup_id, top_level_id},
};

/// What the user wrote.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Draft {
    /// This names the file. For a top-level note, what comes before each `/` is
    /// a folder. A followup is always in the folder of its parent.
    pub title: String,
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
    #[error(transparent)]
    InvalidTitle(#[from] TitleError),
    #[error("there is already a note called `{0}`")]
    TitleTaken(NoteId),
    #[error("the note is empty")]
    Empty,
    #[error("the note has {0} characters, and the limit is {MAX_LENGTH}")]
    TooLong(usize),
    #[error("`{0}` is not a valid tag")]
    InvalidTag(String),
    #[error("can't write the note: {0}")]
    Io(#[from] io::Error),
    /// A change to several files started and couldn't be finished. That is tried
    /// again before the next change and the next time that the folder is opened.
    #[error("can't finish the change: {0}")]
    Unfinished(io::Error),
}

type Result<T, E = WriteError> = std::result::Result<T, E>;

impl Library {
    /// Writes a new top-level note.
    pub fn create(&mut self, draft: &Draft, public: bool) -> Result<NoteId> {
        self.finish_interrupted()?;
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

    /// A note as the user would write it, to change it with
    /// [`edit`](Self::edit). The title is empty if the note doesn't have one.
    ///
    /// For a visitor, a private note is the same as one that doesn't exist.
    pub fn draft(&self, reader: Reader, id: &str) -> Option<Draft> {
        let note = self.note(reader, id)?;
        let is_top_level = self.notes[*self.by_id.get(id)?].parent.is_none();
        let title = match note.id.title() {
            Some(_) if is_top_level => note.id.as_str(),
            title => title.unwrap_or_default(),
        };
        Some(Draft {
            title: title.to_owned(),
            text: note.text.clone(),
            tags: note.tags.clone(),
        })
    }

    /// Changes the title, text and tags of a note, and returns its ID, which is
    /// another one if the title changes.
    ///
    /// If that moves the note to another folder, the followups next to it go
    /// along, and so do theirs.
    ///
    /// The limits on the title and the length only matter if they change. A
    /// longer note written by hand can still get other tags, and one from before
    /// there were titles can stay without one.
    pub fn edit(&mut self, id: &str, version: Version, draft: &Draft) -> Result<NoteId> {
        self.finish_interrupted()?;
        let (old, content) = self.current(id, version)?;

        let renamed = self.renamed(id, &draft.title)?;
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
        let changes = Changes {
            text,
            tags: (!same_tags).then_some(tags),
            ..Changes::default()
        };

        let Some(new) = renamed else {
            self.rewrite(&old, &content, &changes)?;
            return Ok(old.note.id);
        };
        // Everything that can be refused is checked before changing anything.
        let journal = self.plan_rename(id, &new)?;
        self.check_unchanged(id, version, &journal)?;
        self.check_free(&journal)?;
        for id in journal.new_ids() {
            self.folder.create_folders(&id)?;
        }
        // The text goes first: if the rest fails, it is already saved.
        self.rewrite(&old, &content, &changes)?;
        self.folder.record(&journal)?;
        self.finish_interrupted()?;
        Ok(new)
    }

    /// The new ID of a note, if this title changes it.
    fn renamed(&self, id: &str, title: &str) -> Result<Option<NoteId>> {
        let old = self.draft(Reader::Owner, id).ok_or(WriteError::NotFound)?;
        if title::normalize(title) == title::normalize(&old.title) {
            return Ok(None);
        }
        let node = &self.notes[*self.by_id.get(id).ok_or(WriteError::NotFound)?];
        let new = match node.parent {
            Some(parent) => followup_id(&self.notes[parent].parsed.note.id, title)?,
            None => top_level_id(title)?,
        };
        Ok((new.as_str() != id).then_some(new))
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

    pub(crate) fn plan_rename(&self, id: &str, new: &NoteId) -> Result<Journal> {
        let index = *self.by_id.get(id).ok_or(WriteError::NotFound)?;
        let id_of = |index: usize| &self.notes[index].parsed.note.id;

        // In reading order, so a parent is always before its followups.
        let mut moves = vec![(id_of(index), new.clone())];
        let mut new_ids = HashMap::from([(id_of(index), new.clone())]);
        for (followup, _) in self.branch(index).into_iter().skip(1) {
            let parent = self.notes[followup].parent.map(id_of);
            let Some((parent, to)) = parent.and_then(|id| Some((id, new_ids.get(id)?))) else {
                continue;
            };
            let id = id_of(followup);
            // One that was put somewhere else by hand stays there.
            if id.folder() == parent.folder() && to.folder() != parent.folder() {
                let to = NoteId::in_folder(to.folder(), id.name());
                moves.push((id, to.clone()));
                new_ids.insert(id, to);
            }
        }

        // All that name one of them as their parent, even those that aren't
        // shown below it because of a loop. This goes first, as it uses the IDs
        // from before. The note itself is the last to move, so while it is where
        // it was, there is something left to do.
        let reattach = self.notes.iter().filter_map(|node| {
            let from = node.parsed.parent.as_ref()?;
            Some(Step::Reattach {
                note: node.parsed.note.id.to_string(),
                from: from.to_string(),
                to: Some(new_ids.get(from)?.to_string()),
                public: false,
            })
        });
        let moves = moves.iter().rev().map(|(id, to)| Step::Move {
            note: id.to_string(),
            to: to.to_string(),
        });
        Ok(Journal {
            steps: reattach.chain(moves).collect(),
        })
    }

    /// Checks that no note would take the place of another file.
    fn check_free(&mut self, journal: &Journal) -> Result<()> {
        let mut new_ids = HashSet::new();
        for id in journal.new_ids() {
            if self.folder.is_taken(&id) || new_ids.contains(&id) {
                // It may be new here too.
                self.refresh([id.clone()]);
                return Err(WriteError::TitleTaken(id));
            }
            new_ids.insert(id);
        }
        Ok(())
    }

    fn trash_steps(&self, ids: &[NoteId]) -> impl Iterator<Item = Step> {
        let names = self.folder.trash_names(ids).into_iter();
        ids.iter().zip(names).map(|(id, to)| Step::Trash {
            note: id.to_string(),
            to,
        })
    }

    fn delete(&mut self, id: &str, version: Version, journal: &Journal) -> Result<()> {
        self.check_unchanged(id, version, journal)?;
        self.folder.record(journal)?;
        self.finish_interrupted()
    }

    /// Checks that neither a note nor the others that a change affects are
    /// different from what was shown.
    fn check_unchanged(&mut self, id: &str, version: Version, journal: &Journal) -> Result<()> {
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
        Ok(())
    }

    pub(crate) fn create_at(
        &mut self,
        date: NaiveDateTime,
        draft: &Draft,
        parent: Option<NoteId>,
        public: bool,
    ) -> Result<NoteId> {
        let id = match &parent {
            Some(parent) => followup_id(parent, &draft.title)?,
            None => top_level_id(&draft.title)?,
        };
        let text = normalize(&draft.text);
        check_text(&text)?;
        let tags = check_tags(&draft.tags)?;
        let changes = Changes {
            date: Some(self.free_date(date)),
            parent: parent.map(Some),
            tags: (!tags.is_empty()).then_some(tags),
            public: public.then_some(true),
            text: Some(text),
        };
        let content = changes.apply("").map_err(io::Error::other)?;
        if !self.folder.create(&id, &content)? {
            // It may be new here too.
            self.refresh([id.clone()]);
            return Err(WriteError::TitleTaken(id));
        }
        let parsed = self.folder.parse(&id, content.as_bytes());
        self.update(vec![(id.clone(), Some(parsed))]);
        Ok(id)
    }

    /// The date for a new note. Files only have whole seconds, so a note made in
    /// the same second as another gets the next one, to stay after it.
    fn free_date(&self, date: NaiveDateTime) -> NaiveDateTime {
        let mut date = date.with_nanosecond(0).unwrap_or(date);
        while self.notes.iter().any(|node| node.parsed.note.date == date) {
            date += Duration::seconds(1);
        }
        date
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
                self.refresh(journal.notes().chain(journal.new_ids()));
                Ok(())
            }
            Err(error) => {
                // Some steps may have been taken.
                let journal = self.folder.recorded().ok().flatten();
                let new_ids = journal.iter().flat_map(Journal::new_ids);
                self.refresh(self.ids().into_iter().chain(new_ids));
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
        let ids: HashSet<NoteId> = ids.into_iter().collect();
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

    const FILES: [(&str, &str); 9] = [
        ("top.md", "---\ndate: 2026-01-01\npublic: true\n---\ntop\n"),
        ("note.md", "---\ndate: 2026-01-02\nparent: top\n---\nnote\n"),
        (
            "a.md",
            "---\ndate: 2026-01-03\nparent: note\nother: 1\n---\na\n",
        ),
        ("b.md", "---\ndate: 2026-01-04\nparent: note\n---\nb\n"),
        ("below.md", "---\ndate: 2026-01-05\nparent: a\n---\nbelow\n"),
        ("unrelated.md", "---\ndate: 2026-01-06\n---\nunrelated\n"),
        ("in/top.md", "---\ndate: 2026-01-07\n---\ntop\n"),
        ("in/a.md", "---\ndate: 2026-01-08\nparent: in/top\n---\na\n"),
        (
            "in/below.md",
            "---\ndate: 2026-01-09\nparent: in/a\n---\nbelow\n",
        ),
    ];

    fn folder() -> tempfile::TempDir {
        let folder = tempfile::tempdir().unwrap();
        fs::create_dir(folder.path().join("in")).unwrap();
        for (name, content) in FILES {
            fs::write(folder.path().join(name), content).unwrap();
        }
        folder
    }

    /// Every file in the folder and in the trash.
    fn files(folder: &Path) -> BTreeMap<String, String> {
        let mut files = BTreeMap::new();
        let mut places = vec![String::new()];
        while let Some(place) = places.pop() {
            for entry in fs::read_dir(folder.join(&place)).unwrap().flatten() {
                let name = format!("{place}{}", entry.file_name().display());
                if entry.path().is_file() {
                    files.insert(name, fs::read_to_string(entry.path()).unwrap());
                } else if name != ".novelo" {
                    places.push(name + "/");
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
    fn an_interrupted_change_is_finished_when_opening_the_folder() {
        type Plan = fn(&Library, &str) -> Result<Journal>;
        type Delete = fn(&mut Library, &str, Version) -> Result<()>;
        // Renames move to a folder that doesn't exist yet, so everything next to
        // the note goes along.
        const NEW: &str = "new/folder/title";
        let rename: Delete = |library, id, version| {
            let mut draft = library.draft(Reader::Owner, id).unwrap();
            draft.title = NEW.to_owned();
            library.edit(id, version, &draft).map(drop)
        };
        let operations: [(Plan, Delete, &[&str]); 3] = [
            (
                Library::plan_delete_branch,
                Library::delete_branch,
                &["top", "note", "a", "in/a"],
            ),
            (
                Library::plan_delete_and_reattach,
                Library::delete_and_reattach,
                &["top", "note", "a", "in/a"],
            ),
            (
                |library, id| library.plan_rename(id, &NoteId::new(NEW)),
                rename,
                &["top", "in/top"],
            ),
        ];
        for (plan, delete, ids) in operations {
            for &id in ids {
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
            title: "new".to_owned(),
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
    fn finishing_a_rename_never_replaces_a_file() {
        let folder = folder();
        let library = Library::open(folder.path()).unwrap();
        let journal = library.plan_rename("in/top", &NoteId::new("other/top"));
        library.folder.interrupt(&journal.unwrap(), 0);
        drop(library);
        fs::create_dir(folder.path().join("other")).unwrap();
        fs::write(folder.path().join("other/a.md"), "mine").unwrap();

        let library = Library::open(folder.path()).unwrap();
        assert_eq!(library.note(Reader::Owner, "other/a").unwrap().text, "mine");
        assert_eq!(library.note(Reader::Owner, "in/a").unwrap().text, "a");
        assert!(library.note(Reader::Owner, "other/top").is_some());
        assert!(is_idle(folder.path()));
    }

    #[test]
    fn a_rename_that_stops_halfway_loses_nothing() {
        let folder = folder();
        let mut library = Library::open(folder.path()).unwrap();
        let journal = library.plan_rename("in/top", &NoteId::new("other/top"));
        // The deepest one moves, and then something is in the way.
        let journal = journal.unwrap();
        let steps = journal.steps.len();
        library.folder.interrupt(&journal, steps - 2);
        fs::rename(folder.path().join("other"), folder.path().join("away")).unwrap();
        fs::write(folder.path().join("other"), "").unwrap();
        let draft = Draft {
            title: "new".to_owned(),
            text: "new".to_owned(),
            ..Draft::default()
        };
        let result = library.create(&draft, false);
        assert!(matches!(result, Err(WriteError::Unfinished(_))));

        fs::remove_file(folder.path().join("other")).unwrap();
        fs::rename(folder.path().join("away"), folder.path().join("other")).unwrap();
        library.create(&draft, false).unwrap();
        for id in ["other/top", "other/a", "other/below", "new"] {
            assert!(library.note(Reader::Owner, id).is_some(), "{id}");
        }
        assert!(library.problems(Reader::Owner).is_empty());
        assert!(is_idle(folder.path()));
    }

    #[test]
    fn notes_written_at_the_same_time_stay_in_order() {
        let folder = tempfile::tempdir().unwrap();
        let mut library = Library::open(folder.path()).unwrap();
        let now = "2026-12-31T23:59:59.999999".parse().unwrap();
        for (title, expected) in [
            ("c", "2026-12-31T23:59:59"),
            ("b", "2027-01-01T00:00:00"),
            ("a", "2027-01-01T00:00:01"),
        ] {
            let draft = Draft {
                title: title.to_owned(),
                text: "text".to_owned(),
                ..Draft::default()
            };
            let id = library.create_at(now, &draft, None, false).unwrap();
            let date = library.note(Reader::Owner, id.as_str()).unwrap().date;
            assert_eq!(date, expected.parse().unwrap());
        }
    }

    #[test]
    fn new_notes_follow_the_documented_format() {
        let folder = tempfile::tempdir().unwrap();
        let mut library = Library::open(folder.path()).unwrap();
        let first = Draft {
            title: " Bikes / Looking for one ".to_owned(),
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
            title: "Test ride".to_owned(),
            text: "Test ride done.".to_owned(),
            ..Draft::default()
        };
        let date = "2026-12-26T09:12:05.730218".parse().unwrap();
        library.create_at(date, &second, Some(id), false).unwrap();

        let expected = [
            (
                "Bikes/Looking for one.md",
                "---\ndate: 2026-12-25T14:30:22\ntags:\n  - motorbike\n  - trips\npublic: true\n---\n\
                 Looking for a motorbike\n\nfor long trips.\n",
            ),
            (
                "Bikes/Test ride.md",
                "---\ndate: 2026-12-26T09:12:05\nparent: \"[[Bikes/Looking for one]]\"\n---\n\
                 Test ride done.\n",
            ),
        ];
        let expected = expected.map(|(name, content)| (name.to_owned(), content.to_owned()));
        assert_eq!(files(folder.path()), BTreeMap::from(expected));
        assert!(library.problems(Reader::Owner).is_empty());
    }
}
