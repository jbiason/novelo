//! Requests as a browser would make them, with and without htmx.

use std::fs;

use axum::{
    Router,
    body::{Body, to_bytes},
    http::{HeaderMap, Request, StatusCode},
};
use novelo_core::Library;
use tempfile::TempDir;
use tower::ServiceExt;

use crate::app::router;

struct Site {
    folder: TempDir,
    router: Router,
}

struct Answer {
    status: StatusCode,
    headers: HeaderMap,
    body: String,
}

impl Answer {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(|value| value.to_str().unwrap())
    }

    fn is_page(&self) -> bool {
        self.body.starts_with("<!DOCTYPE html>")
    }

    /// The value of the version field in the form that is open.
    fn version(&self) -> &str {
        let forms = &self.body[self.body.find("class=\"panel\"").unwrap()..];
        let start = "name=\"version\" value=\"";
        let start = forms.find(start).unwrap() + start.len();
        &forms[start..start + 16]
    }
}

impl Site {
    fn new(files: &[(&str, &str)]) -> Self {
        let folder = tempfile::tempdir().unwrap();
        for (name, content) in files {
            let path = folder.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }
        let router = router(Library::open(folder.path()).unwrap());
        Self { folder, router }
    }

    async fn send(&self, request: Request<Body>) -> Answer {
        let response = self.router.clone().oneshot(request).await.unwrap();
        let (parts, body) = response.into_parts();
        let body = to_bytes(body, usize::MAX).await.unwrap();
        Answer {
            status: parts.status,
            headers: parts.headers,
            body: String::from_utf8(body.to_vec()).unwrap(),
        }
    }

    async fn get(&self, url: &str) -> Answer {
        let request = Request::get(url).header("host", "localhost:8085");
        self.send(request.body(Body::empty()).unwrap()).await
    }

    /// With htmx, from the page at `from`.
    async fn load(&self, url: &str, from: &str) -> Answer {
        let request = Request::get(url)
            .header("host", "localhost:8085")
            .header("hx-request", "true")
            .header("hx-current-url", format!("http://localhost:8085{from}"));
        self.send(request.body(Body::empty()).unwrap()).await
    }

    async fn post(&self, url: &str, form: &str) -> Answer {
        self.send(post(url).body(Body::from(form.to_owned())).unwrap())
            .await
    }

    /// With htmx, from the page at `from`.
    async fn submit(&self, url: &str, form: &str, from: &str) -> Answer {
        let request = post(url)
            .header("hx-request", "true")
            .header("hx-current-url", format!("http://localhost:8085{from}"));
        self.send(request.body(Body::from(form.to_owned())).unwrap())
            .await
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.folder.path().join(name)).unwrap()
    }

    fn write(&self, name: &str, content: &str) {
        fs::write(self.folder.path().join(name), content).unwrap();
    }

    fn exists(&self, name: &str) -> bool {
        self.folder.path().join(name).exists()
    }
}

fn post(url: &str) -> axum::http::request::Builder {
    Request::post(url)
        .header("host", "localhost:8085")
        .header("origin", "http://localhost:8085")
        .header("content-type", "application/x-www-form-urlencoded")
}

const THREAD: [(&str, &str); 4] = [
    (
        "top.md",
        "---\ndate: 2026-01-01T10:20:30\ntags: [trips]\n---\n**top** text",
    ),
    (
        "one.md",
        "---\ndate: 2026-01-02\nparent: top\n---\nfirst followup",
    ),
    (
        "two.md",
        "---\ndate: 2026-01-03\nparent: top\n---\nsecond followup",
    ),
    (
        "below.md",
        "---\ndate: 2026-01-04\nparent: one\n---\ndeep followup",
    ),
];

#[tokio::test]
async fn the_timeline_only_has_top_level_notes() {
    let site = Site::new(&THREAD);
    let page = site.get("/").await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.is_page());
    assert!(page.body.contains("<strong>top</strong> text"));
    assert!(page.body.contains("3 followups"));
    assert!(page.body.contains("2026-01-01 10:20"));
    assert!(!page.body.contains("first followup"));
}

