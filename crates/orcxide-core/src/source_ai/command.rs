// Ported from Orca (https://github.com/stablyai/orca), commit 544803b9c:
//   src/shared/source-control/ai/generation/commit-message-prompt.ts
//   (tokenizeCustomCommandTemplate, planCustomCommand)
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Command lines of the settings, split into words without a shell.

/// What stands for the prompt in a custom command; without it the prompt is given on standard input.
pub const PROMPT_PLACEHOLDER: &str = "{prompt}";

/// The words of `line`: quotes join and a backslash keeps the next character; nothing is expanded.
///
/// # Errors
///
/// When a quote is not closed.
pub fn words(line: &str) -> Result<Vec<String>, &'static str> {
    let mut words = Vec::new();
    let mut current: Option<String> = None;
    let mut quote = None;
    let mut rest = line.chars().peekable();
    while let Some(c) = rest.next() {
        let escapes = c == '\\' && quote != Some('\'') && rest.peek().is_some();
        if escapes {
            current.get_or_insert_default().extend(rest.next());
        } else if quote == Some(c) {
            quote = None;
        } else if quote.is_some() {
            current.get_or_insert_default().push(c);
        } else if c == '"' || c == '\'' {
            quote = Some(c);
            current.get_or_insert_default();
        } else if c.is_whitespace() {
            words.extend(current.take());
        } else {
            current.get_or_insert_default().push(c);
        }
    }
    if quote.is_some() {
        return Err("Unclosed quote in command template.");
    }
    words.extend(current);
    Ok(words)
}

/// A custom command, ready to be run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planned {
    pub program: String,
    pub arguments: Vec<String>,
    /// The `NAME=value` words that were before the program.
    pub environment: Vec<(String, String)>,
    /// The prompt, when no placeholder took it.
    pub input: Option<String>,
}

fn assignment(word: &str) -> Option<(&str, &str)> {
    let (name, value) = word.split_once('=')?;
    let named = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    named.then_some((name, value))
}

/// How `line` runs with `prompt`.
///
/// # Errors
///
/// When the command is empty, has no program or a quote is not closed.
pub fn plan_custom(line: &str, prompt: &str) -> Result<Planned, &'static str> {
    let mut words = words(line)?.into_iter().peekable();
    if words.peek().is_none() {
        return Err("Custom command is empty.");
    }
    let mut environment = Vec::new();
    while let Some((name, value)) = words.peek().and_then(|word| assignment(word)) {
        environment.push((name.to_owned(), value.to_owned()));
        words.next();
    }
    let Some(program) = words.next() else {
        return Err("Custom command must start with a binary name.");
    };
    let arguments: Vec<String> = words.collect();
    let placed = program.contains(PROMPT_PLACEHOLDER)
        || arguments.iter().any(|a| a.contains(PROMPT_PLACEHOLDER));
    let put = |word: String| word.replace(PROMPT_PLACEHOLDER, prompt);
    Ok(Planned {
        program: put(program),
        arguments: arguments.into_iter().map(put).collect(),
        environment,
        input: (!placed).then(|| prompt.to_owned()),
    })
}

#[cfg(test)]
mod tests {
    use super::{plan_custom, words};

    #[test]
    fn quotes_join_words_and_nothing_is_expanded() {
        let found = words(r#"a"b c"d  '$HOME \n' e\ f "" "#).unwrap();
        assert_eq!(found, ["ab cd", r"$HOME \n", "e f", ""]);
        assert!(words("'open").is_err());
    }

    #[test]
    fn the_prompt_is_an_argument_or_the_input() {
        let placed = plan_custom("A=1 tool --ask={prompt}", "x y").unwrap();
        assert_eq!(placed.program, "tool");
        assert_eq!(placed.arguments, ["--ask=x y"]);
        assert_eq!(placed.environment, [("A".to_owned(), "1".to_owned())]);
        assert_eq!(placed.input, None);
        let piped = plan_custom("tool -p", "x").unwrap();
        assert_eq!(piped.input.as_deref(), Some("x"));
        assert_eq!(plan_custom("  ", "x"), Err("Custom command is empty."));
    }
}
