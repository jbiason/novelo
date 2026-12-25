//! Notes are written in Markdown (CommonMark, plus strikethrough, task lists
//! and tables) and shown as HTML. This is the renderer from Loom.
//!
//! The HTML goes into the page as is, so it must not be able to run anything
//! or load anything on its own. `to_html` changes the parsed Markdown before
//! rendering it:
//!
//! - Raw HTML in the text (`<script>`, `<img onerror=...>`) is shown as text,
//!   as typed.
//! - Links only keep `http:`, `https:` and `mailto:` addresses; any other
//!   (such as `javascript:`) leaves the link's text without a link.
//! - Images become links to the image, with its description as the text:
//!   nothing is fetched from an address written in a note.
//! - A link inside another one (an image inside a link) is left as text, since
//!   browsers don't nest links.
//!
//! Bare web addresses in the text (`https://example.com`) become links too, which CommonMark only does for addresses
//! in angle brackets (see `bare_links`).
//!
//! Every line break is kept: CommonMark joins the lines of a paragraph
//! (a single break is a space), but in a short note a break is meant, as in
//! a list typed line by line.
//!
//! It also wraps each table in a `<div class="table-scroll">`, so a wide
//! table scrolls sideways inside its card instead of widening the page.

use std::ops::Range;

use pulldown_cmark::{CowStr, Event, LinkType, Options, Parser, Tag, TagEnd, html};

/// The addresses a link may point to, in lowercase.
const SAFE_SCHEMES: [&str; 3] = ["http://", "https://", "mailto:"];

/// Renders a note's Markdown as HTML that is safe to put in the page.
pub fn to_html(text: &str) -> String {
    let options =
        Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS | Options::ENABLE_TABLES;

    // For each link (or image) open, whether it was kept: its end is kept
    // or dropped to match.
    let mut links: Vec<bool> = Vec::new();
    let mut in_code_block = false;
    // Text waiting to be searched for bare addresses: the parser can cut a
    // run of text in pieces (around an escape, like `\.`), so they're
    // joined first, and searched when anything else comes.
    let mut pending = String::new();
    let mut events = Vec::new();
    for event in Parser::new_ext(text, options) {
        if let Event::Text(text) = &event
            && !in_code_block
            && links.is_empty()
        {
            pending.push_str(text);
            continue;
        }
        push_text(&mut events, &mut pending);
        match event {
            Event::Start(Tag::CodeBlock(kind)) => {
                in_code_block = true;
                events.push(Event::Start(Tag::CodeBlock(kind)));
            }
            Event::End(TagEnd::CodeBlock) => {
                in_code_block = false;
                events.push(Event::End(TagEnd::CodeBlock));
            }

            // A block of raw HTML is shown as a paragraph of text.
            Event::Start(Tag::HtmlBlock) => events.push(Event::Start(Tag::Paragraph)),
            Event::End(TagEnd::HtmlBlock) => events.push(Event::End(TagEnd::Paragraph)),
            Event::Html(html) | Event::InlineHtml(html) => events.push(Event::Text(html)),

            Event::Start(
                Tag::Link {
                    dest_url, title, ..
                }
                | Tag::Image {
                    dest_url, title, ..
                },
            ) => {
                let keep = is_safe(&dest_url) && !links.contains(&true);
                links.push(keep);
                if keep {
                    events.push(Event::Start(Tag::Link {
                        link_type: LinkType::Inline,
                        dest_url,
                        title,
                        id: CowStr::Borrowed(""),
                    }));
                }
            }
            Event::End(TagEnd::Link | TagEnd::Image) => {
                if links.pop() == Some(true) {
                    events.push(Event::End(TagEnd::Link));
                }
            }

            Event::Start(Tag::Table(alignments)) => {
                events.push(Event::Html(CowStr::Borrowed(
                    r#"<div class="table-scroll">"#,
                )));
                events.push(Event::Start(Tag::Table(alignments)));
            }
            Event::End(TagEnd::Table) => {
                events.push(Event::End(TagEnd::Table));
                events.push(Event::Html(CowStr::Borrowed("</div>")));
            }

            Event::SoftBreak => events.push(Event::HardBreak),

            event => events.push(event),
        }
    }
    push_text(&mut events, &mut pending);

    let mut output = String::with_capacity(text.len() * 3 / 2);
    html::push_html(&mut output, events.into_iter());
    output
}

