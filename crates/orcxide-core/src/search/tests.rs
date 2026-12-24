use super::*;

fn query(text: &str) -> Query {
    Query {
        text: text.to_owned(),
        ..Query::default()
    }
}

/// Each hit as `path:line:match`.
fn found(root: &Path, query: &Query) -> Vec<String> {
    let hits = search(root, query).expect("searched");
    let mut found: Vec<String> = hits
        .iter()
        .map(|hit| format!("{}:{}:{}", hit.path, hit.line, &hit.text[hit.found.clone()]))
        .collect();
    found.sort();
    found
}

#[test]
fn case_words_expressions_and_patterns_narrow_a_search_with_and_without_git() {
    let root = std::env::temp_dir().join(format!("orcxide-search-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("src/deep")).expect("directory");
    fs::write(root.join("a:b.md"), "Two twofold -e\n").expect("write");
    fs::write(root.join("src/c.rs"), "  two 2two\n").expect("write");
    fs::write(root.join("src/deep/d.txt"), "n=42\n").expect("write");
    let check = |query: Query, expected: &[&str]| {
        assert_eq!(found(&root, &query), expected, "{query:?}");
    };
    for git in [false, true] {
        if git {
            git::run(&root, &["init", "-q"]).expect("git");
        }
        check(query("two"), &["a:b.md:1:Two", "src/c.rs:1:two"]);
        check(query("-e"), &["a:b.md:1:-e"]);
        check(query("absent"), &[]);
        check(query(""), &[]);
        let case_sensitive = true;
        check(
            Query {
                case_sensitive,
                ..query("two")
            },
            &["a:b.md:1:two", "src/c.rs:1:two"],
        );
        let whole_word = true;
        check(
            Query {
                whole_word,
                ..query("twofol")
            },
            &[],
        );
        let regex = true;
        check(
            Query {
                regex,
                ..query(r"n=\d+")
            },
            &["src/deep/d.txt:1:n=42"],
        );
        check(query(r"n=\d+"), &[]);
        let only = |include: &str, exclude: &str| Query {
            include: include.to_owned(),
            exclude: exclude.to_owned(),
            ..query("two")
        };
        check(only("*.md", ""), &["a:b.md:1:Two"]);
        check(only("src", ""), &["src/c.rs:1:two"]);
        check(only("./src/", "*.{rs,txt}"), &[]);
        check(only("", "src"), &["a:b.md:1:Two"]);
        check(only("*, !*.md", ""), &["src/c.rs:1:two"]);
    }
    assert!(
        search(
            &root,
            &Query {
                regex: true,
                ..query("(")
            }
        )
        .is_err()
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_match_far_into_a_line_is_still_shown() {
    let line = format!("    {}needle and more", "x".repeat(500));
    let marker = marker(&query("needle")).expect("marker");
    let hit = hit("a", 1, &line, Some(&marker));
    assert_eq!(hit.column, 505);
    assert_eq!(&hit.text[hit.found], "needle");
}

#[test]
fn a_comma_in_braces_stays_in_its_pattern() {
    assert_eq!(
        split(" *.{ts,js} , a\\,b,,[,]x "),
        ["*.{ts,js}", "a\\,b", "[,]x"]
    );
}
