// What a web page says about itself, for the card of a link, how it is fetched and which addresses are never asked,
// follow Orca (https://github.com/stablyai/orca), commit 7873f6ff7:
//   src/main/link-preview/link-preview.ts
//   src/main/link-preview/link-preview-address-guard.ts
//   src/main/link-preview/link-preview-page-fetch.ts
//   src/main/link-preview/link-preview-page-metadata.ts
//   src/main/network/public-ip-address.ts
//   src/renderer/src/components/native-chat/links/previews/native-chat-web-link-preview.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The preview of a web page, fetched without cookies and never from the user's own machine or network.

use std::io::{self, Read as _};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, ToSocketAddrs as _};
use std::time::{Duration, Instant};

use url::{Host, Url};

use crate::http::{Request, send};

/// The whole of a preview, its pictures too.
const DEADLINE: Duration = Duration::from_secs(5);
/// `YouTube` puts its `og` tags some 780 KB into the page.
const MOST_PAGE: usize = 1024 * 1024;
const MOST_IMAGE: usize = 1024 * 1024;
const MOST_FAVICON: usize = 64 * 1024;
const MOST_REDIRECTS: usize = 4;
const MOST_TITLE: usize = 200;
const MOST_DESCRIPTION: usize = 400;
const USER_AGENT: &str =
    "Mozilla/5.0 (compatible; OrcxideLinkPreview/1.0; +https://github.com/small-gear-lab/orcxide)";

const PAGE_TYPES: [&str; 2] = ["text/html", "application/xhtml+xml"];
const IMAGE_TYPES: [&str; 4] = ["image/png", "image/jpeg", "image/gif", "image/webp"];
const ICON_TYPES: [&str; 3] = ["image/x-icon", "image/vnd.microsoft.icon", "image/svg+xml"];

/// A picture and the MIME type it was served as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub mime: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Preview {
    pub title: Option<String>,
    pub description: Option<String>,
    pub site: Option<String>,
    pub image: Option<Picture>,
    pub icon: Option<Picture>,
}

/// The `http` address that a card may preview, without its fragment; none for one that only the user's own network
/// could answer.
pub fn previewable(address: &str) -> Option<Url> {
    let mut url = Url::parse(address).ok()?;
    let Some(Host::Domain(host)) = url.host() else {
        return None;
    };
    let host = host.to_ascii_lowercase();
    let host = host.strip_suffix('.').unwrap_or(&host);
    let private = [".localhost", ".local", ".internal", ".lan", ".home.arpa"];
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || !host.contains('.')
        || private.iter().any(|suffix| host.ends_with(suffix))
    {
        return None;
    }
    url.set_fragment(None);
    Some(url)
}

fn public_v4(address: Ipv4Addr) -> bool {
    const NOT_PUBLIC: [([u8; 4], u32); 14] = [
        ([0, 0, 0, 0], 8),
        ([10, 0, 0, 0], 8),
        ([100, 64, 0, 0], 10),
        ([127, 0, 0, 0], 8),
        ([169, 254, 0, 0], 16),
        ([172, 16, 0, 0], 12),
        ([192, 0, 0, 0], 24),
        ([192, 0, 2, 0], 24),
        ([192, 168, 0, 0], 16),
        ([198, 18, 0, 0], 15),
        ([198, 51, 100, 0], 24),
        ([203, 0, 113, 0], 24),
        ([224, 0, 0, 0], 4),
        ([240, 0, 0, 0], 4),
    ];
    let bits = u32::from(address);
    !NOT_PUBLIC
        .iter()
        .any(|&(network, prefix)| (bits ^ u32::from_be_bytes(network)) >> (32 - prefix) == 0)
}

