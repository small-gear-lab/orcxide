// Transcription by a service follows Orca (https://github.com/stablyai/orca), commit 219953a35ee6:
//   src/main/speech/openai-transcription-client.ts
//   src/main/speech/openai-api-key-verification.ts
//   src/main/speech/cloud-transcription-target.ts
//   src/shared/speech/openai-compatible-endpoint.ts
//   src/shared/speech/dictation/dictation-finish-deadlines.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Speech to text by `OpenAI`, or by a server that speaks as it does, with a key of the user.

use std::fs;
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::http::{self, Request};
use crate::i18n::{tr, trf};

/// The id of `OpenAI`'s model in the settings.
pub const OPENAI: &str = "openai-gpt-transcribe";
/// The id of the model of a server of the user's choice.
pub const COMPATIBLE: &str = "openai-compatible";

pub const OPENAI_URL: &str = "https://api.openai.com/v1/audio/transcriptions";

const PATH: &str = "/audio/transcriptions";
/// `OpenAI` rejects the whole request when a keyword holds one of these, or past about this many.
const NOT_IN_A_KEYWORD: [char; 4] = ['<', '>', '\r', '\n'];
const MOST_KEYWORDS: usize = 900;

/// Where the audio goes.
pub struct Target {
    pub url: String,
    pub model: String,
    /// Empty when the server takes no key.
    pub key: String,
    /// Names the service in errors.
    pub label: String,
    /// Only `OpenAI` itself takes `keywords[]`.
    pub keywords: bool,
}

impl Target {
    pub fn openai(key: String) -> Self {
        Self {
            url: OPENAI_URL.to_owned(),
            model: "gpt-transcribe".to_owned(),
            key,
            label: "OpenAI".to_owned(),
            keywords: true,
        }
    }

    pub fn compatible(base: &str, model: &str, key: String) -> Result<Self, &'static str> {
        let url = compatible_url(base)?;
        let after_scheme = url.split_once("://").map_or("", |(_, rest)| rest);
        let label = after_scheme
            .split('/')
            .next()
            .unwrap_or_default()
            .to_owned();
        Ok(Self {
            url,
            model: model.to_owned(),
            key,
            label,
            keywords: false,
        })
    }
}

/// The address to send to, from a base such as `https://api.groq.com/openai/v1` or from the whole of it.
pub fn compatible_url(base: &str) -> Result<String, &'static str> {
    const FULL: &str = "Enter a full base URL, such as https://api.groq.com/openai/v1";
    let base = base.trim();
    let (scheme, rest) = base.split_once("://").ok_or(FULL)?;
    if !matches!(scheme, "http" | "https") {
        return Err("The base URL must start with https:// or http://");
    }
    let rest = rest.split_once('#').map_or(rest, |(before, _)| before);
    let (rest, query) = rest
        .split_once('?')
        .map_or((rest, None), |(rest, query)| (rest, Some(query)));
    let (host, path) = rest.find('/').map_or((rest, ""), |at| rest.split_at(at));
    if host.is_empty() || host.contains(char::is_whitespace) {
        return Err(FULL);
    }
    // Its error would echo the password.
    if host.contains('@') {
        return Err("Put the key in the API Key field, not in the base URL");
    }
    let path = path.trim_end_matches('/');
    let path = if path.ends_with(PATH) {
        path.to_owned()
    } else {
        format!("{path}{PATH}")
    };
    let query = query.map_or_else(String::new, |query| format!("?{query}"));
    Ok(format!("{scheme}://{host}{path}{query}"))
}

/// What a service said went wrong, without any key in it.
fn sanitized(message: &str, key: &str) -> String {
    if message
        .to_ascii_lowercase()
        .contains("incorrect api key provided:")
    {
        return tr("Incorrect OpenAI API key provided.").to_owned();
    }
    let mut text = if key.len() >= 8 {
        message.replace(key, "[redacted]")
    } else {
        message.to_owned()
    };
    if let Ok(secret) =
        regex::Regex::new(r"\bsk-[A-Za-z0-9_-]+|(?i:\bBearer)\s+[A-Za-z0-9._~+/=-]+")
    {
        text = secret.replace_all(&text, "[redacted]").into_owned();
    }
    text.trim().to_owned()
}

