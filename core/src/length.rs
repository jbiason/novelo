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

    #[test]
    fn counts_what_a_person_would_call_a_character() {
        assert_eq!(text_length(""), 0);
        assert_eq!(text_length("two\nlines"), 9);
        assert_eq!(text_length("**bold**"), 8);
        assert_eq!(text_length("Endereço"), 8);
        assert_eq!(text_length("Enderec\u{327}o"), 8);
        assert_eq!(text_length("👩‍👩‍👧 🇧🇷 👍🏽"), 5);
    }

    #[test]
    fn urls_are_free() {
        assert_eq!(text_length("https://example.com/a/very/long/path?q=1"), 0);
        assert_eq!(
            text_length("see http://a.example and https://b.example now"),
            13
        );
        assert_eq!(text_length("https://a.example\nnext"), 5);
        assert_eq!(text_length("https is not a URL"), 18);
    }

    #[test]
    fn only_the_target_of_a_markdown_link_is_free() {
        assert_eq!(text_length("[text](https://example.com)"), 8);
        assert_eq!(text_length("[text](https://example.com), more"), 14);
        assert_eq!(
            text_length("[film](https://example.com/Rust_(film)) ok"),
            11
        );
        assert_eq!(
            text_length("[a](https://a.example)[b](https://b.example)"),
            10
        );
    }
}