/// Whether an address is on the public internet (RFC 6890 and its updates). An IPv6 address that carries an IPv4 one
/// is as public as what it carries.
fn public(address: IpAddr) -> bool {
    let address = match address {
        IpAddr::V4(address) => return public_v4(address),
        IpAddr::V6(address) => u128::from(address),
    };
    let within =
        |network: Ipv6Addr, prefix: u32| (address ^ u128::from(network)) >> (128 - prefix) == 0;
    let range = |groups: [u16; 3]| Ipv6Addr::new(groups[0], groups[1], groups[2], 0, 0, 0, 0, 0);
    let special = [
        ([0x64, 0xff9b, 1], 48),
        ([0x100, 0, 0], 64),
        ([0x2001, 2, 0], 48),
        ([0x2001, 0xdb8, 0], 32),
        ([0xfc00, 0, 0], 7),
        ([0xfe80, 0, 0], 10),
        ([0xfec0, 0, 0], 10),
        ([0xff00, 0, 0], 8),
    ];
    if special
        .iter()
        .any(|&(groups, prefix)| within(range(groups), prefix))
    {
        return false;
    }
    let carried = |high: u32| {
        let [.., a, b, c, d] = (address >> high).to_be_bytes();
        Ipv4Addr::new(a, b, c, d)
    };
    // IPv4-compatible (which holds `::` and `::1`), IPv4-mapped, SIIT and the well-known NAT64.
    let last = [
        Ipv6Addr::UNSPECIFIED,
        Ipv6Addr::new(0, 0, 0, 0, 0, 0xffff, 0, 0),
        Ipv6Addr::new(0, 0, 0, 0, 0xffff, 0, 0, 0),
        Ipv6Addr::new(0x64, 0xff9b, 0, 0, 0, 0, 0, 0),
    ];
    if last.iter().any(|&network| within(network, 96)) {
        return public_v4(carried(0));
    }
    // 6to4.
    if within(range([0x2002, 0, 0]), 16) {
        return public_v4(carried(80));
    }
    // Teredo: the server's address, then the client's with every bit flipped.
    if within(range([0x2001, 0, 0]), 32) {
        return public_v4(carried(64)) && public_v4(Ipv4Addr::from(!u32::from(carried(0))));
    }
    true
}

/// `host:port:address,…` for `curl`, so that it connects where this looked, and only when every address of the name
/// is public: a name that answers differently the next time gets no other one in.
fn pinned(url: &Url) -> Option<String> {
    let port = url.port_or_known_default()?;
    let host = url.host_str()?;
    let found: Vec<IpAddr> = match url.host()? {
        Host::Ipv4(address) => vec![address.into()],
        Host::Ipv6(address) => vec![address.into()],
        Host::Domain(name) => {
            let name = name.trim_end_matches('.').to_ascii_lowercase();
            let blocked = [".localhost", ".internal", ".local"];
            if name == "localhost" || blocked.iter().any(|suffix| name.ends_with(suffix)) {
                return None;
            }
            (host, port)
                .to_socket_addrs()
                .ok()?
                .map(|address| address.ip())
                .collect()
        }
    };
    if found.is_empty() || !found.iter().all(|&address| public(address)) {
        return None;
    }
    let addresses: Vec<String> = found.iter().map(ToString::to_string).collect();
    Some(format!("{host}:{port}:{}", addresses.join(",")))
}

/// What was fetched.
struct Resource {
    /// The address that answered, after redirects.
    url: Url,
    mime: String,
    content_type: String,
    body: Vec<u8>,
}

/// Fetch without cookies, looking at each redirect anew. A page is read up to its cap or the end of its head; a
/// picture over its cap is dropped.
fn fetch(url: &Url, types: &[&str], most: usize, page: bool, until: Instant) -> Option<Resource> {
    let mut url = url.clone();
    for _ in 0..=MOST_REDIRECTS {
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return None;
        }
        let left = until.checked_duration_since(Instant::now())?;
        let accept = if page { "text/html" } else { "image/*" };
        let request = Request {
            url: url.to_string(),
            headers: vec![
                ("accept".to_owned(), accept.to_owned()),
                ("user-agent".to_owned(), USER_AGENT.to_owned()),
            ],
            seconds: Some(left.as_secs().max(1).try_into().ok()?),
            resolve: Some(pinned(&url)?),
            ..Request::default()
        };
        let mut response = send(&["curl"], &request).ok()?;
        if matches!(response.status, 301 | 302 | 303 | 307 | 308) {
            url = url.join(response.header("location")?).ok()?;
            continue;
        }
        if !(200..300).contains(&response.status) {
            return None;
        }
        let content_type = response
            .header("content-type")
            .unwrap_or_default()
            .to_owned();
        let mime = content_type.split(';').next()?.trim().to_ascii_lowercase();
        if !types.contains(&mime.as_str()) {
            return None;
        }
        let body = if page {
            read_head(&mut response.body, most).ok()?
        } else {
            let mut body = Vec::new();
            let cap = u64::try_from(most).ok()? + 1;
            (&mut response.body).take(cap).read_to_end(&mut body).ok()?;
            (body.len() <= most).then_some(body)?
        };
        return Some(Resource {
            url,
            mime,
            content_type,
            body,
        });
    }
    None
}