/// 16 kHz mono samples as a WAV file.
fn wav(samples: &[f32]) -> Vec<u8> {
    let bytes = u32::try_from(samples.len() * 2).unwrap_or(u32::MAX - 36);
    let mut wav = Vec::with_capacity(44 + samples.len() * 2);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + bytes).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    for part in [16_u32, 0x0001_0001, 16_000, 32_000, 0x0010_0002] {
        wav.extend_from_slice(&part.to_le_bytes());
    }
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&bytes.to_le_bytes());
    for sample in samples {
        #[allow(clippy::cast_possible_truncation)]
        let value = (sample.clamp(-1.0, 1.0) * 32_767.0).round() as i16;
        wav.extend_from_slice(&value.to_le_bytes());
    }
    wav
}

/// The body of a form, and the content type that names its boundary.
fn form(fields: &[(&str, &str)], file: Option<&[u8]>) -> (Vec<u8>, String) {
    const BOUNDARY: &str = "orcxide-dictation-7MA4YWxkTrZu0gW";
    let mut body = Vec::new();
    for (name, value) in fields {
        let _ = write!(
            body,
            "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
        );
    }
    if let Some(file) = file {
        let _ = write!(
            body,
            "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"dictation.wav\"\r\n\
             Content-Type: audio/wav\r\n\r\n"
        );
        body.extend_from_slice(file);
        body.extend_from_slice(b"\r\n");
    }
    let _ = write!(body, "--{BOUNDARY}--\r\n");
    (body, format!("multipart/form-data; boundary={BOUNDARY}"))
}

/// A file of this user alone, gone when it is let go: what is sent stays out of the command line.
struct Sent(PathBuf);

impl Sent {
    fn new(body: &[u8]) -> Result<Self, String> {
        static NUMBER: AtomicU64 = AtomicU64::new(0);
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("orcxide-speech-{}-{number}", std::process::id());
        let directory =
            std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
        let path = directory.join(name);
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .map_err(|error| error.to_string())?;
        let sent = Self(path);
        file.write_all(body).map_err(|error| error.to_string())?;
        Ok(sent)
    }
}

