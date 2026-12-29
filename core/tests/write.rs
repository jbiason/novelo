//! Changing real files.

use std::{fs, path::Path};

use novelo_core::{
    Draft, Library, MAX_LENGTH, NoteId, OpenError, Reader, TitleError, Version, WriteError,
};
use proptest::prelude::*;
use tempfile::TempDir;

struct Folder {
    folder: TempDir,
    library: Library,
}

impl Folder {
    fn new(files: &[(&str, &str)]) -> Self {
        let folder = tempfile::tempdir().unwrap();
        for (name, content) in files {
            let path = folder.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }
        let library = Library::open(folder.path()).unwrap();
        Self { folder, library }
    }

    fn write(&self, name: &str, content: &str) {
        fs::write(self.folder.path().join(name), content).unwrap();
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.folder.path().join(name)).unwrap()
    }

    fn exists(&self, name: &str) -> bool {
        self.folder.path().join(name).exists()
    }

    fn version(&self, id: &str) -> Version {
        self.library.note(Reader::Owner, id).unwrap().version
    }

    /// Changes the text and tags, but not the title.
    fn edit(&mut self, id: &str, text: &str, tags: &[&str]) -> Result<(), WriteError> {
        let title = self.library.draft(Reader::Owner, id).unwrap().title;
        let draft = draft(&title, text, tags);
        let new = self.library.edit(id, self.version(id), &draft)?;
        assert_eq!(new.as_str(), id);
        Ok(())
    }

    fn rename(&mut self, id: &str, title: &str) -> Result<NoteId, WriteError> {
        let draft = Draft {
            title: title.to_owned(),
            ..self.library.draft(Reader::Owner, id).unwrap()
        };
        self.library.edit(id, self.version(id), &draft)
    }

    fn set_public(&mut self, id: &str, public: bool) -> Result<(), WriteError> {
        self.library.set_public(id, self.version(id), public)
    }

    fn delete_branch(&mut self, id: &str) -> Result<(), WriteError> {
        self.library.delete_branch(id, self.version(id))
    }

    fn delete_and_reattach(&mut self, id: &str) -> Result<(), WriteError> {
        self.library.delete_and_reattach(id, self.version(id))
    }

    fn sees(&self, reader: Reader, id: &str) -> bool {
        self.library.note(reader, id).is_some()
    }
}

fn draft(title: &str, text: &str, tags: &[&str]) -> Draft {
    Draft {
        title: title.to_owned(),
        text: text.to_owned(),
        tags: tags.iter().map(|tag| tag.to_string()).collect(),
    }
}

/// Everything that an interface can show.
fn everything(library: &Library) -> String {
    let mut everything = format!("{:?}\n", library.problems(Reader::Owner));
    for reader in [Reader::Owner, Reader::Visitor] {
        everything += &format!("{reader:?} {:?}\n", library.tags(reader));
        for summary in library.timeline(reader) {
            let thread = library.thread(reader, summary.note.id.as_str()).unwrap();
            everything += &format!("{summary:?}\n{thread:?}\n");
        }
    }
    everything
}

const THREAD: [(&str, &str); 5] = [
    ("top.md", "---\ndate: 2026-01-01\npublic: true\n---\ntop\n"),
    (
        "middle.md",
        "---\ndate: 2026-01-02\nparent: top\n---\nmiddle\n",
    ),
    (
        "one.md",
        "---\ndate: 2026-01-03\nparent: middle\n---\none\n",
    ),
    (
        "two.md",
        "---\ndate: 2026-01-04\nparent: middle\n---\ntwo\n",
    ),
    (
        "below.md",
        "---\ndate: 2026-01-05\nparent: one\n---\nbelow\n",
    ),
];

#[test]
fn a_new_note_is_private_unless_asked() {
    let mut folder = Folder::new(&[]);
    let private = folder
        .library
        .create(&draft("a", "text", &[]), false)
        .unwrap();
    let public = folder
        .library
        .create(&draft("b", "text", &[]), true)
        .unwrap();
    assert!(!folder.sees(Reader::Visitor, private.as_str()));
    assert!(folder.sees(Reader::Visitor, public.as_str()));
    let below = folder
        .library
        .follow_up(public.as_str(), &draft("c", "text", &[]))
        .unwrap();
    assert!(folder.sees(Reader::Visitor, below.as_str()));
    let below = folder
        .library
        .follow_up(private.as_str(), &draft("d", "text", &[]))
        .unwrap();
    assert!(!folder.sees(Reader::Visitor, below.as_str()));
}

#[test]
fn a_followup_needs_a_parent() {
    let mut folder = Folder::new(&[("top.md", "text")]);
    let result = folder.library.follow_up("other", &draft("a", "text", &[]));
    assert!(matches!(result, Err(WriteError::NotFound)));

    fs::remove_file(folder.folder.path().join("top.md")).unwrap();
    let result = folder.library.follow_up("top", &draft("a", "text", &[]));
    assert!(matches!(result, Err(WriteError::Changed)));
    assert!(!folder.sees(Reader::Owner, "top"));
}

