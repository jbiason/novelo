//! What each address does.
//!
//! Every link and form works as an ordinary page. When htmx makes the request
//! instead, the answer is only the area of the page that changes: a thread or
//! the whole content. Nothing else in here depends on it.

use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};

use axum::{
    Form, Router,
    extract::{FromRequestParts, Path, Query, State},
    http::{HeaderValue, StatusCode, Uri, request::Parts},
    middleware,
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
};
use maud::Html;
use novelo_core::{Draft, Library, Reader, Version, WriteError};
use serde::{Deserialize, Deserializer, de};

use crate::{
    assets::asset,
    guard::guard,
    views::MAP_QUERY,
    views::{self, Field, NoteForm, Open, Selection, ThreadView, note_url, view_url},
};

type App = Arc<RwLock<Library>>;

pub fn router(library: Library) -> Router {
    Router::new()
        .route("/", get(timeline))
        .route("/problems", get(problems))
        .route("/notes", post(create))
        .route("/notes/{id}", get(thread))
        .route("/notes/{id}/card", get(card))
        .route("/notes/{id}/map", get(map))
        .route("/notes/{id}/follow-up", get(follow_up_form).post(follow_up))
        .route("/notes/{id}/edit", get(edit_form).post(edit))
        .route("/notes/{id}/delete", get(delete_form).post(delete))
        .route(
            "/notes/{id}/visibility",
            get(publish_form).post(set_visibility),
        )
        .route("/assets/{name}", get(asset))
        .fallback(|client: Client| async move { client.not_found() })
        .with_state(Arc::new(RwLock::new(library)))
        .layer(middleware::from_fn(guard))
}

fn read(app: &App) -> RwLockReadGuard<'_, Library> {
    app.read().expect("no change stopped halfway")
}

fn write(app: &App) -> RwLockWriteGuard<'_, Library> {
    app.write().expect("no change stopped halfway")
}

/// How the browser made a request.
struct Client {
    /// Only the area that changes is wanted.
    partial: bool,
    /// The page that is open, if `partial`.
    page: Uri,
    /// Threads are being seen as maps.
    map: bool,
}

impl<S: Sync> FromRequestParts<S> for Client {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        let header = |name| parts.headers.get(name).and_then(|v| v.to_str().ok());
        let page = header("hx-current-url").and_then(|url| url.parse().ok());
        Ok(Self {
            partial: header("hx-request").is_some(),
            page: page.unwrap_or_default(),
            map: parts.uri.query() == Some(MAP_QUERY),
        })
    }
}

impl Client {
    fn is_in_timeline(&self) -> bool {
        self.partial && self.page.path() == "/"
    }

    /// Answers with the whole content of a page.
    ///
    /// `url` is the address of that page, if it isn't the one of the request.
    fn content(&self, title: &str, content: Html, url: Option<&str>) -> Response {
        if !self.partial {
            return views::page(title, &content).into_response();
        }
        let mut response = content.into_response();
        let headers = response.headers_mut();
        // An error can bring here a request that expected only a thread.
        headers.insert("hx-retarget", HeaderValue::from_static("#content"));
        headers.insert("hx-reswap", HeaderValue::from_static("innerHTML"));
        let url = url.filter(|&url| self.page.path_and_query().is_none_or(|page| page != url));
        if let Some(url) = url.and_then(|url| HeaderValue::from_str(url).ok()) {
            headers.insert("hx-push-url", url);
        }
        response
    }

