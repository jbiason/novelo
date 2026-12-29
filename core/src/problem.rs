use crate::NoteId;

/// A file that doesn't follow the rules, and why. Files are never fixed
/// automatically.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// The path of the file inside the notes folder, including `.md`.
    pub file: String,
    pub kind: ProblemKind,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProblemKind {
    /// The file couldn't be read, so its note isn't shown at all.
    #[error("the file can't be read: {0}")]
    Unreadable(String),
    /// The note is shown as raw text and can't be edited.
    #[error("the properties can't be understood: {0}")]
    InvalidProperties(String),
    /// The note is dated by its filename, if that is a timestamp, or by the
    /// file's modification time. It is private if it is a top-level one.
    #[error("there is no date")]
    MissingDate,
    /// Treated like a missing date.
    #[error("the date `{0}` can't be understood")]
    InvalidDate(String),
    #[error("the parent `{0}` doesn't exist")]
    MissingParent(String),
    /// The notes are each other's parents. Reported once, on the oldest, which
    /// is the one shown as top-level.
    #[error("the parents form a loop: {}", list(.0))]
    ParentLoop(Vec<NoteId>),
    /// The tag is ignored. This doesn't affect the rest of the note.
    #[error("`{0}` is not a valid tag")]
    InvalidTag(String),
}

fn list(ids: &[NoteId]) -> String {
    let ids: Vec<&str> = ids.iter().map(NoteId::as_str).collect();
    ids.join(", ")
}