#[test]
fn titles_name_files_and_folders() {
    let mut folder = Folder::new(&[]);
    let title = "Thoughts/Titles in Notes";
    let id = folder.library.create(&draft(title, "text", &[]), false);
    assert_eq!(id.unwrap().as_str(), title);
    assert!(folder.exists("Thoughts/Titles in Notes.md"));

    // A followup goes next to it, and so do its own.
    let id = folder.library.follow_up(title, &draft("More", "text", &[]));
    assert_eq!(id.unwrap().as_str(), "Thoughts/More");
    let more = draft("Even more", "text", &[]);
    folder.library.follow_up("Thoughts/More", &more).unwrap();
    let expected = "parent: \"[[Thoughts/More]]\"\n";
    assert!(folder.read("Thoughts/Even more.md").contains(expected));
    let result = folder
        .library
        .follow_up(title, &draft("Other/a", "text", &[]));
    let error = WriteError::InvalidTitle(TitleError::FollowupFolder);
    assert_eq!(result.unwrap_err().to_string(), error.to_string());

    // The folder is there already.
    let other = draft("Thoughts/Other", "text", &[]);
    folder.library.create(&other, false).unwrap();
    for title in ["", "../a", "Thoughts/", "a?", "C#"] {
        let result = folder.library.create(&draft(title, "text", &[]), false);
        assert!(matches!(result, Err(WriteError::InvalidTitle(_))));
    }
    assert_eq!(folder.library.timeline(Reader::Owner).len(), 2);
}

#[test]
fn a_new_note_never_replaces_a_file() {
    let mut folder = Folder::new(&[("a.md", "mine"), ("file", "")]);
    fs::create_dir(folder.folder.path().join("b.md")).unwrap();
    folder.write("new.md", "new here");
    for title in ["a", "b", "new"] {
        let result = folder.library.create(&draft(title, "text", &[]), false);
        assert!(matches!(result, Err(WriteError::TitleTaken(id)) if id.as_str() == title));
    }
    assert_eq!(folder.read("a.md"), "mine");
    assert!(folder.sees(Reader::Owner, "new"));
    let result = folder.library.create(&draft("file/a", "text", &[]), false);
    assert!(matches!(result, Err(WriteError::Io(_))));
}

const BIKES: [(&str, &str); 5] = [
    (
        "Bikes/top.md",
        "---\ndate: 2026-01-01\npublic: true\n---\ntop\n",
    ),
    (
        "Bikes/one.md",
        "---\ndate: 2026-01-02\nparent: \"[[Bikes/top]]\"\n---\none\n",
    ),
    (
        "Bikes/below.md",
        "---\ndate: 2026-01-03\nparent: \"[[Bikes/one]]\"\n---\nbelow\n",
    ),
    // Put there by hand.
    (
        "Other/two.md",
        "---\ndate: 2026-01-04\nparent: \"[[Bikes/top]]\"\n---\ntwo\n",
    ),
    ("Bikes/unrelated.md", "---\ndate: 2026-01-05\n---\ntext\n"),
];

#[test]
fn another_title_renames_the_file() {
    let mut folder = Folder::new(&BIKES);
    let new = folder.rename("Bikes/one", " first ").unwrap();
    assert_eq!(new.as_str(), "Bikes/first");
    assert!(!folder.exists("Bikes/one.md"));
    let expected = BIKES[1].1;
    assert_eq!(folder.read("Bikes/first.md"), expected);
    let expected = "---\ndate: 2026-01-03\nparent: \"[[Bikes/first]]\"\n---\nbelow\n";
    assert_eq!(folder.read("Bikes/below.md"), expected);

    // Together with everything else.
    let version = folder.version("Bikes/first");
    let draft = draft("second", "new text", &["tag"]);
    folder.library.edit("Bikes/first", version, &draft).unwrap();
    let note = folder.library.note(Reader::Visitor, "Bikes/second");
    assert_eq!(note.unwrap().text, "new text");
    assert_eq!(note.unwrap().tags, ["tag"]);
    assert!(folder.library.problems(Reader::Owner).is_empty());
    assert!(matches!(
        folder.rename("Bikes/second", "Other/second"),
        Err(WriteError::InvalidTitle(TitleError::FollowupFolder))
    ));
}

