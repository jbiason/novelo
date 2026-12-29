//! The HTML of every page.

use std::ops::Range;

use maud::{DOCTYPE, Html, html};
use novelo_core::{Library, MAX_LENGTH, Note, NoteId, Reader, Thread, ThreadEntry, ThreadSummary};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::Deserialize;

use crate::{
    map::{BOX_HEIGHT, BOX_WIDTH, Map},
    markdown,
};

/// How many threads are loaded at a time.
const THREADS: usize = 50;

/// Deeper notes are not indented any further.
const MAX_INDENT: usize = 8;

/// Without the delay, new links and forms work from the start. Without the cache,
/// notes aren't left in the browser's storage.
const HTMX_CONFIG: &str = r#"{
    "allowEval": false,
    "defaultSettleDelay": 0,
    "includeIndicatorStyles": false,
    "historyCacheSize": 0,
    "refreshOnHistoryMiss": true,
    "responseHandling": [
        {"code": "403", "swap": false, "error": true},
        {"code": "...", "swap": true}
    ]
}"#;

/// What the timeline shows, as in its address.
#[derive(Debug, Default, Deserialize)]
pub struct Selection {
    /// A search. The rest doesn't matter with one.
    #[serde(default, deserialize_with = "not_blank")]
    pub q: Option<String>,
    #[serde(default, deserialize_with = "not_blank")]
    pub tag: Option<String>,
    /// Only threads older than this one.
    pub after: Option<String>,
}

fn not_blank<'de, D: serde::Deserializer<'de>>(value: D) -> Result<Option<String>, D::Error> {
    let value = Option::<String>::deserialize(value)?;
    Ok(value.filter(|value| !value.trim().is_empty()))
}

impl Selection {
    pub fn url(&self) -> String {
        let parameters = [("q", &self.q), ("tag", &self.tag), ("after", &self.after)];
        let parameters: Vec<String> = parameters
            .into_iter()
            .filter_map(|(name, value)| Some(format!("{name}={}", encode(value.as_ref()?))))
            .collect();
        match parameters.is_empty() {
            true => "/".to_owned(),
            false => format!("/?{}", parameters.join("&")),
        }
    }
}

/// What is in a form for a note, which isn't always what is in the note.
#[derive(Debug, Default)]
pub struct NoteForm {
    pub title: String,
    pub text: String,
    pub tags: String,
    pub public: bool,
    /// Where to start writing.
    pub focus: Option<Field>,
    /// Why it wasn't saved.
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Title,
    Text,
}

/// What is open below a note, given its ID.
pub enum Open<'a> {
    Nothing,
    FollowUp(&'a str, NoteForm),
    Edit(&'a str, NoteForm),
    /// With what went wrong, if it was already tried.
    Delete(&'a str, Option<String>),
    Publish(&'a str),
    Message(&'a str, String),
}

/// A whole thread.
pub struct ThreadView<'a> {
    pub library: &'a Library,
    pub thread: &'a Thread<'a>,
    pub open: Open<'a>,
    pub highlight: Option<&'a str>,
    /// Among other threads, and not on a page of its own.
    pub in_timeline: bool,
    /// The note to show next to the map, if the thread is seen as one.
    pub map: Option<&'a str>,
}

fn encode(text: &str) -> String {
    const ENCODED: &AsciiSet = &NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'~');
    utf8_percent_encode(text, ENCODED).to_string()
}

pub fn note_url(id: &str) -> String {
    format!("/notes/{}", encode(id))
}

/// The address of a thread as a list or as a map, with a note selected.
pub fn view_url(id: &str, map: bool) -> String {
    let url = note_url(id);
    if map { format!("{url}/map") } else { url }
}

/// In the address of an action, to see the result in the map.
pub const MAP_QUERY: &str = "view=map";

fn action_url(note: &Note, action: &str, map: bool) -> String {
    let url = format!("{}/{action}", note_url(note.id.as_str()));
    if map {
        format!("{url}?{MAP_QUERY}")
    } else {
        url
    }
}

/// The note that another one follows.
pub fn parent<'a>(thread: &Thread<'a>, id: &str) -> Option<&'a NoteId> {
    let mut entries = thread.entries.iter();
    entries.find(|entry| entry.note.id.as_str() == id)?.parent
}

