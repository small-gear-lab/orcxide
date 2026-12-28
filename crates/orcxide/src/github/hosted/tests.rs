//! Stand-in servers for Bitbucket, Gitea and Azure DevOps, and a script in the place of `glab`.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use super::{Found, NewReview, Place, Provider, Vars, by_branch, create, place, read, refused};
use crate::github::Gh;
use crate::github::branch::State;
use crate::github::forges::Failure;

/// Answers each request with the body of the first route that starts its request line, and keeps what was asked,
/// its `Authorization` and its body.
fn serve(
    routes: &'static [(&'static str, u16, &'static str)],
) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("listen");
    let url = format!("http://{}", listener.local_addr().expect("address"));
    let asked = Arc::new(Mutex::new(Vec::new()));
    let kept = Arc::clone(&asked);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.expect("accept");
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let (mut request, mut authorization, mut length) = (String::new(), String::new(), 0);
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).expect("a line") == 0 || line == "\r\n" {
                    break;
                }
                let line = line.trim_end();
                if request.is_empty() {
                    line.clone_into(&mut request);
                } else if let Some(said) = line.strip_prefix("Authorization: ") {
                    said.clone_into(&mut authorization);
                } else if let Some(said) = line.strip_prefix("Content-Length: ") {
                    length = said.parse().expect("a length");
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).expect("the body");
            let body = String::from_utf8_lossy(&body);
            kept.lock()
                .expect("kept")
                .push(format!("{request}|{authorization}|{body}"));
            let found = routes.iter().find(|(start, ..)| request.starts_with(start));
            let (status, answer) = found.map_or((404, "{}"), |(_, status, body)| (*status, *body));
            let _ = write!(
                stream,
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                answer.len()
            );
        }
    });
    (url, asked)
}