#[test]
fn followups_go_to_another_folder_with_their_parent() {
    let mut folder = Folder::new(&BIKES);
    let new = folder.rename("Bikes/top", "Motor/Bikes/first").unwrap();
    assert_eq!(new.as_str(), "Motor/Bikes/first");
    let thread = folder.library.thread(Reader::Visitor, new.as_str());
    let entries = thread.unwrap().entries.into_iter();
    let ids: Vec<_> = entries.map(|entry| entry.note.id.to_string()).collect();
    let expected = [
        "Motor/Bikes/first",
        "Motor/Bikes/one",
        "Motor/Bikes/below",
        "Other/two",
    ];
    assert_eq!(ids, expected);
    for id in expected {
        assert!(folder.exists(&format!("{id}.md")), "{id}");
    }
    assert!(folder.exists("Bikes/unrelated.md"));
    assert!(!folder.exists("Bikes/one.md"));
    assert!(folder.library.problems(Reader::Owner).is_empty());

    // Back to the notes folder itself.
    folder.rename("Motor/Bikes/first", "top").unwrap();
    assert!(folder.exists("top.md") && folder.exists("below.md"));
}

#[test]
fn a_rename_that_is_refused_changes_nothing() {
    let mut folder = Folder::new(&BIKES);
    folder.write("below.md", "in the way of a followup");
    folder.write("file", "");
    for title in [
        "Bikes/unrelated",
        "Bikes/one",
        "moved",
        // It would be in the way of its own followup.
        "New/one",
        "",
        "a?",
        "file/a",
    ] {
        let version = folder.version("Bikes/top");
        let draft = draft(title, "new text", &[]);
        let result = folder.library.edit("Bikes/top", version, &draft);
        let expected = match title {
            "" | "a?" => matches!(result, Err(WriteError::InvalidTitle(_))),
            "file/a" => matches!(result, Err(WriteError::Io(_))),
            _ => matches!(result, Err(WriteError::TitleTaken(_))),
        };
        assert!(expected, "{title}: {result:?}");
        for (name, content) in BIKES {
            assert_eq!(folder.read(name), content, "{title}");
        }
    }

    // Nor if a followup, which would be written again, isn't the one shown.
    let theirs = BIKES[1].1.replace("one", "theirs");
    folder.write("Bikes/one.md", &theirs);
    let result = folder.rename("Bikes/top", "Bikes/new");
    assert!(matches!(result, Err(WriteError::Changed)));
    assert!(folder.exists("Bikes/top.md"));
    folder.rename("Bikes/top", "Bikes/new").unwrap();
    assert!(folder.read("Bikes/one.md").contains("theirs"));
}

#[test]
fn notes_without_a_title_can_get_one() {
    let untitled = "2026-01-01T10-20-30-000000";
    let mut folder = Folder::new(&[
        (
            "2026-01-01T10-20-30-000000.md",
            "---\ndate: 2026-01-01T10:20:30\n---\ntext\n",
        ),
        (
            "2026-01-02T10-20-30-000000.md",
            "---\ndate: 2026-01-02T10:20:30\nparent: \"[[2026-01-01T10-20-30-000000]]\"\n---\nbelow\n",
        ),
    ]);
    // Or stay as they are.
    folder.edit(untitled, "new text", &[]).unwrap();
    folder.rename(untitled, "Bikes/top").unwrap();
    assert!(folder.exists("Bikes/2026-01-02T10-20-30-000000.md"));
    let thread = folder.library.thread(Reader::Owner, "Bikes/top").unwrap();
    assert_eq!(thread.entries.len(), 2);
    let result = folder.rename("Bikes/top", "");
    assert!(matches!(
        result,
        Err(WriteError::InvalidTitle(TitleError::Missing))
    ));
}

#[test]
fn a_title_written_by_hand_can_stay() {
    let mut folder = Folder::new(&[("What? .md", "---\ndate: 2026-01-01\n---\ntext")]);
    folder.edit("What? ", "new text", &[]).unwrap();
    assert!(folder.read("What? .md").ends_with("new text\n"));
}

#[test]
fn text_and_tags_are_checked() {
    let mut folder = Folder::new(&[]);
    for text in ["", " \n\t\r\n "] {
        let result = folder.library.create(&draft("a", text, &[]), false);
        assert!(matches!(result, Err(WriteError::Empty)));
    }
    let url = format!("https://example.com/{}", "long/".repeat(200));
    let limit = "é".repeat(MAX_LENGTH - 1) + " ";
    for (title, text) in [("a", url.clone()), ("b", limit.clone() + &url)] {
        let draft = draft(title, &text, &[]);
        folder.library.create(&draft, false).unwrap();
    }
    let too_long = draft("c", &(limit + "éé"), &[]);
    let result = folder.library.create(&too_long, false);
    assert!(
        matches!(result, Err(WriteError::TooLong(502))),
        "{result:?}"
    );
    for tag in ["2026", "two words", "", "a,b"] {
        let draft = draft("c", "text", &["ok", tag]);
        let result = folder.library.create(&draft, false);
        assert!(matches!(result, Err(WriteError::InvalidTag(t)) if t == tag));
    }
    assert_eq!(folder.library.timeline(Reader::Owner).len(), 2);
}