pub fn page(title: &str, content: &Html) -> Html {
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                meta name="color-scheme" content="light dark";
                meta name="htmx-config" content=(HTMX_CONFIG);
                title { (title) }
                link rel="stylesheet" href="/assets/style.css";
                script src="/assets/htmx.min.js" defer {}
                script src="/assets/app.js" type="module" {}
            }
            body {
                p #failure role="alert" hidden {
                    "Novelo didn't answer, so nothing changed. Check that it is still running."
                }
                div #content { (content) }
            }
        }
    }
}

fn header(library: &Library, selection: &Selection) -> Html {
    let tags = library.tags(Reader::Owner);
    let is_open = |tag: &str| {
        let open = selection.tag.as_ref();
        open.is_some_and(|open| open.to_lowercase() == tag.to_lowercase())
    };
    html! {
        header {
            a.name href="/" { "Novelo" }
            form action="/" role="search" {
                input type="search" name="q" value=[&selection.q] placeholder="Search…"
                    aria-label="Search";
            }
            @if !tags.is_empty() {
                form.tags action="/" {
                    select name="tag" aria-label="Tag" data-submit {
                        option value="" { "All tags" }
                        @for tag in tags {
                            option value=(tag) selected[is_open(tag)] { "#" (tag) }
                        }
                    }
                    noscript { button { "Show" } }
                }
            }
            @let problems = library.problems(Reader::Owner).len();
            @if problems > 0 {
                a.problems href="/problems" { (count(problems, "problem")) }
            }
        }
    }
}

pub fn timeline(library: &Library, selection: &Selection, form: &NoteForm) -> Html {
    if let Some(query) = &selection.q {
        return search_results(library, selection, query);
    }
    let is_empty = library.timeline(Reader::Owner).is_empty();
    html! {
        (header(library, selection))
        main {
            form.new-note action="/notes" method="post" hx-post="/notes" hx-target="#content"
                hx-swap="innerHTML show:window:top" hx-disabled-elt="find button"
                data-limit=(MAX_LENGTH) {
                (error(form.error.as_deref()))
                (title_field(form, "Title, or Folder/Title", true))
                (text_field(form, "New note"))
                div.row {
                    (tags_field(form))
                    label { input type="checkbox" name="public" value="true" checked[form.public];
                        " Public" }
                    output.counter {}
                    button { "Add" }
                }
            }
            @if is_empty {
                div.empty {
                    p { "There are no notes yet. Write the first one above." }
                    p { "The title names the file. With a title such as “Thoughts/Titles in \
                         Notes”, the note goes in a folder named “Thoughts”." }
                    p { "Notes are short, up to " (MAX_LENGTH) " characters. To continue a \
                         thought, add a followup to a note. A note can have as many as you want, \
                         and so can its followups, and together they make a thread." }
                }
            }
            (threads(library, selection))
        }
    }
}

/// Some threads and, if there are more, a link to load them.
pub fn threads(library: &Library, selection: &Selection) -> Html {
    let mut threads = match &selection.tag {
        Some(tag) => library.timeline_with_tag(Reader::Owner, tag),
        None => library.timeline(Reader::Owner),
    };
    let after = selection.after.as_deref().and_then(|after| {
        let mut threads = threads.iter();
        threads.position(|thread| thread.note.id.as_str() == after)
    });
    if let Some(after) = after {
        threads.drain(..=after);
    }
    let more = threads.len() > THREADS;
    threads.truncate(THREADS);
    let next = Selection {
        q: None,
        tag: selection.tag.clone(),
        after: threads.last().map(|thread| thread.note.id.to_string()),
    };
    html! {
        @for thread in &threads { (draw_card(library, thread)) }
        @if more {
            a.older href=(next.url()) hx-get=(next.url()) hx-target="this" hx-swap="outerHTML" {
                "Older notes"
            }
        }
    }
}

pub fn card(library: &Library, id: &str) -> Option<Html> {
    let thread = library.thread(Reader::Owner, id)?;
    let summary = ThreadSummary {
        note: thread.entries[0].note,
        public: thread.public,
        followups: thread.entries.len() - 1,
    };
    Some(draw_card(library, &summary))
}

