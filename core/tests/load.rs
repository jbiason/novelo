//! Loading folders of real files.

use std::{fs, path::Path};

use chrono::{DateTime, Local, NaiveDateTime};
use novelo_core::{Library, NoteId, OpenError, Problem, ProblemKind, Reader};
use tempfile::TempDir;

fn folder(files: &[(&str, &str)]) -> TempDir {
    let folder = tempfile::tempdir().unwrap();
    for (name, content) in files {
        let path = folder.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    folder
}

fn load(files: &[(&str, &str)]) -> Library {
    Library::open(folder(files).path()).unwrap()
}

fn date(date: &str) -> NaiveDateTime {
    date.parse().unwrap()
}

/// The problems, as (file, kind).
fn problems(library: &Library) -> Vec<(&str, &ProblemKind)> {
    let problems = library.problems(Reader::Owner).iter();
    problems
        .map(|Problem { file, kind }| (file.as_str(), kind))
        .collect()
}

/// A thread as (ID, depth).
fn outline(library: &Library, id: &str) -> Vec<(String, usize)> {
    let thread = library.thread(Reader::Owner, id).unwrap();
    let entries = thread.entries.iter();
    entries
        .map(|entry| (entry.note.id.to_string(), entry.depth))
        .collect()
}

fn timeline(library: &Library, reader: Reader) -> Vec<&str> {
    let timeline = library.timeline(reader).into_iter();
    timeline.map(|thread| thread.note.id.as_str()).collect()
}

fn is_top_level_and_private(library: &Library, id: &str) -> bool {
    timeline(library, Reader::Owner).contains(&id) && library.note(Reader::Visitor, id).is_none()
}

/// Two files from before there were titles.
const EXAMPLE: [(&str, &str); 2] = [
    (
        "2026-12-25T14-30-22-481093.md",
        "---\ndate: 2026-12-25T14:30:22\ntags:\n  - motorbike\npublic: true\n---\n\
         Looking for a motorbike that is comfortable on long trips.\n",
    ),
    (
        "2026-12-26T09-12-05-730218.md",
        "---\ndate: 2026-12-26T09:12:05\nparent: \"[[2026-12-25T14-30-22-481093]]\"\n---\n\
         Test ride done. Too heavy in the city, great on the road.\n",
    ),
];

#[test]
fn reads_notes_without_titles() {
    let library = load(&EXAMPLE);
    assert_eq!(problems(&library), []);

    for reader in [Reader::Owner, Reader::Visitor] {
        let timeline = library.timeline(reader);
        assert_eq!(timeline.len(), 1);
        assert_eq!(timeline[0].followups, 1);
        assert!(timeline[0].public);

        let thread = library
            .thread(reader, "2026-12-26T09-12-05-730218")
            .unwrap();
        assert!(thread.public);
        let [first, second] = thread.entries.as_slice() else {
            panic!("{thread:?}");
        };
        assert_eq!(first.note.id.as_str(), "2026-12-25T14-30-22-481093");
        assert_eq!(first.note.id.title(), None);
        assert_eq!(first.note.date, date("2026-12-25T14:30:22"));
        assert_eq!(first.note.tags, ["motorbike"]);
        assert_eq!(
            first.note.text,
            "Looking for a motorbike that is comfortable on long trips."
        );
        assert_eq!((first.parent, first.depth), (None, 0));
        assert_eq!((second.parent, second.depth), (Some(&first.note.id), 1));
    }
}

#[test]
fn an_empty_folder_is_an_empty_library() {
    assert!(load(&[]).timeline(Reader::Owner).is_empty());
}

#[test]
fn a_missing_folder_is_an_error() {
    let error = Library::open("/nowhere/at/all").unwrap_err();
    assert!(
        matches!(error, OpenError::Unusable { path, .. } if path == Path::new("/nowhere/at/all"))
    );
}

#[test]
fn ignores_everything_that_is_not_a_note() {
    let folder = folder(&[
        ("note.md", "---\ndate: 2026-01-01\n---\nyes"),
        (".hidden.md", "no"),
        ("notes.txt", "no"),
        ("no-extension", "no"),
        (".obsidian/inside.md", "no"),
        (".trash/inside.md", "no"),
        ("folder/.hidden/inside.md", "no"),
        ("folder/notes.txt", "no"),
    ]);
    fs::create_dir(folder.path().join("folder.md")).unwrap();
    let library = Library::open(folder.path()).unwrap();
    assert_eq!(timeline(&library, Reader::Owner), ["note"]);
    assert_eq!(problems(&library), []);
}

#[test]
fn reads_the_folders_inside() {
    let library = load(&[
        ("a.md", "---\ndate: 2026-01-01\n---\n"),
        ("Bikes/a.md", "---\ndate: 2026-01-02\n---\n"),
        (
            "Bikes/Test/b.md",
            "---\ndate: 2026-01-03\nparent: \"[[Bikes/a]]\"\n---\n",
        ),
        ("folder.md/c.md", "undated"),
    ]);
    let expected = [("Bikes/a", 0), ("Bikes/Test/b", 1)];
    let expected = expected.map(|(id, depth)| (id.to_owned(), depth));
    assert_eq!(outline(&library, "Bikes/Test/b"), expected);
    let note = library.note(Reader::Owner, "Bikes/Test/b").unwrap();
    assert_eq!(note.id.folder(), Some("Bikes/Test"));
    assert_eq!(note.id.title(), Some("b"));
    assert_eq!(
        problems(&library),
        [("folder.md/c.md", &ProblemKind::MissingDate)]
    );
}

#[test]
fn orders_threads_newest_first_and_followups_oldest_first() {
    let library = load(&[
        ("old.md", "---\ndate: 2026-01-01T10:00:00\n---\n"),
        ("new.md", "---\ndate: 2026-01-02T10:00:00\n---\n"),
        ("b.md", "---\ndate: 2026-02-02\nparent: old\n---\n"),
        ("a.md", "---\ndate: 2026-02-03\nparent: old\n---\n"),
        ("b1.md", "---\ndate: 2026-02-04\nparent: b\n---\n"),
        // Same date: by ID.
        ("a2.md", "---\ndate: 2026-02-05\nparent: a\n---\n"),
        ("a1.md", "---\ndate: 2026-02-05\nparent: a\n---\n"),
    ]);
    assert_eq!(timeline(&library, Reader::Owner), ["new", "old"]);
    let expected = [
        ("old", 0),
        ("b", 1),
        ("b1", 2),
        ("a", 1),
        ("a1", 2),
        ("a2", 2),
    ];
    let expected = expected.map(|(id, depth)| (id.to_owned(), depth));
    assert_eq!(outline(&library, "a1"), expected);
}

#[test]
fn accepts_every_way_to_write_a_parent() {
    for parent in [
        "\"[[top]]\"",
        "[[top]]",
        "\"[[top.md]]\"",
        "\"[[top|label]]\"",
        "\"[[top#heading]]\"",
        "top",
        "top.md",
        "\n  - \"[[top]]\"",
    ] {
        let followup = format!("---\ndate: 2026-01-02\nparent: {parent}\n---\n");
        let library = load(&[
            ("top.md", "---\ndate: 2026-01-01\n---\n"),
            ("f.md", &followup),
        ]);
        assert_eq!(problems(&library), [], "{parent}");
        assert_eq!(timeline(&library, Reader::Owner), ["top"], "{parent}");
    }
}

#[test]
fn an_empty_parent_is_no_parent() {
    for parent in ["", "\"\"", "[]", "null"] {
        let note = format!("---\ndate: 2026-01-02\nparent: {parent}\npublic: true\n---\n");
        let library = load(&[("note.md", &note)]);
        assert_eq!(problems(&library), [], "{parent}");
        assert_eq!(timeline(&library, Reader::Visitor), ["note"], "{parent}");
    }
}

#[test]
fn accepts_dates_with_and_without_a_time() {
    for (written, expected) in [
        ("2026-12-25T14:30:22", "2026-12-25T14:30:22"),
        ("\"2026-12-25T14:30:22\"", "2026-12-25T14:30:22"),
        ("2026-12-25T14:30:22.5", "2026-12-25T14:30:22.5"),
        ("2026-12-25 14:30:22", "2026-12-25T14:30:22"),
        ("2026-12-25T14:30", "2026-12-25T14:30:00"),
        ("2026-12-25", "2026-12-25T00:00:00"),
    ] {
        let library = load(&[("note.md", &format!("---\ndate: {written}\n---\n"))]);
        assert_eq!(problems(&library), [], "{written}");
        let note = library.note(Reader::Owner, "note").unwrap();
        assert_eq!(note.date, date(expected), "{written}");
    }

    let library = load(&[("note.md", "---\ndate: 2026-12-25T14:30:22Z\n---\n")]);
    let expected: DateTime<Local> = "2026-12-25T14:30:22Z".parse().unwrap();
    let note = library.note(Reader::Owner, "note").unwrap();
    assert_eq!(note.date, expected.naive_local());
}

#[test]
fn keeps_valid_tags_and_reports_the_others() {
    let library = load(&[
        (
            "list.md",
            "---\ndate: 2026-01-01\npublic: true\n\
             tags: [One, one, '#two', a/b_c-d, São, 2026, two words, 'x,y']\n---\n",
        ),
        (
            "line.md",
            "---\ndate: 2026-01-01\ntags: one, two three\n---\n",
        ),
        (
            "none.md",
            "---\ndate: 2026-01-01\ntags:\n---\n#text is not a tag",
        ),
    ]);
    let tags = |id| &library.note(Reader::Owner, id).unwrap().tags;
    assert_eq!(tags("list"), &["One", "two", "a/b_c-d", "São"]);
    assert_eq!(tags("line"), &["one", "two", "three"]);
    assert!(tags("none").is_empty());

    let invalid = |tag: &str| ProblemKind::InvalidTag(tag.to_owned());
    assert_eq!(
        problems(&library),
        [
            ("list.md", &invalid("2026")),
            ("list.md", &invalid("two words")),
            ("list.md", &invalid("x,y")),
        ]
    );
    // A bad tag is no reason to hide a public note.
    assert!(library.note(Reader::Visitor, "list").is_some());
}

#[test]
fn only_true_on_the_top_level_note_makes_a_thread_public() {
    let library = load(&[
        ("private.md", "---\ndate: 2026-01-01\n---\n"),
        (
            "followup.md",
            "---\ndate: 2026-01-02\nparent: private\npublic: true\n---\n",
        ),
        ("text.md", "---\ndate: 2026-01-03\npublic: \"true\"\n---\n"),
        ("no.md", "---\ndate: 2026-01-04\npublic: false\n---\n"),
        ("public.md", "---\ndate: 2026-01-05\npublic: true\n---\n"),
        (
            "shown.md",
            "---\ndate: 2026-01-06\nparent: public\npublic: false\n---\n",
        ),
    ]);
    assert_eq!(timeline(&library, Reader::Visitor), ["public"]);
    for id in ["private", "followup", "text", "no"] {
        assert!(library.thread(Reader::Visitor, id).is_none(), "{id}");
        assert!(library.note(Reader::Visitor, id).is_none(), "{id}");
        assert!(library.note(Reader::Owner, id).is_some(), "{id}");
    }
    assert!(library.note(Reader::Visitor, "shown").is_some());
}

#[test]
fn reads_files_from_other_editors() {
    let library = load(&[
        (
            "crlf.md",
            "---\r\ndate: 2026-01-01\r\n---\r\nOne\r\nTwo\r\n",
        ),
        ("bom.md", "\u{feff}---\ndate: 2026-01-01\n---\ntext"),
        (
            "rule.md",
            "---\ndate: 2026-01-01\nother: kept\n---\n\nabove\n\n---\n\nbelow\n",
        ),
        ("no-text.md", "---\ndate: 2026-01-01\n---"),
    ]);
    assert_eq!(problems(&library), []);
    let text = |id| library.note(Reader::Owner, id).unwrap().text.as_str();
    assert_eq!(text("crlf"), "One\r\nTwo");
    assert_eq!(text("bom"), "text");
    assert_eq!(text("rule"), "above\n\n---\n\nbelow");
    assert_eq!(text("no-text"), "");
}

#[test]
fn a_top_level_note_without_a_date_is_private() {
    let folder = folder(&[
        ("plain.md", "Just text"),
        ("empty.md", "---\n---\nNo properties"),
        ("no-date.md", "---\npublic: true\n---\nText"),
        (
            "bad-date.md",
            "---\ndate: yesterday\npublic: true\n---\nText",
        ),
    ]);
    let modified = fs::metadata(folder.path().join("plain.md")).unwrap();
    let modified: DateTime<Local> = modified.modified().unwrap().into();

    let library = Library::open(folder.path()).unwrap();
    let invalid = ProblemKind::InvalidDate("yesterday".to_owned());
    assert_eq!(
        problems(&library),
        [
            ("bad-date.md", &invalid),
            ("empty.md", &ProblemKind::MissingDate),
            ("no-date.md", &ProblemKind::MissingDate),
            ("plain.md", &ProblemKind::MissingDate),
        ]
    );
    for id in ["plain", "empty", "no-date", "bad-date"] {
        assert!(is_top_level_and_private(&library, id), "{id}");
        assert!(!library.note(Reader::Owner, id).unwrap().read_only, "{id}");
    }
    let plain = library.note(Reader::Owner, "plain").unwrap();
    assert_eq!(plain.text, "Just text");
    assert_eq!(plain.date, modified.naive_local());
}

#[test]
fn a_followup_without_a_date_stays_in_its_thread() {
    let library = load(&[
        ("public.md", "---\ndate: 2026-01-01\npublic: true\n---\n"),
        ("private.md", "---\ndate: 2026-01-01\n---\n"),
        ("shown.md", "---\nparent: public\n---\n"),
        ("below.md", "---\ndate: 2026-01-02\nparent: shown\n---\n"),
        (
            "hidden.md",
            "---\nparent: private\ndate: soon\npublic: true\n---\n",
        ),
    ]);
    assert_eq!(timeline(&library, Reader::Owner), ["public", "private"]);
    let expected = [("public", 0), ("shown", 1), ("below", 2)];
    let expected = expected.map(|(id, depth)| (id.to_owned(), depth));
    assert_eq!(outline(&library, "below"), expected);
    assert!(library.note(Reader::Visitor, "shown").is_some());
    assert!(library.note(Reader::Visitor, "hidden").is_none());

    let invalid = ProblemKind::InvalidDate("soon".to_owned());
    let missing = ProblemKind::MissingDate;
    assert_eq!(
        problems(&library),
        [("hidden.md", &invalid), ("shown.md", &missing)]
    );
}

#[test]
fn a_missing_date_comes_from_the_filename_if_it_has_one() {
    let folder = folder(&[
        ("2026-12-25T14-30-22-481093.md", "No properties"),
        ("2026-12-25T14-30-23-000001.md", "---\ndate: soon\n---\n"),
        ("2026-12-25T14-30-24-000000.md", "---\nbroken: [\n---\n"),
        // The property wins.
        (
            "2026-12-25T14-30-25-000000.md",
            "---\ndate: 2020-01-01\n---\n",
        ),
        // Not quite timestamps.
        ("2026-12-25.md", ""),
        ("2026-13-25T14-30-22-481093.md", ""),
        ("2026-12-25T14-30-22-481093 copy.md", ""),
        ("2026-12-25T14-30-22-48.md", ""),
    ]);
    let library = Library::open(folder.path()).unwrap();
    let date_of = |id| library.note(Reader::Owner, id).unwrap().date;
    for (id, expected) in [
        ("2026-12-25T14-30-22-481093", "2026-12-25T14:30:22.481093"),
        ("2026-12-25T14-30-23-000001", "2026-12-25T14:30:23.000001"),
        ("2026-12-25T14-30-24-000000", "2026-12-25T14:30:24"),
        ("2026-12-25T14-30-25-000000", "2020-01-01T00:00:00"),
    ] {
        assert_eq!(date_of(id), date(expected), "{id}");
        assert_eq!(library.note(Reader::Visitor, id), None, "{id}");
    }
    for id in [
        "2026-12-25",
        "2026-13-25T14-30-22-481093",
        "2026-12-25T14-30-22-481093 copy",
        "2026-12-25T14-30-22-48",
    ] {
        let metadata = fs::metadata(folder.path().join(format!("{id}.md"))).unwrap();
        let modified: DateTime<Local> = metadata.modified().unwrap().into();
        assert_eq!(date_of(id), modified.naive_local(), "{id}");
    }
}

#[test]
fn a_note_with_broken_properties_is_shown_raw_and_read_only() {
    let folder = folder(&[
        ("syntax.md", "---\ndate: [2026\npublic: true\n---\nText"),
        (
            "twice.md",
            "---\ndate: 2026-01-01\npublic: false\npublic: true\n---\n",
        ),
        ("list.md", "---\n- date\n---\n"),
        ("open.md", "---\ndate: 2026-01-01\npublic: true\nText"),
    ]);
    fs::write(
        folder.path().join("latin1.md"),
        b"---\ndate: 2026-01-01\npublic: true\n---\nEndere\xe7o",
    )
    .unwrap();

    let library = Library::open(folder.path()).unwrap();
    for id in ["syntax", "twice", "list", "open", "latin1"] {
        assert!(is_top_level_and_private(&library, id), "{id}");
        let note = library.note(Reader::Owner, id).unwrap();
        assert!(note.read_only && note.text.starts_with("---\n"), "{id}");
        let found = problems(&library);
        let (_, kind) = found
            .iter()
            .find(|(file, _)| *file == format!("{id}.md"))
            .unwrap();
        assert!(matches!(kind, ProblemKind::InvalidProperties(_)), "{id}");
    }
    assert_eq!(problems(&library).len(), 5);
}

#[test]
fn a_note_with_a_missing_parent_is_private_even_if_marked_public() {
    let library = load(&[
        (
            "orphan.md",
            "---\ndate: 2026-01-01\nparent: \"[[gone]]\"\npublic: true\n---\n",
        ),
        ("below.md", "---\ndate: 2026-01-02\nparent: orphan\n---\n"),
        (
            "nonsense.md",
            "---\ndate: 2026-01-01\nparent: [a, b]\npublic: true\n---\n",
        ),
    ]);
    assert!(is_top_level_and_private(&library, "orphan"));
    assert!(is_top_level_and_private(&library, "nonsense"));
    assert!(library.note(Reader::Visitor, "below").is_none());
    assert_eq!(outline(&library, "below").len(), 2);

    let missing = ProblemKind::MissingParent("gone".to_owned());
    assert!(problems(&library).contains(&("orphan.md", &missing)));
    assert_eq!(problems(&library).len(), 2);
}

#[test]
fn the_oldest_note_in_a_loop_becomes_top_level() {
    let library = load(&[
        (
            "x.md",
            "---\ndate: 2026-01-03\nparent: y\npublic: true\n---\n",
        ),
        (
            "y.md",
            "---\ndate: 2026-01-01\nparent: z\npublic: true\n---\n",
        ),
        (
            "z.md",
            "---\ndate: 2026-01-02\nparent: x\npublic: true\n---\n",
        ),
        // Older than the loop, but only hanging from it.
        ("outside.md", "---\ndate: 2025-01-01\nparent: x\n---\n"),
        (
            "self.md",
            "---\ndate: 2026-01-01\nparent: self\npublic: true\n---\n",
        ),
    ]);
    assert!(is_top_level_and_private(&library, "y"));
    assert!(is_top_level_and_private(&library, "self"));
    let expected = [("y", 0), ("x", 1), ("outside", 2), ("z", 2)];
    let expected = expected.map(|(id, depth)| (id.to_owned(), depth));
    assert_eq!(outline(&library, "z"), expected);
    assert!(library.timeline(Reader::Visitor).is_empty());

    let ids = |ids: &[&str]| -> Vec<String> { ids.iter().map(|id| id.to_string()).collect() };
    let found = problems(&library);
    let [
        ("self.md", ProblemKind::ParentLoop(one)),
        ("y.md", ProblemKind::ParentLoop(three)),
    ] = found.as_slice()
    else {
        panic!("{found:?}");
    };
    assert_eq!(
        one.iter().map(NoteId::to_string).collect::<Vec<_>>(),
        ids(&["self"])
    );
    assert_eq!(
        three.iter().map(NoteId::to_string).collect::<Vec<_>>(),
        ids(&["y", "z", "x"])
    );
}

#[test]
fn visitors_are_not_told_about_problems() {
    let library = load(&[("plain.md", "Just text")]);
    assert_eq!(library.problems(Reader::Owner).len(), 1);
    assert!(library.problems(Reader::Visitor).is_empty());
}

#[cfg(unix)]
#[test]
fn follows_links_to_files_but_not_to_folders() {
    use std::os::unix::fs::symlink;

    let elsewhere = folder(&[("real.txt", "---\ndate: 2026-01-01\n---\nlinked")]);
    let folder = folder(&[]);
    symlink(
        elsewhere.path().join("real.txt"),
        folder.path().join("link.md"),
    )
    .unwrap();
    symlink(elsewhere.path(), folder.path().join("folder.md")).unwrap();
    let library = Library::open(folder.path()).unwrap();
    assert_eq!(library.note(Reader::Owner, "link").unwrap().text, "linked");
    assert_eq!(timeline(&library, Reader::Owner), ["link"]);
    assert_eq!(problems(&library), []);
}

#[cfg(unix)]
#[test]
fn a_file_that_cannot_be_read_does_not_stop_the_others() {
    let folder = folder(&[("note.md", "---\ndate: 2026-01-01\n---\n")]);
    std::os::unix::fs::symlink("/nowhere", folder.path().join("broken.md")).unwrap();
    let library = Library::open(folder.path()).unwrap();
    assert_eq!(timeline(&library, Reader::Owner), ["note"]);
    let found = problems(&library);
    assert!(matches!(
        found.as_slice(),
        [("broken.md", ProblemKind::Unreadable(_))]
    ));
}
