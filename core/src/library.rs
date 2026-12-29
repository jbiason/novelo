use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, DirEntry},
    io,
    num::NonZero,
    path::{Path, PathBuf},
    thread,
};

use crate::{
    Note, NoteId, OpenError, Problem, ProblemKind, SearchResult,
    note::{ParsedNote, modified},
    search::Query,
    store::Folder,
};

/// Who is asking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reader {
    /// The one user. Sees everything.
    Owner,
    /// Anyone else. Sees only public threads.
    Visitor,
}

impl Reader {
    fn can_see(self, public: bool) -> bool {
        self == Self::Owner || public
    }
}

/// All the notes in a folder, connected into threads.
#[derive(Debug)]
pub struct Library {
    pub(crate) folder: Folder,
    /// Oldest first.
    pub(crate) notes: Vec<Node>,
    pub(crate) by_id: HashMap<NoteId, usize>,
    /// The files that aren't in `notes`.
    unreadable: Vec<Problem>,
    /// All of them, including the unreadable ones.
    problems: Vec<Problem>,
}

/// A note and its place in a thread. Other notes are indexes in
/// [`Library::notes`].
#[derive(Debug)]
pub(crate) struct Node {
    /// The note as it is in its file, which can say something else about its
    /// place.
    pub parsed: ParsedNote,
    pub parent: Option<usize>,
    /// Oldest first.
    pub followups: Vec<usize>,
    /// The top-level note of the thread.
    pub root: usize,
    /// Whether the thread is public. Only meaningful on top-level notes.
    pub public: bool,
}

/// A thread as shown in the timeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThreadSummary<'a> {
    /// The top-level note.
    pub note: &'a Note,
    pub public: bool,
    /// How many notes there are below the top-level one, at any depth.
    pub followups: usize,
}

/// A whole thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thread<'a> {
    pub public: bool,
    /// Every note, in reading order: each one is followed by everything below
    /// it, and the followups of a note go from oldest to newest. The first is
    /// the top-level note.
    pub entries: Vec<ThreadEntry<'a>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThreadEntry<'a> {
    pub note: &'a Note,
    pub parent: Option<&'a NoteId>,
    /// How far the note is from the top-level one, which is at 0.
    pub depth: usize,
}

impl Library {
    /// Opens a folder, which has to exist, and reads every note in it.
    ///
    /// This includes the folders inside it. Hidden files and folders, links to
    /// folders, and files that don't end in `.md` are ignored.
    /// A file with something wrong never makes this fail; see
    /// [`problems`](Self::problems). A change that was interrupted is
    /// finished first.
    ///
    /// Only one library can be open for each folder.
    pub fn open(folder: impl AsRef<Path>) -> Result<Self, OpenError> {
        let mut library = Self {
            folder: Folder::open(folder.as_ref())?,
            notes: Vec::new(),
            by_id: HashMap::new(),
            unreadable: Vec::new(),
            problems: Vec::new(),
        };

        let path = library.folder.path();
        let (files, unreadable) = find_files(path).map_err(|source| OpenError::Unusable {
            path: path.to_owned(),
            source,
        })?;
        library.unreadable = unreadable;
        let mut notes = Vec::with_capacity(files.len());
        for (file, note) in files.iter().zip(read_all(&files)) {
            match note {
                Ok(note) => notes.extend(note),
                Err(source) => library
                    .unreadable
                    .push(unreadable_file(&file.path, &source)),
            }
        }
        library.connect(notes);
        Ok(library)
    }

    /// Adds, replaces or removes notes, and builds the threads again.
    pub(crate) fn update(&mut self, changes: Vec<(NoteId, Option<ParsedNote>)>) {
        let changed: HashSet<&NoteId> = changes.iter().map(|(id, _)| id).collect();
        let mut notes: Vec<ParsedNote> = std::mem::take(&mut self.notes)
            .into_iter()
            .map(|node| node.parsed)
            .filter(|parsed| !changed.contains(&parsed.note.id))
            .collect();
        notes.extend(changes.into_iter().filter_map(|(_, parsed)| parsed));
        self.connect(notes);
    }