fn draw_card(library: &Library, thread: &ThreadSummary) -> Html {
    let url = note_url(thread.note.id.as_str());
    html! {
        section.thread.card hx-target="this" hx-swap="outerHTML" {
            article.note {
                (note_text(library, thread.note, thread.public, true))
                footer {
                    (details(thread.note))
                    @if thread.followups > 0 {
                        a.expand href=(url) hx-get=(url) { (count(thread.followups, "followup")) }
                    }
                    (actions(thread.note, Some(thread.public), false))
                }
            }
        }
    }
}

pub fn thread_page(view: &ThreadView) -> Html {
    html! {
        (header(view.library, &Selection::default()))
        main { (view.draw()) }
    }
}

impl ThreadView<'_> {
    pub fn draw(&self) -> Html {
        html! {
            section.thread.with-map[self.map.is_some()] hx-target="this" hx-swap="outerHTML" {
                (self.views())
                @if let Some(selected) = self.map {
                    (self.draw_map(selected))
                } @else {
                    @for (index, entry) in self.thread.entries.iter().enumerate() {
                        (self.note(index, entry))
                    }
                }
            }
        }
    }

    /// The other ways to see the thread.
    fn views(&self) -> Html {
        let top = self.thread.entries[0].note;
        let has_followups = self.thread.entries.len() > 1;
        // Changing between them keeps the same note.
        let selected = self.map.or(self.highlight).unwrap_or(top.id.as_str());
        let other = view_url(selected, self.map.is_none());
        html! {
            @if has_followups || self.in_timeline || self.map.is_some() {
                nav.views {
                    @if self.map.is_some() {
                        a href=(other) hx-get=(other) { "List" }
                    } @else if has_followups {
                        a href=(other) hx-get=(other) { "Map" }
                    }
                    @if self.in_timeline {
                        a href="/" hx-get=(action_url(top, "card", false)) { "Collapse" }
                    }
                }
            }
        }
    }

    fn draw_map(&self, selected: &str) -> Html {
        let entries = &self.thread.entries;
        let map = Map::new(self.thread);
        let selected = entries
            .iter()
            .position(|entry| entry.note.id.as_str() == selected);
        let selected = selected.unwrap_or(0);
        html! {
            div.map {
                svg width=(map.width) height=(map.height) role="group" aria-label="Map" {
                    path d=(map.lines()) {}
                    @for (index, (entry, place)) in entries.iter().zip(&map.places).enumerate() {
                        @let url = view_url(entry.note.id.as_str(), true);
                        foreignObject x=(place.x) y=(place.y) width=(BOX_WIDTH)
                            height=(BOX_HEIGHT) {
                            // With an ID, it keeps the focus after selecting it.
                            a.box id={ "box-" (encode(entry.note.id.as_str())) } href=(url) hx-get=(url)
                                aria-current=[(index == selected).then_some("true")] {
                                span { (entry.note.label()) }
                            }
                        }
                    }
                }
            }
            div.selected { (self.note(selected, &entries[selected])) }
        }
    }

    fn note(&self, index: usize, entry: &ThreadEntry) -> Html {
        let is_map = self.map.is_some();
        let note = entry.note;
        let id = note.id.as_str();
        let public = (entry.depth == 0).then_some(self.thread.public);
        let indent = if is_map {
            0
        } else {
            entry.depth.min(MAX_INDENT)
        };
        let parent = entry.parent.filter(|_| entry.depth > MAX_INDENT && !is_map);
        let parent = parent.and_then(|id| self.library.note(Reader::Owner, id.as_str()));
        let is_highlighted = self.highlight == Some(id) && !is_map;
        html! {
            article.note.{ "indent-" (indent) }.highlight[is_highlighted] {
                @if let Some(parent) = parent {
                    p.parent { "Follows “" (parent.label()) "”" }
                }
                // The others are in the same folder.
                (note_text(self.library, note, public == Some(true), entry.depth == 0))
                footer { (details(note)) (actions(note, public, is_map)) }
                @match &self.open {
                    Open::FollowUp(open, form) if *open == id => { (self.follow_up(note, form)) }
                    Open::Edit(open, form) if *open == id => { (self.edit(note, form)) }
                    Open::Delete(open, error) if *open == id => {
                        (self.delete(index, entry, error.as_deref()))
                    }
                    Open::Publish(open) if *open == id => { (self.publish(note)) }
                    Open::Message(open, message) if *open == id => { (error(Some(message))) }
                    _ => {}
                }
            }
        }
    }

    fn action_url(&self, note: &Note, action: &str) -> String {
        action_url(note, action, self.map.is_some())
    }

    fn cancel(&self, note: &Note) -> Html {
        let url = view_url(note.id.as_str(), self.map.is_some());
        html! { a.action href=(url) hx-get=(url) data-discard { "Cancel" } }
    }

    fn follow_up(&self, note: &Note, form: &NoteForm) -> Html {
        let url = self.action_url(note, "follow-up");
        html! {
            form.panel action=(url) method="post" hx-post=(url) hx-disabled-elt="find button"
                data-limit=(MAX_LENGTH) {
                (error(form.error.as_deref()))
                @if self.thread.public {
                    p { "This thread is public, and so will be the followup." }
                }
                (title_field(form, "Title", true))
                (text_field(form, "Followup"))
                div.row {
                    (tags_field(form))
                    output.counter {}
                    (self.cancel(note))
                    button { "Add followup" }
                }
            }
        }
    }

    fn edit(&self, note: &Note, form: &NoteForm) -> Html {
        let url = self.action_url(note, "edit");
        html! {
            form.panel action=(url) method="post" hx-post=(url) hx-disabled-elt="find button"
                data-limit=(MAX_LENGTH) {
                (error(form.error.as_deref()))
                (version(note))
                // Notes from before there were titles can stay without one.
                (title_field(form, "Title", note.id.title().is_some()))
                (text_field(form, "Text"))
                div.row {
                    (tags_field(form))
                    output.counter {}
                    (self.cancel(note))
                    button { "Save" }
                }
            }
        }
    }

    fn delete(&self, index: usize, entry: &ThreadEntry, problem: Option<&str>) -> Html {
        let note = entry.note;
        let url = self.action_url(note, "delete");
        let after = self.thread.entries[index + 1..].iter();
        let below = after.take_while(|other| other.depth > entry.depth).count();
        let is_top = entry.depth == 0;
        html! {
            // Without its top-level note, the whole list of threads changes.
            form.panel action=(url) method="post" hx-post=(url) hx-disabled-elt="find button"
                hx-target=[is_top.then_some("#content")] hx-swap=[is_top.then_some("innerHTML")] {
                (error(problem))
                p { strong { "Delete this note?" } }
                (version(note))
                @if below == 0 {
                    input type="hidden" name="what" value="note";
                } @else {
                    p { "It has " (count(below, "followup")) " below it." }
                    label.choice {
                        input type="radio" name="what" value="note" checked;
                        span {
                            "Delete only this note" br;
                            small {
                                @if is_top { "Its followups will become separate threads" }
                                @else { "Its followups will attach to the note above it" }
                            }
                        }
                    }
                    label.choice {
                        input type="radio" name="what" value="branch";
                        span {
                            "Delete this note and everything below it ("
                            (count(below + 1, "note")) ")"
                        }
                    }
                }
                div.row { (self.cancel(note)) button.danger { "Delete" } }
            }
        }
    }

    fn publish(&self, note: &Note) -> Html {
        let url = self.action_url(note, "visibility");
        html! {
            form.panel action=(url) method="post" hx-post=(url) hx-disabled-elt="find button" {
                p { strong { "Make this thread public?" } }
                p {
                    "Visitors will be able to see "
                    @match self.thread.entries.len() {
                        1 => { "this note" }
                        notes => { "all of its " (notes) " notes" }
                    }
                    ", and any followup added later."
                }
                (version(note))
                input type="hidden" name="public" value="true";
                div.row { (self.cancel(note)) button { "Make public" } }
            }
        }
    }
}