    /// Answers with a thread.
    fn thread(&self, library: &Library, id: &str, open: Open, highlight: bool) -> Response {
        let Some(thread) = library.thread(Reader::Owner, id) else {
            return self.not_found();
        };
        let view = ThreadView {
            library,
            thread: &thread,
            open,
            highlight: highlight.then_some(id),
            in_timeline: self.is_in_timeline(),
            map: self.map.then_some(id),
        };
        if self.partial {
            let is_done = matches!(view.open, Open::Nothing);
            let mut response = view.draw().into_response();
            let headers = response.headers_mut();
            // Deleting a top-level note expects the whole content, but not if
            // it is refused.
            headers.insert("hx-retarget", HeaderValue::from_static("closest .thread"));
            headers.insert("hx-reswap", HeaderValue::from_static("outerHTML"));
            // On its own page, the address is the one of what is shown.
            if is_done
                && !self.is_in_timeline()
                && let Ok(url) = HeaderValue::from_str(&view_url(id, self.map))
            {
                headers.insert("hx-replace-url", url);
            }
            response
        } else {
            let title = thread.entries[0].note.label();
            self.content(&title, views::thread_page(&view), None)
        }
    }

    /// Answers a change that worked: a browser goes to the page with the
    /// result, so that loading it again doesn't repeat the change.
    fn changed_thread(&self, library: &Library, id: &str) -> Response {
        match self.partial {
            true => self.thread(library, id, Open::Nothing, true),
            false => Redirect::to(&view_url(id, self.map)).into_response(),
        }
    }

    /// The same for a change to the list of threads.
    fn changed_timeline(&self, library: &Library, selection: &Selection) -> Response {
        if !self.partial {
            return Redirect::to(&selection.url()).into_response();
        }
        let content = views::timeline(library, selection, &NoteForm::default());
        self.content("Novelo", content, Some(&selection.url()))
    }

    /// What was written for a note that isn't there anymore goes to the form
    /// for a new one.
    fn orphan_text(&self, library: &Library, input: NoteInput) -> Response {
        let error = "The note was deleted elsewhere. What you wrote is here, and you can add it \
                     as a new note.";
        let form = input.into_form(error.to_owned(), Field::Text);
        let content = views::timeline(library, &Selection::default(), &form);
        let response = self.content("Novelo", content, Some("/"));
        (StatusCode::CONFLICT, response).into_response()
    }

    fn not_found(&self) -> Response {
        let response = self.content("Not found", views::not_found(), None);
        (StatusCode::NOT_FOUND, response).into_response()
    }
}

fn exists(library: &Library, id: &str) -> bool {
    library.note(Reader::Owner, id).is_some()
}

