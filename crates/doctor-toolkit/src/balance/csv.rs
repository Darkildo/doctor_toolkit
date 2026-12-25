//! A table as CSV, for a spreadsheet program, and back.
//!
//! The first cell of the header names the table, the first column holds the
//! ids of the rows, and the heading of a column ends with its id in square
//! brackets; the rest is for people and is not read back. So the file may be
//! sorted, columns may be moved or deleted, and names may come back in
//! another encoding.
//!
//! The Russian form has semicolons and decimal commas, as Excel and
//! LibreOffice with Russian settings read it; the other one commas and
//! points. Reading takes either, and what the programs save by themselves:
//! tabs, UTF-16, groups of digits.

use super::sheet::TableView;
use super::{Change, Column, Edit, Kind, Sheet};
use crate::{Error, Result};

/// Separator and decimal sign of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Style {
    pub separator: char,
    pub decimal: char,
}

impl Style {
    pub const RUSSIAN: Self = Self {
        separator: ';',
        decimal: ',',
    };
    pub const ENGLISH: Self = Self {
        separator: ',',
        decimal: '.',
    };

    /// What a spreadsheet program with settings of this language opens.
    pub fn of(lang: &str) -> Self {
        match lang {
            "ru" => Self::RUSSIAN,
            _ => Self::ENGLISH,
        }
    }
}

/// What to write.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Options<'a> {
    pub style: Style,
    /// Language of the headings and the names.
    pub lang: &'a str,
    /// A column with the number of the game after every one.
    pub originals: bool,
    /// Only the rows with a change.
    pub changed_only: bool,
}

const TABLE: &str = "[table:";

fn quoted(text: &str, separator: char) -> String {
    if text.contains([separator, '"', '\n', '\r']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.to_owned()
    }
}

/// The table as a file: UTF-8 with a byte order mark, without which Excel
/// takes the names for another encoding.
pub fn write(view: &TableView, options: &Options<'_>) -> Vec<u8> {
    let (style, lang) = (options.style, options.lang);
    let ru = lang == "ru";
    let number = |text: String| match style.decimal {
        '.' => text,
        sign => text.replace('.', &sign.to_string()),
    };
    // Two points stand between the numbers of a cell that holds several.
    let span = |span: super::Span, column: &Column| match span.single() {
        Some(v) => number(column.format(v)),
        None => format!(
            "{}..{}",
            number(column.format(span.min)),
            number(column.format(span.max))
        ),
    };
    let mut lines: Vec<Vec<String>> = Vec::new();
    let mut head = vec![
        format!("{TABLE}{}]", view.table.id),
        (if ru { "Название" } else { "Name" }).to_owned(),
        (if ru { "Группа" } else { "Group" }).to_owned(),
    ];
    let shown: Vec<usize> = (0..view.table.columns.len())
        .filter(|&c| view.rows.iter().any(|r| *r.cell(c) != super::Cell::Empty))
        .collect();
    for &c in &shown {
        let column = &view.table.columns[c];
        head.push(match column.editable() {
            true => format!("{} [{}]", column.heading(lang), column.id),
            false => column.heading(lang),
        });
        if options.originals && column.editable() {
            head.push(format!(
                "{}{}",
                if ru { "В игре: " } else { "In the game: " },
                column.title.get(lang)
            ));
        }
    }
    lines.push(head);
    for row in &view.rows {
        if options.changed_only && !row.changed() {
            continue;
        }
        let group = row
            .group
            .as_deref()
            .and_then(|g| view.table.group_title(g, lang))
            .unwrap_or_default();
        let mut line = vec![row.id.clone(), row.name.clone(), group.to_owned()];
        for &c in &shown {
            let column = &view.table.columns[c];
            let cell = row.cell(c);
            line.push(match cell.number() {
                Some(n) => span(n.now(), column),
                None => cell.text(column),
            });
            if options.originals && column.editable() {
                let original = cell.number().and_then(super::Number::original);
                line.push(original.map_or_else(String::new, |o| span(o, column)));
            }
        }
        lines.push(line);
    }
    let mut out = String::from("\u{feff}");
    for line in lines {
        let cells: Vec<String> = line.iter().map(|c| quoted(c, style.separator)).collect();
        out += &cells.join(&style.separator.to_string());
        out += "\r\n";
    }
    out.into_bytes()
}