#[tokio::test]
async fn an_empty_timeline_explains_threads() {
    let page = Site::new(&[]).get("/").await;
    assert!(page.body.contains("There are no notes yet"));
    assert!(
        !Site::new(&THREAD)
            .get("/")
            .await
            .body
            .contains("no notes yet")
    );
}

#[tokio::test]
async fn threads_load_fifty_at_a_time() {
    let files: Vec<(String, String)> = (0..120)
        .map(|index| {
            let date = format!("2026-01-01T{:02}:{:02}:00", index / 60, index % 60);
            (
                format!("n{index:03}.md"),
                format!("---\ndate: {date}\n---\nnote {index:03}."),
            )
        })
        .collect();
    let files: Vec<_> = files
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let site = Site::new(&files);
    let notes = |answer: &Answer| answer.body.matches("<article").count();

    let first = site.get("/").await;
    assert_eq!(notes(&first), 50);
    assert!(first.body.contains("note 119.") && first.body.contains("note 070."));
    assert!(first.body.contains("hx-get=\"/?after=n070\""));
    let second = site.load("/?after=n070", "/").await;
    assert!(!second.is_page() && !second.body.contains("<header"));
    assert_eq!(notes(&second), 50);
    assert!(second.body.contains("note 069.") && !second.body.contains("note 070."));
    let last = site.load("/?after=n020", "/").await;
    assert_eq!(notes(&last), 20);
    assert!(!last.body.contains("Older notes"));
    assert!(site.get("/?after=n070").await.is_page());
}

#[tokio::test]
async fn a_thread_is_a_page_or_part_of_one() {
    let site = Site::new(&THREAD);
    let page = site.get("/notes/below").await;
    assert!(page.is_page());
    let positions = ["top", "first", "deep", "second"].map(|text| page.body.find(text).unwrap());
    assert!(positions.is_sorted());
    assert_eq!(page.body.matches("highlight").count(), 1);
    assert!(!page.body.contains("Collapse"));

    let part = site.load("/notes/top", "/").await;
    assert!(part.body.starts_with("<section class=\"thread\""));
    assert!(part.body.contains("deep followup") && part.body.contains("Collapse"));
    let card = site.load("/notes/top/card", "/").await;
    assert!(card.body.starts_with("<section class=\"thread card\""));
    assert!(!card.body.contains("deep followup"));
}

#[tokio::test]
async fn what_does_not_exist_is_not_found() {
    let site = Site::new(&THREAD);
    for url in [
        "/notes/other",
        "/notes/other/edit",
        "/other",
        "/assets/other",
        "/notes/a/b/c",
    ] {
        assert_eq!(site.get(url).await.status, StatusCode::NOT_FOUND, "{url}");
    }
    let part = site.load("/notes/other/edit", "/").await;
    assert_eq!(part.status, StatusCode::NOT_FOUND);
    assert_eq!(part.header("hx-retarget"), Some("#content"));
}

#[tokio::test]
async fn adds_notes_with_and_without_htmx() {
    let site = Site::new(&[]);
    let answer = site
        .post("/notes", "title=one&text=first&tags=%23a%2C+b&public=true")
        .await;
    assert_eq!(answer.status, StatusCode::SEE_OTHER);
    assert_eq!(answer.header("location"), Some("/"));

    let answer = site
        .submit("/notes", "title=two&text=second&tags=", "/?tag=a")
        .await;
    assert_eq!(answer.status, StatusCode::OK);
    assert!(!answer.is_page());
    assert_eq!(answer.header("hx-push-url"), Some("/"));
    let (first, second) = (answer.body.find("first"), answer.body.find("second"));
    assert!(second.unwrap() < first.unwrap());
    assert!(answer.body.contains("#a") && answer.body.contains("#b"));
    assert_eq!(answer.body.matches("class=\"public\"").count(), 1);

    let answer = site.submit("/notes", "title=three&text=third", "/").await;
    assert_eq!(answer.header("hx-push-url"), None);
}

