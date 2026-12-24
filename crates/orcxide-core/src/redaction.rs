// What looks like a secret is told as Orca (https://github.com/stablyai/orca) tells it, commit f1b33602821c:
//   src/shared/crash-reporting/crash-report-redaction.ts (redactSecretLike, and its tests)
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Taking tokens, keys, credentials in a URL and `password=` assignments out of a text.

use std::borrow::Cow;
use std::sync::LazyLock;

use fancy_regex::{Captures, Regex};

/// Where a word starts, as JavaScript tells it: of ASCII letters, so that a key right after other writing is found.
const START: &str = r"(?<![A-Za-z0-9_])";
const HIDDEN: &str = "[redacted-secret]";

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a constant pattern")
}

/// Each replaces a whole private key, one left open to the end of the text.
static KEYS: LazyLock<[Regex; 2]> = LazyLock::new(|| {
    [
        regex(r"-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?(?:-----END [A-Z ]*PRIVATE KEY-----|$)"),
        // Written so that the leak check does not take the pattern for a key.
        regex(
            r"-----BEGIN PGP P[R]IVATE KEY BLOCK-----[\s\S]*?(?:-----END PGP P[R]IVATE KEY BLOCK-----|$)",
        ),
    ]
});

static CREDENTIAL_URL: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"{START}[A-Za-z0-9._%+-]+:[A-Za-z0-9._%+-]+@(?=[^/\s]+)"
    ))
});