/// A repository with `origin` at `address`, on the branch `topic`.
fn repository(name: &str, address: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("orcxide-hosted-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("directory");
    for arguments in [
        &["init", "-q", "-b", "topic"][..],
        &["remote", "add", "origin", address],
    ] {
        let done = std::process::Command::new("git")
            .args(arguments)
            .current_dir(&root)
            .status()
            .expect("git");
        assert!(done.success());
    }
    root
}

fn at(root: &Path, pairs: &[(&str, &str)]) -> Place {
    let glab = Gh::new(
        &["sh".to_owned(), root.join("glab").display().to_string()],
        root.to_path_buf(),
    );
    let pairs = pairs.iter().map(|&(k, v)| (k.to_owned(), v.to_owned()));
    place(&glab, &Vars::only(pairs)).expect("a forge")
}

const NEW: NewReview = NewReview {
    base: "main",
    head: "topic",
    title: "Greet \"the\" world",
    body: "Line one\nline two",
    draft: true,
};

/// What the panel would show, in short.
fn shown(place: &Place) -> (u64, String, bool, Vec<(String, State)>) {
    let pull = read(place, None).expect("read").expect("a review");
    assert_eq!(pull.problems, Vec::<String>::new());
    let checks = pull.checks.into_iter().map(|c| (c.name, c.state));
    (pull.target.number, pull.state, pull.draft, checks.collect())
}

#[test]
fn gitea_reviews_and_checks_are_read_and_one_is_made() {
    let (url, asked) = serve(&[
        (
            "GET /api/v1/repos/o/n/pulls?state=all",
            200,
            r#"[{"number":8,"title":"Theirs","html_url":"https://g/8","state":"open",
                 "head":{"ref":"topic","sha":"aa","repo":{"full_name":"x/n"}},"base":{"repo":{"full_name":"o/n"}}},
                {"number":7,"title":"WIP: Ours","html_url":"https://g/7","state":"open",
                 "head":{"ref":"topic","sha":"abc","repo":{"full_name":"o/n"}},"base":{"repo":{"full_name":"o/n"}}}]"#,
        ),
        (
            "GET /api/v1/repos/o/n/commits/abc/status",
            200,
            r#"{"statuses":[{"context":"ci","status":"success"},{"context":"lint","status":"failure"}]}"#,
        ),
        (
            "POST /api/v1/repos/o/n/pulls",
            201,
            r#"{"number":9,"title":"t","html_url":"https://g/9","head":{"ref":"topic"}}"#,
        ),
    ]);
    let root = repository("gitea", "http://127.0.0.1/o/n.git");
    let place = at(
        &root,
        &[("ORCXIDE_GITEA_URL", &url), ("ORCXIDE_GITEA_TOKEN", "t")],
    );
    assert_eq!(place.provider, Provider::Gitea);
    let checks = vec![
        ("lint".to_owned(), State::Failed),
        ("ci".to_owned(), State::Passed),
    ];
    assert_eq!(shown(&place), (7, "OPEN".to_owned(), true, checks));
    assert_eq!(create(&place, NEW).as_deref(), Ok("https://g/9"));
    let posted = asked.lock().expect("asked").last().cloned().expect("asked");
    assert_eq!(
        posted,
        "POST /api/v1/repos/o/n/pulls HTTP/1.1|token t|\
         {\"base\":\"main\",\"head\":\"topic\",\"title\":\"WIP: Greet \\\"the\\\" world\",\
         \"body\":\"Line one\\nline two\"}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn bitbucket_reviews_and_checks_are_read_and_one_is_made() {
    let (url, asked) = serve(&[
        (
            "GET /repositories/o/n/pullrequests?",
            200,
            r#"{"values":[{"id":3,"title":"Old","state":"MERGED","links":{"html":{"href":"https://b/3"}},
                 "source":{"branch":{"name":"topic"},"commit":{"hash":"def"}}}]}"#,
        ),
        (
            "GET /repositories/o/n/commit/def/statuses",
            200,
            r#"{"values":[{"key":"build","state":"INPROGRESS","url":"file:///x"}]}"#,
        ),
        (
            "POST /repositories/o/n/pullrequests",
            401,
            r#"{"error":{"message":"no"}}"#,
        ),
    ]);
    let root = repository("bitbucket", "git@bitbucket.org:o/n.git");
    let place = at(
        &root,
        &[
            ("ORCXIDE_BITBUCKET_API_URL", &url),
            ("ORCXIDE_BITBUCKET_ACCESS_TOKEN", "t"),
        ],
    );
    let checks = vec![("build".to_owned(), State::Running)];
    assert_eq!(shown(&place), (3, "MERGED".to_owned(), false, checks));
    let problem = create(&place, NEW).expect_err("refused");
    assert!(problem.contains("is not authenticated"), "{problem}");
    let posted = asked.lock().expect("asked").last().cloned().expect("asked");
    assert!(posted.contains("|Bearer t|{"), "{posted}");
    assert!(
        posted.contains(r#""destination":{"branch":{"name":"main"}}"#),
        "{posted}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn azure_devops_reviews_and_checks_are_read_and_one_is_made() {
    let (url, asked) = serve(&[
        (
            "GET /org/proj/_apis/git/repositories/repo/pullRequests?searchCriteria",
            200,
            r#"{"value":[{"pullRequestId":4,"title":"Ours","status":"active","isDraft":false,
                 "sourceRefName":"refs/heads/topic","lastMergeSourceCommit":{"commitId":"abc"}}]}"#,
        ),
        (
            "GET /org/proj/_apis/git/repositories/repo/pullRequests/4/statuses",
            200,
            r#"{"value":[{"id":1,"state":"failed","context":{"genre":"ci","name":"build"}},
                 {"id":2,"state":"succeeded","context":{"genre":"ci","name":"build"}}]}"#,
        ),
        (
            "POST /org/proj/_apis/git/repositories/repo/pullRequests?api-version=7.1",
            409,
            r#"{"message":"An active pull request already exists"}"#,
        ),
    ]);
    let root = repository("azure", "http://127.0.0.1/org/proj/_git/repo");
    let place = at(
        &root,
        &[
            ("ORCXIDE_AZURE_DEVOPS_URL", &url),
            ("ORCXIDE_AZURE_DEVOPS_TOKEN", "pat"),
        ],
    );
    let checks = vec![("ci/build".to_owned(), State::Passed)];
    assert_eq!(shown(&place), (4, "OPEN".to_owned(), false, checks));
    let pull = read(&place, None).expect("read").expect("a review");
    assert!(
        pull.url.ends_with("/org/proj/_git/repo/pullrequest/4"),
        "{}",
        pull.url
    );
    let problem = create(&place, NEW).expect_err("refused");
    assert_eq!(problem, "A PR already exists for this branch.");
    let posted = asked.lock().expect("asked").last().cloned().expect("asked");
    assert!(posted.contains("|Basic OnBhdA==|"), "{posted}");
    assert!(posted.contains(r#""isDraft":true"#), "{posted}");
    let _ = std::fs::remove_dir_all(&root);
}

/// Answers as `glab` would, and notes what it was asked.
const GLAB: &str = r#"
printf '%s\n' "$*" >> "$(dirname "$0")/asked"
case "$*" in
  *"merge_requests?source_branch=topic&"*)
    echo '[{"iid":5,"title":"Ours","state":"opened","web_url":"https://gitlab.test/g/s/n/-/merge_requests/5","source_branch":"topic","source_project_id":1,"target_project_id":1,"sha":"abc"}]' ;;
  *merge_requests/5/discussions*) echo '[{"id":"d1","notes":[{"system":false,"body":"Fine","author":{"username":"ann"}}]}]' ;;
  *merge_requests/5) echo '{"head_pipeline":{"id":11,"status":"failed","web_url":"https://gitlab.test/p/11"}}' ;;
  *pipelines/11/jobs*)
    echo '[{"id":21,"name":"unit","stage":"test","status":"failed"},{"id":22,"name":"flaky","stage":"test","status":"failed","allow_failure":true}]' ;;
  *jobs/21/trace) printf 'error: \033[31mit broke\033[0m\n' ;;
  *jobs/21) echo '{"status":"failed","failure_reason":"script_failure"}' ;;
  "mr create"*) echo 'https://gitlab.test/g/s/n/-/merge_requests/6' ;;
  *) echo "unexpected: $*" >&2; exit 1 ;;