fn note_text(library: &Library, note: &Note, public: bool, with_folder: bool) -> Html {
    let file = note.id.file_name();
    let problems = library.problems(Reader::Owner).iter();
    html! {
        @if public { span.public { "public" } }
        @if let Some(title) = note.id.title() {
            h2.title {
                @if let Some(folder) = note.id.folder().filter(|_| with_folder) {
                    span.folder { (folder) "/" }
                }
                (title)
            }
        }
        @if note.read_only {
            pre { (note.text) }
        } @else {
            div.text { (Html::from_already_escaped(markdown::to_html(&note.text))) }
        }
        @for problem in problems.filter(|problem| problem.file == file) {
            p.warning { "Problem: " (problem.kind) }
        }
    }
}

fn details(note: &Note) -> Html {
    html! {
        a.date href=(note_url(note.id.as_str())) {
            time datetime=(note.date.format("%Y-%m-%dT%H:%M:%S")) {
                (note.date.format("%Y-%m-%d %H:%M"))
            }
        }
        @for tag in &note.tags {
            @let selection = Selection { tag: Some(tag.clone()), ..Selection::default() };
            a.tag href=(selection.url()) { "#" (tag) }
        }
    }
}

/// `public` is only there for a top-level note.
fn actions(note: &Note, public: Option<bool>, map: bool) -> Html {
    let action = |action: &str, name: &str| {
        let url = action_url(note, action, map);
        html! { a.action href=(url) hx-get=(url) { (name) } }
    };
    html! {
        div.actions {
            @if !note.read_only {
                @match public {
                    Some(true) => {
                        @let url = action_url(note, "visibility", map);
                        form action=(url) method="post" hx-post=(url)
                            hx-disabled-elt="find button" {
                            (version(note))
                            input type="hidden" name="public" value="false";
                            button.action { "Make private" }
                        }
                    }
                    Some(false) => { (action("visibility", "Make public")) }
                    None => {}
                }
            }
            (action("delete", "Delete"))
            @if !note.read_only { (action("edit", "Edit")) }
            (action("follow-up", "+ Followup"))
        }
    }
}