#[tokio::test]
async fn a_text_that_cannot_be_saved_stays_in_the_form() {
    let site = Site::new(&THREAD);
    let long = "x".repeat(501);
    let edit = site.get("/notes/one/edit").await;
    let version = edit.version();
    for url in ["/notes", "/notes/one/follow-up", "/notes/one/edit"] {
        let form = format!("title=one&text={long}&tags=kept&version={version}");
        for answer in [
            site.post(url, &form).await,
            site.submit(url, &form, "/").await,
        ] {
            assert_eq!(answer.status, StatusCode::UNPROCESSABLE_ENTITY, "{url}");
            assert!(answer.body.contains(&format!("{long}</textarea>")), "{url}");
            assert!(answer.body.contains("value=\"kept\""), "{url}");
            assert!(answer.body.contains("the limit is 500"), "{url}");
        }
    }
    let answer = site
        .post("/notes", "title=new&text=fine&tags=2026&public=true")
        .await;
    assert!(answer.body.contains("`2026` is not a valid tag"));
    assert!(
        answer
            .body
            .contains("name=\"public\" value=\"true\" checked")
    );
}

#[tokio::test]
async fn follows_up_and_edits() {
    let site = Site::new(&THREAD);
    let form = site.load("/notes/one/follow-up", "/").await;
    assert!(form.body.contains("Add followup"));
    let answer = site
        .submit("/notes/one/follow-up", "title=new&text=new", "/")
        .await;
    assert!(answer.body.starts_with("<section"));
    assert!(answer.body.contains("indent-2 highlight"));
    assert_eq!(answer.header("hx-push-url"), None);

    let form = site.get("/notes/one/edit").await;
    assert!(form.body.contains("first followup</textarea>"));
    let version = form.version();
    let answer = site
        .post(
            "/notes/one/edit",
            &format!("title=one&text=changed&tags=x&version={version}"),
        )
        .await;
    assert_eq!(answer.header("location"), Some("/notes/one"));
    assert_eq!(
        site.read("one.md"),
        "---\ndate: 2026-01-02\nparent: \"top\"\ntags:\n  - x\n---\nchanged\n"
    );
}

#[tokio::test]
async fn titles_are_shown_with_their_folder() {
    let site = Site::new(&[
        ("It's \"a\"/top note.md", "---\ndate: 2026-01-01\n---\ntext"),
        (
            "It's \"a\"/below.md",
            "---\ndate: 2026-01-02\nparent: \"It's \\\"a\\\"/top note\"\n---\nmore",
        ),
        (
            "2026-01-03T10-20-30-000000.md",
            "---\ndate: 2026-01-03\n---\nuntitled",
        ),
    ]);
    let folder = "<span class=\"folder\">It's &quot;a&quot;/</span>";
    let page = site.get("/").await;
    assert_eq!(page.body.matches("<h2").count(), 1);
    assert!(page.body.contains(&format!("{folder}top note</h2>")));

    let url = "/notes/It%27s%20%22a%22%2Ftop%20note";
    assert!(page.body.contains(&format!("hx-get=\"{url}\"")));
    let page = site.get(url).await;
    assert!(page.body.contains("<title>top note</title>"));
    // Once is enough for the whole thread.
    assert_eq!(page.body.matches(folder).count(), 1);
    assert!(page.body.contains("<h2 class=\"title\">below</h2>"));
    let map = site.get(&format!("{url}/map")).await;
    assert!(map.body.contains("<span>top note</span>"));
    assert!(map.body.contains("id=\"box-It%27s%20%22a%22%2Fbelow\""));

    let page = site.get("/?q=top").await;
    assert!(page.body.contains("/<mark>top</mark> note</h2>"));
}