esac
"#;

#[test]
fn gitlab_is_asked_with_glab() {
    let root = repository("gitlab", "git@gitlab.test:g/s/n.git");
    std::fs::write(root.join("glab"), GLAB).expect("script");
    let place = at(&root, &[]);
    assert_eq!(place.provider, Provider::GitLab);
    assert_eq!(place.target(5).repository(), "gitlab.test/g/s/n");
    let (number, state, _, checks) = shown(&place);
    assert_eq!((number, state.as_str()), (5, "OPEN"));
    let checks: Vec<_> = checks.iter().map(|(n, s)| (n.as_str(), *s)).collect();
    assert_eq!(
        checks,
        [
            ("Pipeline #11", State::Failed),
            ("test: unit", State::Failed),
            ("test: flaky", State::Neutral),
        ]
    );
    let job = super::details(&place, 21).expect("details");
    assert_eq!(job.title, "script_failure");
    assert_eq!(job.log.as_deref(), Some("error: it broke"));
    let made = create(&place, NEW).expect("made");
    assert!(made.ends_with("/merge_requests/6"));
    let asked = std::fs::read_to_string(root.join("asked")).expect("asked");
    assert!(
        asked.contains("api --hostname gitlab.test projects/g%2Fs%2Fn/merge_requests?"),
        "{asked}"
    );
    assert!(
        asked.contains(
            "mr create --repo=https://gitlab.test/g/s/n --target-branch=main --source-branch=topic"
        ),
        "{asked}"
    );
    let same = NewReview {
        base: "topic",
        ..NEW
    };
    assert!(create(&place, same).is_err());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn an_open_review_of_the_repository_counts_and_refusals_are_said_as_orca_says_them() {
    let one = |number, state, fork| Found {
        number,
        state,
        fork,
        branch: "b".to_owned(),
        ..Found::default()
    };
    let found = vec![
        one(3, "CLOSED", false),
        one(2, "OPEN", true),
        one(1, "OPEN", false),
    ];
    assert_eq!(by_branch(found.clone())["b"].number, 1);
    let picked = super::pick(found, "b", Some("main")).map(|f| f.number);
    assert_eq!(picked, Some(1));
    let over = vec![one(3, "MERGED", false)];
    assert_eq!(super::pick(over, "b", Some("b")), None);
    let slow = Failure {
        status: None,
        unconfirmed: true,
        message: String::new(),
    };
    assert!(refused(Provider::GitLab, &slow).starts_with("MR creation may have completed"));
    let unsigned = Failure::from("glab: not logged in".to_owned());
    assert!(refused(Provider::GitLab, &unsigned).contains("glab auth login"));
}