fn version(note: &Note) -> Html {
    html! { input type="hidden" name="version" value=(note.version); }
}

fn title_field(form: &NoteForm, placeholder: &str, required: bool) -> Html {
    html! {
        input type="text" name="title" value=(form.title) required[required] aria-label="Title"
            placeholder=(placeholder) autocomplete="off"
            autofocus[form.focus == Some(Field::Title)];
    }
}

fn text_field(form: &NoteForm, label: &str) -> Html {
    html! {
        textarea name="text" rows="4" required aria-label=(label) placeholder=(label)
            autofocus[form.focus == Some(Field::Text)] data-unsaved[form.error.is_some()] {
            (form.text)
        }
    }
}

fn tags_field(form: &NoteForm) -> Html {
    html! {
        input type="text" name="tags" value=(form.tags) placeholder="Tags" aria-label="Tags"
            autocapitalize="none" autocomplete="off";
    }
}

fn error(message: Option<&str>) -> Html {
    html! { @if let Some(message) = message { p.error role="alert" { (message) } } }
}

fn count(number: usize, name: &str) -> String {
    let plural = if number == 1 { "" } else { "s" };
    format!("{number} {name}{plural}")
}

fn search_results(library: &Library, selection: &Selection, query: &str) -> Html {
    let results = library.search(Reader::Owner, query);
    html! {
        (header(library, selection))
        main {
            p.summary {
                @if results.is_empty() { "No notes with “" (query) "”" }
                @else { (count(results.len(), "note")) " with “" (query) "”" }
            }
            @for result in &results {
                article.note.result {
                    @if result.note.id.title().is_some() {
                        h2.title { (marked(result.note.id.as_str(), &result.title_matches)) }
                    }
                    // As typed, since that is where the matches are.
                    p.typed { (marked(&result.note.text, &result.matches)) }
                    footer { (details(result.note)) }
                }
            }
        }
    }
}

fn marked(text: &str, matches: &[Range<usize>]) -> Html {
    let mut from = 0;
    html! {
        @for found in matches {
            (text[std::mem::replace(&mut from, found.end)..found.start])
            mark { (text[found.clone()]) }
        }
        (text[from..])
    }
}

pub fn problems(library: &Library) -> Html {
    let problems = library.problems(Reader::Owner);
    html! {
        (header(library, &Selection::default()))
        main {
            h1 { "Problems" }
            @if problems.is_empty() {
                p { "Every file in the notes folder is fine." }
            } @else {
                p { "Novelo never fixes files by itself. After changing one, start Novelo again \
                     to read it." }
                ul.problems {
                    @for problem in problems {
                        @let id = problem.file.strip_suffix(".md").unwrap_or(&problem.file);
                        li {
                            @if library.note(Reader::Owner, id).is_some() {
                                a href=(note_url(id)) { (problem.file) }
                            } @else {
                                (problem.file)
                            }
                            ": " (problem.kind)
                        }
                    }
                }
            }
        }
    }
}

pub fn not_found() -> Html {
    html! {
        header { a.name href="/" { "Novelo" } }
        main { p { "There is nothing here. The note may have been deleted." } }
    }
}