/// Adds the text in `pending` to `events`, with its bare addresses as links
/// (see `bare_links`), and empties it.
fn push_text(events: &mut Vec<Event<'_>>, pending: &mut String) {
    if pending.is_empty() {
        return;
    }
    let text = std::mem::take(pending);
    let mut from = 0;
    for link in bare_links(&text) {
        if link.start > from {
            events.push(Event::Text(CowStr::from(text[from..link.start].to_owned())));
        }
        let url = CowStr::from(text[link.clone()].to_owned());
        events.push(Event::Start(Tag::Link {
            link_type: LinkType::Inline,
            dest_url: url.clone(),
            title: CowStr::Borrowed(""),
            id: CowStr::Borrowed(""),
        }));
        events.push(Event::Text(url));
        events.push(Event::End(TagEnd::Link));
        from = link.end;
    }
    if from < text.len() {
        events.push(Event::Text(CowStr::from(text[from..].to_owned())));
    }
}

/// Where the bare web addresses are in `text`: from `http://` or `https://`
/// (in any case, and not in the middle of a word) to the first space or
/// `<`, like GitHub finds them. Punctuation at the end is left out, as
/// it's usually the sentence's (`see https://example.com.`), and so is a
/// closing parenthesis the address didn't open (`(https://example.com)`),
/// while `https://example.com/a_(b)` keeps its own.
fn bare_links(text: &str) -> Vec<Range<usize>> {
    // ASCII lowercase keeps every byte where it was.
    let lower = text.to_ascii_lowercase();
    let mut links = Vec::new();
    let mut from = 0;
    while let Some(found) = lower[from..].find("http") {
        let start = from + found;
        let scheme = ["http://", "https://"]
            .into_iter()
            .find(|scheme| lower[start..].starts_with(scheme));
        let in_word = text[..start]
            .chars()
            .next_back()
            .is_some_and(char::is_alphanumeric);
        let Some(scheme) = scheme.filter(|_| !in_word) else {
            from = start + "http".len();
            continue;
        };

        let mut end = text[start..]
            .find(|c: char| c.is_whitespace() || c == '<')
            .map_or(text.len(), |length| start + length);
        loop {
            let link = &text[start..end];
            match link.chars().next_back() {
                Some(c) if "?!.,:;*_~'\"".contains(c) => end -= c.len_utf8(),
                Some(')') if link.matches('(').count() < link.matches(')').count() => end -= 1,
                _ => break,
            }
        }
        // Nothing after the scheme isn't an address.
        if end > start + scheme.len() {
            links.push(start..end);
        }
        from = end.max(start + scheme.len());
    }
    links
}

/// Whether a link may point to this address.
fn is_safe(url: &str) -> bool {
    let url = url.to_ascii_lowercase();
    SAFE_SCHEMES.iter().any(|scheme| url.starts_with(scheme))
}

#[cfg(test)]
mod tests {
    use super::to_html;

    #[test]
    fn raw_html_is_text() {
        let html = to_html("<script>alert(1)</script>");
        assert!(!html.contains("<script"), "{html}");
        assert!(
            html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"),
            "{html}"
        );

        let html = to_html("a <img src=x onerror=alert(1)> b");
        assert!(!html.contains("<img"), "{html}");
        assert!(
            html.contains("&lt;img src=x onerror=alert(1)&gt;"),
            "{html}"
        );
    }

    #[test]
    fn unsafe_links_keep_only_their_text() {
        for markdown in [
            "[click](javascript:alert(1))",
            "[click](JaVaScRiPt:alert(1))",
            "[click](data:text/html,hi)",
            "[click](/relative)",
        ] {
            let html = to_html(markdown);
            assert!(!html.contains("<a"), "{markdown}: {html}");
            assert!(html.contains("click"), "{markdown}: {html}");
        }

        let html = to_html("<javascript:alert(1)>");
        assert!(!html.contains("<a"), "{html}");
    }

    #[test]
    fn safe_links_are_kept() {
        assert_eq!(
            to_html("[site](https://example.com \"Title\")"),
            "<p><a href=\"https://example.com\" title=\"Title\">site</a></p>\n"
        );
        assert!(
            to_html("[me](mailto:me@example.com)").contains("<a href=\"mailto:me@example.com\">")
        );
        assert!(to_html("<HTTP://example.com>").contains("<a href=\"HTTP://example.com\">"));
    }

    #[test]
    fn images_become_links() {
        assert_eq!(
            to_html("![a cat](https://example.com/cat.png)"),
            "<p><a href=\"https://example.com/cat.png\">a cat</a></p>\n"
        );

        let html = to_html("![a cat](javascript:alert(1))");
        assert!(!html.contains("<a") && !html.contains("<img"), "{html}");
        assert!(html.contains("a cat"), "{html}");
    }