#[tokio::test]
async fn titles_name_the_files() {
    let site = Site::new(&[]);
    let form = "title=Thoughts%2FTitles+in+Notes&text=first";
    let answer = site.post("/notes", form).await;
    assert_eq!(answer.status, StatusCode::SEE_OTHER);
    assert!(
        site.read("Thoughts/Titles in Notes.md")
            .ends_with("first\n")
    );
    let url = "/notes/Thoughts%2FTitles%20in%20Notes";
    let answer = site
        .post(&format!("{url}/follow-up"), "title=More&text=second")
        .await;
    assert_eq!(answer.header("location"), Some("/notes/Thoughts%2FMore"));
    assert!(site.exists("Thoughts/More.md"));

    // The one of a top-level note has the folder, so that it can change.
    let form = site.get("/notes/Thoughts%2FMore/edit").await;
    assert!(form.body.contains("name=\"title\" value=\"More\""));
    let form = site.get(&format!("{url}/edit")).await;
    let title = "name=\"title\" value=\"Thoughts/Titles in Notes\"";
    assert!(form.body.contains(title));
    let input = format!("title=Ideas%2FTitles&text=first&version={}", form.version());
    let answer = site.submit(&format!("{url}/edit"), &input, url).await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(
        answer.header("hx-replace-url"),
        Some("/notes/Ideas%2FTitles")
    );
    assert!(site.exists("Ideas/Titles.md") && site.exists("Ideas/More.md"));
}

#[tokio::test]
async fn a_title_that_cannot_be_used_stays_in_the_form() {
    let site = Site::new(&THREAD);
    let version = site.get("/notes/one/edit").await.version().to_owned();
    for (title, value, reason) in [
        ("two", "two", "There is already a note called `two`."),
        ("what%3F", "what?", "The title can't have `?`"),
        ("", "", "The note has no title."),
    ] {
        for url in ["/notes", "/notes/one/follow-up", "/notes/one/edit"] {
            let form = format!("title={title}&text=kept&version={version}");
            let answer = site.submit(url, &form, "/").await;
            assert_eq!(answer.status, StatusCode::UNPROCESSABLE_ENTITY, "{url}");
            assert!(answer.body.contains(reason), "{url} {title}");
            assert!(answer.body.contains("kept</textarea>"), "{url}");
            let title = answer.body.find("name=\"title\"").unwrap();
            let field = &answer.body[title..];
            let field = &field[..field.find('>').unwrap()];
            assert!(field.contains(&format!("value=\"{value}\"")), "{field}");
            assert!(field.contains("autofocus"), "{field}");
        }
    }
    assert!(site.read("one.md").ends_with("first followup"));
}

#[tokio::test]
async fn a_conflict_shows_both_texts() {
    let site = Site::new(&THREAD);
    let version = site.get("/notes/one/edit").await.version().to_owned();
    site.write("one.md", "---\ndate: 2026-01-02\nparent: top\n---\ntheirs");
    let form = format!("title=one&text=mine&version={version}");
    let answer = site.submit("/notes/one/edit", &form, "/").await;
    assert_eq!(answer.status, StatusCode::CONFLICT);
    assert!(answer.body.contains("<p>theirs</p>") && answer.body.contains("mine</textarea>"));

    // Now that they have seen it, they can still save theirs.
    let form = format!("title=one&text=mine&version={}", answer.version());
    assert_eq!(
        site.submit("/notes/one/edit", &form, "/").await.status,
        StatusCode::OK
    );
    assert!(site.read("one.md").ends_with("mine\n"));
}

#[tokio::test]
async fn text_for_a_deleted_note_is_not_lost() {
    for action in ["edit", "follow-up"] {
        let site = Site::new(&THREAD);
        let version = site.get("/notes/two/edit").await.version().to_owned();
        fs::remove_file(site.folder.path().join("two.md")).unwrap();
        let form = format!("title=one&text=mine&version={version}");
        let answer = site
            .submit(&format!("/notes/two/{action}"), &form, "/notes/two")
            .await;
        assert_eq!(answer.status, StatusCode::CONFLICT);
        assert_eq!(answer.header("hx-retarget"), Some("#content"));
        assert_eq!(answer.header("hx-push-url"), Some("/"));
        assert!(answer.body.contains("mine</textarea>"));
    }
}

