//! The core of Novelo: note files, threads and visibility.
//!
//! Everything here is independent of any interface. Notes are Markdown files in
//! a single folder; [`Library::load`] reads them all and connects them into
//! threads. Every read says who is asking, a [`Reader`], and returns only what
//! that reader may see.

mod length;
mod library;
mod note;
mod problem;

pub use length::{MAX_LENGTH, text_length};
pub use library::{Library, LoadError, Reader, Thread, ThreadEntry, ThreadSummary};
pub use note::{Note, NoteId};
pub use problem::{Problem, ProblemKind};