#[test]
fn an_edit_only_changes_what_the_user_did() {
    let original = "---\ndate: \"2026-01-01\" # comment\nmood: good\n---\n\nold text\n\n";
    let mut folder = Folder::new(&[("note.md", original)]);

    folder.edit("note", "old text", &[]).unwrap();
    assert_eq!(folder.read("note.md"), original);

    folder.edit("note", "new text", &[]).unwrap();
    let expected = "---\ndate: \"2026-01-01\" # comment\nmood: good\n---\nnew text\n";
    assert_eq!(folder.read("note.md"), expected);

    folder.edit("note", "new text", &["tag"]).unwrap();
    let expected = "---\ndate: 2026-01-01\nmood: good\ntags:\n  - tag\n---\nnew text\n";
    assert_eq!(folder.read("note.md"), expected);

    folder.edit("note", "new text", &[]).unwrap();
    let expected = "---\ndate: 2026-01-01\nmood: good\n---\nnew text\n";
    assert_eq!(folder.read("note.md"), expected);
}

#[test]
fn a_long_note_can_get_tags_but_not_another_long_text() {
    let long = "word ".repeat(200);
    let content = format!("---\ndate: 2026-01-01\n---\n{long}\n");
    let mut folder = Folder::new(&[("note.md", &content)]);
    let text = folder
        .library
        .note(Reader::Owner, "note")
        .unwrap()
        .text
        .clone();
    folder.edit("note", &text, &["long"]).unwrap();
    assert!(folder.read("note.md").contains(&long));
    let result = folder.edit("note", &(text + "x"), &["long"]);
    assert!(matches!(result, Err(WriteError::TooLong(_))));
    folder.edit("note", "short", &["long"]).unwrap();
}

#[test]
fn tags_that_are_not_valid_are_not_lost() {
    let content = "---\ndate: 2026-01-01\ntags: [good, two words]\n---\ntext\n";
    let mut folder = Folder::new(&[("note.md", content)]);
    folder.edit("note", "text", &["good", "new"]).unwrap();
    let expected = "tags:\n  - good\n  - new\n  - two words\n";
    assert!(folder.read("note.md").contains(expected));
}

#[test]
fn a_note_changed_elsewhere_is_not_overwritten() {
    type Change = fn(&mut Library, &str, Version) -> Result<(), WriteError>;
    let changes: [Change; 5] = [
        |library, id, version| {
            let draft = draft("top", "mine", &[]);
            library.edit(id, version, &draft).map(drop)
        },
        |library, id, version| {
            let draft = draft("other", "mine", &[]);
            let new = library.edit(id, version, &draft)?;
            assert_eq!(new.as_str(), "other");
            Ok(())
        },
        |library, id, version| library.set_public(id, version, false),
        |library, id, version| library.delete_branch(id, version),
        |library, id, version| library.delete_and_reattach(id, version),
    ];
    for change in changes {
        let mut folder = Folder::new(&THREAD);
        let version = folder.version("top");
        let theirs = "---\ndate: 2026-01-01\n---\ntheirs\n";
        folder.write("top.md", theirs);
        let result = change(&mut folder.library, "top", version);
        assert!(matches!(result, Err(WriteError::Changed)));
        assert_eq!(folder.read("top.md"), theirs);
        assert_eq!(
            folder.library.note(Reader::Owner, "top").unwrap().text,
            "theirs"
        );

        // The same version again, as from another tab.
        let result = change(&mut folder.library, "top", version);
        assert!(matches!(result, Err(WriteError::Changed)));
        let version = folder.version("top");
        change(&mut folder.library, "top", version).unwrap();

        let mut folder = Folder::new(&THREAD);
        let version = folder.version("top");
        fs::remove_file(folder.folder.path().join("top.md")).unwrap();
        let result = change(&mut folder.library, "top", version);
        assert!(matches!(result, Err(WriteError::Changed)));
        assert!(!folder.sees(Reader::Owner, "top"));
        assert!(!folder.sees(Reader::Visitor, "middle"));
    }
}

#[test]
fn nothing_is_deleted_if_any_affected_note_changed() {
    let theirs = "---\ndate: 2026-01-03\nparent: middle\n---\ntheirs\n";
    for reattach in [true, false] {
        let mut folder = Folder::new(&THREAD);
        folder.write("one.md", theirs);
        let version = folder.version("middle");
        let result = match reattach {
            true => folder.library.delete_and_reattach("middle", version),
            false => folder.library.delete_branch("middle", version),
        };
        assert!(matches!(result, Err(WriteError::Changed)));
        for (name, content) in THREAD {
            let expected = if name == "one.md" { theirs } else { content };
            assert_eq!(folder.read(name), expected);
        }
        assert_eq!(
            folder.library.note(Reader::Owner, "one").unwrap().text,
            "theirs"
        );
    }
}

