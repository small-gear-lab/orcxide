//! A request over HTTP through `curl`. All that it sends, the address too, is handed to `curl` on its input, so that
//! no key is put on a command line. Redirects are not followed, so that nothing is sent to another place.

use std::fmt::Write as _;
use std::io::{self, BufRead as _, BufReader, Read, Write as _};
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};

/// What is asked.
#[derive(Debug, Clone, Default)]
pub struct Request {
    pub method: &'static str,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
    /// How long the whole of it may take; without it only the connection has a limit.
    pub seconds: Option<u32>,
    /// `host:port:address,…`: the addresses to connect to, in place of those that the name has then.
    pub resolve: Option<String>,
}

/// An answer whose body is still to be read, as it comes.
pub struct Response {
    pub status: u16,
    /// The names in lower case.
    pub headers: Vec<(String, String)>,
    pub body: BufReader<ChildStdout>,
    child: Child,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        let found = self.headers.iter().find(|(header, _)| header == name);
        found.map(|(_, value)| value.as_str())
    }

    /// The whole body, up to `limit` bytes.
    pub fn text(&mut self, limit: u64) -> io::Result<String> {
        let mut text = String::new();
        (&mut self.body).take(limit).read_to_string(&mut text)?;
        Ok(text)
    }

    /// The whole body as it is, refused when it is more than `limit` bytes.
    pub fn bytes(&mut self, limit: u64) -> Result<Vec<u8>, crate::chat_apps::Unfetched> {
        let mut bytes = Vec::new();
        (&mut self.body)
            .take(limit + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| crate::chat_apps::Unfetched::Failed)?;
        if bytes.len() as u64 > limit {
            return Err(crate::chat_apps::Unfetched::TooLarge);
        }
        Ok(bytes)
    }

    /// The process that reads it, to stop one that is left open.
    pub fn id(&self) -> u32 {
        self.child.id()
    }
}

impl Drop for Response {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// `value` inside quotes of a configuration of `curl`.
pub fn quoted(value: &str) -> String {
    let value = value.replace(char::is_control, "");
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

fn configuration(request: &Request) -> String {
    let mut lines = vec![format!("url = \"{}\"", quoted(&request.url))];
    if !request.method.is_empty() {
        lines.push(format!("request = \"{}\"", request.method));
    }
    for (name, value) in &request.headers {
        lines.push(format!("header = \"{}: {}\"", quoted(name), quoted(value)));
    }
    if let Some(body) = &request.body {
        // `data-raw` takes a leading `@` as it is, not as the name of a file.
        lines.push(format!("data-raw = \"{}\"", quoted(body)));
    }
    if let Some(resolve) = &request.resolve {
        lines.push(format!("resolve = \"{}\"", quoted(resolve)));
    }
    lines.join("\n") + "\n"
}

/// One line of the head, without its end; `None` when there is no more.
fn line(reader: &mut BufReader<ChildStdout>) -> io::Result<Option<String>> {
    let mut bytes = Vec::new();
    if reader.read_until(b'\n', &mut bytes)? == 0 {
        return Ok(None);
    }
    Ok(Some(String::from_utf8_lossy(&bytes).trim_end().to_owned()))
}

/// The status and the headers that stand before the body.
fn head(reader: &mut BufReader<ChildStdout>) -> io::Result<(u16, Vec<(String, String)>)> {
    let no_answer = || io::Error::other("no answer");
    loop {
        let status = line(reader)?.ok_or_else(no_answer)?;
        let status = status
            .split_whitespace()
            .nth(1)
            .and_then(|code| code.parse::<u16>().ok())
            .ok_or_else(no_answer)?;
        let mut headers = Vec::new();
        while let Some(header) = line(reader)?.filter(|header| !header.is_empty()) {
            if let Some((name, value)) = header.split_once(':') {
                headers.push((name.to_ascii_lowercase(), value.trim().to_owned()));
            }
        }
        // What only says to go on stands before the answer itself.
        if status >= 200 {
            return Ok((status, headers));
        }
    }
}

/// Ask `request` with `curl`, a command and the arguments before those of orcxide. It waits for the head of the
/// answer.
pub fn send(curl: &[&str], request: &Request) -> io::Result<Response> {
    run(curl, request, Body::None)
}

/// As [`send`], with the bytes of `file` as the body of the request.
pub fn send_file(curl: &[&str], request: &Request, file: &Path) -> io::Result<Response> {
    run(curl, request, Body::File(file))
}

/// A file of a form, sent as the field `field` under the name `name`.
#[derive(Debug, Clone, Copy)]
pub struct Upload<'a> {
    pub field: &'a str,
    pub file: &'a Path,
    pub name: &'a str,
}

/// As [`send`], with a `multipart/form-data` body of `fields` and of the file of `upload`.
pub fn send_form(
    curl: &[&str],
    request: &Request,
    fields: &[(&str, String)],
    upload: Upload,
) -> io::Result<Response> {
    let mut form = String::new();
    for (name, value) in fields {
        // `form-string` takes a leading `@` and `;` as they are.
        let _ = writeln!(
            form,
            "form-string = \"{}\"",
            quoted(&format!("{name}={value}"))
        );
    }
    let path = upload
        .file
        .to_str()
        .ok_or_else(|| io::Error::other("the name of the file is not text"))?;
    let part = format!(
        "{}=@\"{}\";filename=\"{}\"",
        upload.field,
        quoted(path),
        quoted(upload.name)
    );
    let _ = writeln!(form, "form = \"{}\"", quoted(&part));
    run(curl, request, Body::Form(form))
}

/// What is sent besides what the request says.
enum Body<'a> {
    None,
    File(&'a Path),
    /// Lines of the configuration of `curl`.
    Form(String),
}

fn run(curl: &[&str], request: &Request, extra: Body) -> io::Result<Response> {
    let (program, before) = curl
        .split_first()
        .ok_or_else(|| io::Error::other("no curl"))?;
    let mut command = Command::new(program);
    command.args(before).args([
        "-q",
        "--silent",
        "--globoff",
        "--no-buffer",
        "--include",
        "--suppress-connect-headers",
        "--connect-timeout",
        "30",
        "--proto",
        "=http,https",
    ]);
    if let Some(seconds) = request.seconds {
        command.args(["--max-time", &seconds.to_string()]);
    }
    let mut child = command
        .args(["--config", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let sent = child.stdin.take().map(|mut input| {
        let mut told = configuration(request);
        match extra {
            Body::None => {}
            Body::File(file) => {
                let file = quoted(&file.to_string_lossy());
                let _ = writeln!(told, "data-binary = \"@{file}\"");
            }
            Body::Form(form) => told.push_str(&form),
        }
        input.write_all(told.as_bytes())
    });
    let Some(output) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(io::Error::other("no output"));
    };
    let mut body = BufReader::new(output);
    let head = match sent {
        Some(Err(error)) => Err(error),
        _ => head(&mut body),
    };
    match head {
        Ok((status, headers)) => Ok(Response {
            status,
            headers,
            body,
            child,
        }),
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            Err(error)
        }
    }
}