/// What a file asks for.
#[derive(Debug, Clone, PartialEq)]
pub struct Import {
    pub table: String,
    /// Only the cells whose number is not there already.
    pub edits: Vec<Edit>,
    /// Rows and columns of the file the table does not have.
    pub skipped: Vec<String>,
}

fn decode(data: &[u8]) -> String {
    let wide = |of: fn([u8; 2]) -> u16| {
        let words: Vec<u16> = data[2..]
            .chunks_exact(2)
            .map(|c| of([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&words)
    };
    match data {
        [0xFF, 0xFE, ..] => wide(u16::from_le_bytes),
        [0xFE, 0xFF, ..] => wide(u16::from_be_bytes),
        // Names in a one-byte encoding come out damaged: only ids and
        // numbers are read.
        _ => String::from_utf8_lossy(data)
            .trim_start_matches('\u{feff}')
            .to_owned(),
    }
}

fn records(text: &str, separator: char) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    let (mut line, mut cell) = (Vec::new(), String::new());
    let mut inside = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if inside && chars.peek() == Some(&'"') => {
                chars.next();
                cell.push('"');
            }
            '"' if inside => inside = false,
            '"' if cell.is_empty() => inside = true,
            _ if inside => cell.push(c),
            '\r' => {}
            '\n' => {
                line.push(std::mem::take(&mut cell));
                out.push(std::mem::take(&mut line));
            }
            _ if c == separator => line.push(std::mem::take(&mut cell)),
            _ => cell.push(c),
        }
    }
    if !cell.is_empty() || !line.is_empty() {
        line.push(cell);
        out.push(line);
    }
    out.retain(|l| l.iter().any(|c| !c.trim().is_empty()));
    out
}

/// The id at the end of a heading: `Damage, hp [damage]`.
fn id_of(heading: &str) -> Option<&str> {
    let (_, id) = heading.trim().strip_suffix(']')?.rsplit_once('[')?;
    (!id.is_empty() && !id.contains([' ', ':'])).then_some(id)
}

/// A number as a spreadsheet program may have written it. With a semicolon
/// or a tab between the cells a comma is the decimal sign; between commas a
/// comma inside a number divides groups of three digits, or is the sign.
pub fn parse_number(text: &str, separator: char) -> std::result::Result<f64, String> {
    let plain: String = text
        .trim()
        .chars()
        .filter(|c| !matches!(c, ' ' | '\u{a0}' | '\u{202f}' | '\''))
        .collect();
    let bad = || format!("`{}` is not a number", text.trim());
    match plain.to_lowercase().as_str() {
        "true" | "yes" | "истина" | "да" => return Ok(1.0),
        "false" | "no" | "ложь" | "нет" => return Ok(0.0),
        _ => {}
    }
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let date = || {
        format!(
            "`{}` looks like a date: the spreadsheet program changed the number",
            text.trim()
        )
    };
    let parts: Vec<&str> = plain.split(['.', '-', '/', ':']).collect();
    if parts.len() == 3 && parts.iter().all(|p| digits(p) && p.len() <= 4) {
        return Err(date());
    }
    if plain
        .chars()
        .any(|c| c.is_alphabetic() && !matches!(c, 'e' | 'E'))
    {
        return Err(match plain.starts_with(|c: char| c.is_ascii_digit()) {
            true => date(),
            false => bad(),
        });
    }
    let commas = plain.matches(',').count();
    let points = plain.matches('.').count();
    let grouped = |sign: char| {
        let body = plain.trim_start_matches(['-', '+']);
        let mut parts = body.split(sign);
        parts.next().is_some_and(|p| digits(p) && p.len() <= 3)
            && parts.all(|p| digits(p) && p.len() == 3)
    };
    let normal = match (commas, points) {
        (0, 0 | 1) => plain,
        // Both: the last one is the decimal sign.
        (_, 1..) if commas > 0 => {
            if plain.rfind(',') > plain.rfind('.') {
                plain.replace('.', "").replace(',', ".")
            } else {
                plain.replace(',', "")
            }
        }
        (1, 0) if separator == ',' && grouped(',') => plain.replace(',', ""),
        (1, 0) => plain.replace(',', "."),
        (_, 0) if grouped(',') => plain.replace(',', ""),
        (0, _) if grouped('.') => plain.replace('.', ""),
        _ => return Err(bad()),
    };
    normal
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .ok_or_else(bad)
}