#[tokio::test]
async fn asks_what_to_delete() {
    let site = Site::new(&THREAD);
    let page = site.get("/notes/two/delete").await;
    assert!(page.body.contains("Delete this note?") && !page.body.contains("type=\"radio\""));
    let page = site.get("/notes/one/delete").await;
    assert!(page.body.contains("It has 1 followup below it."));
    assert!(page.body.contains("attach to the note above it"));
    assert!(page.body.contains("everything below it (2 notes)"));
    let page = site.get("/notes/top/delete").await;
    assert!(page.body.contains("It has 3 followups below it."));
    assert!(page.body.contains("become separate threads"));
}

#[tokio::test]
async fn deletes_part_of_a_thread() {
    let site = Site::new(&THREAD);
    let version = site.get("/notes/one/delete").await.version().to_owned();
    let form = format!("what=note&version={version}");
    let answer = site.submit("/notes/one/delete", &form, "/notes/one").await;
    assert!(answer.body.starts_with("<section"));
    assert!(answer.body.contains("deep") && !answer.body.contains("first"));
    // The page can't stay at the address of a deleted note.
    assert_eq!(answer.header("hx-replace-url"), Some("/notes/top"));
    assert!(site.exists(".trash/one.md"));
}

#[tokio::test]
async fn deleting_a_thread_changes_the_timeline() {
    for (from, push) in [
        ("/", None),
        ("/?tag=trips", None),
        ("/notes/top", Some("/")),
    ] {
        let site = Site::new(&THREAD);
        let version = site.get("/notes/top/delete").await.version().to_owned();
        let form = format!("what=note&version={version}");
        let answer = site.submit("/notes/top/delete", &form, from).await;
        assert!(answer.body.starts_with("<header"));
        assert_eq!(answer.header("hx-push-url"), push, "{from}");
        // They have no tags, so they aren't in that part of the timeline.
        assert_eq!(
            answer.body.contains("first followup"),
            from != "/?tag=trips"
        );
    }
    let site = Site::new(&THREAD);
    let version = site.get("/notes/top/delete").await.version().to_owned();
    let form = format!("what=branch&version={version}");
    let answer = site.post("/notes/top/delete", &form).await;
    assert_eq!(answer.header("location"), Some("/"));
    assert!(site.get("/").await.body.contains("There are no notes yet"));
}

#[tokio::test]
async fn a_deletion_that_is_refused_asks_again() {
    let site = Site::new(&THREAD);
    let version = site.get("/notes/top/delete").await.version().to_owned();
    site.write("top.md", "theirs");
    let form = format!("what=branch&version={version}");
    let answer = site.submit("/notes/top/delete", &form, "/").await;
    assert_eq!(answer.status, StatusCode::CONFLICT);
    assert!(answer.body.contains("theirs") && answer.body.contains("Delete this note?"));
    // The form expected the timeline, but this is only the thread.
    assert!(answer.body.starts_with("<section"));
    assert_eq!(answer.header("hx-retarget"), Some("closest .thread"));
    assert_eq!(answer.header("hx-reswap"), Some("outerHTML"));
    assert!(site.exists("top.md"));
}

