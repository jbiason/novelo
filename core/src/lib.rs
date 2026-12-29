//! The core of Novelo: note files, threads and visibility.
//!
//! Everything here is independent of any interface. Notes are Markdown files in
//! a folder and the ones inside it; [`Library::open`] reads them all and connects
//! them into threads. Every read says who is asking, a [`Reader`], and returns only what
//! that reader may see. Changes are only for the owner, so an interface must
//! know that it is talking to them before making any.

mod length;
mod library;
mod note;
mod problem;
mod search;
mod store;
mod title;
mod write;

pub use length::{MAX_LENGTH, text_length};
pub use library::{Library, Reader, Thread, ThreadEntry, ThreadSummary};
pub use note::{Note, NoteId, Version};
pub use problem::{Problem, ProblemKind};
pub use search::SearchResult;
pub use store::OpenError;
pub use title::TitleError;
pub use write::{Draft, WriteError};
