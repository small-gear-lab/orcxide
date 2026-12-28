// Ported from Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/main/google/google-sheets.ts
//   src/main/google/google-sheets-tab.ts
//   src/main/google/google-sheets-upsert-keys.ts
//   src/shared/google/sheets-a1.ts
//   src/shared/rpc-contract/google-files-params.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Cells of Sheets by tab and range. Values go in as a person typing them would, but text that would start a formula
//! stays text unless formulas are asked for.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::api::{Api, Body};
use super::drive::require_id;
use super::mail::read;
use super::scopes::Service;
use super::text::OUTPUT_MAX_CHARS;

/// Room under what a command prints for the lines around the table.
const READ_BUDGET: usize = OUTPUT_MAX_CHARS - 2_000;

/// Percent encoding of one part of a path.
pub fn encoded(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// `A` is 1, `AA` is 27.
fn column_number(letters: &str) -> u64 {
    letters.bytes().fold(0, |sum: u64, c| {
        sum.saturating_mul(26)
            .saturating_add(u64::from(c.to_ascii_uppercase().saturating_sub(b'A')) + 1)
    })
}

fn column_letters(mut number: u64) -> String {
    let mut letters = Vec::new();
    while number > 0 {
        letters.push(char::from(
            b'A' + u8::try_from((number - 1) % 26).unwrap_or(0),
        ));
        number = (number - 1) / 26;
    }
    letters.iter().rev().collect()
}

/// A tab as Sheets wants it inside a range: always quoted, quotes doubled.
fn quoted_tab(tab: &str) -> String {
    format!("'{}'", tab.replace('\'', "''"))
}

/// A range that Google answers with, as its tab and its first cell.
#[derive(Debug, PartialEq, Eq)]
pub struct A1<'a> {
    pub tab: Option<String>,
    pub cells: &'a str,
    pub row: u64,
    pub column: u64,
}

pub fn split_a1(range: &str) -> A1<'_> {
    let (tab, cells) = range.rfind('!').map_or((None, range), |bang| {
        (Some(&range[..bang]), &range[bang + 1..])
    });
    let tab = tab.map(|tab| {
        tab.strip_prefix('\'')
            .and_then(|tab| tab.strip_suffix('\''))
            .map_or_else(|| tab.to_owned(), |tab| tab.replace("''", "'"))
    });
    let letters: String = cells
        .chars()
        .take_while(char::is_ascii_alphabetic)
        .collect();
    let digits: String = cells[letters.len()..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    A1 {
        tab,
        cells,
        row: digits.parse().unwrap_or(1),
        column: if letters.is_empty() {
            1
        } else {
            column_number(&letters)
        },
    }
}

/// Rows under column letters, each led by its number, so that a cell can be written back where it was read.
pub fn table(values: &[Vec<String>], row: u64, column: u64) -> String {
    let width = values.iter().map(Vec::len).max().unwrap_or(1).max(1);
    let letters: Vec<String> = (0..width)
        .map(|at| column_letters(column + at as u64))
        .collect();
    let mut lines = vec![format!("row | {}", letters.join(" | "))];
    for (index, cells) in values.iter().enumerate() {
        let cells: Vec<String> = (0..width)
            .map(|at| {
                cells.get(at).map_or_default(|cell| {
                    cell.replace('|', "\\|")
                        .replace("\r\n", " ⏎ ")
                        .replace(['\r', '\n'], " ⏎ ")
                })
            })
            .collect();
        lines.push(format!("{} | {}", row + index as u64, cells.join(" | ")));
    }
    lines.join("\n")
}