#[test]
fn a_note_with_broken_properties_can_only_be_deleted_or_followed_up() {
    let mut folder = Folder::new(&[("bad.md", "---\n[\n---\ntext")]);
    assert!(matches!(
        folder.edit("bad", "new", &[]),
        Err(WriteError::ReadOnly)
    ));
    assert!(matches!(
        folder.set_public("bad", true),
        Err(WriteError::ReadOnly)
    ));
    folder
        .library
        .follow_up("bad", &draft("below", "text", &[]))
        .unwrap();
    assert_eq!(folder.read("bad.md"), "---\n[\n---\ntext");
    folder.delete_and_reattach("bad").unwrap();
    assert_eq!(folder.library.timeline(Reader::Owner).len(), 1);
}

#[test]
fn visibility_is_for_the_whole_thread() {
    let mut folder = Folder::new(&THREAD);
    folder.set_public("top", false).unwrap();
    assert_eq!(folder.read("top.md"), "---\ndate: 2026-01-01\n---\ntop\n");
    assert!(!folder.sees(Reader::Visitor, "below"));
    folder.set_public("top", true).unwrap();
    assert!(folder.sees(Reader::Visitor, "below"));
    assert!(matches!(
        folder.set_public("one", true),
        Err(WriteError::NotTopLevel)
    ));
}

#[test]
fn a_note_with_a_problem_cannot_be_made_public() {
    let mut folder = Folder::new(&[
        (
            "orphan.md",
            "---\ndate: 2026-01-01\nparent: gone\npublic: true\n---\n",
        ),
        ("no-date.md", "text"),
        ("loop.md", "---\ndate: 2026-01-01\nparent: loop\n---\n"),
    ]);
    for id in ["orphan", "no-date", "loop"] {
        assert!(
            matches!(folder.set_public(id, true), Err(WriteError::CannotBePublic)),
            "{id}"
        );
        folder.set_public(id, false).unwrap();
    }
    assert!(!folder.read("orphan.md").contains("public"));
}

#[test]
fn deleting_a_branch_moves_it_to_the_trash() {
    let mut folder = Folder::new(&THREAD);
    folder.write("notes.txt", "not a note");
    folder.delete_branch("one").unwrap();
    for (name, content) in THREAD {
        let deleted = ["one.md", "below.md"].contains(&name);
        assert_eq!(folder.exists(name), !deleted, "{name}");
        let place = if deleted { ".trash/" } else { "" };
        assert_eq!(folder.read(&format!("{place}{name}")), content);
    }
    folder.delete_branch("top").unwrap();
    assert!(folder.library.timeline(Reader::Owner).is_empty());
    assert!(folder.library.problems(Reader::Owner).is_empty());
    assert!(folder.exists("notes.txt"));
}

#[test]
fn the_trash_keeps_notes_with_the_same_name() {
    let mut folder = Folder::new(&[("a.md", "first"), ("a 2.md", "other")]);
    folder.delete_branch("a").unwrap();
    folder.write("a.md", "second");
    let Folder { folder, library } = folder;
    drop(library);
    let library = Library::open(folder.path()).unwrap();
    let mut folder = Folder { folder, library };
    folder.delete_branch("a").unwrap();
    folder.delete_branch("a 2").unwrap();
    assert_eq!(folder.read(".trash/a.md"), "first");
    assert_eq!(folder.read(".trash/a 2.md"), "second");
    assert_eq!(folder.read(".trash/a 2 2.md"), "other");
}

#[test]
fn the_trash_has_no_folders() {
    let mut folder = Folder::new(&[("a.md", "first"), ("b/a.md", "second"), ("c/a.md", "third")]);
    for id in ["a", "b/a", "c/a"] {
        folder.delete_branch(id).unwrap();
    }
    assert_eq!(folder.read(".trash/a.md"), "first");
    assert_eq!(folder.read(".trash/a 2.md"), "second");
    assert_eq!(folder.read(".trash/a 3.md"), "third");
}

#[test]
fn followups_of_a_deleted_note_move_to_its_parent() {
    let mut folder = Folder::new(&THREAD);
    folder.delete_and_reattach("middle").unwrap();
    let thread = folder.library.thread(Reader::Visitor, "top").unwrap();
    let outline: Vec<_> = thread
        .entries
        .iter()
        .map(|e| (e.note.id.as_str(), e.depth))
        .collect();
    assert_eq!(outline, [("top", 0), ("one", 1), ("below", 2), ("two", 1)]);
    let expected = "---\ndate: 2026-01-03\nparent: \"[[top]]\"\n---\none\n";
    assert_eq!(folder.read("one.md"), expected);
    assert!(folder.exists(".trash/middle.md"));
}