    /// Builds the threads. The order of the notes doesn't matter.
    fn connect(&mut self, mut notes: Vec<ParsedNote>) {
        // With the notes in order, so are the followups added below.
        notes.sort_by(|a, b| (a.note.date, &a.note.id).cmp(&(b.note.date, &b.note.id)));
        self.by_id = notes
            .iter()
            .enumerate()
            .map(|(index, parsed)| (parsed.note.id.clone(), index))
            .collect();

        self.problems = self.unreadable.clone();
        for parsed in &notes {
            let problems = parsed.problems.iter().cloned();
            self.problems.extend(problems.map(|kind| Problem {
                file: parsed.note.id.file_name(),
                kind,
            }));
        }

        let mut parents = Vec::with_capacity(notes.len());
        for parsed in &notes {
            let parent = parsed.parent.as_ref();
            let index = parent.and_then(|id| self.by_id.get(id)).copied();
            if let (Some(id), None) = (parent, index) {
                self.problems.push(Problem {
                    file: parsed.note.id.file_name(),
                    kind: ProblemKind::MissingParent(id.to_string()),
                });
            }
            parents.push(index);
        }
        for members in loops(&parents) {
            // The oldest, since the notes are in order.
            parents[members[0]] = None;
            let ids = members.iter().map(|&index| notes[index].note.id.clone());
            self.problems.push(Problem {
                file: notes[members[0]].note.id.file_name(),
                kind: ProblemKind::ParentLoop(ids.collect()),
            });
        }
        self.problems.sort_by(|a, b| a.file.cmp(&b.file));

        self.notes = notes
            .into_iter()
            .enumerate()
            .map(|(index, parsed)| Node {
                parent: parents[index],
                followups: Vec::new(),
                root: index,
                // With a parent that is missing or in a loop, it stays private.
                public: parsed.public && parsed.parent.is_none(),
                parsed,
            })
            .collect();
        for (index, parent) in parents.into_iter().enumerate() {
            if let Some(parent) = parent {
                self.notes[parent].followups.push(index);
            }
        }
        for root in 0..self.notes.len() {
            if self.notes[root].parent.is_none() {
                for (index, _) in self.branch(root) {
                    self.notes[index].root = root;
                }
            }
        }
    }

