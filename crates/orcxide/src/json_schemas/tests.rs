use std::fs;

use super::*;

struct Directory(PathBuf);

impl Directory {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("orcxide-json-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("directory");
        Self(root)
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A `curl` that answers from the files of `root`, by the last part of the URL, and notes what it was asked.
fn stand_in(root: &Path) -> Arc<Schemas> {
    let curl = root.join("curl");
    let held = root.display();
    crate::stand_in::write(
        &curl,
        &format!(
            "#!/bin/sh\nurl=$(sed -n 's/^url = \"\\(.*\\)\"$/\\1/p')\n\
             echo \"$url\" >> '{held}/asked'\n\
             cat \"{held}/net/${{url##*/}}\" || exit 22\n\
             case \"$url\" in */moved.json) url=https://127.0.0.1/x;; esac\n\
             printf %s \"$url\" >&2\n"
        ),
    );
    fs::create_dir_all(root.join("net")).expect("directory");
    let schemas = Arc::new(Schemas::default());
    schemas.set_curl(&curl);
    schemas
}

fn said(found: &[Problem]) -> Vec<(u32, u32, &str)> {
    found
        .iter()
        .map(|p| (p.line, p.column, p.message.as_str()))
        .collect()
}

const PORT: &str = r#"{"type":"object","properties":{"port":{"type":"integer"}}}"#;

#[test]
fn json_is_checked_against_the_schema_beside_it() {
    let root = Directory::new("beside");
    let schemas = stand_in(&root.0);
    fs::write(root.0.join("s.json"), PORT).expect("write");
    let file = root.0.join("a.json");
    let found = problems(
        &schemas,
        &file,
        "{\n  \"$schema\": \"./s.json\",\n  \"port\": \"eighty\"\n}",
    );
    assert_eq!(
        said(&found),
        [(3, 11, "\"eighty\" is not of type \"integer\"")]
    );
    assert_eq!(
        problems(&schemas, &file, r#"{"$schema":"s.json","port":80}"#),
        []
    );
    assert_eq!(problems(&schemas, &file, "not json"), []);
    let missing = problems(&schemas, &file, r#"{"$schema":"missing.json"}"#);
    assert!(
        missing[0]
            .message
            .starts_with("Unable to load schema from ")
    );
}

#[test]
fn a_schema_of_the_network_is_downloaded_once_and_only_while_that_is_on() {
    let root = Directory::new("network");
    let schemas = stand_in(&root.0);
    fs::write(root.0.join("net/s.json"), PORT).expect("write");
    let file = root.0.join("a.json");
    let text = r#"{"$schema":"https://example.com/s.json","port":"x"}"#;
    assert_eq!(problems(&schemas, &file, text).len(), 1);
    assert_eq!(problems(&schemas, &file, text).len(), 1);
    let asked = fs::read_to_string(root.0.join("asked")).expect("asked");
    assert_eq!(asked, "https://example.com/s.json\n");
    schemas.set_enabled(false);
    let off = problems(&schemas, &file, text);
    assert!(off[0].message.ends_with(DISABLED), "{}", off[0].message);
    assert_eq!(
        fs::read_to_string(root.0.join("asked")).expect("asked"),
        asked
    );
}

#[test]
fn a_file_without_a_schema_gets_that_of_the_catalog_for_its_name() {
    let root = Directory::new("catalog");
    let schemas = stand_in(&root.0);
    fs::write(
        root.0.join("net/catalog.json"),
        r#"{"schemas":[
            {"url":"https://example.com/any.json","fileMatch":["*.json"]},
            {"url":"https://example.com/s.json","fileMatch":["package.json","!skip/package.json"]},
            {"url":"https://example.com/deep.json","fileMatch":["**/.github/*.json"]}
        ]}"#,
    )
    .expect("write");
    fs::write(root.0.join("net/s.json"), PORT).expect("write");
    let found = |path: &str| schemas.of_catalog(Path::new(path), None);
    let of = |name: &str| Some(format!("https://example.com/{name}.json"));
    assert_eq!(found("/w/Package.JSON"), of("s"));
    // A name of its own says more than a path with a star.
    assert_eq!(found("/w/.github/package.json"), of("s"));
    assert_eq!(found("/w/.github/other.json"), of("deep"));
    assert_eq!(found("/w/skip/package.json"), of("any"));
    assert_eq!(found("/w/notes.txt"), None);
    let text = r#"{"port":"x"}"#;
    assert_eq!(
        problems(&schemas, &root.0.join("package.json"), text).len(),
        1
    );
    schemas.set_enabled(false);
    assert_eq!(problems(&schemas, &root.0.join("package.json"), text), []);
}

#[test]
fn only_https_of_hosts_of_the_network_is_asked() {
    assert_eq!(
        safe_url("http://json.schemastore.org/a").as_deref(),
        Ok("https://json.schemastore.org/a")
    );
    for refused in [
        "http://example.com/a",
        "file:///etc/passwd",
        "https://user:pw@example.com/a",
        "https://localhost/a",
        "https://box.local/a",
        "https://127.0.0.1/a",
        "https://10.1.2.3:8443/a",
        "https://192.168.1.1/a",
        "https://[::1]/a",
        "https://2130706433/a",
    ] {
        assert!(safe_url(refused).is_err(), "{refused}");
    }
    let root = Directory::new("moved");
    let schemas = stand_in(&root.0);
    fs::write(root.0.join("net/moved.json"), PORT).expect("write");
    assert!(schemas.fetch("https://example.com/moved.json").is_err());
}

#[test]
fn a_schema_of_the_network_reads_no_file_of_this_machine() {
    let root = Directory::new("boundary");
    let schemas = stand_in(&root.0);
    fs::write(root.0.join("secret.json"), PORT).expect("write");
    let secret = crate::browser::address::address(&root.0.join("secret.json").to_string_lossy());
    fs::write(
        root.0.join("net/s.json"),
        format!(r#"{{"$ref":"{secret}"}}"#),
    )
    .expect("write");
    let found = problems(
        &schemas,
        &root.0.join("a.json"),
        r#"{"$schema":"https://example.com/s.json"}"#,
    );
    assert!(
        found[0].message.starts_with("Unable to load schema"),
        "{found:?}"
    );
}

#[test]
fn the_place_of_a_value_is_found_by_its_pointer() {
    let text = "{\"a/b\": [1, {\"c}\": \"]\"}, 2],\n \"d\": {\"e\": true}}";
    assert_eq!(place(text, "/a~1b/2"), (1, 26));
    assert_eq!(place(text, "/a~1b/1/c}"), (1, 20));
    assert_eq!(place(text, "/d/e"), (2, 13));
    assert_eq!(place(text, ""), (1, 1));
    assert_eq!(place(text, "/missing"), (1, 1));
}