#[test]
fn followups_of_a_deleted_top_level_note_keep_its_visibility() {
    for public in [true, false] {
        let mut folder = Folder::new(&[
            (
                "top.md",
                &format!("---\ndate: 2026-01-01\npublic: {public}\n---\n"),
            ),
            // What a followup says about being public means nothing, so it must
            // not start to matter now.
            (
                "yes.md",
                "---\ndate: 2026-01-02\nparent: top\npublic: true\n---\n",
            ),
            (
                "no.md",
                "---\ndate: 2026-01-03\nparent: top\npublic: false\n---\n",
            ),
            ("below.md", "---\ndate: 2026-01-04\nparent: yes\n---\n"),
        ]);
        folder.delete_and_reattach("top").unwrap();
        assert_eq!(folder.library.timeline(Reader::Owner).len(), 2);
        for id in ["yes", "no", "below"] {
            assert_eq!(folder.sees(Reader::Visitor, id), public, "{id}");
        }
        assert!(folder.library.problems(Reader::Owner).is_empty());
    }
}

#[test]
fn followups_of_a_deleted_orphan_become_private() {
    let mut folder = Folder::new(&[
        (
            "orphan.md",
            "---\ndate: 2026-01-01\nparent: gone\npublic: true\n---\n",
        ),
        (
            "below.md",
            "---\ndate: 2026-01-02\nparent: orphan\npublic: true\n---\n",
        ),
    ]);
    folder.delete_and_reattach("orphan").unwrap();
    assert!(folder.sees(Reader::Owner, "below"));
    assert!(!folder.sees(Reader::Visitor, "below"));
    assert!(folder.library.problems(Reader::Owner).is_empty());
}

#[test]
fn an_edit_does_not_change_a_date_that_comes_from_the_file() {
    let mut folder = Folder::new(&[
        ("plain.md", "text"),
        ("below.md", "---\nparent: plain\n---\n"),
    ]);
    let past = std::time::SystemTime::now() - std::time::Duration::from_secs(1_000_000);
    for name in ["plain.md", "below.md"] {
        let file = fs::File::options()
            .write(true)
            .open(folder.folder.path().join(name));
        file.unwrap().set_modified(past).unwrap();
    }
    let Folder {
        folder: directory,
        library,
    } = folder;
    drop(library);
    let library = Library::open(directory.path()).unwrap();
    folder = Folder {
        folder: directory,
        library,
    };

    let date = |folder: &Folder, id| folder.library.note(Reader::Owner, id).unwrap().date;
    let before = (date(&folder, "plain"), date(&folder, "below"));
    folder.edit("plain", "new text", &["tag"]).unwrap();
    assert_eq!(date(&folder, "plain"), before.0);
    folder.delete_and_reattach("plain").unwrap();
    assert_eq!(date(&folder, "below"), before.1);
}

#[test]
fn only_one_library_can_use_a_folder() {
    let folder = Folder::new(&[]);
    let again = Library::open(folder.folder.path());
    assert!(matches!(again, Err(OpenError::InUse(_))));
    drop(folder.library);
    Library::open(folder.folder.path()).unwrap();
}

#[test]
fn files_left_by_a_crash_are_removed() {
    let folder = tempfile::tempdir().unwrap();
    let left = folder.path().join(".novelo/.novelo-tmp-abc123");
    fs::create_dir(folder.path().join(".novelo")).unwrap();
    fs::write(&left, "half a no").unwrap();
    let library = Library::open(folder.path()).unwrap();
    assert!(!left.exists());
    assert!(library.timeline(Reader::Owner).is_empty());
}

#[cfg(unix)]
#[test]
fn links_and_permissions_are_kept() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let elsewhere = tempfile::tempdir().unwrap();
    let real = elsewhere.path().join("real.md");
    fs::write(&real, "text").unwrap();
    fs::set_permissions(&real, fs::Permissions::from_mode(0o640)).unwrap();

    let directory = tempfile::tempdir().unwrap();
    let link = directory.path().join("link.md");
    symlink(&real, &link).unwrap();
    let library = Library::open(directory.path()).unwrap();
    let mut folder = Folder {
        folder: directory,
        library,
    };
    folder.edit("link", "new", &[]).unwrap();
    assert!(link.is_symlink());
    assert_eq!(fs::read_to_string(&real).unwrap(), "new\n");
    assert_eq!(mode(&real), 0o640);
    assert_eq!(fs::read_dir(elsewhere.path()).unwrap().count(), 1);

    // Like any other new file, whatever the system's default is.
    let id = folder
        .library
        .create(&draft("new", "text", &[]), false)
        .unwrap();
    folder.write("ordinary", "");
    let path = folder.folder.path();
    assert_eq!(
        mode(&path.join(id.file_name())),
        mode(&path.join("ordinary"))
    );
}