/// The page up to the end of its head, or `most` bytes of it.
fn read_head(from: &mut impl io::Read, most: usize) -> io::Result<Vec<u8>> {
    let mut body = Vec::new();
    let mut part = [0; 16 * 1024];
    let mut searched = 0;
    while body.len() < most {
        let read = from.read(&mut part)?;
        if read == 0 {
            break;
        }
        body.extend_from_slice(&part[..read.min(most - body.len())]);
        // A closing tag may stand across two reads. It may stand in a script too: the parser says whether it closed.
        let tail = &body[searched.min(body.len())..];
        if tail.windows(6).any(|w| w.eq_ignore_ascii_case(b"</head"))
            && head_tags(&text(&body, "")).closed
        {
            break;
        }
        searched = body.len().saturating_sub(6);
    }
    Ok(body)
}

/// The page as text, in the encoding that its mark, its header or its `meta` says.
fn text(body: &[u8], content_type: &str) -> String {
    let charset = |value: &str| {
        let lower = value.to_ascii_lowercase();
        let at = lower.find("charset")? + "charset".len();
        let rest = value[at..].trim_start().strip_prefix('=')?.trim_start();
        let rest = rest.trim_start_matches(['"', '\'']);
        let end = rest.find(['"', '\'', ';', ' ']).unwrap_or(rest.len());
        Some(rest[..end].to_owned())
    };
    let declared = || {
        let tags = head_tags(&String::from_utf8_lossy(body));
        tags.meta.iter().find_map(|attributes| {
            let of = |name: &str| attributes.iter().find(|(n, _)| n == name).map(|(_, v)| v);
            of("charset").cloned().or_else(|| {
                of("http-equiv")
                    .filter(|v| v.eq_ignore_ascii_case("content-type"))
                    .and_then(|_| charset(of("content")?))
            })
        })
    };
    let label = encoding_rs::Encoding::for_bom(body)
        .map(|(encoding, _)| encoding)
        .or_else(|| {
            let label = if content_type.is_empty() {
                None
            } else {
                charset(content_type).or_else(declared)
            };
            encoding_rs::Encoding::for_label(label?.trim().as_bytes())
        })
        .unwrap_or(encoding_rs::UTF_8);
    label.decode(body).0.into_owned()
}

/// What the head of a page holds.
#[derive(Default)]
struct Tags {
    title: Option<String>,
    meta: Vec<Attributes>,
    icon: Option<String>,
    closed: bool,
}

/// The names and the values of a tag.
type Attributes = Vec<(String, String)>;

/// The name and the attributes of a tag, from just after its `<`, and where it ends.
fn tag(html: &str) -> Option<(String, Attributes, usize)> {
    let bytes = html.as_bytes();
    let space = |b: u8| b.is_ascii_whitespace() || b == b'/';
    let mut at = 0;
    while at < bytes.len() && !space(bytes[at]) && bytes[at] != b'>' {
        at += 1;
    }
    let name = html[..at].to_ascii_lowercase();
    let mut attributes = Vec::new();
    loop {
        while at < bytes.len() && space(bytes[at]) {
            at += 1;
        }
        if *bytes.get(at)? == b'>' {
            return Some((name, attributes, at + 1));
        }
        let start = at;
        at += 1;
        while at < bytes.len() && !space(bytes[at]) && !matches!(bytes[at], b'=' | b'>') {
            at += 1;
        }
        let attribute = html.get(start..at)?.to_ascii_lowercase();
        while at < bytes.len() && bytes[at].is_ascii_whitespace() {
            at += 1;
        }
        let mut value = "";
        if bytes.get(at) == Some(&b'=') {
            at += 1;
            while at < bytes.len() && bytes[at].is_ascii_whitespace() {
                at += 1;
            }
            let first = *bytes.get(at)?;
            if matches!(first, b'"' | b'\'') {
                let from = at + 1;
                let length = html[from..].find(char::from(first))?;
                value = &html[from..from + length];
                at = from + length + 1;
            } else {
                let from = at;
                while at < bytes.len() && !bytes[at].is_ascii_whitespace() && bytes[at] != b'>' {
                    at += 1;
                }
                value = html.get(from..at)?;
            }
        }
        attributes.push((attribute, unescaped(value)));
    }
}

/// Where `end`, a closing tag, stands in `html`, whatever its case.
fn closing(html: &str, end: &str) -> Option<usize> {
    let end = end.as_bytes();
    html.as_bytes()
        .windows(end.len())
        .position(|w| w.eq_ignore_ascii_case(end))
}

