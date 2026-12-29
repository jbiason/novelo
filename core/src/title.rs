//! Titles, which name the files.

use crate::NoteId;

/// The most bytes in the name of a file or folder. Most systems allow 255, but
/// it also needs room for `.md` and for a number in the trash.
const MAX_BYTES: usize = 240;

/// Why a title can't name a file.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TitleError {
    #[error("the note has no title")]
    Missing,
    /// Not every system allows it in filenames.
    #[error("the title can't have `{0}`, because it names the file")]
    Character(char),
    /// Obsidian takes what comes after it in a link for a heading, and there is no
    /// way to escape it.
    #[error("the title can't have `#`, because Obsidian couldn't link to the note")]
    Unlinkable,
    #[error("the title can't have tabs or other control characters")]
    Control,
    /// The file or folder would be hidden.
    #[error("a title or folder can't start with a dot")]
    Hidden,
    #[error("a folder can't end with a dot")]
    FolderDot,
    #[error("the title needs something before and after each `/`")]
    EmptyPart,
    #[error("the title is too long to name a file")]
    TooLong,
    #[error("a followup stays in the folder of the note it follows, so its title can't have `/`")]
    FollowupFolder,
}

/// A title without spaces around it or around the folders in it.
pub(crate) fn normalize(title: &str) -> String {
    let parts: Vec<&str> = title.split('/').map(str::trim).collect();
    parts.join("/")
}

/// The ID for the title of a top-level note. What comes before each `/` is a
/// folder.
pub(crate) fn top_level_id(title: &str) -> Result<NoteId, TitleError> {
    let title = normalize(title);
    if title.is_empty() {
        return Err(TitleError::Missing);
    }
    let mut parts = title.split('/').peekable();
    while let Some(part) = parts.next() {
        let is_folder = parts.peek().is_some();
        check_part(part, is_folder)?;
    }
    Ok(NoteId::new(title))
}

/// The ID for the title of a followup, which is next to its parent.
pub(crate) fn followup_id(parent: &NoteId, title: &str) -> Result<NoteId, TitleError> {
    if title.contains('/') {
        return Err(TitleError::FollowupFolder);
    }
    let name = top_level_id(title)?;
    Ok(NoteId::in_folder(parent.folder(), name.as_str()))
}

fn check_part(part: &str, is_folder: bool) -> Result<(), TitleError> {
    if part.is_empty() {
        return Err(TitleError::EmptyPart);
    }
    if part.starts_with('.') {
        return Err(TitleError::Hidden);
    }
    if is_folder && part.ends_with('.') {
        return Err(TitleError::FolderDot);
    }
    if part.contains(char::is_control) {
        return Err(TitleError::Control);
    }
    if part.contains('#') {
        return Err(TitleError::Unlinkable);
    }
    if let Some(character) = part.chars().find(|&c| r#"\:*?"<>|"#.contains(c)) {
        return Err(TitleError::Character(character));
    }
    if part.len() > MAX_BYTES {
        return Err(TitleError::TooLong);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_can_have_folders() {
        for (title, folder, name) in [
            ("Titles in Notes", None, "Titles in Notes"),
            (
                "Thoughts/Titles in Notes",
                Some("Thoughts"),
                "Titles in Notes",
            ),
            (" a / b/c. ", Some("a/b"), "c."),
            ("C^ & [São] 100%", None, "C^ & [São] 100%"),
        ] {
            let id = top_level_id(title).unwrap();
            assert_eq!((id.folder(), id.name()), (folder, name), "{title}");
        }
    }

    #[test]
    fn a_title_has_to_name_a_file_anywhere() {
        for (title, error) in [
            ("", TitleError::Missing),
            (" \t ", TitleError::Missing),
            ("/", TitleError::EmptyPart),
            ("a/", TitleError::EmptyPart),
            ("/a", TitleError::EmptyPart),
            ("a//b", TitleError::EmptyPart),
            ("../a", TitleError::Hidden),
            ("a/../b", TitleError::Hidden),
            (".trash/a", TitleError::Hidden),
            ("a/.b", TitleError::Hidden),
            ("a./b", TitleError::FolderDot),
            ("a\tb", TitleError::Control),
            ("what?", TitleError::Character('?')),
            ("C# notes", TitleError::Unlinkable),
            ("C#/notes", TitleError::Unlinkable),
            ("a\\b", TitleError::Character('\\')),
        ] {
            assert_eq!(top_level_id(title), Err(error), "{title:?}");
        }
        assert_eq!(top_level_id(&"é".repeat(121)), Err(TitleError::TooLong));
        assert!(top_level_id(&["é".repeat(120), "é".repeat(120)].join("/")).is_ok());
    }

    #[test]
    fn a_followup_is_next_to_its_parent() {
        let parent = NoteId::new("a/b/parent");
        assert_eq!(followup_id(&parent, " new ").unwrap().as_str(), "a/b/new");
        let parent = NoteId::new("parent");
        assert_eq!(followup_id(&parent, "new").unwrap().as_str(), "new");
        assert_eq!(
            followup_id(&parent, "a/new"),
            Err(TitleError::FollowupFolder)
        );
        assert_eq!(followup_id(&parent, " "), Err(TitleError::Missing));
    }
}