/// `--range`: `A1:F50`, a column or a row, with no tab.
pub fn check_range(range: &str) -> Result<&str, String> {
    let range = range.trim();
    let cell = |part: &str| {
        let letters = part.bytes().take_while(u8::is_ascii_alphabetic).count();
        letters <= 3 && part.bytes().skip(letters).all(|b| b.is_ascii_digit())
    };
    let mut parts = range.split(':');
    let shaped = parts.clone().count() <= 2 && parts.all(cell);
    if shaped && range.bytes().any(|b| b.is_ascii_alphanumeric()) {
        Ok(range)
    } else {
        Err("Give the range as A1:F50, and the tab with --tab.".to_owned())
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Grid {
    row_count: u64,
    column_count: u64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Properties {
    #[serde(default)]
    sheet_id: Option<i64>,
    title: String,
    #[serde(default, rename = "gridProperties")]
    grid: Grid,
}

#[derive(Debug, Deserialize)]
struct Sheet {
    properties: Properties,
}

#[derive(Debug, Deserialize)]
struct Title {
    title: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Spreadsheet {
    #[serde(rename = "spreadsheetId")]
    id: String,
    #[serde(default, rename = "spreadsheetUrl")]
    url: Option<String>,
    properties: Title,
    #[serde(default)]
    sheets: Vec<Sheet>,
}

impl Spreadsheet {
    fn link(&self) -> String {
        self.url
            .clone()
            .unwrap_or_else(|| format!("https://docs.google.com/spreadsheets/d/{}/edit", self.id))
    }
}

#[derive(Debug, Deserialize)]
struct Values {
    range: String,
    #[serde(default)]
    values: Vec<Vec<Value>>,
}

fn as_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn texts(rows: &[Vec<Value>]) -> Vec<Vec<String>> {
    rows.iter()
        .map(|row| row.iter().map(as_text).collect())
        .collect()
}

fn base(api: &Api, id: &str) -> String {
    format!("{}/{}", api.host.ends.sheets, encoded(id))
}

fn values_url(api: &Api, id: &str, range: &str, suffix: &str) -> String {
    format!("{}/values/{}{suffix}", base(api, id), encoded(range))
}

fn spreadsheet(api: &Api, given: &str) -> Result<Spreadsheet, String> {
    let id = require_id(given, "spreadsheet")?;
    let url = format!(
        "{}?fields={}",
        base(api, &id),
        encoded(
            "spreadsheetId,spreadsheetUrl,properties.title,sheets.properties(sheetId,title,gridProperties(rowCount,columnCount))"
        )
    );
    let found = api
        .find(Service::Sheets, &url)?
        .ok_or_else(|| format!("No spreadsheet {id} that {} can see.", api.email))?;
    read(found)
}

/// The tab that `--tab` names, else the one of the link, else the first.
fn pick_tab(sheet: &Spreadsheet, given: &str, wanted: Option<&str>) -> Result<String, String> {
    let titles = || sheet.sheets.iter().map(|s| s.properties.title.as_str());
    let Some(wanted) = wanted else {
        let gid = url::Url::parse(given.trim()).ok().and_then(|url| {
            let fragment = url.fragment().unwrap_or_default().to_owned();
            url::form_urlencoded::parse(fragment.as_bytes())
                .chain(url.query_pairs())
                .find(|(name, _)| name == "gid")
                .map(|(_, value)| value.into_owned())
        });
        if let Some(gid) = gid {
            return sheet
                .sheets
                .iter()
                .find(|s| s.properties.sheet_id.is_some_and(|id| id.to_string() == gid))
                .map(|s| s.properties.title.clone())
                .ok_or_else(|| {
                    "The tab in that Google Sheets link was not found. Use a current link or name the tab with --tab."
                        .to_owned()
                });
        }
        return titles()
            .next()
            .map(str::to_owned)
            .ok_or_else(|| "This spreadsheet has no tabs.".to_owned());
    };
    titles()
        .find(|title| *title == wanted)
        .or_else(|| titles().find(|title| title.to_lowercase() == wanted.to_lowercase()))
        .map(str::to_owned)
        .ok_or_else(|| {
            format!(
                "No tab \"{wanted}\". Its tabs: {}.",
                titles().collect::<Vec<_>>().join(", ")
            )
        })
}

#[derive(Debug, Serialize)]
pub struct Tab {
    pub title: String,
    pub rows: u64,
    pub columns: u64,
}

#[derive(Debug, Serialize)]
pub struct Origin {
    pub row: u64,
    pub column: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Cells {
    pub account: String,
    pub id: String,
    pub title: String,
    pub link: String,
    pub tabs: Vec<Tab>,
    pub range: String,
    pub values: Vec<Vec<String>>,
    pub origin: Origin,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_range: Option<String>,
}

/// The cells of a tab, whole rows only, as many as a command prints; the rest is named as the next range.
pub fn read_cells(
    api: &Api,
    given: &str,
    tab: Option<&str>,
    range: Option<&str>,
) -> Result<Cells, String> {
    let range = range.map(check_range).transpose()?;
    let sheet = spreadsheet(api, given)?;
    let tab = quoted_tab(&pick_tab(&sheet, given, tab)?);
    let asked = range.map_or_else(|| tab.clone(), |range| format!("{tab}!{range}"));
    let url = values_url(api, &sheet.id, &asked, "");
    let answer: Values = read(api.get(Service::Sheets, &url)?)?;
    let place = split_a1(&answer.range);
    let mut rows = texts(&answer.values);
    let widest = rows.iter().map(Vec::len).max().unwrap_or(0) as u64;
    let mut used = 0;
    let mut kept = 0;
    for row in &rows {
        used += 8 + row
            .iter()
            .map(|cell| cell.chars().count() + 3)
            .sum::<usize>();
        if used > READ_BUDGET && kept > 0 {
            break;
        }
        kept += 1;
    }
    let next_range = (kept < rows.len()).then(|| {
        let end = place.cells.split_once(':').map_or("", |(_, end)| end);
        let letters: String = end.chars().take_while(char::is_ascii_alphabetic).collect();
        let digits = &end[letters.len()..];
        let last = if letters.is_empty() {
            column_letters(place.column + widest.saturating_sub(1))
        } else {
            letters
        };
        format!(
            "{}{}:{last}{digits}",
            column_letters(place.column),
            place.row + kept as u64
        )
    });
    let origin = Origin {
        row: place.row,
        column: place.column,
    };
    rows.truncate(kept);
    Ok(Cells {
        account: api.email.clone(),
        id: sheet.id.clone(),
        title: sheet.properties.title.clone(),
        link: sheet.link(),
        tabs: sheet
            .sheets
            .iter()
            .map(|s| Tab {
                title: s.properties.title.clone(),
                rows: s.properties.grid.row_count,
                columns: s.properties.grid.column_count,
            })
            .collect(),
        range: answer.range,
        values: rows,
        origin,
        next_range,
    })
}

pub struct WholeTab {
    pub title: String,
    pub range: String,
    pub values: Vec<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Batch {
    #[serde(default)]
    value_ranges: Vec<Values>,
}

/// Every tab, for reading a spreadsheet as a file.
pub fn all_tabs(api: &Api, given: &str) -> Result<Vec<WholeTab>, String> {
    let sheet = spreadsheet(api, given)?;
    let ranges: Vec<String> = sheet
        .sheets
        .iter()
        .map(|s| format!("ranges={}", encoded(&quoted_tab(&s.properties.title))))
        .collect();
    let url = format!(
        "{}/values:batchGet?{}",
        base(api, &sheet.id),
        ranges.join("&")
    );
    let answer: Batch = read(api.get(Service::Sheets, &url)?)?;
    Ok(answer
        .value_ranges
        .into_iter()
        .enumerate()
        .map(|(index, values)| WholeTab {
            title: sheet.sheets.get(index).map_or_else(
                || split_a1(&values.range).tab.unwrap_or_default(),
                |s| s.properties.title.clone(),
            ),
            values: texts(&values.values),
            range: values.range,
        })
        .collect())
}

/// What a write did.
#[derive(Debug, Serialize)]
pub struct Written {
    pub account: String,
    pub id: String,
    pub title: String,
    pub link: String,
    pub done: String,
    pub ranges: Vec<String>,
}

fn written(api: &Api, sheet: &Spreadsheet, done: String, ranges: Vec<String>) -> Written {
    Written {
        account: api.email.clone(),
        id: sheet.id.clone(),
        title: sheet.properties.title.clone(),
        link: sheet.link(),
        done,
        ranges,
    }
}

pub fn create(api: &Api, title: &str) -> Result<Written, String> {
    let body = Body::Json(json!({"properties": {"title": title}}));
    let answer = api.send(Service::Sheets, "POST", &api.host.ends.sheets, &body, None)?;
    let sheet: Spreadsheet = read(answer)?;
    Ok(written(api, &sheet, "Created".to_owned(), Vec::new()))
}

/// Rows of cells, as `--values` gives them.
pub type Rows = Vec<Vec<Value>>;

/// `--values` as JSON: an array of rows of text, numbers, booleans and nulls.
pub fn parse_rows(text: &str) -> Result<Rows, String> {
    let parsed: Value = serde_json::from_str(text)
        .map_err(|_| "--values must be JSON: an array of rows, e.g. [[\"Ada\",42]].".to_owned())?;
    let rows: Rows = serde_json::from_value(parsed).map_err(|_| {
        "--values must be an array of rows, e.g. [[\"Ada\",42]]; one row is [[\"Ada\",42]], not [\"Ada\",42]."
            .to_owned()
    })?;
    if rows.is_empty() || rows.len() > 20_000 {
        return Err("--values takes 1 to 20,000 rows.".to_owned());
    }
    let cell = |cell: &Value| match cell {
        Value::String(text) => text.chars().count() <= 50_000,
        Value::Array(_) | Value::Object(_) => false,
        _ => true,
    };
    if rows
        .iter()
        .any(|row| row.len() > 1_000 || !row.iter().all(cell))
    {
        return Err(
            "A row takes up to 1,000 cells, each text of up to 50,000 characters, a number, true, false or null."
                .to_owned(),
        );
    }
    Ok(rows)
}

/// Text that Sheets reads as a plain number, never as a formula.
fn plain_number(text: &str) -> bool {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let text = text.strip_prefix(['+', '-']).unwrap_or(text);
    let (mantissa, exponent) = match text.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => (mantissa, Some(exponent)),
        None => (text, None),
    };
    let mantissa = match mantissa.split_once('.') {
        Some((whole, part)) => {
            (digits(whole) && (part.is_empty() || digits(part)))
                || (whole.is_empty() && digits(part))
        }
        None => digits(mantissa),
    };
    mantissa
        && exponent
            .is_none_or(|exponent| digits(exponent.strip_prefix(['+', '-']).unwrap_or(exponent)))
}

/// Text that would start a formula stays text, by a leading apostrophe, unless formulas are wanted.
fn for_input(values: &[Vec<Value>], formulas: bool) -> Rows {
    values
        .iter()
        .map(|row| {
            row.iter()
                .map(|cell| match cell {
                    Value::String(text)
                        if !formulas
                            && text.starts_with(['=', '+', '-', '@'])
                            && !plain_number(text) =>
                    {
                        json!(format!("'{text}"))
                    }
                    other => other.clone(),
                })
                .collect()
        })
        .collect()
}

const fn plural(count: usize) -> &'static str {
    if count == 1 { "" } else { "s" }
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Updated {
    updated_range: Option<String>,
}

/// What the rows of a write are for.
pub struct Write<'a> {
    pub given: &'a str,
    pub tab: Option<&'a str>,
    pub values: Rows,
    pub formulas: bool,
}

pub fn write(api: &Api, wanted: &Write, range: &str) -> Result<Written, String> {
    let range = check_range(range)?;
    let sheet = spreadsheet(api, wanted.given)?;
    let tab = pick_tab(&sheet, wanted.given, wanted.tab)?;
    let range = format!("{}!{range}", quoted_tab(&tab));
    let url = values_url(api, &sheet.id, &range, "?valueInputOption=USER_ENTERED");
    let values = for_input(&wanted.values, wanted.formulas);
    let count = values.len();
    let body = Body::Json(json!({"range": range, "majorDimension": "ROWS", "values": values}));
    let answer: Updated = read(api.send(Service::Sheets, "PUT", &url, &body, None)?)?;
    Ok(written(
        api,
        &sheet,
        format!("Wrote {count} row{}", plural(count)),
        vec![answer.updated_range.unwrap_or(range)],
    ))
}

#[derive(Deserialize)]
struct Appended {
    #[serde(default)]
    updates: Updated,
}

fn append_rows(
    api: &Api,
    id: &str,
    tab: &str,
    values: &[Vec<Value>],
    input: &str,
) -> Result<Option<String>, String> {
    let url = values_url(
        api,
        id,
        &format!("{}!A1", quoted_tab(tab)),
        &format!(":append?valueInputOption={input}&insertDataOption=INSERT_ROWS"),
    );
    let body = Body::Json(json!({"majorDimension": "ROWS", "values": values}));
    let answer: Appended = read(api.send(Service::Sheets, "POST", &url, &body, None)?)?;
    Ok(answer.updates.updated_range)
}

fn update_ranges(api: &Api, id: &str, data: &[(String, Rows)]) -> Result<Vec<String>, String> {
    let url = format!("{}/values:batchUpdate", base(api, id));
    let updates: Vec<Value> = data
        .iter()
        .map(|(range, values)| json!({"range": range, "values": values}))
        .collect();
    let body = Body::Json(json!({"valueInputOption": "USER_ENTERED", "data": updates}));
    api.send(Service::Sheets, "POST", &url, &body, None)?;
    Ok(data.iter().map(|(range, _)| range.clone()).collect())
}

pub fn append(api: &Api, wanted: &Write) -> Result<Written, String> {
    let sheet = spreadsheet(api, wanted.given)?;
    let values = for_input(&wanted.values, wanted.formulas);
    let tab = pick_tab(&sheet, wanted.given, wanted.tab)?;
    let range = append_rows(api, &sheet.id, &tab, &values, "USER_ENTERED")?
        .unwrap_or_else(|| quoted_tab(&tab));
    let count = values.len();
    Ok(written(
        api,
        &sheet,
        format!("Added {count} row{}", plural(count)),
        vec![range],
    ))
}

/// Sheets takes one leading apostrophe off what is typed.
fn key_of(text: &str) -> String {
    text.strip_prefix('\'').unwrap_or(text).trim().to_owned()
}

/// Whether Sheets would show a text differently after it stored it as a number: it keeps 15 digits, and shows
/// `1e-7` as `1.00E-07`.
fn changes_as_number(text: &str) -> bool {
    if !plain_number(text) {
        return false;
    }
    if text.contains(['e', 'E']) {
        return true;
    }
    let Ok(number) = text.parse::<f64>() else {
        return false;
    };
    let rounded: f64 = format!("{number:.14e}").parse().unwrap_or(number);
    let shown = if rounded == 0.0 {
        "0".to_owned()
    } else if rounded.abs() < 1e-6 || rounded.abs() >= 1e21 {
        return true;
    } else {
        rounded.to_string()
    };
    shown != text
}

/// Sheets would store `007` as 7 and `1.10` as 1.1, so that the next upsert would not find the row.
fn needs_text(cell: &Value) -> bool {
    let text = match cell {
        Value::String(text) => text.trim().to_owned(),
        // A whole number past what is exact has lost digits already, so it is not kept as text.
        Value::Number(number) => match number.as_i64() {
            Some(n) if n.unsigned_abs() < 1 << 53 => n.to_string(),
            _ => return false,
        },
        _ => return false,
    };
    (text.len() >= 16 && text.bytes().all(|b| b.is_ascii_digit())) || changes_as_number(&text)
}

/// The key column by its exact header, else the only one that matches but for case, else by its letter.
fn key_column(header: &[String], key: &str, first: u64) -> Result<usize, String> {
    let wanted = key.trim();
    let columns = |matches: &dyn Fn(&str) -> bool| -> Vec<usize> {
        header
            .iter()
            .enumerate()
            .filter(|(_, name)| matches(name))
            .map(|(index, _)| index)
            .collect()
    };
    let exact = columns(&|name| name == wanted);
    let named = if exact.is_empty() {
        columns(&|name| name.to_lowercase() == wanted.to_lowercase())
    } else {
        exact
    };
    match named[..] {
        [only] => return Ok(only),
        [] => {}
        _ => {
            let letters: Vec<String> = named
                .iter()
                .map(|&index| column_letters(first + index as u64))
                .collect();
            return Err(format!(
                "Multiple columns match \"{key}\" ({}). Use a unique header or a column letter.",
                letters.join(", ")
            ));
        }
    }
    if (1..=3).contains(&wanted.len())
        && wanted.bytes().all(|b| b.is_ascii_alphabetic())
        && let Some(index) = column_number(wanted).checked_sub(first)
    {
        return Ok(usize::try_from(index).unwrap_or(usize::MAX));
    }
    let headers: Vec<&str> = header
        .iter()
        .map(String::as_str)
        .filter(|name| !name.is_empty())
        .collect();
    let headers = if headers.is_empty() {
        "none".to_owned()
    } else {
        headers.join(", ")
    };
    Err(format!(
        "No column \"{key}\". Use a header from row 1 ({headers}) or a column letter."
    ))
}

/// The row of the sheet that each key of the input names, refusing a key that the input or the sheet has twice.
fn matching_rows<'a>(
    keys: &'a [String],
    rows: &[Vec<Value>],
    column: usize,
    first: u64,
    key: &str,
) -> Result<BTreeMap<&'a str, Option<usize>>, String> {
    // Keys match the text that is stored; the escape of a formula applies only to what is written.
    let mut existing: BTreeMap<&str, Option<usize>> = BTreeMap::new();
    for one in keys {
        if one.is_empty() {
            return Err(format!("A row has no value in the key column {key}."));
        }
        if existing.insert(one, None).is_some() {
            return Err(format!(
                "Duplicate input key {}. Keep one input row per key; nothing changed.",
                json!(one)
            ));
        }
    }
    for (index, row) in rows.iter().enumerate().skip(1) {
        let stored = row.get(column).map_or_default(as_text);
        if let Some(found) = existing.get_mut(stored.trim()) {
            if let Some(previous) = *found {
                return Err(format!(
                    "Existing key {} matches rows {}, {}. Make that key unique in the sheet; nothing changed.",
                    json!(stored.trim()),
                    first + previous as u64,
                    first + index as u64
                ));
            }
            *found = Some(index);
        }
    }
    Ok(existing)
}

/// The rows of the input, without a header row passed along with them: that is not a row to add.
fn data_rows<'a>(values: &'a [Vec<Value>], header: &[String]) -> Vec<&'a Vec<Value>> {
    let same = |row: &[Value]| {
        !header.is_empty()
            && row.len() == header.len()
            && row
                .iter()
                .zip(header)
                .all(|(cell, name)| as_text(cell).trim() == name)
    };
    values
        .iter()
        .enumerate()
        .filter(|(index, row)| !(*index == 0 && same(row)))
        .map(|(_, row)| row)
        .collect()
}

