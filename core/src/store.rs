//! The notes folder on disk: safe writes and unfinished changes.
//!
//! Besides the notes, the folder has two of its own:
//!
//! - `.novelo/`, with the lock, the journal and files still being written;
//! - `.trash/`, with deleted notes. It is the same one that Obsidian uses.

use std::{
    collections::HashSet,
    fs::{self, File, Metadata, OpenOptions, TryLockError},
    io::{self, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};

use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

use crate::{
    NoteId,
    note::{Changes, ParsedNote, modified},
};

const PRIVATE: &str = ".novelo";
const TRASH: &str = ".trash";
const LOCK: &str = "lock";
const JOURNAL: &str = "journal";
const TEMPORARY: &str = ".novelo-tmp-";

#[derive(Debug, thiserror::Error)]
pub enum OpenError {
    #[error("can't use the notes folder {}: {source}", .path.display())]
    Unusable { path: PathBuf, source: io::Error },
    #[error("the notes folder {} is in use by another Novelo", .0.display())]
    InUse(PathBuf),
    /// The journal is still there, so opening the folder again tries again.
    #[error("can't finish the change recorded in {}: {source}", .path.display())]
    Unfinished { path: PathBuf, source: io::Error },
}

/// The notes folder, locked while this exists.
#[derive(Debug)]
pub(crate) struct Folder {
    path: PathBuf,
    _lock: File,
}

/// A change to several files. It is recorded before it starts, to be finished
/// later if it is interrupted.
///
/// The steps say what to do instead of what to write, and they check that it
/// still makes sense. Notes can be edited elsewhere before it is finished.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Journal {
    pub steps: Vec<Step>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Step {
    /// Moves a followup to another parent or, without one, makes it top-level.
    Reattach {
        note: String,
        from: String,
        to: Option<String>,
        /// Only for a note that becomes top-level.
        public: bool,
    },
    Trash {
        note: String,
        /// The filename in the trash.
        to: String,
    },
    /// Gives a note another ID. This doesn't change its followups.
    Move { note: String, to: String },
}

impl Journal {
    /// The notes that this changes. One can be there more than once.
    pub fn notes(&self) -> impl Iterator<Item = NoteId> {
        self.steps.iter().map(|step| match step {
            Step::Reattach { note, .. } | Step::Trash { note, .. } | Step::Move { note, .. } => {
                NoteId::new(note)
            }
        })
    }

    /// The IDs that this gives to notes.
    pub fn new_ids(&self) -> impl Iterator<Item = NoteId> {
        self.steps.iter().filter_map(|step| match step {
            Step::Move { to, .. } => Some(NoteId::new(to)),
            Step::Reattach { .. } | Step::Trash { .. } => None,
        })
    }
}

impl Folder {
    /// Locks the folder and finishes what was interrupted.
    pub fn open(path: &Path) -> Result<Self, OpenError> {
        let unusable = |source| OpenError::Unusable {
            path: path.to_owned(),
            source,
        };
        let path = path.canonicalize().map_err(unusable)?;
        let private = path.join(PRIVATE);
        create_dir(&private).map_err(unusable)?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(private.join(LOCK))
            .map_err(unusable)?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(OpenError::InUse(path)),
            Err(TryLockError::Error(source)) => return Err(unusable(source)),
        }

        let folder = Self { path, _lock: lock };
        folder.remove_temporary_files();
        folder
            .finish_interrupted()
            .map_err(|source| OpenError::Unfinished {
                path: private.join(JOURNAL),
                source,
            })?;
        Ok(folder)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn note_path(&self, id: &NoteId) -> PathBuf {
        self.path.join(id.file_name())
    }

    /// The content of a note, or `None` if it isn't there anymore.
    pub fn read(&self, id: &NoteId) -> io::Result<Option<Vec<u8>>> {
        match fs::read(self.note_path(id)) {
            Ok(content) => Ok(Some(content)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub fn parse(&self, id: &NoteId, content: &[u8]) -> ParsedNote {
        let modified = || modified(&self.note_path(id)).unwrap_or_default();
        ParsedNote::parse(id.clone(), content, modified)
    }

    /// Whether there is anything with the filename of a note.
    pub fn is_taken(&self, id: &NoteId) -> bool {
        fs::symlink_metadata(self.note_path(id)).is_ok()
    }

    /// Creates the folders that a note is in, if they don't exist.
    pub fn create_folders(&self, id: &NoteId) -> io::Result<()> {
        let mut path = self.path.clone();
        for name in id.folder().into_iter().flat_map(|folder| folder.split('/')) {
            let parent = path.clone();
            path.push(name);
            match fs::symlink_metadata(&path) {
                Ok(metadata) if metadata.is_dir() => {}
                // Notes in a link to a folder wouldn't be read again.
                Ok(_) => return Err(io::Error::other(format!("`{name}` is not a folder"))),
                Err(_) => {
                    create_dir(&path)?;
                    sync_dir(&parent);
                }
            }
        }
        Ok(())
    }

    /// Writes a new note, or returns `false` if there is one with that ID.
    pub fn create(&self, id: &NoteId, content: &str) -> io::Result<bool> {
        self.create_folders(id)?;
        let path = self.note_path(id);
        let file = write_temporary(&self.path.join(PRIVATE), content, None, None)?;
        match file.persist_noclobber(&path) {
            Ok(_) => {
                sync_parent(&path);
                Ok(true)
            }
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
            Err(error) => Err(error.error),
        }
    }

    /// Replaces the content of a note.
    pub fn replace(&self, old: &ParsedNote, content: &str) -> io::Result<()> {
        // If this is a link, the file to replace is the one it points to.
        let path = self.note_path(&old.note.id).canonicalize()?;
        let elsewhere = path.parent().filter(|_| !path.starts_with(&self.path));
        let temporary = elsewhere.map_or_else(|| self.path.join(PRIVATE), Path::to_owned);

        let metadata = fs::metadata(&path)?;
        // The date of a note never changes, even if it is the file's.
        let modified = match old.dated_by_file {
            true => Some(metadata.modified()?),
            false => None,
        };
        write_temporary(&temporary, content, Some(&metadata), modified)?.persist(&path)?;
        sync_parent(&path);
        Ok(())
    }

    /// Names for notes in the trash that don't replace what is already there.
    /// The trash has no folders.
    pub fn trash_names(&self, ids: &[NoteId]) -> Vec<String> {
        let trash = self.path.join(TRASH);
        let mut taken = HashSet::new();
        let free = |name: &String| fs::symlink_metadata(trash.join(name)).is_err();
        ids.iter()
            .map(|id| {
                let numbered = (2..).map(|number| format!("{} {number}.md", id.name()));
                let first = std::iter::once(format!("{}.md", id.name()));
                let mut names = first.chain(numbered);
                let name = names.find(|name| free(name) && !taken.contains(name));
                let name = name.expect("there is always another number");
                taken.insert(name.clone());
                name
            })
            .collect()
    }

    /// Records a change, so that from now on it is either finished or can be.
    pub fn record(&self, journal: &Journal) -> io::Result<()> {
        let private = self.path.join(PRIVATE);
        let content = serde_json::to_string_pretty(journal)?;
        write_temporary(&private, &content, None, None)?.persist(private.join(JOURNAL))?;
        sync_dir(&private);
        Ok(())
    }

    /// The change that is recorded and not finished, if there is one.
    pub fn recorded(&self) -> io::Result<Option<Journal>> {
        match fs::read(self.path.join(PRIVATE).join(JOURNAL)) {
            Ok(content) => Ok(Some(serde_json::from_slice(&content)?)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Finishes the recorded change, if there is one, and returns it.
    pub fn finish_interrupted(&self) -> io::Result<Option<Journal>> {
        let Some(journal) = self.recorded()? else {
            return Ok(None);
        };
        for step in &journal.steps {
            self.take(step)?;
        }
        sync_dir(&self.path);
        sync_dir(&self.path.join(TRASH));
        fs::remove_file(self.path.join(PRIVATE).join(JOURNAL))?;
        sync_dir(&self.path.join(PRIVATE));
        Ok(Some(journal))
    }

    /// Takes one step. Does nothing if it was already taken.
    fn take(&self, step: &Step) -> io::Result<()> {
        match step {
            Step::Reattach {
                note,
                from,
                to,
                public,
            } => {
                let id = NoteId::new(note);
                let Some(content) = self.read(&id)? else {
                    return Ok(());
                };
                let parsed = self.parse(&id, &content);
                let changes = Changes {
                    parent: Some(to.as_ref().map(NoteId::new)),
                    public: to.is_none().then_some(*public),
                    ..Changes::default()
                };
                match std::str::from_utf8(&content) {
                    Ok(content) if parsed.parent == Some(NoteId::new(from)) => {
                        let content = changes.apply(content).map_err(io::Error::other)?;
                        self.replace(&parsed, &content)
                    }
                    // Already done, or changed by hand since then.
                    _ => Ok(()),
                }
            }
            Step::Trash { note, to } => {
                let trash = self.path.join(TRASH);
                create_dir(&trash)?;
                let from = self.note_path(&NoteId::new(note));
                rename(&from, &trash.join(to))
            }
            Step::Move { note, to } => {
                let to = NoteId::new(to);
                // Already done, or a file that appeared since then, which must
                // not be lost. The note then stays where it was.
                if self.is_taken(&to) {
                    return Ok(());
                }
                self.create_folders(&to)?;
                rename(&self.note_path(&NoteId::new(note)), &self.note_path(&to))
            }
        }
    }

    /// Removes what a crash left behind. Nothing depends on it.
    fn remove_temporary_files(&self) {
        let entries = fs::read_dir(self.path.join(PRIVATE));
        for entry in entries.into_iter().flatten().flatten() {
            if entry.file_name().to_string_lossy().starts_with(TEMPORARY) {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

/// Writes a file that is ready to be renamed into place. It is removed if it
/// isn't.
fn write_temporary(
    folder: &Path,
    content: &str,
    like: Option<&Metadata>,
    modified: Option<SystemTime>,
) -> io::Result<NamedTempFile> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(TEMPORARY);
    // By default, only the user can read temporary files. A new note should
    // have the same permissions as any other new file.
    #[cfg(unix)]
    builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o666));

    let mut file = builder.tempfile_in(folder)?;
    file.write_all(content.as_bytes())?;
    if let Some(metadata) = like {
        file.as_file().set_permissions(metadata.permissions())?;
    }
    if let Some(modified) = modified {
        file.as_file().set_modified(modified)?;
    }
    file.as_file().sync_all()?;
    Ok(file)
}

/// Renames a file, unless it isn't there anymore.
fn rename(from: &Path, to: &Path) -> io::Result<()> {
    match fs::rename(from, to) {
        Ok(()) => {
            sync_parent(to);
            sync_parent(from);
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn sync_parent(path: &Path) {
    if let Some(parent) = path.parent() {
        sync_dir(parent);
    }
}

fn create_dir(path: &Path) -> io::Result<()> {
    match fs::create_dir(path) {
        Err(_) if path.is_dir() => Ok(()),
        result => result,
    }
}

/// Makes sure that renamed files stay so after a power failure. Not every
/// system can do this, and the files are already in place, so errors don't
/// matter.
fn sync_dir(path: &Path) {
    #[cfg(unix)]
    let _ = File::open(path).and_then(|folder| folder.sync_all());
    #[cfg(not(unix))]
    let _ = path;
}

#[cfg(test)]
impl Folder {
    /// Records a change and takes only its first steps, as if interrupted.
    pub fn interrupt(&self, journal: &Journal, steps: usize) {
        self.record(journal).unwrap();
        for step in &journal.steps[..steps] {
            self.take(step).unwrap();
        }
    }
}
