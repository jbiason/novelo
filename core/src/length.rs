use unicode_segmentation::UnicodeSegmentation;

/// The most characters a note's text can have, as counted by [`text_length`].
pub const MAX_LENGTH: usize = 500;

/// The number of characters in a text, not counting URLs.
///
/// A character is what a person would call one, so an accented letter or an
/// emoji counts once however it is encoded. A URL goes from `http://` or
/// `https://` to the next whitespace or, as the target of a Markdown link, to
/// the parenthesis that closes the link.
pub fn text_length(text: &str) -> usize {
    let mut length = 0;
    let mut rest = text;
    while let Some(start) = find_url(rest) {
        let (before, url) = rest.split_at(start);
        length += before.graphemes(true).count();
        rest = &url[url_end(url, before.ends_with("](") || before.ends_with("](<"))..];
    }
    length + rest.graphemes(true).count()
}

fn find_url(text: &str) -> Option<usize> {
    match (text.find("http://"), text.find("https://")) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

fn url_end(url: &str, in_link: bool) -> usize {
    let mut open = 0;
    for (position, c) in url.char_indices() {
        match c {
            c if c.is_whitespace() => return position,
            // URLs such as https://en.wikipedia.org/wiki/Rust_(film) have
            // parentheses of their own.
            '(' if in_link => open += 1,
            ')' if in_link && open == 0 => return position,
            ')' if in_link => open -= 1,
            _ => {}
        }
    }
    url.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(serde::Deserialize)]
    struct Example {
        text: String,
        length: usize,
    }

    /// Interfaces that count by themselves are tested with these too.
    #[test]
    fn counts_the_examples() {
        let examples = include_str!("../tests/lengths.json");
        let examples: Vec<Example> = serde_json::from_str(examples).unwrap();
        for Example { text, length } in examples {
            assert_eq!(text_length(&text), length, "{text:?}");
        }
    }
}