    /// Every thread, by its top-level note and with the newest first.
    pub fn timeline(&self, reader: Reader) -> Vec<ThreadSummary<'_>> {
        self.threads(reader)
            .map(|index| self.summary(index))
            .collect()
    }

    /// The threads in which any note has a tag, with the newest first.
    pub fn timeline_with_tag(&self, reader: Reader, tag: &str) -> Vec<ThreadSummary<'_>> {
        let tag = tag.to_lowercase();
        let has_tag = |index: usize| {
            let mut tags = self.notes[index].parsed.note.tags.iter();
            tags.any(|other| other.to_lowercase() == tag)
        };
        self.threads(reader)
            .filter(|&root| self.branch(root).iter().any(|&(index, _)| has_tag(index)))
            .map(|index| self.summary(index))
            .collect()
    }

    /// Every tag that the reader can see on some note, in alphabetical order.
    ///
    /// Tags that are only different in case are the same, and are spelled as in
    /// the oldest note.
    pub fn tags(&self, reader: Reader) -> Vec<&str> {
        let mut tags = BTreeMap::new();
        for note in self.visible(reader) {
            for tag in &note.tags {
                tags.entry(tag.to_lowercase()).or_insert(tag.as_str());
            }
        }
        tags.into_values().collect()
    }

    /// The notes that have every word of the query in their title or text, with
    /// the newest first. Case and accents don't matter.
    pub fn search(&self, reader: Reader, query: &str) -> Vec<SearchResult<'_>> {
        let query = Query::new(query);
        let notes = self.visible(reader).rev();
        notes
            .filter_map(|note| {
                let title = note.id.title().map_or("", |_| note.id.as_str());
                let [title_matches, matches] = query.find([title, &note.text])?;
                Some(SearchResult {
                    note,
                    title_matches,
                    matches,
                })
            })
            .collect()
    }

    /// The thread that a note is in, whether or not it is the top-level note.
    ///
    /// For a visitor, a private note is the same as one that doesn't exist.
    pub fn thread(&self, reader: Reader, id: &str) -> Option<Thread<'_>> {
        let root = self.notes[self.find(reader, id)?].root;
        let entries = self
            .branch(root)
            .into_iter()
            .map(|(index, depth)| {
                let node = &self.notes[index];
                ThreadEntry {
                    note: &node.parsed.note,
                    parent: node.parent.map(|parent| &self.notes[parent].parsed.note.id),
                    depth,
                }
            })
            .collect();
        Some(Thread {
            public: self.notes[root].public,
            entries,
        })
    }

    /// A single note.
    ///
    /// For a visitor, a private note is the same as one that doesn't exist.
    pub fn note(&self, reader: Reader, id: &str) -> Option<&Note> {
        self.find(reader, id)
            .map(|index| &self.notes[index].parsed.note)
    }

    /// The files that don't follow the rules, by name. Only the owner is told.
    pub fn problems(&self, reader: Reader) -> &[Problem] {
        match reader {
            Reader::Owner => &self.problems,
            Reader::Visitor => &[],
        }
    }

    pub(crate) fn ids(&self) -> Vec<NoteId> {
        let notes = self.notes.iter();
        notes.map(|node| node.parsed.note.id.clone()).collect()
    }

    fn find(&self, reader: Reader, id: &str) -> Option<usize> {
        let index = *self.by_id.get(id)?;
        self.can_see(reader, index).then_some(index)
    }

    fn can_see(&self, reader: Reader, index: usize) -> bool {
        reader.can_see(self.notes[self.notes[index].root].public)
    }

    /// The notes that a reader can see, with the oldest first.
    fn visible(&self, reader: Reader) -> impl DoubleEndedIterator<Item = &Note> {
        let notes = self.notes.iter().enumerate();
        notes
            .filter(move |&(index, _)| self.can_see(reader, index))
            .map(|(_, node)| &node.parsed.note)
    }

    /// The top-level notes that a reader can see, with the newest first.
    fn threads(&self, reader: Reader) -> impl Iterator<Item = usize> {
        (0..self.notes.len())
            .rev()
            .filter(move |&index| self.notes[index].parent.is_none() && self.can_see(reader, index))
    }

    fn summary(&self, root: usize) -> ThreadSummary<'_> {
        ThreadSummary {
            note: &self.notes[root].parsed.note,
            public: self.notes[root].public,
            followups: self.branch(root).len() - 1,
        }
    }

    /// A note and everything below it, in reading order and with the depth from
    /// that note. Not recursive, as a thread can be of any depth.
    pub(crate) fn branch(&self, index: usize) -> Vec<(usize, usize)> {
        let mut branch = Vec::new();
        let mut pending = vec![(index, 0)];
        while let Some((index, depth)) = pending.pop() {
            branch.push((index, depth));
            let followups = self.notes[index].followups.iter().rev();
            pending.extend(followups.map(|&followup| (followup, depth + 1)));
        }
        branch
    }
}

/// A file that can be a note.
struct NoteFile {
    /// Inside the notes folder, with `/` and including `.md`.
    path: String,
    entry: DirEntry,
}

fn unreadable_file(path: &str, error: &io::Error) -> Problem {
    Problem {
        file: path.to_owned(),
        kind: ProblemKind::Unreadable(error.to_string()),
    }
}

