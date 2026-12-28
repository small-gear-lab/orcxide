// The document that is printed and its look are ported from Orca (https://github.com/stablyai/orca), commit 482c3f76:
// src/renderer/src/components/editor/markdown/export/markdown-export-html.ts,
// src/renderer/src/components/editor/markdown/export/export-css.ts.
// The carousels are laid out as src/renderer/src/components/editor/document-images/markdown-image-carousel-export.ts
// does, at commit ac959917b.
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! "Export as PDF" of a Markdown preview: the document as HTML, printed by a Chromium of its own without a window.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gpui_kit::*;
use markdown::{CompileOptions, Constructs, Options, ParseOptions};

use super::super::Workbench;
use super::super::confirm::{Choice, Confirmation, Line};
use super::{carousel, diagrams, linked, math};
use crate::config::Config;
use crate::i18n::{tr, trf};
use crate::layout::Id;

/// How long the browser is given to print.
const PATIENCE: Duration = Duration::from_secs(60);

const PROGRAMS: [&str; 4] = [
    "chromium",
    "chromium-browser",
    "google-chrome",
    "google-chrome-stable",
];

const CSS: &str = "* { box-sizing: border-box; }
html, body { margin: 0; padding: 0; background: #ffffff; color: #1f2328;
  font-family: -apple-system, BlinkMacSystemFont, \"Segoe UI\", Helvetica, Arial, sans-serif; font-size: 14px;
  line-height: 1.6; }