impl Drop for Sent {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// The status and the body of the answer to a form that is posted to `target`.
fn post(
    curl: &[&str],
    target: &Target,
    fields: &[(&str, &str)],
    file: Option<&[u8]>,
    seconds: u32,
) -> Result<(u16, serde_json::Value), String> {
    let (body, content) = form(fields, file);
    let body = Sent::new(&body)?;
    let mut headers = vec![("Content-Type".to_owned(), content)];
    // A local server that takes no key gets none.
    if !target.key.is_empty() {
        headers.push(("Authorization".to_owned(), format!("Bearer {}", target.key)));
    }
    let request = Request {
        method: "POST",
        url: target.url.clone(),
        headers,
        seconds: Some(seconds),
        ..Request::default()
    };
    let mut answer = http::send_file(curl, &request, &body.0).map_err(|error| error.to_string())?;
    let text = answer.text(1 << 20).map_err(|error| error.to_string())?;
    let said = serde_json::from_str(&text).unwrap_or_default();
    Ok((answer.status, said))
}

fn error_of(said: &serde_json::Value, key: &str) -> Option<String> {
    let message = said.get("error")?.get("message")?.as_str()?;
    Some(sanitized(message, key))
}

/// What the service hears in the samples. `language` is a code, or `auto`.
pub fn transcribe(
    curl: &[&str],
    target: &Target,
    samples: &[f32],
    language: &str,
    vocabulary: &[String],
) -> Result<String, String> {
    let wav = wav(samples);
    // Room to answer, and the time to upload the file at 1 Mbit/s.
    let seconds = u32::try_from(30 + wav.len().div_ceil(125_000)).unwrap_or(u32::MAX);
    let mut fields = vec![("model", target.model.as_str())];
    if language != "auto" {
        // The new models take a list of the languages that are expected.
        let field = if target.model.starts_with("gpt-transcribe") {
            "languages[]"
        } else {
            "language"
        };
        fields.push((field, language));
    }
    let without = fields.len();
    if target.keywords {
        let words = vocabulary
            .iter()
            .map(|word| word.trim())
            .filter(|word| !word.is_empty() && !word.contains(NOT_IN_A_KEYWORD));
        fields.extend(words.take(MOST_KEYWORDS).map(|word| ("keywords[]", word)));
    }
    let (mut status, mut said) = post(curl, target, &fields, Some(&wav), seconds)?;
    // Once more without them, should the service reject a limit or a sign that it does not say.
    if status == 400 && fields.len() > without {
        fields.truncate(without);
        (status, said) = post(curl, target, &fields, Some(&wav), seconds)?;
    }
    let error = error_of(&said, &target.key);
    if !(200..300).contains(&status) {
        let error = error.unwrap_or_else(|| status.to_string());
        return Err(trf("{} transcription failed: {}", &[&target.label, &error]));
    }
    let text = said.get("text").and_then(serde_json::Value::as_str);
    text.map(|text| text.trim().to_owned()).ok_or_else(|| {
        error.unwrap_or_else(|| {
            let said = "{} transcription response did not include text";
            trf(said, &[&target.label])
        })
    })
}

/// Refuse a key that the service rejects, or an address with nothing behind it. Being offline refuses nothing.
pub fn check(curl: &[&str], target: &Target) -> Result<(), String> {
    // An empty form is refused before any transcription, but only after the key is checked.
    let Ok((status, said)) = post(curl, target, &[], None, 10) else {
        return Ok(());
    };
    match status {
        404 | 405 => Err(trf(
            "{} has no transcription endpoint at {}. Check the base URL.",
            &[&target.label, &target.url],
        )),
        401 => Err(error_of(&said, &target.key).unwrap_or_else(|| {
            if target.key.is_empty() {
                trf("{} needs an API key.", &[&target.label])
            } else {
                trf("{} rejected this API key.", &[&target.label])
            }
        })),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::{Target, check, compatible_url, sanitized, transcribe};

    #[test]
    fn a_base_url_is_made_the_whole_address() {
        for (base, whole) in [
            (
                "https://api.groq.com/openai/v1/",
                "https://api.groq.com/openai/v1/audio/transcriptions",
            ),
            (
                "http://localhost:8000/v1/audio/transcriptions",
                "http://localhost:8000/v1/audio/transcriptions",
            ),
        ] {
            assert_eq!(compatible_url(base).as_deref(), Ok(whole));
        }
        for wrong in [
            "localhost:8000",
            "ftp://host/v1",
            "https://me:secret@host/v1",
        ] {
            assert!(compatible_url(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn no_key_is_said_back() {
        let said = sanitized(
            "bad sk-abc123 and Bearer xyz.9 and hunter2hunter2",
            "hunter2hunter2",
        );
        assert_eq!(said, "bad [redacted] and [redacted] and [redacted]");
    }

    /// A stand-in for `curl`: it answers what it is told to, whatever it is asked.
    fn answering(answer: &str) -> Vec<String> {
        let script = format!("cat >/dev/null; printf 'HTTP/1.1 {answer}'");
        vec!["sh".to_owned(), "-c".to_owned(), script]
    }

    #[test]
    fn the_text_and_the_errors_of_a_service_are_read() {
        let target = Target::openai("sk-stand-in".to_owned());
        let curl = answering(r#"200 OK\r\n\r\n{"text":" heard "}"#);
        let curl: Vec<&str> = curl.iter().map(String::as_str).collect();
        let heard = transcribe(&curl, &target, &[0.0; 16], "en", &["Orcxide".to_owned()]);
        assert_eq!(heard.as_deref(), Ok("heard"));
        assert_eq!(check(&curl, &target), Ok(()));
        let curl = answering(r#"401 No\r\n\r\n{"error":{"message":"no such key"}}"#);
        let curl: Vec<&str> = curl.iter().map(String::as_str).collect();
        assert_eq!(check(&curl, &target), Err("no such key".to_owned()));
        assert_eq!(
            transcribe(&curl, &target, &[0.0; 16], "auto", &[]),
            Err("OpenAI transcription failed: no such key".to_owned())
        );
    }
}
