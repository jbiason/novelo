use std::ops::Range;

use unicode_normalization::char::{decompose_canonical, is_combining_mark};

use crate::Note;

/// A note that matches a search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchResult<'a> {
    pub note: &'a Note,
    /// The parts of the title that match, as in `matches`. This is the whole
    /// title, with the folder, which is the same as the note's ID.
    pub title_matches: Vec<Range<usize>>,
    /// The parts of the text that match, in bytes. They are in order and don't
    /// overlap.
    pub matches: Vec<Range<usize>>,
}

/// The words of a search, ignoring case and accents.
pub(crate) struct Query {
    words: Vec<String>,
}

impl Query {
    pub fn new(query: &str) -> Self {
        let words = query.split_whitespace().map(|word| fold(word).0);
        Self {
            words: words.filter(|word| !word.is_empty()).collect(),
        }
    }

    /// Where the words are in each text, or `None` unless every word is in one
    /// of them.
    pub fn find<const N: usize>(&self, texts: [&str; N]) -> Option<[Vec<Range<usize>>; N]> {
        if self.words.is_empty() {
            return None;
        }
        let folded = texts.map(fold);
        let mut matches = texts.map(|_| Vec::new());
        for word in &self.words {
            let mut found = false;
            for ((text, (folded, positions)), matches) in
                texts.iter().zip(&folded).zip(&mut matches)
            {
                for (start, _) in folded.match_indices(word.as_str()) {
                    matches.push(original_range(text, positions, start..start + word.len()));
                    found = true;
                }
            }
            if !found {
                return None;
            }
        }
        Some(matches.map(join))
    }
}

/// Puts matches in order and joins those that overlap.
fn join(mut matches: Vec<Range<usize>>) -> Vec<Range<usize>> {
    matches.sort_by_key(|range| (range.start, range.end));
    matches.dedup_by(|next, previous| {
        let overlap = next.start < previous.end;
        if overlap {
            previous.end = previous.end.max(next.end);
        }
        overlap
    });
    matches
}

/// A text without case or accents and, for each of its bytes, the position of
/// the original character.
fn fold(text: &str) -> (String, Vec<usize>) {
    let mut folded = String::with_capacity(text.len());
    let mut positions = Vec::with_capacity(text.len());
    for (position, c) in text.char_indices() {
        if c.is_ascii() {
            folded.push(c.to_ascii_lowercase());
        } else {
            decompose_canonical(c, |c| {
                let lowercase = c.to_lowercase();
                folded.extend(lowercase.filter(|&c| !is_combining_mark(c)));
            });
        }
        positions.resize(folded.len(), position);
    }
    (folded, positions)
}

fn original_range(text: &str, positions: &[usize], folded: Range<usize>) -> Range<usize> {
    let last = positions[folded.end - 1];
    let next = positions.get(folded.end).copied().unwrap_or(text.len());
    let end = if next > last {
        next
    } else {
        // Only part of a character that became several.
        last + text[last..].chars().next().map_or(0, char::len_utf8)
    };
    positions[folded.start]..end
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find<'a>(query: &str, text: &'a str) -> Option<Vec<&'a str>> {
        let [matches] = Query::new(query).find([text])?;
        Some(matches.into_iter().map(|range| &text[range]).collect())
    }

    #[test]
    fn ignores_case_and_accents() {
        assert_eq!(find("endereco", "Meu Endereço"), Some(vec!["Endereço"]));
        assert_eq!(find("ENDEREÇO", "meu endereco"), Some(vec!["endereco"]));
        assert_eq!(
            find("acao", "a AC\u{327}A\u{303}O!"),
            Some(vec!["AC\u{327}A\u{303}O"])
        );
        assert_eq!(find("istanbul", "İstanbul"), Some(vec!["İstanbul"]));
    }

    #[test]
    fn needs_every_word_anywhere_in_the_text() {
        assert_eq!(
            find("test heavy", "Too heavy. Test: done"),
            Some(vec!["heavy", "Test"])
        );
        assert_eq!(find("test light", "Too heavy. Test: done"), None);
        assert_eq!(find("eav", "Too heavy"), Some(vec!["eav"]));
    }

    #[test]
    fn words_can_be_in_different_texts() {
        let texts = ["Motorbikes", "too heavy"];
        let find = |query: &str| {
            let [title, text] = Query::new(query).find(texts)?;
            let words = |text: &'static str, matches: Vec<Range<usize>>| -> Vec<&str> {
                matches.into_iter().map(|range| &text[range]).collect()
            };
            Some((words(texts[0], title), words(texts[1], text)))
        };
        assert_eq!(find("heavy motor"), Some((vec!["Motor"], vec!["heavy"])));
        assert_eq!(find("o"), Some((vec!["o", "o"], vec!["o", "o"])));
        assert_eq!(find("heavy car"), None);
    }

    #[test]
    fn joins_matches_that_overlap() {
        assert_eq!(
            find("motor torbike", "a motorbike"),
            Some(vec!["motorbike"])
        );
        assert_eq!(find("a", "banana"), Some(vec!["a", "a", "a"]));
    }

    #[test]
    fn nothing_matches_an_empty_query() {
        assert_eq!(find("", "text"), None);
        assert_eq!(find("  \u{301} ", "text"), None);
    }

    #[test]
    fn matches_are_whole_characters() {
        // Each syllable becomes several characters.
        assert_eq!(find("\u{1112}", "한국"), Some(vec!["한"]));
        assert_eq!(find("국", "한국"), Some(vec!["국"]));
    }
}