#[test]
fn searches_text_with_the_newest_first() {
    let folder = Folder::new(&[
        ("old.md", "---\ndate: 2026-01-01\n---\nMeu Endereço novo"),
        (
            "new.md",
            "---\ndate: 2026-01-02\nparent: old\ntags: [endereco]\n---\nNOVO enderéco",
        ),
        (
            "other.md",
            "---\ndate: 2026-01-03\ntags: [endereco]\n---\nnovo",
        ),
    ]);
    let results = folder.library.search(Reader::Owner, "endereco novo");
    let ids: Vec<_> = results
        .iter()
        .map(|result| result.note.id.as_str())
        .collect();
    assert_eq!(ids, ["new", "old"]);
    let text = &results[1].note.text;
    let matches: Vec<_> = results[1]
        .matches
        .iter()
        .map(|m| &text[m.clone()])
        .collect();
    assert_eq!(matches, ["Endereço", "novo"]);
    assert!(folder.library.search(Reader::Owner, " ").is_empty());
}

#[test]
fn searches_titles_with_their_folders() {
    let folder = Folder::new(&[
        ("Viagens/São Paulo.md", "---\ndate: 2026-01-01\n---\nhotel"),
        ("other.md", "---\ndate: 2026-01-02\n---\nhotel em Paris"),
        // It has no title, only a date.
        ("2026-01-03T10-20-30-000000.md", "text"),
    ]);
    let results = folder.library.search(Reader::Owner, "viagens hotel sao");
    assert_eq!(results.len(), 1);
    let title = results[0].note.id.as_str();
    let matches = results[0].title_matches.iter().map(|m| &title[m.clone()]);
    assert_eq!(matches.collect::<Vec<_>>(), ["Viagens", "São"]);
    let text = &results[0].note.text;
    let matches = results[0].matches.iter().map(|m| &text[m.clone()]);
    assert_eq!(matches.collect::<Vec<_>>(), ["hotel"]);
    assert!(folder.library.search(Reader::Owner, "2026").is_empty());
}

#[test]
fn a_tag_finds_threads_with_it_on_any_note() {
    let folder = Folder::new(&[
        ("top.md", "---\ndate: 2026-01-01\n---\n"),
        (
            "below.md",
            "---\ndate: 2026-01-02\nparent: top\ntags: [Trips]\n---\n",
        ),
        (
            "other.md",
            "---\ndate: 2026-01-03\ntags: [trips/europe, bikes]\n---\n#trips",
        ),
        ("newest.md", "---\ndate: 2026-01-04\ntags: [trips]\n---\n"),
    ]);
    let threads = folder.library.timeline_with_tag(Reader::Owner, "TRIPS");
    let ids: Vec<_> = threads
        .iter()
        .map(|thread| thread.note.id.as_str())
        .collect();
    assert_eq!(ids, ["newest", "top"]);
    assert_eq!(threads[1].followups, 1);
    assert_eq!(
        folder.library.tags(Reader::Owner),
        ["bikes", "Trips", "trips/europe"]
    );
}

#[test]
fn search_and_tags_show_visitors_nothing_private() {
    let folder = Folder::new(&[
        (
            "private.md",
            "---\ndate: 2026-01-01\ntags: [secret, shared]\n---\nword",
        ),
        (
            "below.md",
            "---\ndate: 2026-01-02\nparent: private\npublic: true\ntags: [secret]\n---\nword",
        ),
        (
            "public.md",
            "---\ndate: 2026-01-03\npublic: true\ntags: [shared]\n---\nword",
        ),
    ]);
    let library = &folder.library;
    let results = library.search(Reader::Visitor, "word");
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].note.id.as_str(), "public");
    assert_eq!(library.tags(Reader::Visitor), ["shared"]);
    assert!(
        library
            .timeline_with_tag(Reader::Visitor, "secret")
            .is_empty()
    );
    assert_eq!(
        library.timeline_with_tag(Reader::Visitor, "shared").len(),
        1
    );
    assert_eq!(library.search(Reader::Owner, "word").len(), 3);
}

#[derive(Debug, Clone)]
enum Operation {
    Create {
        title: String,
        text: String,
        tags: Vec<String>,
        public: bool,
    },
    FollowUp {
        note: usize,
        title: String,
        text: String,
    },
    Edit {
        note: usize,
        text: String,
        tags: Vec<String>,
    },
    Rename {
        note: usize,
        title: String,
    },
    SetPublic {
        note: usize,
        public: bool,
    },
    DeleteBranch {
        note: usize,
    },
    DeleteAndReattach {
        note: usize,
    },
}

fn any_operation() -> impl Strategy<Value = Operation> {
    let text = "[a-cé#\\-:\\[\\] \\n]{0,8}[a-c]";
    let tags = proptest::collection::vec("[a-c]{1,2}", 0..3);
    // Few enough to be the same often.
    let title = "([ab]/){0,2}[a-cé^\\[\\]]{1,2}";
    let name = "[a-cé^\\[\\]]{1,2}";
    let note = 0usize..100;
    prop_oneof![
        2 => (title, text, tags.clone(), any::<bool>()).prop_map(
            |(title, text, tags, public)| Operation::Create { title, text, tags, public }
        ),
        6 => (note.clone(), name, text)
            .prop_map(|(note, title, text)| Operation::FollowUp { note, title, text }),
        3 => (note.clone(), prop_oneof![title, name])
            .prop_map(|(note, title)| Operation::Rename { note, title }),
        2 => (note.clone(), text, tags)
            .prop_map(|(note, text, tags)| Operation::Edit { note, text, tags }),
        1 => (note.clone(), any::<bool>())
            .prop_map(|(note, public)| Operation::SetPublic { note, public }),
        1 => note.clone().prop_map(|note| Operation::DeleteBranch { note }),
        2 => note.prop_map(|note| Operation::DeleteAndReattach { note }),
    ]
}

