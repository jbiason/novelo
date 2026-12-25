//! Times loading a folder of notes. The target is 10,000 notes in under a
//! second.
//!
//! With a folder as its argument, loads that one. Otherwise, creates 10,000
//! notes in a temporary folder first.

use std::{error::Error, fs, path::Path, time::Instant};

use chrono::{Duration, NaiveDate};
use novelo_core::{Library, Reader};

const NOTES: usize = 10_000;

fn main() -> Result<(), Box<dyn Error>> {
    if let Some(folder) = std::env::args_os().nth(1) {
        return measure(Path::new(&folder));
    }
    let folder = tempfile::tempdir()?;
    create(folder.path())?;
    measure(folder.path())
}

fn measure(folder: &Path) -> Result<(), Box<dyn Error>> {
    for run in 1..=5 {
        let start = Instant::now();
        let library = Library::load(folder)?;
        let elapsed = start.elapsed();
        let timeline = library.timeline(Reader::Owner);
        let notes: usize = timeline.iter().map(|thread| thread.followups + 1).sum();
        println!(
            "run {run}: {notes} notes, {} threads, {elapsed:.1?}",
            timeline.len()
        );
    }
    Ok(())
}

/// Threads of ten notes, all of them close to the maximum length.
fn create(folder: &Path) -> Result<(), Box<dyn Error>> {
    let start = NaiveDate::from_ymd_opt(2026, 1, 1)
        .unwrap()
        .and_hms_opt(0, 0, 0)
        .unwrap();
    let text = "Lorem ipsum dolor sit amet. ".repeat(17);
    let id = |index: usize| {
        let date = start + Duration::minutes(index as i64);
        date.format("%Y-%m-%dT%H-%M-%S-%6f").to_string()
    };
    for index in 0..NOTES {
        let date = start + Duration::minutes(index as i64);
        let place = match index % 10 {
            0 => "public: true".to_owned(),
            position => format!("parent: \"[[{}]]\"", id(index - position.div_ceil(2))),
        };
        let content = format!(
            "---\ndate: {}\n{place}\ntags:\n  - one\n  - two\n---\n{text}\n",
            date.format("%Y-%m-%dT%H:%M:%S"),
        );
        fs::write(folder.join(format!("{}.md", id(index))), content)?;
    }
    Ok(())
}