#[tokio::test]
async fn asks_before_making_a_thread_public() {
    let site = Site::new(&THREAD);
    let page = site.get("/notes/top/visibility").await;
    assert!(page.body.contains("all of its 4 notes"));
    let form = format!("public=true&version={}", page.version());
    let answer = site.submit("/notes/top/visibility", &form, "/").await;
    assert!(answer.body.contains("Make private"));
    assert!(site.read("top.md").contains("public: true"));
    let followup = site.get("/notes/two/follow-up").await;
    assert!(followup.body.contains("This thread is public"));

    let site = Site::new(&[("undated.md", "text")]);
    let form = format!(
        "public=true&version={}",
        site.get("/notes/undated/visibility").await.version()
    );
    let answer = site.post("/notes/undated/visibility", &form).await;
    assert_eq!(answer.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(answer.body.contains("keeps it private"));
}

#[tokio::test]
async fn a_thread_can_be_a_map() {
    let site = Site::new(&THREAD);
    assert!(
        site.get("/notes/below")
            .await
            .body
            .contains("href=\"/notes/below/map\"")
    );
    let page = site.get("/notes/one/map").await;
    assert!(page.is_page());
    assert_eq!(page.body.matches("<foreignObject").count(), 4);
    assert_eq!(page.body.matches("aria-current").count(), 1);
    // Only the selected note is shown in full.
    assert_eq!(page.body.matches("<article").count(), 1);
    assert!(page.body.contains("<p>first followup</p>"));
    assert!(page.body.contains("href=\"/notes/below/map\""));
    assert!(
        page.body
            .contains("href=\"/notes/one\" hx-get=\"/notes/one\">List")
    );

    let part = site.load("/notes/top/map", "/").await;
    assert!(part.body.starts_with("<section class=\"thread with-map\""));
    assert_eq!(part.header("hx-replace-url"), None);
    let part = site.load("/notes/top/map", "/notes/one/map").await;
    assert_eq!(part.header("hx-replace-url"), Some("/notes/top/map"));
    assert_eq!(
        site.get("/notes/other/map").await.status,
        StatusCode::NOT_FOUND
    );
    // A single note has nothing to map.
    let single = Site::new(&[("a.md", "text")]);
    assert!(!single.get("/notes/a").await.body.contains("/map"));
}

#[tokio::test]
async fn everything_done_in_the_map_stays_in_it() {
    let site = Site::new(&THREAD);
    let map = "class=\"thread with-map\"";
    for action in ["follow-up", "edit", "delete"] {
        let page = site.get(&format!("/notes/one/{action}?view=map")).await;
        assert!(page.body.contains(map), "{action}");
        let url = format!("action=\"/notes/one/{action}?view=map\"");
        assert!(page.body.contains(&url), "{action}");
        assert!(
            page.body.contains("hx-get=\"/notes/one/map\" data-discard"),
            "{action}"
        );
    }
    let page = site.get("/notes/top/visibility?view=map").await;
    assert!(
        page.body
            .contains("action=\"/notes/top/visibility?view=map\"")
    );

    let new = site
        .submit(
            "/notes/one/follow-up?view=map",
            "title=new&text=new+one",
            "/",
        )
        .await;
    assert!(new.body.contains(map) && new.body.contains("<p>new one</p>"));
    let answer = site
        .submit("/notes/one/follow-up?view=map", "title=new&text=", "/")
        .await;
    assert_eq!(answer.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(answer.body.contains(map));

    let version = site.get("/notes/one/delete").await.version().to_owned();
    let form = format!("what=branch&version={version}");
    let answer = site.post("/notes/one/delete?view=map", &form).await;
    assert_eq!(answer.header("location"), Some("/notes/top/map"));
}

#[tokio::test]
async fn searches_and_filters() {
    let site = Site::new(&[
        (
            "a.md",
            "---\ndate: 2026-01-01\ntags: [Trips]\n---\nMeu <b>Endereço</b>",
        ),
        (
            "b.md",
            "---\ndate: 2026-01-02\nparent: a\n---\nendereço novo",
        ),
        ("c.md", "---\ndate: 2026-01-03\n---\noutro"),
    ]);
    let page = site.get("/?q=endereco").await;
    assert!(page.body.contains("2 notes with"));
    assert!(
        page.body
            .contains("Meu &lt;b&gt;<mark>Endereço</mark>&lt;/b&gt;")
    );
    assert!(page.body.contains("href=\"/notes/b\""));
    assert!(
        site.get("/?q=%3Cscript%3E")
            .await
            .body
            .contains("No notes with “&lt;script&gt;”")
    );

    let page = site.get("/?tag=trips").await;
    assert!(page.body.contains("<option value=\"Trips\" selected>"));
    assert!(page.body.contains("Meu") && !page.body.contains("outro"));
    let page = site.get("/?q=&tag=").await;
    assert!(page.body.contains("outro"));
}

#[tokio::test]
async fn shows_problems_only_if_there_are_any() {
    assert!(
        !Site::new(&THREAD)
            .get("/")
            .await
            .body
            .contains("href=\"/problems\"")
    );
    let site = Site::new(&[
        ("bad.md", "---\n[\n---\n<b>raw</b>"),
        ("a b?.md", "undated"),
    ]);
    let page = site.get("/").await;
    assert!(page.body.contains("2 problems"));
    assert!(page.body.contains("&lt;b&gt;raw"));
    assert!(page.body.contains("Problem: there is no date"));
    let page = site.get("/problems").await;
    assert!(page.body.contains("href=\"/notes/a%20b%3F\""));
    assert_eq!(site.get("/notes/a%20b%3F").await.status, StatusCode::OK);
    // It can't be changed, so there is no point in offering it.
    assert!(
        !site
            .get("/notes/bad")
            .await
            .body
            .contains("/notes/bad/edit")
    );
}

#[tokio::test]
async fn only_answers_to_this_machine_and_its_own_pages() {
    let site = Site::new(&THREAD);
    let status = async |request: axum::http::request::Builder| {
        let request = request.header("content-type", "application/x-www-form-urlencoded");
        site.send(request.body(Body::from("title=hi&text=hi")).unwrap())
            .await
            .status
    };
    let forbidden = StatusCode::FORBIDDEN;
    let get = |host| Request::get("/").header("host", host);
    assert_eq!(status(get("127.0.0.1:8085")).await, StatusCode::OK);
    assert_eq!(status(get("evil.example")).await, forbidden);
    assert_eq!(status(Request::get("/")).await, forbidden);
    for header in [
        "forwarded",
        "x-forwarded-for",
        "x-forwarded-host",
        "x-real-ip",
    ] {
        assert_eq!(
            status(get("localhost").header(header, "x")).await,
            forbidden,
            "{header}"
        );
    }

    let post = || Request::post("/notes").header("host", "localhost:8085");
    for origin in [
        "http://evil.example",
        "null",
        "http://localhost:1",
        "https://localhost:8085",
    ] {
        assert_eq!(
            status(post().header("origin", origin)).await,
            forbidden,
            "{origin}"
        );
    }
    assert_eq!(status(post()).await, forbidden);
    assert_eq!(site.get("/").await.body.matches("<article").count(), 1);
    let own = post().header("origin", "http://localhost:8085");
    assert_eq!(status(own).await, StatusCode::SEE_OTHER);
}

#[tokio::test]
async fn pages_cannot_run_or_load_anything_from_elsewhere() {
    let site = Site::new(&[("a.md", "<script>alert(1)</script> [x](javascript:alert(1))")]);
    let page = site.get("/").await;
    assert!(!page.body.contains("<script>") && !page.body.contains("href=\"javascript"));
    let policy = page.header("content-security-policy").unwrap();
    assert!(policy.starts_with("default-src 'none'") && !policy.contains("unsafe"));
    assert_eq!(page.header("cache-control"), Some("no-store"));
    // The policy also forbids these in Novelo's own pages.
    assert!(!page.body.contains("style=\"") && !page.body.contains("onclick"));
}

#[tokio::test]
async fn assets_are_only_sent_again_if_they_change() {
    let site = Site::new(&[]);
    let first = site.get("/assets/app.js").await;
    assert_eq!(
        first.header("content-type"),
        Some("text/javascript; charset=utf-8")
    );
    let request = Request::get("/assets/app.js")
        .header("host", "localhost")
        .header("if-none-match", first.header("etag").unwrap());
    let again = site.send(request.body(Body::empty()).unwrap()).await;
    assert_eq!(again.status, StatusCode::NOT_MODIFIED);
    assert!(again.body.is_empty());
}