/// Updates the row whose key matches, else adds it. Not atomic: an edit made at the same time can race. The cell of a
/// matched key is never written, so that a formula there stays.
pub fn upsert(api: &Api, wanted: &Write, key: &str) -> Result<Written, String> {
    let key = key.trim();
    if key.is_empty() || key.chars().count() > 200 {
        return Err("--key is a header from row 1 or a column letter.".to_owned());
    }
    let sheet = spreadsheet(api, wanted.given)?;
    let id = &sheet.id;
    let tab = pick_tab(&sheet, wanted.given, wanted.tab)?;
    let url = values_url(api, id, &quoted_tab(&tab), "");
    let current: Values = read(api.get(Service::Sheets, &url)?)?;
    let origin = split_a1(&current.range);
    let header: Vec<String> = current.values.first().map_or_default(|row| {
        row.iter()
            .map(|cell| as_text(cell).trim().to_owned())
            .collect()
    });
    let column = key_column(&header, key, origin.column)?;
    let rows = data_rows(&wanted.values, &header);
    let keys: Vec<String> = rows
        .iter()
        .map(|row| key_of(&row.get(column).map_or_default(as_text)))
        .collect();
    let existing = matching_rows(&keys, &current.values, column, origin.row, key)?;
    let mut updates = Vec::new();
    let mut additions: Rows = Vec::new();
    let mut new_keys: Rows = Vec::new();
    let mut keeps_text = false;
    for (row, one) in rows.iter().zip(&keys) {
        let without_key = || {
            let mut row = (*row).clone();
            if let Some(cell) = row.get_mut(column) {
                *cell = Value::Null;
            }
            row
        };
        let Some(at) = existing.get(one.as_str()).copied().flatten() else {
            let text = row.get(column).is_some_and(needs_text);
            keeps_text |= text;
            additions.push(if text { without_key() } else { (*row).clone() });
            new_keys.push(
                row.iter()
                    .enumerate()
                    .map(|(index, cell)| {
                        if index == column {
                            json!(one)
                        } else if cell.is_null() {
                            json!("")
                        } else {
                            cell.clone()
                        }
                    })
                    .collect(),
            );
            continue;
        };
        // Sheets skips null: writing the matched key again could turn a stored text id into a number.
        updates.push((
            format!(
                "{}!{}{}",
                quoted_tab(&tab),
                column_letters(origin.column),
                origin.row + at as u64
            ),
            for_input(&[without_key()], wanted.formulas),
        ));
    }
    let mut ranges = Vec::new();
    // Matched rows go first: an append can insert above rows that sit below a blank one.
    if !updates.is_empty() {
        ranges.extend(update_ranges(api, id, &updates)?);
    }
    if !additions.is_empty() {
        let new_rows = for_input(&additions, wanted.formulas);
        // Raw keeps the keys as text in every format of a column; an apostrophe could show in a plain text one.
        let added = if keeps_text {
            let added = append_rows(api, id, &tab, &new_keys, "RAW")?
                .ok_or("Google answered in a shape orcxide does not understand.")?;
            let place = split_a1(&added);
            let range = format!(
                "{}!{}{}",
                quoted_tab(&tab),
                column_letters(place.column),
                place.row
            );
            update_ranges(api, id, &[(range, new_rows)])?;
            Some(added)
        } else {
            append_rows(api, id, &tab, &new_rows, "USER_ENTERED")?
        };
        ranges.push(added.unwrap_or_else(|| quoted_tab(&tab)));
    }
    Ok(written(
        api,
        &sheet,
        format!("Updated {}, added {}", updates.len(), additions.len()),
        ranges,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_are_named_and_shown_under_their_letters() {
        let place = split_a1("'Q4''s plan'!B2:F40");
        assert_eq!(place.tab.as_deref(), Some("Q4's plan"));
        assert_eq!((place.cells, place.row, place.column), ("B2:F40", 2, 2));
        assert_eq!(column_letters(27), "AA");
        assert_eq!(column_number("aa"), 27);
        let values = vec![vec!["a|b".to_owned(), "c\nd".to_owned()], vec![]];
        assert_eq!(
            table(&values, 2, 2),
            "row | B | C\n2 | a\\|b | c ⏎ d\n3 |  | "
        );
        for range in ["A1:F50", "B2", "A:C", "1:3"] {
            check_range(range).expect(range);
        }
        for range in ["Sheet1!A1", ":", "", "A1:B2:C3", "ABCD1"] {
            check_range(range).expect_err(range);
        }
    }

    #[test]
    fn text_that_would_start_a_formula_or_lose_digits_stays_text() {
        let rows = parse_rows(r#"[["=1+1", "-5", "+a", "@x", 3, null]]"#).expect("rows");
        assert_eq!(
            for_input(&rows, false),
            [[
                json!("'=1+1"),
                json!("-5"),
                json!("'+a"),
                json!("'@x"),
                json!(3),
                json!(null)
            ]]
        );
        assert_eq!(for_input(&rows, true), rows);
        for text in ["007", "1.10", "1e5", "+5", "1234567890123456", "0.0000001"] {
            assert!(needs_text(&json!(text)), "{text}");
        }
        for cell in [json!("42"), json!("-1.5"), json!("Ada"), json!(42)] {
            assert!(!needs_text(&cell), "{cell}");
        }
        parse_rows("[\"Ada\"]").expect_err("one row, not rows");
        parse_rows("[[{}]]").expect_err("no object");
    }
}