fn run(library: &mut Library, operation: Operation) -> Result<(), WriteError> {
    let pick = |library: &Library, note: usize| {
        let threads = library.timeline(Reader::Owner).into_iter();
        let notes: Vec<(NoteId, Version)> = threads
            .flat_map(|t| {
                library
                    .thread(Reader::Owner, t.note.id.as_str())
                    .unwrap()
                    .entries
            })
            .map(|entry| (entry.note.id.clone(), entry.note.version))
            .collect();
        (!notes.is_empty()).then(|| notes[note % notes.len()].clone())
    };
    // Titles that can't be used are refused, which is fine.
    let titled = |result: Result<NoteId, WriteError>| match result {
        Err(WriteError::TitleTaken(_) | WriteError::InvalidTitle(TitleError::FollowupFolder)) => {
            Ok(())
        }
        result => result.map(drop),
    };
    match operation {
        Operation::Create {
            title,
            text,
            tags,
            public,
        } => titled(library.create(&Draft { title, text, tags }, public)),
        Operation::FollowUp { note, title, text } => match pick(library, note) {
            Some((id, _)) => titled(library.follow_up(id.as_str(), &draft(&title, &text, &[]))),
            None => Ok(()),
        },
        Operation::Edit { note, text, tags } => match pick(library, note) {
            Some((id, version)) => {
                let title = library.draft(Reader::Owner, id.as_str()).unwrap().title;
                let draft = Draft { title, text, tags };
                library.edit(id.as_str(), version, &draft).map(drop)
            }
            None => Ok(()),
        },
        Operation::Rename { note, title } => match pick(library, note) {
            Some((id, version)) => {
                let draft = Draft {
                    title,
                    ..library.draft(Reader::Owner, id.as_str()).unwrap()
                };
                titled(library.edit(id.as_str(), version, &draft))
            }
            None => Ok(()),
        },
        Operation::SetPublic { note, public } => match pick(library, note) {
            Some((id, version)) => match library.set_public(id.as_str(), version, public) {
                Err(WriteError::NotTopLevel | WriteError::CannotBePublic) => Ok(()),
                result => result,
            },
            None => Ok(()),
        },
        Operation::DeleteBranch { note } => match pick(library, note) {
            Some((id, version)) => library.delete_branch(id.as_str(), version),
            None => Ok(()),
        },
        Operation::DeleteAndReattach { note } => match pick(library, note) {
            Some((id, version)) => library.delete_and_reattach(id.as_str(), version),
            None => Ok(()),
        },
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn the_files_always_say_the_same_as_the_library(
        messy in any::<bool>(),
        operations in proptest::collection::vec(any_operation(), 1..25),
    ) {
        // Some notes with problems from the start, or none at all.
        let files: &[(&str, &str)] = if messy {
            &[
                ("orphan.md", "---\ndate: 2026-01-01\nparent: gone\npublic: true\n---\norphan"),
                ("x.md", "---\ndate: 2026-01-02\nparent: y\npublic: true\n---\nx"),
                ("y.md", "---\ndate: 2026-01-03\nparent: x\n---\ny"),
                ("z.md", "---\ndate: 2026-01-04\nparent: y\npublic: true\n---\nz"),
                ("C# [1].md", "no properties"),
                ("undated.md", "---\nparent: C# [1].md\n---\nundated"),
                ("a/x.md", "---\ndate: 2026-01-05\nparent: y\n---\nin a folder"),
                ("a/y.md", "---\ndate: 2026-01-06\nparent: a/x\n---\nin a folder"),
            ]
        } else {
            &[]
        };
        let Folder { folder, mut library } = Folder::new(files);
        for operation in operations {
            let result = run(&mut library, operation.clone());
            prop_assert!(result.is_ok(), "{:?}: {:?}", operation, result);
            let before = everything(&library);
            drop(library);
            library = Library::open(folder.path()).unwrap();
            prop_assert_eq!(before, everything(&library), "{:?}", operation);
            if !messy {
                prop_assert!(library.problems(Reader::Owner).is_empty());
                for summary in library.timeline(Reader::Owner) {
                    let thread = library.thread(Reader::Owner, summary.note.id.as_str()).unwrap();
                    for entry in &thread.entries {
                        prop_assert_eq!(entry.note.id.folder(), summary.note.id.folder());
                    }
                }
            }
        }
    }
}