fn head_tags(html: &str) -> Tags {
    let mut tags = Tags::default();
    let mut rest = html;
    while let Some(at) = rest.find('<') {
        rest = &rest[at + 1..];
        if let Some(comment) = rest.strip_prefix("!--") {
            let Some(end) = comment.find("-->") else {
                break;
            };
            rest = &comment[end + 3..];
            continue;
        }
        if closing(rest.get(..5).unwrap_or_default(), "/head") == Some(0) {
            tags.closed = true;
            break;
        }
        if !rest.starts_with(|c: char| c.is_ascii_alphabetic()) {
            continue;
        }
        let Some((name, attributes, end)) = tag(rest) else {
            break;
        };
        rest = &rest[end..];
        let of = |wanted: &str| attributes.iter().find(|(n, _)| n == wanted).map(|(_, v)| v);
        match name.as_str() {
            "body" => {
                tags.closed = true;
                break;
            }
            "meta" => tags.meta.push(attributes.clone()),
            "link" => {
                let icon = of("rel").is_some_and(|rel| {
                    rel.split_ascii_whitespace()
                        .any(|word| word.eq_ignore_ascii_case("icon"))
                });
                if icon && tags.icon.is_none() {
                    tags.icon = of("href").filter(|href| !href.is_empty()).cloned();
                }
            }
            // What stands in these is not markup.
            "title" | "script" | "style" | "noscript" | "template" => {
                let end = format!("</{name}");
                let length = closing(rest, &end).unwrap_or(rest.len());
                if name == "title" && tags.title.is_none() {
                    tags.title = Some(words(&unescaped(&rest[..length]))).filter(|t| !t.is_empty());
                }
                rest = &rest[length..];
            }
            _ => {}
        }
    }
    tags
}

/// The character references of HTML that titles and descriptions use.
fn unescaped(text: &str) -> String {
    const NAMED: [(&str, char); 20] = [
        ("amp", '&'),
        ("lt", '<'),
        ("gt", '>'),
        ("quot", '"'),
        ("apos", '\''),
        ("nbsp", '\u{a0}'),
        ("ndash", '–'),
        ("mdash", '—'),
        ("hellip", '…'),
        ("lsquo", '‘'),
        ("rsquo", '’'),
        ("ldquo", '“'),
        ("rdquo", '”'),
        ("copy", '©'),
        ("reg", '®'),
        ("trade", '™'),
        ("middot", '·'),
        ("bull", '•'),
        ("laquo", '«'),
        ("raquo", '»'),
    ];
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        let found = rest.find(';').filter(|&end| end <= 10).and_then(|end| {
            let name = &rest[..end];
            let number = |number: &str| {
                let hex = |hex| u32::from_str_radix(hex, 16).ok();
                let code = number
                    .strip_prefix(['x', 'X'])
                    .map_or_else(|| number.parse().ok(), hex);
                code.and_then(char::from_u32)
            };
            let named = || NAMED.iter().find(|(n, _)| *n == name).map(|&(_, c)| c);
            let character = name.strip_prefix('#').map_or_else(named, number);
            character.map(|c| (c, end + 1))
        });
        if let Some((character, length)) = found {
            out.push(character);
            rest = &rest[length..];
        } else {
            out.push('&');
        }
    }
    out.push_str(rest);
    out
}

