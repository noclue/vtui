use super::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use vim_rs::vc_core::{Connection, Credentials};

/// Answers the tagging requests like a vCenter, and remembers them.
struct Server {
    connection: Connection,
    state: Arc<Mutex<State>>,
}

#[derive(Default)]
struct State {
    requests: Vec<String>,
    /// How many logins there were. Only the last session is valid.
    logins: usize,
    expired: bool,
    rejects_login: bool,
    shares_session: bool,
}

impl Server {
    fn start(state: State) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(state));
        let shared = state.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut reader = BufReader::new(stream.unwrap());
                let (mut head, mut length, mut session) = (String::new(), 0, String::new());
                reader.read_line(&mut head).unwrap();
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap() <= 2 {
                        break;
                    }
                    let (name, value) = line.split_once(':').unwrap();
                    match name.to_lowercase().as_str() {
                        "content-length" => length = value.trim().parse().unwrap(),
                        "vmware-api-session-id" => session = value.trim().into(),
                        _ => {}
                    }
                }
                reader.read_exact(&mut vec![0; length]).unwrap();
                let request = head.rsplit_once(' ').unwrap().0;
                let (status, body) = shared.lock().unwrap().answer(request, &session);
                let length = body.len();
                write!(
                    reader.get_mut(),
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {length}\r\nconnection: close\r\n\r\n{body}"
                )
                .unwrap();
            }
        });
        Self {
            connection: Connection::builder(&origin).build().unwrap(),
            state,
        }
    }

    fn loader(&self, json_release: Option<&str>) -> TagLoader {
        TagLoader::new(Login::for_tests(self.connection.clone(), json_release))
    }

    /// The requests since the last call, without the common part.
    fn requests(&self) -> Vec<String> {
        let mut requests = std::mem::take(&mut self.state.lock().unwrap().requests);
        for request in &mut requests {
            *request = request.replace("/api/", "").replace("cis/tagging/", "");
        }
        requests
    }
}