h1, h2, h3, h4, h5, h6 { font-weight: 600; line-height: 1.25; margin-top: 1.5em; margin-bottom: 0.5em; }
h1 { font-size: 1.9em; } h2 { font-size: 1.5em; } h3 { font-size: 1.25em; } h4 { font-size: 1em; }
p, blockquote, ul, ol, pre, table { margin-top: 0; margin-bottom: 1em; }
a { color: #0969da; text-decoration: underline; }
blockquote { padding: 0 1em; color: #57606a; border-left: 0.25em solid #d0d7de; }
code, pre { font-family: \"SF Mono\", Menlo, Consolas, \"Liberation Mono\", monospace; font-size: 0.9em; }
code { background: #f6f8fa; padding: 0.2em 0.4em; border-radius: 4px; }
pre { background: #f6f8fa; padding: 12px 16px; border-radius: 6px; overflow: auto; white-space: pre-wrap;
  word-break: break-word; }
pre code { background: transparent; padding: 0; border-radius: 0; font-size: inherit; }
table { border-collapse: collapse; width: 100%; }
th, td { border: 1px solid #d0d7de; padding: 6px 12px; text-align: left; }
th { background: #f6f8fa; }
img, svg { max-width: 100%; height: auto; }
.mermaid-block { text-align: center; margin-bottom: 1em; }
.mermaid-error { color: #cf222e; margin-bottom: 0.5em; white-space: pre-wrap; }
ul, ol { padding-left: 2em; } li { margin: 0.25em 0; }
input[type=\"checkbox\"] { margin-right: 0.4em; }
hr { border: 0; border-top: 1px solid #d0d7de; margin: 1.5em 0; }
.math-display { display: block; text-align: center; margin: 0 0 1em; }
.math-inline { display: inline-block; line-height: 0; }
@media print { pre, code, table, img, svg { page-break-inside: avoid; }
  h1, h2, h3, h4, h5, h6 { page-break-after: avoid; } }";

pub(super) fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub(super) fn unescaped(html: &str) -> String {
    html.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&amp;", "&")
}

/// Put the pictures of the formulas where the converter wrote their source as code.
fn typeset(html: &str) -> String {
    let mut done = String::with_capacity(html.len());
    let mut rest = html;
    loop {
        let inline = rest.find("<code class=\"language-math math-inline\">");
        let block = rest.find("<pre><code class=\"language-math math-display\">");
        let (at, display) = match (inline, block) {
            (Some(inline), Some(block)) if block < inline => (block, true),
            (Some(inline), _) => (inline, false),
            (None, Some(block)) => (block, true),
            (None, None) => break,
        };
        let (before, from) = rest.split_at(at);
        let end = if display { "</code></pre>" } else { "</code>" };
        let Some((open, after)) = from
            .find("math-")
            .and_then(|class| Some(class + from[class..].find('>')? + 1))
            .and_then(|open| Some((open, from.find(end)?)))
        else {
            break;
        };
        let tex = unescaped(from[open..after].trim());
        let drawn = math::typeset(&tex, display, 14.0, rgb(0x001f_2328));
        done.push_str(before);
        match drawn {
            Some(formula) => {
                let _ = if display {
                    write!(done, "<div class=\"math-display\">{}</div>", formula.svg)
                } else {
                    // What is below the line of the formula hangs below that of the text.
                    let below = formula.height - formula.baseline;
                    write!(
                        done,
                        "<span class=\"math-inline\" style=\"vertical-align: -{below:.1}px\">{}</span>",
                        formula.svg
                    )
                };
            }
            None => done.push_str(&from[..after + end.len()]),
        }
        rest = &from[after + end.len()..];
    }
    done.push_str(rest);
    done
}

/// A whole document of `source`, a Markdown file of `directory`.
pub(super) fn html(title: &str, source: &str, directory: &Path) -> String {
    let options = Options {
        parse: ParseOptions {
            constructs: Constructs {
                frontmatter: true,
                math_flow: true,
                math_text: true,
                ..Constructs::gfm()
            },
            ..ParseOptions::gfm()
        },
        // Raw HTML of the document stays text.
        compile: CompileOptions::gfm(),
    };
    let text = linked::linked(source).text;
    let body = markdown::to_html_with_options(&text, &options).unwrap_or_else(|_| escaped(source));
    // So that the pictures beside the document are found from where the page is printed.
    let base =
        directory
            .to_string_lossy()
            .bytes()
            .fold(String::from("file://"), |mut base, byte| {
                if byte.is_ascii_alphanumeric() || b"/-_.~".contains(&byte) {
                    base.push(char::from(byte));
                } else {
                    let _ = write!(base, "%{byte:02X}");
                }
                base
            });
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\" />\n\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; img-src data: https: http: file:; \
         style-src 'unsafe-inline'; font-src data: https:;\" />\n\
         <base href=\"{base}/\" />\n<title>{}</title>\n<style>{CSS}</style>\n</head>\n<body>\n{}\n</body>\n</html>\n",
        escaped(title),
        typeset(&carousel::exported(&body, directory))
    )
}

/// Print `html` with `program` and put the PDF at `to`, which is replaced only by a whole one.
fn print(program: &Path, html: &str, work: &Path, to: &Path) -> Result<(), String> {
    let said = |error: std::io::Error| error.to_string();
    fs::create_dir_all(work).map_err(said)?;
    let (page, made) = (work.join("page.html"), work.join("page.pdf"));
    fs::write(&page, html).map_err(said)?;
    let mut child = Command::new(program)
        .args([
            "--headless",
            "--disable-gpu",
            "--no-first-run",
            "--no-pdf-header-footer",
        ])
        .arg(format!(
            "--user-data-dir={}",
            work.join("profile").display()
        ))
        .arg(format!("--print-to-pdf={}", made.display()))
        .arg(&page)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("{}: {error}", program.display()))?;
    let deadline = Instant::now() + PATIENCE;
    while child.try_wait().map_err(said)?.is_none() {
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(tr("the browser did not print in time").to_owned());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    if fs::metadata(&made).map_or(0, |made| made.len()) == 0 {
        return Err(tr("the browser made no PDF").to_owned());
    }
    // Beside the destination first, so that what is there is never left half written.
    let beside = to.with_extension("pdf.part");
    fs::File::create_new(&beside).map_err(said)?;
    let moved = fs::copy(&made, &beside).and_then(|_| fs::rename(&beside, to));
    if moved.is_err() {
        let _ = fs::remove_file(&beside);
    }
    moved.map_err(said)
}

/// The Chromium that is configured or installed.
pub(in crate::workbench) fn browser() -> Option<PathBuf> {
    let configured = Config::load()
        .ok()
        .and_then(|config| config.browser.program);
    let search = std::env::var_os("PATH").unwrap_or_default();
    configured.map(PathBuf::from).or_else(|| {
        PROGRAMS
            .iter()
            .find_map(|name| orcxide_core::find_command(name, &search))
    })
}

impl Workbench {
    fn say_in_file(&mut self, id: Id, said: String, cx: &mut Context<Self>) {
        if let Some(file) = self.files.iter_mut().find(|file| file.id == id) {
            file.said = Some(said.into());
            cx.notify();
        }
    }

    /// Ask where the PDF of the file of the tab `id` goes, and make it.
    pub(super) fn export_pdf(&self, id: Id, window: &Window, cx: &Context<Self>) {
        let Some(file) = self.files.iter().find(|file| file.id == id) else {
            return;
        };
        let directory = file.path.parent().map_or_default(Path::to_path_buf);
        let name = file
            .path
            .file_stem()
            .map_or_default(|name| name.to_string_lossy());
        let picked = cx.prompt_for_new_path(&directory, Some(&format!("{name}.pdf")));
        cx.spawn_in(window, async move |this, cx| {
            let picked = picked.await;
            let _ = this.update_in(cx, |this, window, cx| match picked {
                Ok(Ok(Some(to))) if to.symlink_metadata().is_err() => {
                    this.print_pdf(id, to, window, cx);
                }
                Ok(Ok(Some(to))) => this.ask_replace_pdf(id, to, window, cx),
                Ok(Err(error)) => this.say_in_file(id, error.to_string(), cx),
                Ok(Ok(None)) | Err(_) => {}
            });
        })
        .detach();
    }

    fn ask_replace_pdf(
        &mut self,
        id: Id,
        to: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = to
            .file_name()
            .map_or_default(|name| name.to_string_lossy().into_owned());
        let title = trf("“{}” already exists here", &[&name]);
        let lines = vec![Line::Text(to.display().to_string())];
        let replace = Choice::new("replace", "Replace", true, move |this, window, cx| {
            this.print_pdf(id, to.clone(), window, cx);
        });
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![replace], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    fn print_pdf(&mut self, id: Id, to: PathBuf, window: &Window, cx: &mut Context<Self>) {
        static PRINTED: AtomicUsize = AtomicUsize::new(0);
        let Some(file) = self.files.iter().find(|file| file.id == id) else {
            return;
        };
        let Some(source) = file.source(cx) else {
            return;
        };
        let Some(program) = browser() else {
            self.say_in_file(
                id,
                tr("no Chromium is installed: set browser.program").to_owned(),
                cx,
            );
            return;
        };
        let title = file
            .path
            .file_stem()
            .map_or_default(|name| name.to_string_lossy());
        let directory = file.path.parent().map_or_default(Path::to_path_buf);
        let page = html(&title, &source, &directory);
        let Some(runtime) = orcxide_protocol::runtime_directory() else {
            return;
        };
        let number = PRINTED.fetch_add(1, Ordering::Relaxed);
        let work = runtime
            .path()
            .join(format!("export-{}-{number}", std::process::id()));
        self.say_in_file(id, tr("Exporting…").to_owned(), cx);
        let mmdc = diagrams::program(cx);
        let printing = cx.background_spawn(async move {
            let page = diagrams::drawn_into(&page, &mmdc, &work);
            let printed = print(&program, &page, &work, &to);
            let _ = fs::remove_dir_all(&work);
            printed.map(|()| to)
        });
        cx.spawn_in(window, async move |this, cx| {
            let printed = printing.await;
            let _ = this.update(cx, |this, cx| {
                let said = match printed {
                    Ok(to) => trf("Exported to {}", &[&to.display().to_string()]),
                    Err(why) => trf("Not exported: {}", &[&why]),
                };
                this.say_in_file(id, said, cx);
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::{html, print};

    #[test]
    fn a_printed_file_replaces_only_as_a_whole() {
        let root = std::env::temp_dir().join(format!("orcxide-print-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("directory");
        let program = root.join("browser");
        let script = "#!/bin/sh\nfor a in \"$@\"; do case \"$a\" in --print-to-pdf=*) out=${a#*=};; esac; done\n\
                      grep -q broken \"$a\" || printf PDF > \"$out\"\n";
        crate::stand_in::write(&program, script);
        let to = root.join("to.pdf");
        fs::write(&to, "old").expect("write");
        let failed = print(&program, "broken", &root.join("one"), &to);
        assert!(failed.is_err());
        assert_eq!(fs::read_to_string(&to).expect("read"), "old");
        print(&program, "fine", &root.join("two"), &to).expect("printed");
        assert_eq!(fs::read_to_string(&to).expect("read"), "PDF");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_page_is_self_contained_and_runs_nothing() {
        let source = "# T\n\n<script>x</script>\n\n$a<b$ and [[n]]\n\n$$\n\\frac12\n$$\n";
        let page = html("a<b", source, Path::new("/tmp/a b"));
        assert!(page.contains("<title>a&lt;b</title>"));
        assert!(page.contains("<base href=\"file:///tmp/a%20b/\" />"));
        assert!(page.contains("default-src 'none'"));
        assert!(!page.contains("<script>"));
        assert!(page.contains("<span class=\"math-inline\" style=\"vertical-align: -"));
        assert!(page.contains("<div class=\"math-display\"><svg"));
        assert!(!page.contains("language-math"));
        assert!(page.contains("href=\"#orca-doc-link=n\""));
    }
}