/// Every file that can be a note, in the notes folder and those inside it, and
/// what couldn't be read. It only fails for the notes folder itself.
fn find_files(root: &Path) -> io::Result<(Vec<NoteFile>, Vec<Problem>)> {
    let mut files = Vec::new();
    let mut problems = Vec::new();
    let mut folders: Vec<(PathBuf, String)> = vec![(root.to_owned(), String::new())];
    while let Some((folder, prefix)) = folders.pop() {
        let entries = fs::read_dir(&folder).and_then(Iterator::collect::<io::Result<Vec<_>>>);
        let entries = match entries {
            Ok(entries) => entries,
            Err(error) if prefix.is_empty() => return Err(error),
            Err(error) => {
                problems.push(unreadable_file(prefix.trim_end_matches('/'), &error));
                continue;
            }
        };
        for entry in entries {
            let name = entry.file_name();
            let path = format!("{prefix}{}", name.to_string_lossy());
            if name.to_string_lossy().starts_with('.') {
                continue;
            }
            // Not for links, which could go around in circles.
            let is_folder = entry.file_type().is_ok_and(|file_type| file_type.is_dir());
            if !is_folder && !path.ends_with(".md") {
                continue;
            }
            if name.to_str().is_none() {
                let error = io::Error::other("the filename is not valid Unicode");
                problems.push(unreadable_file(&path, &error));
            } else if is_folder {
                folders.push((entry.path(), path + "/"));
            } else {
                files.push(NoteFile { path, entry });
            }
        }
    }
    Ok((files, problems))
}

/// Reads every file, in the order given.
///
/// Most of the time to load a folder goes to waiting for the disk, one small
/// file after another, so this uses several threads.
fn read_all(files: &[NoteFile]) -> Vec<io::Result<Option<ParsedNote>>> {
    let threads = thread::available_parallelism().map_or(1, NonZero::get);
    let share = files.len().div_ceil(threads).max(1);
    thread::scope(|scope| {
        let readers: Vec<_> = files
            .chunks(share)
            .map(|files| scope.spawn(|| files.iter().map(read).collect::<Vec<_>>()))
            .collect();
        readers
            .into_iter()
            .flat_map(|reader| reader.join().expect("reading notes doesn't panic"))
            .collect()
    })
}

/// Reads a note, or `None` if the file isn't one.
fn read(NoteFile { path, entry }: &NoteFile) -> io::Result<Option<ParsedNote>> {
    let id = NoteId::new(path.strip_suffix(".md").unwrap_or(path));
    let path = entry.path();
    let mut file_type = entry.file_type()?;
    if file_type.is_symlink() {
        file_type = fs::metadata(&path)?.file_type();
    }
    if !file_type.is_file() {
        return Ok(None);
    }
    let content = fs::read(&path)?;
    let modified = || modified(&path).unwrap_or_default();
    Ok(Some(ParsedNote::parse(id, &content, modified)))
}