impl State {
    fn answer(&mut self, request: &str, session: &str) -> (u16, String) {
        self.requests.push(request.into());
        let (method, path) = request.split_once(' ').unwrap();
        if path.ends_with("action=hello") {
            let release = if self.shares_session { "8.0.3.0" } else { "" };
            return (200, format!(r#"{{"api_release":"{release}"}}"#));
        }
        if (method, path) == ("POST", "/api/session") {
            if self.rejects_login {
                return (401, "{}".into());
            }
            self.logins += 1;
            self.expired = false;
            return (201, format!(r#""session-{}""#, self.logins));
        }
        if self.expired || session != format!("session-{}", self.logins) {
            let error = r#"{"error_type":"UNAUTHENTICATED","messages":[]}"#;
            return (401, error.into());
        }
        let category = |id: &str, name: &str| {
            format!(
                r#"{{"id":"{id}","name":"{name}","description":"","cardinality":"MULTIPLE","associable_types":[],"used_by":[]}}"#
            )
        };
        let tag = |id: &str, name: &str, category: &str| {
            format!(
                r#"{{"id":"{id}","category_id":"{category}","name":"{name}","description":"","used_by":[]}}"#
            )
        };
        let last = path.rsplit('/').next().unwrap();
        let body = match last {
            "session" => return (if method == "DELETE" { 204 } else { 200 }, String::new()),
            "tag-association?action=list-attached-tags" => {
                r#"["t-weekly","t-gold","t-daily","t-gone"]"#.into()
            }
            "t-weekly" => tag(last, "weekly", "c-backup"),
            "t-daily" => tag(last, "Daily", "c-backup"),
            "t-gold" => tag(last, "Gold", "c-tier"),
            "c-backup" => category(last, "Backup"),
            "c-tier" => category(last, "Service Tier"),
            _ => {
                let error = r#"{"error_type":"NOT_FOUND","messages":[]}"#;
                return (404, error.into());
            }
        };
        (200, body)
    }
}

fn vm() -> DynamicId {
    DynamicId::new("VirtualMachine", "vm-1")
}

fn groups(groups: &[(&str, &[&str])]) -> Vec<TagGroup> {
    groups
        .iter()
        .map(|(category, tags)| TagGroup {
            category: category.to_string(),
            tags: tags.iter().map(ToString::to_string).collect(),
        })
        .collect()
}

const LIST: &str = "POST tag-association?action=list-attached-tags";

// Logging out when the connection is dropped needs more than one thread.
#[tokio::test(flavor = "multi_thread")]
async fn loads_names_once() {
    let server = Server::start(State::default());
    let loader = server.loader(None);
    let expected = groups(&[
        ("Backup", &["Daily", "weekly"]),
        ("Service Tier", &["Gold"]),
    ]);

    assert_eq!(loader.fetch(&vm()).await.unwrap(), expected);
    let mut requests = server.requests();
    assert_eq!(requests[..2], ["POST session", LIST]);
    requests[2..].sort();
    // The deleted tag is left out, and the shared category is asked for once.
    assert_eq!(
        requests[2..],
        [
            "GET category/c-backup",
            "GET category/c-tier",
            "GET tag/t-daily",
            "GET tag/t-gold",
            "GET tag/t-gone",
            "GET tag/t-weekly",
        ]
    );

    assert_eq!(loader.fetch(&vm()).await.unwrap(), expected);
    assert_eq!(server.requests(), [LIST, "GET tag/t-gone"]);

    server.connection.close().await.unwrap();
    assert_eq!(server.requests(), ["DELETE session"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn logs_in_again_when_its_own_session_is_lost() {
    let server = Server::start(State::default());
    let loader = server.loader(None);
    loader.fetch(&vm()).await.unwrap();
    server.requests();

    server.state.lock().unwrap().expired = true;
    assert_eq!(loader.fetch(&vm()).await.unwrap().len(), 2);
    let requests = server.requests();
    // `GET session` is how the library makes sure.
    assert_eq!(requests[..4], [LIST, "GET session", "POST session", LIST]);
}

#[tokio::test(flavor = "multi_thread")]
async fn does_not_repeat_a_rejected_login() {
    let server = Server::start(State {
        rejects_login: true,
        ..State::default()
    });
    let loader = server.loader(None);
    for _ in 0..3 {
        assert!(loader.fetch(&vm()).await.is_err());
    }
    assert_eq!(server.requests(), ["POST session"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn summaries_at_the_same_time_log_in_once() {
    let server = Server::start(State::default());
    let loader = server.loader(None);
    let (vm1, vm2) = (vm(), vm());
    let (a, b) = tokio::join!(loader.fetch(&vm1), loader.fetch(&vm2));
    assert_eq!(a.unwrap(), b.unwrap());
    assert_eq!(server.state.lock().unwrap().logins, 1);
}

/// The app does that, for the hub and for us.
#[tokio::test(flavor = "multi_thread")]
async fn does_not_renew_a_shared_session() {
    let server = Server::start(State {
        shares_session: true,
        ..State::default()
    });
    let main_login = Credentials::password("user", "pass");
    server.connection.login(&main_login).await.unwrap();
    let loader = server.loader(Some("8.0.3.0"));
    assert_eq!(loader.fetch(&vm()).await.unwrap().len(), 2);
    assert_eq!(server.state.lock().unwrap().logins, 1);

    server.state.lock().unwrap().expired = true;
    assert!(loader.fetch(&vm()).await.is_err());
    assert_eq!(server.state.lock().unwrap().logins, 1);
}

fn text(lines: &[Line]) -> Vec<String> {
    lines.iter().map(ToString::to_string).collect()
}

#[test]
fn wraps_between_categories_first() {
    let tags = groups(&[
        ("Backup", &["Daily", "Offsite"]),
        ("Service Tier", &["Platinum"]),
        ("VM Classes", &["Production"]),
    ]);
    assert_eq!(
        text(&wrap(&tags, 60)),
        [
            " Backup  Daily, Offsite    Service Tier  Platinum",
            " VM Classes  Production",
        ]
    );
    assert_eq!(text(&wrap(&tags, 100)).len(), 1);
}

#[test]
fn never_wider_than_the_pop_up() {
    let many: Vec<_> = (0..40).map(|i| format!("tag-{i}")).collect();
    let many: Vec<_> = many.iter().map(String::as_str).collect();
    let tags = groups(&[
        ("A category with quite a long name", &many),
        ("分类", &["ジェイソン ジェイソン ジェイソン", "x\ty\n"]),
        (
            "B",
            &["a tag with a name that is longer than any line here"],
        ),
    ]);
    for width in 0..130 {
        let lines = section(&TagsView::Ready(tags.clone()), width);
        for line in &lines {
            assert!(line.width() <= width.max(8), "{width}: {line}");
        }
        if width >= 60 {
            let all = text(&lines).join("");
            assert!(many.iter().all(|tag| all.contains(tag)), "{width}: {all}");
        }
    }
}

#[test]
fn sections_without_tags() {
    let last = |view| text(&section(&view, 80)).pop().unwrap();
    assert_eq!(last(TagsView::Loading), "loading…");
    assert_eq!(last(TagsView::Unavailable), "(not available)");
    assert_eq!(last(TagsView::Ready(vec![])), "(no tags)");
}