/// The text with each run of white space as one space.
fn words(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn clamped(text: String, most: usize) -> String {
    if text.chars().count() <= most {
        return text;
    }
    let cut: String = text.chars().take(most - 1).collect();
    format!("{}…", cut.trim_end())
}

/// What a page says about itself, with the addresses of its picture and its icon.
struct Metadata {
    preview: Preview,
    image: Option<String>,
    icon: String,
}

fn metadata(tags: &Tags) -> Metadata {
    let pick = |names: &[&str]| {
        names.iter().find_map(|name| {
            tags.meta
                .iter()
                .filter(|attributes| {
                    attributes.iter().any(|(key, value)| {
                        matches!(key.as_str(), "property" | "name")
                            && value.eq_ignore_ascii_case(name)
                    })
                })
                .find_map(|attributes| attributes.iter().find(|(key, _)| key == "content"))
                .map(|(_, content)| words(content))
                .filter(|content| !content.is_empty())
        })
    };
    let title = pick(&["og:title", "twitter:title"]).or_else(|| tags.title.clone());
    let description = pick(&["og:description", "twitter:description", "description"]);
    Metadata {
        preview: Preview {
            title: title.map(|t| clamped(t, MOST_TITLE)),
            description: description.map(|d| clamped(d, MOST_DESCRIPTION)),
            site: pick(&["og:site_name"]).map(|s| clamped(s, MOST_TITLE)),
            image: None,
            icon: None,
        },
        image: pick(&["og:image", "og:image:secure_url", "twitter:image"]),
        icon: tags
            .icon
            .clone()
            .unwrap_or_else(|| "/favicon.ico".to_owned()),
    }
}

/// The preview of the page at `url`; none for a blocked address, what is no page, and a page without a title or a
/// description. It asks the network and waits for it.
pub fn preview(url: &Url) -> Option<Preview> {
    let until = Instant::now() + DEADLINE;
    let page = fetch(url, &PAGE_TYPES, MOST_PAGE, true, until)?;
    let found = metadata(&head_tags(&text(&page.body, &page.content_type)));
    let mut preview = found.preview;
    if preview.title.is_none() && preview.description.is_none() {
        return None;
    }
    let picture = |address: &str, types: &[&str], most| {
        let url = page.url.join(address).ok()?;
        let got = fetch(&url, types, most, false, until)?;
        (!got.body.is_empty()).then_some(Picture {
            mime: got.mime,
            bytes: got.body,
        })
    };
    preview.image = found
        .image
        .and_then(|image| picture(&image, &IMAGE_TYPES, MOST_IMAGE));
    let icons: Vec<&str> = IMAGE_TYPES.iter().chain(&ICON_TYPES).copied().collect();
    preview.icon = picture(&found.icon, &icons, MOST_FAVICON);
    Some(preview)
}

#[cfg(test)]
mod tests {
    use super::{head_tags, metadata, pinned, previewable, public, text};

    #[test]
    fn what_is_on_the_users_own_machine_or_network_is_never_asked() {
        for address in [
            "127.0.0.1",
            "10.1.2.3",
            "172.31.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "::1",
            "::",
            "fe80::1",
            "fd00::1",
            "::ffff:127.0.0.1",
            "64:ff9b::a00:1",
            "2002:7f00:1::",
        ] {
            assert!(!public(address.parse().expect("an address")), "{address}");
        }
        for address in [
            "93.184.216.34",
            "172.32.0.1",
            "2606:4700::1111",
            "::ffff:8.8.8.8",
        ] {
            assert!(public(address.parse().expect("an address")), "{address}");
        }
        for address in [
            "http://localhost:3000/",
            "http://app.localhost/",
            "http://printer.local/",
            "http://intranet/",
            "http://192.168.0.1/",
            "http://[::1]/",
            "http://user:secret@example.com/",
            "file:///etc/passwd",
        ] {
            assert_eq!(previewable(address), None, "{address}");
        }
        assert_eq!(
            previewable("https://example.com/a#part").map(String::from),
            Some("https://example.com/a".to_owned())
        );
        // A redirect is looked at as well.
        for address in [
            "http://127.0.0.1/",
            "http://localhost./",
            "http://[fd00::1]/",
        ] {
            assert_eq!(
                pinned(&address.parse().expect("an address")),
                None,
                "{address}"
            );
        }
        assert_eq!(
            pinned(&"https://93.184.216.34/".parse().expect("an address")),
            Some("93.184.216.34:443:93.184.216.34".to_owned())
        );
    }

    #[test]
    fn a_page_says_what_it_is_in_its_head() {
        let html = "<!doctype html><html><head><!-- </head> --><script>\"</head>\"</script>\
            <title> A &amp; B\n page </title><meta name=description content='What it is'>\
            <META property=\"og:image\" content=\"/i.png\"/><link rel='shortcut icon' href=f.ico></head>\
            <body><meta property=og:title content=no>";
        let tags = head_tags(html);
        assert!(tags.closed);
        let found = metadata(&tags);
        assert_eq!(found.preview.title.as_deref(), Some("A & B page"));
        assert_eq!(found.preview.description.as_deref(), Some("What it is"));
        assert_eq!(found.image.as_deref(), Some("/i.png"));
        assert_eq!(found.icon, "f.ico");
        assert!(!head_tags("<head><title>x").closed);
        // Shift_JIS, as the page says.
        let page = b"<meta charset=\"Shift_JIS\"><title>\x93\xfa\x96{</title>";
        assert_eq!(
            head_tags(&text(page, "text/html")).title.as_deref(),
            Some("日本")
        );
    }
}