fn status(error: &WriteError) -> StatusCode {
    match error {
        WriteError::NotFound => StatusCode::NOT_FOUND,
        WriteError::Changed => StatusCode::CONFLICT,
        WriteError::ReadOnly
        | WriteError::NotTopLevel
        | WriteError::CannotBePublic
        | WriteError::InvalidTitle(_)
        | WriteError::TitleTaken(_)
        | WriteError::Empty
        | WriteError::TooLong(_)
        | WriteError::InvalidTag(_) => StatusCode::UNPROCESSABLE_ENTITY,
        WriteError::Io(_) | WriteError::Unfinished(_) => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

fn message(error: &WriteError) -> String {
    match error {
        WriteError::Changed => {
            "This was changed elsewhere in the meantime. The current version is above; try again \
             if you still want to."
                .to_owned()
        }
        WriteError::CannotBePublic => {
            "This note has a problem that keeps it private. Fix it first, and then start Novelo \
             again."
                .to_owned()
        }
        error => {
            let message = error.to_string();
            let mut characters = message.chars();
            let first = characters.next().into_iter().flat_map(char::to_uppercase);
            first.chain(characters).chain(['.']).collect()
        }
    }
}

async fn timeline(
    State(app): State<App>,
    client: Client,
    Query(selection): Query<Selection>,
) -> Response {
    let library = read(&app);
    if client.partial && selection.after.is_some() {
        return views::threads(&library, &selection).into_response();
    }
    let title = match (&selection.q, &selection.tag) {
        (Some(query), _) => format!("{query} - Novelo"),
        (None, Some(tag)) => format!("#{tag} - Novelo"),
        (None, None) => "Novelo".to_owned(),
    };
    let content = views::timeline(&library, &selection, &NoteForm::default());
    client.content(&title, content, None)
}

async fn problems(State(app): State<App>, client: Client) -> Response {
    client.content("Problems", views::problems(&read(&app)), None)
}

async fn thread(State(app): State<App>, client: Client, Path(id): Path<String>) -> Response {
    // Expanding a thread isn't about any note in particular.
    client.thread(&read(&app), &id, Open::Nothing, !client.partial)
}

async fn map(State(app): State<App>, client: Client, Path(id): Path<String>) -> Response {
    let client = Client {
        map: true,
        ..client
    };
    client.thread(&read(&app), &id, Open::Nothing, false)
}

/// A thread as it is in the timeline, before expanding it.
async fn card(State(app): State<App>, client: Client, Path(id): Path<String>) -> Response {
    let library = read(&app);
    match views::card(&library, &id) {
        Some(card) if client.partial => card.into_response(),
        Some(_) => Redirect::to(&note_url(&id)).into_response(),
        None => client.not_found(),
    }
}

/// What the user wrote, exactly as typed.
#[derive(Debug, Deserialize)]
struct NoteInput {
    #[serde(default)]
    title: String,
    text: String,
    #[serde(default)]
    tags: String,
}

impl NoteInput {
    fn draft(&self) -> Draft {
        let tags = self.tags.split([',', ' ']).filter(|tag| !tag.is_empty());
        Draft {
            title: self.title.clone(),
            text: self.text.clone(),
            tags: tags.map(str::to_owned).collect(),
        }
    }

    fn into_form(self, error: String, focus: Field) -> NoteForm {
        NoteForm {
            title: self.title,
            text: self.text,
            tags: self.tags,
            public: false,
            focus: Some(focus),
            error: Some(error),
        }
    }

    /// The form to try again, at the field that has to change.
    fn refused(self, error: &WriteError) -> NoteForm {
        let focus = match error {
            WriteError::InvalidTitle(_) | WriteError::TitleTaken(_) => Field::Title,
            _ => Field::Text,
        };
        self.into_form(message(error), focus)
    }
}

#[derive(Debug, Deserialize)]
struct CreateInput {
    #[serde(default)]
    title: String,
    text: String,
    #[serde(default)]
    tags: String,
    #[serde(default)]
    public: bool,
}

async fn create(
    State(app): State<App>,
    client: Client,
    Form(input): Form<CreateInput>,
) -> Response {
    let CreateInput {
        title,
        text,
        tags,
        public,
    } = input;
    let input = NoteInput { title, text, tags };
    let mut library = write(&app);
    match library.create(&input.draft(), public) {
        Ok(_) => client.changed_timeline(&library, &Selection::default()),
        Err(error) => {
            let form = NoteForm {
                public,
                ..input.refused(&error)
            };
            let content = views::timeline(&library, &Selection::default(), &form);
            let response = client.content("Novelo", content, Some("/"));
            (status(&error), response).into_response()
        }
    }
}

async fn follow_up_form(
    State(app): State<App>,
    client: Client,
    Path(id): Path<String>,
) -> Response {
    let form = NoteForm {
        focus: Some(Field::Title),
        ..NoteForm::default()
    };
    let open = Open::FollowUp(&id, form);
    client.thread(&read(&app), &id, open, false)
}

async fn follow_up(
    State(app): State<App>,
    client: Client,
    Path(id): Path<String>,
    Form(input): Form<NoteInput>,
) -> Response {
    let mut library = write(&app);
    match library.follow_up(&id, &input.draft()) {
        Ok(new) => client.changed_thread(&library, new.as_str()),
        Err(_) if !exists(&library, &id) => client.orphan_text(&library, input),
        Err(error) => {
            let open = Open::FollowUp(&id, input.refused(&error));
            let response = client.thread(&library, &id, open, false);
            (status(&error), response).into_response()
        }
    }
}

async fn edit_form(State(app): State<App>, client: Client, Path(id): Path<String>) -> Response {
    let library = read(&app);
    let Some(draft) = library.draft(Reader::Owner, &id) else {
        return client.not_found();
    };
    let form = NoteForm {
        title: draft.title,
        text: draft.text,
        tags: draft.tags.join(" "),
        focus: Some(Field::Text),
        ..NoteForm::default()
    };
    client.thread(&library, &id, Open::Edit(&id, form), false)
}

#[derive(Debug, Deserialize)]
struct EditInput {
    #[serde(deserialize_with = "version")]
    version: Version,
    #[serde(default)]
    title: String,
    text: String,
    #[serde(default)]
    tags: String,
}

async fn edit(
    State(app): State<App>,
    client: Client,
    Path(id): Path<String>,
    Form(input): Form<EditInput>,
) -> Response {
    let mut library = write(&app);
    let EditInput {
        version,
        title,
        text,
        tags,
    } = input;
    let input = NoteInput { title, text, tags };
    match library.edit(&id, version, &input.draft()) {
        // With another title, it is somewhere else.
        Ok(new) => client.changed_thread(&library, new.as_str()),
        Err(_) if !exists(&library, &id) => client.orphan_text(&library, input),
        Err(error) => {
            let open = Open::Edit(&id, input.refused(&error));
            let response = client.thread(&library, &id, open, false);
            (status(&error), response).into_response()
        }
    }
}

async fn delete_form(State(app): State<App>, client: Client, Path(id): Path<String>) -> Response {
    client.thread(&read(&app), &id, Open::Delete(&id, None), false)
}

#[derive(Debug, Deserialize)]
struct DeleteInput {
    #[serde(deserialize_with = "version")]
    version: Version,
    what: What,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
enum What {
    Note,
    Branch,
}

async fn delete(
    State(app): State<App>,
    client: Client,
    Path(id): Path<String>,
    Form(input): Form<DeleteInput>,
) -> Response {
    let mut library = write(&app);
    let parent = library
        .thread(Reader::Owner, &id)
        .and_then(|thread| views::parent(&thread, &id).cloned());
    let result = match input.what {
        What::Note => library.delete_and_reattach(&id, input.version),
        What::Branch => library.delete_branch(&id, input.version),
    };
    // Even with an error, it can be gone: it was already deleted elsewhere, or
    // what couldn't be finished was something else.
    if !exists(&library, &id) {
        return match parent.filter(|parent| exists(&library, parent.as_str())) {
            Some(parent) => client.changed_thread(&library, parent.as_str()),
            None => client.changed_timeline(&library, &client.selection()),
        };
    }
    let Err(error) = result else {
        // Only if another note with the same name appeared at once.
        return client.changed_thread(&library, &id);
    };
    let open = Open::Delete(&id, Some(message(&error)));
    let response = client.thread(&library, &id, open, false);
    (status(&error), response).into_response()
}

impl Client {
    /// The part of the timeline that is open.
    fn selection(&self) -> Selection {
        if !self.is_in_timeline() {
            return Selection::default();
        }
        let selection = Query::<Selection>::try_from_uri(&self.page);
        Selection {
            after: None,
            ..selection.map(|query| query.0).unwrap_or_default()
        }
    }
}

async fn publish_form(State(app): State<App>, client: Client, Path(id): Path<String>) -> Response {
    client.thread(&read(&app), &id, Open::Publish(&id), false)
}

#[derive(Debug, Deserialize)]
struct VisibilityInput {
    #[serde(deserialize_with = "version")]
    version: Version,
    public: bool,
}

async fn set_visibility(
    State(app): State<App>,
    client: Client,
    Path(id): Path<String>,
    Form(input): Form<VisibilityInput>,
) -> Response {
    let mut library = write(&app);
    match library.set_public(&id, input.version, input.public) {
        Ok(()) => client.changed_thread(&library, &id),
        Err(error) => {
            let open = Open::Message(&id, message(&error));
            let response = client.thread(&library, &id, open, false);
            (status(&error), response).into_response()
        }
    }
}

fn version<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Version, D::Error> {
    let version = String::deserialize(deserializer)?;
    version.parse().map_err(de::Error::custom)
}