/// Reads a file made by [`write`], or edited in a spreadsheet program: what
/// it changes against the numbers `sheet` has now. An empty cell changes
/// nothing. A cell that is not a number refuses the file.
pub fn read(sheet: &Sheet, data: &[u8]) -> Result<Import> {
    let text = decode(data);
    let bad = |what: String| Error::InvalidArgument(format!("the file was not read: {what}"));
    let (separator, lines) = [';', ',', '\t']
        .into_iter()
        .map(|separator| (separator, records(&text, separator)))
        .filter(|(_, lines)| {
            lines
                .first()
                .and_then(|l| l.first())
                .is_some_and(|c| c.trim().starts_with(TABLE) && c.trim().ends_with(']'))
        })
        .max_by_key(|(_, lines)| lines[0].len())
        .ok_or_else(|| {
            bad(format!(
                "its first cell is not `{TABLE}…]`; export the table first and edit that file"
            ))
        })?;
    let head = &lines[0];
    let id = head[0]
        .trim()
        .trim_start_matches(TABLE)
        .trim_end_matches(']');
    let view = sheet.table(id, "en")?;
    let mut skipped = Vec::new();
    let mut columns: Vec<(usize, &'static Column)> = Vec::new();
    for (i, heading) in head.iter().enumerate().skip(1) {
        let Some(id) = id_of(heading) else { continue };
        match view.table.column(id) {
            Some(c) if c.editable() => {
                if columns.iter().any(|(_, known)| known.id == c.id) {
                    return Err(bad(format!("column {id} is there twice")));
                }
                columns.push((i, c));
            }
            _ => skipped.push(format!("column {id}")),
        }
    }
    if columns.is_empty() {
        return Err(bad(
            "no heading ends with the id of a column in square brackets".into(),
        ));
    }
    let mut problems: Vec<String> = Vec::new();
    let mut edits = Vec::new();
    for line in &lines[1..] {
        let row = line[0].trim();
        if row.is_empty() {
            continue;
        }
        if view.row(row).is_none() {
            skipped.push(format!("row {row}"));
            continue;
        }
        for (i, column) in &columns {
            let text = line.get(*i).map_or("", |c| c.trim());
            if text.is_empty() {
                continue;
            }
            let Some((cell, _)) = view.cell(row, &column.id) else {
                continue;
            };
            let at = format!("{row}, {}", column.id);
            let Some(number) = cell.number() else {
                problems.push(format!("{at}: there is no number to change"));
                continue;
            };
            // Several numbers, as they were written.
            if let Some((a, b)) = text.split_once("..") {
                let now = number.now();
                let same = |text: &str, v: f64| {
                    parse_number(text, separator).is_ok_and(|p| column.same(p, v))
                };
                if !(same(a, now.min) && same(b, now.max)) {
                    problems.push(format!(
                        "{at}: `{text}` stands for several numbers; write one for all of them"
                    ));
                }
                continue;
            }
            match parse_number(text, separator) {
                Ok(v) => {
                    let v = match column.kind {
                        Kind::Float => f64::from(v as f32),
                        _ => v,
                    };
                    if number.values.iter().any(|one| !column.same(one.now, v)) {
                        edits.push(Edit {
                            table: view.table.id.clone(),
                            row: row.to_ascii_lowercase(),
                            column: column.id.clone(),
                            change: Change::Set(v),
                        });
                    }
                }
                Err(e) => problems.push(format!("{at}: {e}")),
            }
        }
    }
    if !problems.is_empty() {
        const SHOWN: usize = 8;
        let more = problems.len().saturating_sub(SHOWN);
        problems.truncate(SHOWN);
        if more > 0 {
            problems.push(format!("and {more} more"));
        }
        return Err(bad(problems.join("; ")));
    }
    Ok(Import {
        table: view.table.id.clone(),
        edits,
        skipped,
    })
}