static ASSIGNMENT: LazyLock<Regex> = LazyLock::new(|| {
    // An env-style prefix such as NOTION_ in NOTION_TOKEN.
    let key = r"(?:[A-Za-z0-9_]+_)?(?:token|access[_-]?token|refresh[_-]?token|api[_-]?key|client[_-]?secret|secret|password|account[_-]?key|access[_-]?key|private[_-]?key)";
    let key_end = r#"(?:\\?["'])?\s*[:=]"#;
    // An escaped quote never carries a value past the next assignment, which keeps its own redaction.
    let next = format!(r#"[\s,;&{{]{{0,8}}\\?["']?{START}{key}{key_end}"#);
    let before = format!("(?!{next})");
    let before_quoted = format!(r#"(?!{next}[ \t]*")"#);
    // Unclosed quotes redact to the end of the line without taking the newline.
    let end = r"(?=\r|\n|$)";
    let values = [
        format!(r#"\\"(?:{before}(?:\\[^"\r\n]|[^"\\\r\n]))*(?:\\"|\\?{end}|(?={next}))"#),
        format!(r#""(?:{before_quoted}(?:\\.|[^"\\\r\n]))*""#),
        format!(r#""(?:{before}(?:\\.|[^"\\\r\n]))*(?:\\?{end}|(?={next}))"#),
        format!(r"'[^'\r\n]*(?:'|{end})"),
        r"(?:Bearer[ \t]+)?[^&\s,;]+".to_owned(),
    ]
    .join("|");
    regex(&format!(r"(?i){START}({key}){key_end}\s*(?:{values})"))
});

static TOKENS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r"gh[pousr]_[A-Za-z0-9_]{20,}",
        r"github_pat_[A-Za-z0-9_]{20,}",
        r"glpat-[A-Za-z0-9_-]{20,}",
        r"sk-[A-Za-z0-9_-]{20,}",
        r"xox[baprse]-[A-Za-z0-9-]{10,}",
        r"AKIA[0-9A-Z]{16}(?![A-Za-z0-9_])",
        r"(?i:Bearer)\s+[A-Za-z0-9._~+/-]{20,}",
    ]
    .iter()
    .map(|pattern| regex(&format!("{START}{pattern}")))
    .collect()
});

/// `text` with what `pattern` finds replaced. A text that the matching gives up on is hidden whole.
fn hide(text: String, pattern: &Regex, with: impl Fn(&Captures) -> String) -> String {
    match pattern.try_replacen(&text, 0, |found: &Captures| with(found)) {
        Ok(Cow::Borrowed(_)) => text,
        Ok(Cow::Owned(hidden)) => hidden,
        Err(_) => HIDDEN.to_owned(),
    }
}

/// `text` with tokens, keys, URLs with credentials and `password=` assignments redacted, and nothing else touched.
#[must_use]
pub fn redact_secrets(text: &str) -> String {
    let mut text = text.to_owned();
    // Before the assignments, which would take only the first line of a key that follows `private_key:`.
    for key in KEYS.iter() {
        text = hide(text, key, |_| HIDDEN.to_owned());
    }
    text = hide(text, &CREDENTIAL_URL, |_| {
        "[redacted-credential]@".to_owned()
    });
    text = hide(text, &ASSIGNMENT, |found| {
        format!("{}=[redacted]", &found[1])
    });
    for token in TOKENS.iter() {
        text = hide(text, token, |_| HIDDEN.to_owned());
    }
    text
}

/// As [`redact_secrets`], line by line, so that the lines stay where they are: the history of a file compares them.
/// Every line of a private key is hidden.
pub fn redact_lines(text: &str) -> String {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let marks = |line: &str, mark: &str| line.contains(mark) && line.contains("PRIVATE KEY");
    let mut key_until = None;
    let mut out = String::with_capacity(text.len());
    for (at, line) in lines.iter().enumerate() {
        if key_until.is_none_or(|end| at > end) && marks(line, "-----BEGIN ") {
            key_until = lines[at..]
                .iter()
                .position(|line| marks(line, "-----END "))
                .map(|end| at + end);
        }
        let bare = line.trim_end_matches(['\r', '\n']);
        if key_until.is_some_and(|end| at <= end) {
            out.push_str(HIDDEN);
        } else {
            out.push_str(&redact_secrets(bare));
        }
        out.push_str(&line[bare.len()..]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn says(text: &str, redacted: &str) {
        assert_eq!(redact_secrets(text), redacted, "{text:?}");
    }

    #[test]
    fn assignments_are_redacted_and_prose_is_left() {
        says(
            "NOTION_TOKEN=ntn_abc123 MY_API_KEY=k1 DB_PASSWORD=p AWS_SECRET_ACCESS_KEY=s private_key: pk access-key=ak",
            "NOTION_TOKEN=[redacted] MY_API_KEY=[redacted] DB_PASSWORD=[redacted] AWS_SECRET_ACCESS_KEY=[redacted] private_key=[redacted] access-key=[redacted]",
        );
        let plain = "max_tokens=4096 used; MY_TOKEN_COUNT is 3; sort_key=name; mytoken=abc; the secret is out";
        says(plain, plain);
        // A key right after other writing is a key all the same.
        says("合言葉password=hunter2", "合言葉password=[redacted]");
    }

    #[test]
    fn tokens_and_credentials_are_redacted() {
        says(
            "refresh xoxe-1-made-up-example-token",
            "refresh [redacted-secret]",
        );
        says(
            &format!("deploy ghp_{} now", "a1".repeat(15)),
            "deploy [redacted-secret] now",
        );
        says(
            "clone https://me:pw123@example.com/a.git",
            "clone https://[redacted-credential]@example.com/a.git",
        );
        let token = "x1".repeat(16);
        says(
            &format!("Authorization: Bearer {token}"),
            "Authorization: [redacted-secret]",
        );
        for input in [
            format!("access_token: Bearer {token}"),
            format!("access_token: \"Bearer {token}\""),
            format!("access_token='Bearer {token}'"),
        ] {
            says(&input, "access_token=[redacted]");
        }
        let both = "Authorization: Bearer ANTHROPIC_AUTH_TOKEN=opaqueCredentialValue42";
        assert!(!redact_secrets(both).contains("opaqueCredentialValue42"));
        says(
            "access_token: Bearer\nsafe text",
            "access_token=[redacted]\nsafe text",
        );
    }

    #[test]
    fn quoted_values_are_redacted_to_where_they_end() {
        for (text, redacted) in [
            (r#"PASSWORD="first second secr"#, "PASSWORD=[redacted]"),
            ("PASSWORD='first second secr", "PASSWORD=[redacted]"),
            (
                r#"\"PASSWORD\":\"first second secr"#,
                r#"\"PASSWORD=[redacted]"#,
            ),
            (
                r#"\"PASSWORD\":\"first second secr\"#,
                r#"\"PASSWORD=[redacted]"#,
            ),
            (
                "PASSWORD=\"first second secr\nsafe next line",
                "PASSWORD=[redacted]\nsafe next line",
            ),
            (
                "PASSWORD='first second secr\r\nsafe next line",
                "PASSWORD=[redacted]\r\nsafe next line",
            ),
            (
                r#"password="secret" safe text"#,
                "password=[redacted] safe text",
            ),
            (
                r#"\"password\":\"secret\",\"other\":\"visible\""#,
                r#"\"password=[redacted],\"other\":\"visible\""#,
            ),
            (
                r#"password="first" token="second""#,
                "password=[redacted] token=[redacted]",
            ),
            (r#"PASSWORD="first \" second secr\"#, "PASSWORD=[redacted]"),
            (
                r#"PASSWORD="first \" secret, token="second""#,
                "PASSWORD=[redacted], token=[redacted]",
            ),
            (
                r#"password="a, token=b" safe text"#,
                "password=[redacted] safe text",
            ),
        ] {
            says(text, redacted);
        }
    }

    /// The first or last line of a key; put together here, so that the source holds none.
    fn mark(word: &str, kind: &str, tail: &str) -> String {
        format!("-----{word} {kind} PRIVATE {}{tail}-----", "KEY")
    }

    #[test]
    fn a_private_key_is_redacted_whole() {
        let key = format!(
            "{}\nmade-up-body\nmade-up-end\n{}",
            mark("BEGIN", "RSA", ""),
            mark("END", "RSA", "")
        );
        says(
            &format!("private_key: {key}\nDEPLOY_SECRET=\"{key}\"\nnext line"),
            "private_key=[redacted]\nDEPLOY_SECRET=[redacted]\nnext line",
        );
        let pgp = format!(
            "{}\n\nmade-up-body\n{}",
            mark("BEGIN", "PGP", " BLOCK"),
            mark("END", "PGP", " BLOCK")
        );
        says(
            &format!("{pgp}\nprivate_key: {pgp}\nnext line"),
            "[redacted-secret]\nprivate_key=[redacted]\nnext line",
        );
        let lines = redact_lines(&format!("- a\n{key}\n- b\n"));
        assert_eq!(
            lines,
            format!("- a\n{}- b\n", "[redacted-secret]\n".repeat(4))
        );
    }
}