    #[test]
    fn links_inside_links_are_text() {
        let html = to_html("[![a cat](https://example.com/cat.png)](https://example.com)");
        assert_eq!(html.matches("<a ").count(), 1, "{html}");
        assert!(
            html.contains("<a href=\"https://example.com\">a cat</a>"),
            "{html}"
        );
    }

    #[test]
    fn tables_scroll() {
        assert_eq!(
            to_html("| a | b |\n|---|---|\n| 1 | 2 |"),
            "<div class=\"table-scroll\"><table><thead><tr><th>a</th><th>b</th></tr></thead>\
             <tbody>\n<tr><td>1</td><td>2</td></tr>\n</tbody></table>\n</div>"
        );
    }

    #[test]
    fn extensions() {
        assert!(to_html("~~gone~~").contains("<del>gone</del>"));
        let html = to_html("- [ ] todo\n- [x] done");
        assert!(
            html.contains("<input disabled=\"\" type=\"checkbox\"/>"),
            "{html}"
        );
        assert!(
            html.contains("<input disabled=\"\" type=\"checkbox\" checked=\"\"/>"),
            "{html}"
        );
    }

    #[test]
    fn bare_links_become_links() {
        assert_eq!(
            to_html("Demo video: http://www.youtube.com/watch?v=9znOFW6Bvg4"),
            "<p>Demo video: <a href=\"http://www.youtube.com/watch?v=9znOFW6Bvg4\">\
             http://www.youtube.com/watch?v=9znOFW6Bvg4</a></p>\n"
        );
        assert_eq!(
            to_html("See HTTPS://Example.com/a, then go."),
            "<p>See <a href=\"HTTPS://Example.com/a\">HTTPS://Example.com/a</a>, then go.</p>\n"
        );
        // Two in a row, on separate lines.
        let html = to_html("https://a.example\nhttps://b.example");
        assert_eq!(html.matches("<a ").count(), 2, "{html}");
    }

    #[test]
    fn bare_links_end_like_sentences() {
        for (markdown, link) in [
            ("Go to https://example.com.", "https://example.com"),
            (
                "Really? https://example.com/?q=1!",
                "https://example.com/?q=1",
            ),
            ("(see https://example.com)", "https://example.com"),
            (
                "https://en.wikipedia.org/wiki/Loom_(weaving) is nice",
                "https://en.wikipedia.org/wiki/Loom_(weaving)",
            ),
            ("\"https://example.com\"", "https://example.com"),
            ("https://example.com<br>", "https://example.com"),
        ] {
            let html = to_html(markdown);
            assert!(
                html.contains(&format!("<a href=\"{link}\">{link}</a>")),
                "{markdown}: {html}"
            );
        }
    }

    #[test]
    fn bare_links_cut_by_escapes() {
        // The parser gives the text in pieces.
        let html = to_html("Site: https://example\\.com/a\\_b");
        assert!(
            html.contains("<a href=\"https://example.com/a_b\">https://example.com/a_b</a>"),
            "{html}"
        );
    }

    #[test]
    fn not_bare_links() {
        for markdown in [
            "`https://example.com`",
            "    https://example.com",
            "```\nhttps://example.com\n```",
            "xhttps://example.com",
            "https:// alone",
            "www.example.com",
            "httpx://example.com",
        ] {
            let html = to_html(markdown);
            assert!(!html.contains("<a"), "{markdown}: {html}");
        }
        // Already a link: not linked again inside.
        let html = to_html("[https://example.com](https://example.com)");
        assert_eq!(html.matches("<a ").count(), 1, "{html}");
        let html = to_html("<https://example.com>");
        assert_eq!(html.matches("<a ").count(), 1, "{html}");
    }

    #[test]
    fn line_breaks_are_kept() {
        assert_eq!(to_html("one\ntwo"), "<p>one<br />\ntwo</p>\n");
        assert_eq!(
            to_html("Wordle 1,234 3/6\n\n⬛🟨⬛⬛⬛\n🟩🟩⬛🟨⬛\n🟩🟩🟩🟩🟩"),
            "<p>Wordle 1,234 3/6</p>\n<p>⬛🟨⬛⬛⬛<br />\n🟩🟩⬛🟨⬛<br />\n🟩🟩🟩🟩🟩</p>\n"
        );
        // Breaks that were already hard aren't doubled.
        assert_eq!(to_html("one  \ntwo"), "<p>one<br />\ntwo</p>\n");
        // Inside code they stay as they are.
        assert_eq!(
            to_html("```\none\ntwo\n```"),
            "<pre><code>one\ntwo\n</code></pre>\n"
        );
    }
}