/// Every loop in the parents, each in ascending order.
fn loops(parents: &[Option<usize>]) -> Vec<Vec<usize>> {
    let mut loops = Vec::new();
    // The walk in which each note was first reached.
    let mut reached = vec![None; parents.len()];
    for start in 0..parents.len() {
        let mut current = Some(start);
        while let Some(index) = current.filter(|&index| reached[index].is_none()) {
            reached[index] = Some(start);
            current = parents[index];
        }
        // Stopping at a note from this same walk means going around.
        if let Some(first) = current.filter(|&index| reached[index] == Some(start)) {
            let mut members = vec![first];
            let mut next = parents[first];
            while let Some(index) = next.filter(|&index| index != first) {
                members.push(index);
                next = parents[index];
            }
            members.sort_unstable();
            loops.push(members);
        }
    }
    loops
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};

    use chrono::{Days, NaiveDate};
    use proptest::prelude::*;

    use super::*;
    use crate::Version;

    fn library(notes: Vec<ParsedNote>) -> Library {
        let mut library = Library::open(tempfile::tempdir().unwrap()).unwrap();
        library.connect(notes);
        library
    }

    /// Notes with any parents: missing ones, themselves, loops and valid ones.
    fn any_notes() -> impl Strategy<Value = Vec<ParsedNote>> {
        let note = (proptest::option::of(0usize..45), any::<bool>(), 0u64..20);
        proptest::collection::vec(note, 0..40).prop_map(|notes| {
            let start = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
            let notes = notes.into_iter().enumerate();
            notes
                .map(|(index, (parent, public, day))| ParsedNote {
                    note: Note {
                        id: NoteId::new(index.to_string()),
                        date: (start + Days::new(day)).into(),
                        tags: Vec::new(),
                        text: String::new(),
                        read_only: false,
                        version: Version::of(b""),
                    },
                    parent: parent.map(|parent| NoteId::new(parent.to_string())),
                    public,
                    dated_by_file: false,
                    problems: Vec::new(),
                })
                .collect()
        })
    }

    fn threads(library: &Library, reader: Reader) -> Vec<Thread<'_>> {
        let timeline = library.timeline(reader).into_iter();
        timeline
            .map(|summary| {
                let thread = library.thread(reader, summary.note.id.as_str()).unwrap();
                assert_eq!(thread.entries.len(), summary.followups + 1);
                assert_eq!(thread.public, summary.public);
                thread
            })
            .collect()
    }

    proptest! {
        #[test]
        fn every_note_is_in_exactly_one_thread(notes in any_notes()) {
            let library = library(notes.clone());
            let mut seen = HashSet::new();
            for thread in threads(&library, Reader::Owner) {
                for entry in &thread.entries {
                    prop_assert!(seen.insert(entry.note.id.clone()));
                    let same = library.thread(Reader::Owner, entry.note.id.as_str());
                    prop_assert_eq!(same.as_ref(), Some(&thread));
                }
            }
            prop_assert_eq!(seen.len(), notes.len());
        }

        #[test]
        fn a_changed_parent_is_always_reported(notes in any_notes()) {
            let library = library(notes.clone());
            let written: HashMap<_, _> =
                notes.iter().map(|n| (&n.note.id, n.parent.as_ref())).collect();
            for thread in threads(&library, Reader::Owner) {
                for entry in &thread.entries {
                    let file = entry.note.id.file_name();
                    let reported = library.problems.iter().any(|p| p.file == file);
                    prop_assert_eq!(entry.parent != written[&entry.note.id], reported);
                }
            }
        }

        #[test]
        fn visitors_only_see_threads_whose_first_note_is_public(notes in any_notes()) {
            let library = library(notes.clone());
            let public: HashSet<_> = notes
                .iter()
                .filter(|n| n.public && n.parent.is_none())
                .map(|n| n.note.id.clone())
                .collect();
            for thread in threads(&library, Reader::Owner) {
                let visible = public.contains(&thread.entries[0].note.id);
                for entry in &thread.entries {
                    let id = entry.note.id.as_str();
                    prop_assert_eq!(library.note(Reader::Visitor, id).is_some(), visible);
                    prop_assert_eq!(library.thread(Reader::Visitor, id).is_some(), visible);
                }
            }
            prop_assert_eq!(threads(&library, Reader::Visitor).len(), public.len());
        }

        #[test]
        fn the_order_of_the_files_does_not_matter(
            (notes, shuffled) in any_notes().prop_flat_map(|notes| {
                (Just(notes.clone()), Just(notes).prop_shuffle())
            })
        ) {
            let a = library(notes);
            let b = library(shuffled);
            prop_assert_eq!(threads(&a, Reader::Owner), threads(&b, Reader::Owner));
            prop_assert_eq!(a.problems, b.problems);
        }
    }

    #[test]
    fn a_very_deep_thread_is_fine() {
        let date = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap().into();
        let notes = (0..100_000).map(|index: usize| ParsedNote {
            note: Note {
                id: NoteId::new(index.to_string()),
                date,
                tags: Vec::new(),
                text: String::new(),
                read_only: false,
                version: Version::of(b""),
            },
            parent: index.checked_sub(1).map(|p| NoteId::new(p.to_string())),
            public: true,
            dated_by_file: false,
            problems: Vec::new(),
        });
        let library = library(notes.collect());
        let thread = library.thread(Reader::Visitor, "50000").unwrap();
        assert_eq!(thread.entries.last().unwrap().depth, 99_999);
    }
}
