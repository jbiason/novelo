use std::{
    collections::HashMap,
    fs::{self, DirEntry},
    io,
    num::NonZero,
    path::{Path, PathBuf},
    thread,
};

use crate::{
    Note, NoteId, Problem, ProblemKind,
    note::{ParsedNote, id_from_file_name, modified},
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

#[derive(Debug, thiserror::Error)]
#[error("can't read the notes folder {}: {source}", .path.display())]
pub struct LoadError {
    pub path: PathBuf,
    pub source: io::Error,
}

/// All the notes in a folder, connected into threads.
#[derive(Debug)]
pub struct Library {
    /// Oldest first.
    notes: Vec<Node>,
    by_id: HashMap<NoteId, usize>,
    problems: Vec<Problem>,
}

/// A note and its place in a thread. Other notes are indexes in
/// [`Library::notes`].
#[derive(Debug)]
struct Node {
    note: Note,
    parent: Option<usize>,
    /// Oldest first.
    followups: Vec<usize>,
    /// The top-level note of the thread.
    root: usize,
    /// Whether the thread is public. Only meaningful on top-level notes.
    public: bool,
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
    /// Reads every note in a folder.
    ///
    /// Subfolders, hidden files and files that don't end in `.md` are ignored.
    /// A file with something wrong never makes this fail; see
    /// [`problems`](Self::problems).
    pub fn load(folder: impl AsRef<Path>) -> Result<Self, LoadError> {
        let folder = folder.as_ref();
        let error = |source| LoadError {
            path: folder.to_owned(),
            source,
        };

        let entries: Vec<DirEntry> = fs::read_dir(folder)
            .and_then(Iterator::collect)
            .map_err(error)?;

        let mut notes = Vec::with_capacity(entries.len());
        let mut problems = Vec::new();
        for (entry, note) in entries.iter().zip(read_all(&entries)) {
            match note {
                Ok(note) => notes.extend(note),
                Err(source) => problems.push(Problem {
                    file: entry.file_name().to_string_lossy().into_owned(),
                    kind: ProblemKind::Unreadable(source.to_string()),
                }),
            }
        }
        Ok(Self::connect(notes, problems))
    }

    /// Builds the threads. The order of the notes doesn't matter.
    fn connect(mut parsed: Vec<ParsedNote>, mut problems: Vec<Problem>) -> Self {
        // With the notes in order, so are the followups added below.
        parsed.sort_by(|a, b| (a.note.date, &a.note.id).cmp(&(b.note.date, &b.note.id)));
        let by_id: HashMap<NoteId, usize> = parsed
            .iter()
            .enumerate()
            .map(|(index, parsed)| (parsed.note.id.clone(), index))
            .collect();

        let mut parents = Vec::with_capacity(parsed.len());
        for note in &mut parsed {
            let parent = note.parent.as_ref().and_then(|id| by_id.get(id)).copied();
            if let (Some(id), None) = (&note.parent, parent) {
                note.problems
                    .push(ProblemKind::MissingParent(id.to_string()));
                note.public = false;
            }
            parents.push(parent);
        }
        for members in loops(&parents) {
            // The oldest, since the notes are in order.
            let first = members[0];
            parents[first] = None;
            let ids = members.iter().map(|&i| parsed[i].note.id.clone()).collect();
            parsed[first].public = false;
            parsed[first].problems.push(ProblemKind::ParentLoop(ids));
        }

        let mut notes = Vec::with_capacity(parsed.len());
        for (index, parsed) in parsed.into_iter().enumerate() {
            let file = parsed.note.id.file_name();
            problems.extend(parsed.problems.into_iter().map(|kind| Problem {
                file: file.clone(),
                kind,
            }));
            notes.push(Node {
                note: parsed.note,
                parent: parents[index],
                followups: Vec::new(),
                root: index,
                public: parsed.public,
            });
        }
        for (index, parent) in parents.into_iter().enumerate() {
            if let Some(parent) = parent {
                notes[parent].followups.push(index);
            }
        }
        problems.sort_by(|a, b| a.file.cmp(&b.file));

        let mut library = Self {
            notes,
            by_id,
            problems,
        };
        for root in 0..library.notes.len() {
            if library.notes[root].parent.is_none() {
                for (index, _) in library.branch(root) {
                    library.notes[index].root = root;
                }
            }
        }
        library
    }

    /// The top-level notes, newest first.
    pub fn timeline(&self, reader: Reader) -> Vec<ThreadSummary<'_>> {
        self.notes
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, node)| node.parent.is_none() && reader.can_see(node.public))
            .map(|(index, node)| ThreadSummary {
                note: &node.note,
                public: node.public,
                followups: self.branch(index).len() - 1,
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
                    note: &node.note,
                    parent: node.parent.map(|parent| &self.notes[parent].note.id),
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
        self.find(reader, id).map(|index| &self.notes[index].note)
    }

    /// The files that don't follow the rules, by name. Only the owner is told.
    pub fn problems(&self, reader: Reader) -> &[Problem] {
        match reader {
            Reader::Owner => &self.problems,
            Reader::Visitor => &[],
        }
    }

    fn find(&self, reader: Reader, id: &str) -> Option<usize> {
        let index = *self.by_id.get(id)?;
        let public = self.notes[self.notes[index].root].public;
        reader.can_see(public).then_some(index)
    }

    /// A note and everything below it, in reading order and with the depth from
    /// that note. Not recursive, as a thread can be of any depth.
    fn branch(&self, index: usize) -> Vec<(usize, usize)> {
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

/// Reads every file, in the order given.
///
/// Most of the time to load a folder goes to waiting for the disk, one small
/// file after another, so this uses several threads.
fn read_all(entries: &[DirEntry]) -> Vec<io::Result<Option<ParsedNote>>> {
    let threads = thread::available_parallelism().map_or(1, NonZero::get);
    let share = entries.len().div_ceil(threads).max(1);
    thread::scope(|scope| {
        let readers: Vec<_> = entries
            .chunks(share)
            .map(|entries| scope.spawn(|| entries.iter().map(read).collect::<Vec<_>>()))
            .collect();
        readers
            .into_iter()
            .flat_map(|reader| reader.join().expect("reading notes doesn't panic"))
            .collect()
    })
}

/// Reads a note, or `None` if the file isn't one.
fn read(entry: &DirEntry) -> io::Result<Option<ParsedNote>> {
    let name = entry.file_name();
    let Some(id) = id_from_file_name(&name.to_string_lossy()) else {
        return Ok(None);
    };
    if name.to_str().is_none() {
        return Err(io::Error::other("the filename is not valid Unicode"));
    }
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
                    },
                    parent: parent.map(|parent| NoteId::new(parent.to_string())),
                    public,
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
            let library = Library::connect(notes.clone(), Vec::new());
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
            let library = Library::connect(notes.clone(), Vec::new());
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
            let library = Library::connect(notes.clone(), Vec::new());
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
            let a = Library::connect(notes, Vec::new());
            let b = Library::connect(shuffled, Vec::new());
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
            },
            parent: index.checked_sub(1).map(|p| NoteId::new(p.to_string())),
            public: true,
            problems: Vec::new(),
        });
        let library = Library::connect(notes.collect(), Vec::new());
        let thread = library.thread(Reader::Visitor, "50000").unwrap();
        assert_eq!(thread.entries.last().unwrap().depth, 99_999);
    }
}
