//! Page flows in, document blocks out, Markdown from those.
//!
//! [`pdf_text`] segments a single page: paragraphs, headings, tables. This
//! module puts the pages together into one document. Four things happen here
//! that a page cannot do on its own:
//!
//! * running headers, footers and page numbers are dropped (`pdf_text` sees
//!   them as ordinary text, and they would otherwise end up in the middle of
//!   the prose);
//! * a paragraph that runs over a page break is joined back into one — the
//!   page splitter cannot know that the last line of one page and the first
//!   line of the next are one sentence;
//! * a table that continues on the next page is joined to the one before it,
//!   and a repeated header row is dropped;
//! * headings get their level from the document, not from one page: the
//!   document's own numbering wins over glyph size, sizes map to levels
//!   consistently, and a level is never skipped (a heading is at most one
//!   level deeper than the heading before it).

use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use pdf_text::entry::{Flow, Line, Run, RunType, TableRun, Word};

use crate::{Options, PageBreak};

/// Where a page boundary falls inside a block that was merged across it.
#[derive(Debug)]
struct Seam {
    /// Byte offset in [`Block::text`] where the next page's text starts.
    at: usize,
    /// The page number that starts there.
    page: usize,
}

#[derive(Debug)]
pub(crate) enum Kind {
    Para,
    Heading {
        /// Median glyph height of the heading, the size class it belongs to.
        size: f32,
        /// Depth of its leading numbering (`1.2` → 2), when it has any.
        numbered: Option<u8>,
        /// 1-based Markdown level, assigned by [`grade_headings`].
        level: u8,
    },
    Table(TableBlock),
}

#[derive(Debug)]
pub(crate) struct TableBlock {
    pub(crate) columns: usize,
    pub(crate) rows: Vec<Vec<String>>,
}

#[derive(Debug)]
pub(crate) struct Block {
    pub(crate) kind: Kind,
    /// Text of a paragraph or heading; empty for a table.
    pub(crate) text: String,
    /// Page the block starts on (1-based, as the caller numbers pages).
    pub(crate) page: usize,
    /// Page the block ends on; greater than `page` once it spans a break.
    pub(crate) end_page: usize,
    seams: Vec<Seam>,
    /// Bottom of the last line, in page units: the vertical gap to the next
    /// run is what tells a wrapped heading from two headings.
    last_y: f32,
}

/// The Markdown for a run of pages numbered `first_page += 1`.
pub(crate) fn flows_to_markdown(pages: &[Flow], options: &Options) -> String {
    let numbered: Vec<(usize, &Flow)> = pages
        .iter()
        .enumerate()
        .map(|(i, flow)| (options.first_page + i, flow))
        .collect();
    let blocks = build(&numbered, options);
    let numbers: Vec<usize> = numbered.iter().map(|(nr, _)| *nr).collect();
    render(&blocks, &numbers, options)
}

/// Assemble the document: per-page blocks, then page joins, then headings.
pub(crate) fn build(pages: &[(usize, &Flow)], options: &Options) -> Vec<Block> {
    let furniture = Furniture::detect(pages);
    let mut blocks = Vec::new();
    for (nr, flow) in pages {
        let filter = furniture.page_filter(flow);
        blocks.extend(page_blocks(flow, *nr, &filter, options));
    }
    if options.merge_pages {
        merge_across_pages(&mut blocks, options);
    }
    grade_headings(&mut blocks, body_height(pages), options);
    blocks
}

// ---------------------------------------------------------------- page → blocks

fn page_blocks(flow: &Flow, page: usize, filter: &PageFilter, options: &Options) -> Vec<Block> {
    let pitch = page_pitch(flow);
    let mut out: Vec<Block> = Vec::new();
    let mut cur: Option<Block> = None;

    for run in &flow.runs {
        match &run.kind {
            RunType::Cell => {}
            RunType::Table(table) => {
                flush(&mut cur, &mut out);
                let rows = table_rows(table, filter);
                if rows.len() < 2 || table.columns < 2 {
                    // The line splitter calls anything with wide gaps a
                    // table; that includes formulas and stray lines, which
                    // render better as text. A real table needs a second row
                    // and a second column.
                    let text = table_text(table, filter);
                    if !text.is_empty() {
                        out.push(plain(text, page));
                    }
                } else {
                    out.push(Block {
                        kind: Kind::Table(TableBlock {
                            columns: table.columns,
                            rows,
                        }),
                        text: String::new(),
                        page,
                        end_page: page,
                        seams: vec![],
                        last_y: 0.0,
                    });
                }
            }
            RunType::Header => {
                let lines = kept_lines(run, filter);
                let text = lines_text(&lines, options);
                if text.is_empty() {
                    continue;
                }
                let size = median_height(run);
                let (first_y, last_y) = ends(&lines);
                // A heading wrapped over two lines arrives as two runs; they
                // are one heading when the gap between them is the line pitch.
                if let Some(b) = cur.as_mut() {
                    if let Kind::Heading { size: prev, .. } = b.kind {
                        if same_size(prev, size)
                            && !closes(&b.text)
                            && pitch > 0.0
                            && (first_y - b.last_y).abs() <= 1.35 * pitch
                        {
                            append(&mut b.text, &text, options.dehyphenate);
                            b.last_y = last_y;
                            b.end_page = page;
                            continue;
                        }
                    }
                }
                flush(&mut cur, &mut out);
                cur = Some(Block {
                    kind: Kind::Heading {
                        size,
                        numbered: None,
                        level: 1,
                    },
                    text,
                    page,
                    end_page: page,
                    seams: vec![],
                    last_y,
                });
            }
            RunType::Paragraph | RunType::ParagraphContinuation => {
                let lines = kept_lines(run, filter);
                let text = lines_text(&lines, options);
                if text.is_empty() {
                    continue;
                }
                let (_, last_y) = ends(&lines);
                let continuation = matches!(run.kind, RunType::ParagraphContinuation);
                if let Some(b) = cur.as_mut() {
                    if continuation && matches!(b.kind, Kind::Para) {
                        append(&mut b.text, &text, options.dehyphenate);
                        b.last_y = last_y;
                        b.end_page = page;
                        continue;
                    }
                }
                flush(&mut cur, &mut out);
                cur = Some(Block {
                    kind: Kind::Para,
                    text,
                    page,
                    end_page: page,
                    seams: vec![],
                    last_y,
                });
            }
        }
    }
    flush(&mut cur, &mut out);
    out
}

fn plain(text: String, page: usize) -> Block {
    Block {
        kind: Kind::Para,
        text,
        page,
        end_page: page,
        seams: vec![],
        last_y: 0.0,
    }
}

fn flush(cur: &mut Option<Block>, out: &mut Vec<Block>) {
    if let Some(block) = cur.take() {
        out.push(block);
    }
}

/// The run's lines that hold real text, with any running header or footer
/// cut out of them, each with its line (for its vertical position).
fn kept_lines<'a>(run: &'a Run, filter: &PageFilter) -> Vec<(&'a Line, String)> {
    run.lines
        .iter()
        .filter_map(|line| filter.clean(line).map(|text| (line, text)))
        .collect()
}

fn ends(lines: &[(&Line, String)]) -> (f32, f32) {
    match (lines.first(), lines.last()) {
        (Some(first), Some(last)) => (line_y(first.0), line_y(last.0)),
        _ => (0.0, 0.0),
    }
}

fn line_y(line: &Line) -> f32 {
    line.words.first().map(|w| w.rect.y).unwrap_or(0.0)
}

fn same_size(a: f32, b: f32) -> bool {
    (a - b).abs() <= 0.04 * a.max(b).max(0.001)
}

/// The page's line pitch: the median distance between consecutive lines.
fn page_pitch(flow: &Flow) -> f32 {
    let ys: Vec<f32> = flow
        .runs
        .iter()
        .flat_map(|run| run.lines.iter())
        .map(line_y)
        .collect();
    let mut gaps: Vec<f32> = ys
        .windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .filter(|g| *g > 0.0)
        .collect();
    if gaps.is_empty() {
        return 0.0;
    }
    gaps.sort_by(|a, b| a.partial_cmp(b).unwrap());
    gaps[gaps.len() / 2]
}

/// A run's text: its lines joined, line-end hyphenation undone.
fn lines_text(lines: &[(&Line, String)], options: &Options) -> String {
    let mut s = String::new();
    for (_, text) in lines {
        append(&mut s, text, options.dehyphenate);
    }
    s
}

/// How [`append`] joined the text.
enum Joined {
    /// The text was empty, or the piece was empty: nothing was added.
    None,
    /// A space was added between the two.
    Space,
    /// The trailing hyphen was dropped and the word continued.
    Hyphen,
}

fn append(text: &mut String, next: &str, dehyphenate: bool) -> Joined {
    let next = next.trim();
    if next.is_empty() {
        return Joined::None;
    }
    if text.is_empty() {
        text.push_str(next);
        return Joined::None;
    }
    if dehyphenate && ends_with_hyphenation(text) && next.starts_with(|c: char| c.is_lowercase()) {
        text.pop();
        text.push_str(next);
        return Joined::Hyphen;
    }
    text.push(' ');
    text.push_str(next);
    Joined::Space
}

pub(crate) fn ends_with_hyphenation(s: &str) -> bool {
    // A hyphen inside a line ("well- known") is not hyphenation, and a line
    // ending in "--" is a dash; a single trailing hyphen after a lowercase
    // letter is.
    if !s.ends_with('-') || s.ends_with("--") {
        return false;
    }
    let before = s[..s.len() - 1].chars().next_back();
    matches!(before, Some(c) if c.is_lowercase())
}

pub(crate) fn words_text(words: &[Word]) -> String {
    let mut s = String::new();
    for word in words {
        let text = word.text.trim();
        if text.is_empty() {
            continue;
        }
        if !s.is_empty() {
            s.push(' ');
        }
        s.push_str(text);
    }
    s
}

// ------------------------------------------------------- merging across pages

fn merge_across_pages(blocks: &mut Vec<Block>, options: &Options) {
    let mut i = 0;
    while i + 1 < blocks.len() {
        // Only a break in the middle of the text is worth undoing: a page
        // that is empty between the two is a real break (a chapter end, a
        // full-page figure), not a continuation.
        let adjacent = blocks[i + 1].page == blocks[i].end_page + 1;
        if adjacent && try_merge(blocks, i, options) {
            blocks.remove(i + 1);
        } else {
            i += 1;
        }
    }
}

/// Join block `i` with block `i + 1` if they are one paragraph, heading or
/// table cut in two by a page break. `blocks.remove(i + 1)` follows a `true`.
fn try_merge(blocks: &mut [Block], i: usize, options: &Options) -> bool {
    let (head, tail) = blocks.split_at_mut(i + 1);
    let a = &mut head[i];
    let b = &tail[0];
    match (&mut a.kind, &b.kind) {
        (Kind::Para, Kind::Para) => {
            // "ends with a letter" is what a sentence cut by a page break
            // looks like. A line ending in a full stop, a colon (a list may
            // follow), a digit (a list item, a table row) or a bracket is a
            // real end.
            if !open(&a.text) || starts_item(&b.text) {
                return false;
            }
            let at = a.text.len();
            match append(&mut a.text, &b.text, options.dehyphenate) {
                Joined::Space => a.seams.push(Seam { at, page: b.page }),
                // Inside a word: the text is one word now, so there is no
                // place to put a page mark that would not split it.
                Joined::Hyphen => {}
                Joined::None => return false,
            }
            a.end_page = b.end_page;
            true
        }
        (Kind::Heading { size: a_size, .. }, Kind::Heading { size: b_size, .. }) => {
            if !same_size(*a_size, *b_size) {
                return false;
            }
            let continues =
                a.text.ends_with('-') || a.text.trim_end().ends_with(',') || starts_lower(&b.text);
            if !continues {
                return false;
            }
            let at = a.text.len();
            match append(&mut a.text, &b.text, options.dehyphenate) {
                Joined::Space => a.seams.push(Seam { at, page: b.page }),
                Joined::Hyphen | Joined::None => {}
            }
            a.end_page = b.end_page;
            true
        }
        (Kind::Table(a_table), Kind::Table(b_table)) => {
            if a_table.columns != b_table.columns {
                return false;
            }
            let mut rows = b_table.rows.clone();
            // A table that continues on the next page usually repeats its
            // header row.
            if !rows.is_empty() && rows.first() == a_table.rows.first() {
                rows.remove(0);
            }
            a_table.rows.extend(rows);
            a.end_page = b.end_page;
            true
        }
        _ => false,
    }
}

/// Whether a paragraph's text is cut off rather than ended.
fn open(text: &str) -> bool {
    match text.trim_end().chars().next_back() {
        Some(c) => c.is_alphabetic() || matches!(c, ',' | ';' | '-'),
        None => false,
    }
}

fn closes(text: &str) -> bool {
    !open(text)
}

fn starts_lower(text: &str) -> bool {
    text.trim_start().starts_with(|c: char| c.is_lowercase())
}

/// Whether the text starts something that never continues the paragraph
/// before it: a bullet, a list number, a quote.
fn starts_item(text: &str) -> bool {
    let t = text.trim_start();
    if t.starts_with(['•', '·', '▪', '◦', '–', '—', '>', '|']) {
        return true;
    }
    if t.starts_with("- ") || t.starts_with("* ") {
        return true;
    }
    let digits = t.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 && digits <= 3 {
        let rest = &t[digits..];
        if rest.starts_with(". ") || rest.starts_with(')') {
            return true;
        }
    }
    if let Some(rest) = t.strip_prefix('(') {
        let mut chars = rest.chars();
        if let Some(first) = chars.next() {
            if first.is_alphanumeric() && chars.next() == Some(')') {
                return true;
            }
        }
    }
    false
}

// ------------------------------------------------------------------- headings

fn grade_headings(blocks: &mut [Block], body: f32, options: &Options) {
    // The shallowest numbering in the document becomes level 1, so a
    // document whose sections are all "4.3 …" does not start at level 2.
    let mut min_depth = u8::MAX;
    for block in blocks.iter_mut() {
        if !matches!(block.kind, Kind::Heading { .. }) {
            continue;
        }
        if !heading_like(&block.text) {
            block.kind = Kind::Para;
            continue;
        }
        if let Kind::Heading {
            numbered, level, ..
        } = &mut block.kind
        {
            *level = 1;
            *numbered = numbering(&block.text);
            if let Some(depth) = *numbered {
                min_depth = min_depth.min(depth);
            }
        }
    }

    let mut prev = 0u8;
    // A size seen before keeps the level it was given: glyph heights jitter
    // (10.0 vs 10.4) and must not change the level of a heading.
    let mut classes: Vec<(f32, u8)> = Vec::new();
    for block in blocks.iter_mut() {
        let Kind::Heading {
            size,
            numbered,
            level,
        } = &mut block.kind
        else {
            continue;
        };
        let mut lvl = match *numbered {
            Some(depth) => depth.saturating_sub(min_depth) + 1,
            None => classes
                .iter()
                .find(|(s, _)| same_size(*s, *size))
                .map(|(_, level)| *level)
                .unwrap_or_else(|| size_level(*size, body)),
        };
        // A heading set smaller than one before it is not a sibling of that
        // one: it sits inside it. This is what keeps a chapter's numbered
        // list ("1. How do current operations work?") from turning into a
        // second chapter, and what nests a chapter under its part.
        if let Some((_, outer)) = classes.iter().rev().find(|(s, _)| *s > *size * 1.05) {
            lvl = lvl.max(outer + 1);
        }
        // Never skip a level: "2" under "1" is fine, "3" under "1" is a
        // missed heading, not a deeper one.
        if prev > 0 && lvl > prev + 1 {
            lvl = prev + 1;
        }
        lvl = lvl.clamp(1, options.max_heading_level.max(1));
        *level = lvl;
        classes.push((*size, lvl));
        prev = lvl;
    }
}

/// Whether a `RunType::Header` really is a heading. The extractor marks every
/// line set entirely in one bold font as a header, which includes bold
/// sentences and bullets.
fn heading_like(text: &str) -> bool {
    let t = text.trim();
    if t.is_empty() {
        return false;
    }
    let words = t.split_whitespace().count();
    if words > 20 || t.chars().count() > 160 {
        return false;
    }
    if t.starts_with(['•', '·', '▪', '◦', '-', '*', '|']) {
        return false;
    }
    if t.ends_with(',') || t.ends_with(';') {
        return false;
    }
    // A bold sentence, not a title over it.
    if words > 10 && t.ends_with('.') {
        return false;
    }
    // A whole sentence set large is a pull quote, not a section title; a
    // heading that is numbered ("4.3 …") may of course end in a full stop.
    if words > 6 && t.ends_with('.') && numbering(t).is_none() {
        return false;
    }
    if words > 8 && t.contains(". ") {
        return false;
    }
    true
}

fn size_level(size: f32, body: f32) -> u8 {
    if body <= 0.0 || !size.is_finite() || size <= 0.0 {
        return 1;
    }
    let ratio = size / body;
    if ratio >= 1.7 {
        1
    } else if ratio >= 1.3 {
        2
    } else if ratio >= 1.1 {
        3
    } else {
        4
    }
}

/// The depth of a heading's own numbering: `1.2 Title` → 2, `Chapter 4` → 2,
/// `Part II` → 1. `None` when the heading is not numbered.
fn numbering(text: &str) -> Option<u8> {
    let t = text.trim_start();
    if t.is_empty() {
        return None;
    }
    let lower = t.to_ascii_lowercase();
    for (word, depth) in [
        // Relative ranks, so that a document using several schemes lines up:
        // "Part II" holds "Chapter 4", which holds "4.3". A document that
        // uses only one of them starts at level 1 all the same, because the
        // shallowest numbering in the document becomes level 1.
        ("part", 0u8),
        ("book", 0),
        ("volume", 0),
        ("chapter", 1),
        ("appendix", 1),
        ("annex", 1),
        ("section", 2),
    ] {
        let Some(rest) = lower.strip_prefix(word) else {
            continue;
        };
        if !rest.starts_with(' ') && !rest.starts_with(':') {
            continue;
        }
        let rest = rest.trim_start_matches([':', ' ']);
        let len = designator_len(rest)?;
        let after = rest[len..]
            .trim_start_matches(['.', ':', ')', ','])
            .trim_start_matches(['-', '–', '—'])
            .trim_start();
        if after.is_empty() || starts_upper(after) {
            return Some(depth);
        }
        return None;
    }
    // Dotted arabic numbering: 1, 1.2, 1.2.3, with an optional trailing `.`
    // or `)`.
    let b = t.as_bytes();
    let mut i = 0;
    while i < b.len() && i < 3 && b[i].is_ascii_digit() {
        i += 1;
    }
    if i == 0 {
        return None;
    }
    let mut depth = 1u8;
    while i + 1 < b.len() && b[i] == b'.' && b[i + 1].is_ascii_digit() {
        i += 1;
        let start = i;
        while i < b.len() && i - start < 3 && b[i].is_ascii_digit() {
            i += 1;
        }
        depth += 1;
        if depth > 6 {
            return None;
        }
    }
    if i < b.len() && (b[i] == b'.' || b[i] == b')') {
        i += 1;
    }
    if i >= b.len() || !b[i].is_ascii_whitespace() {
        return None;
    }
    let rest = t[i..].trim_start();
    if rest.is_empty() || !starts_upper(rest) {
        return None;
    }
    Some(depth)
}

/// Byte length of a leading designator: digits, a roman numeral or a letter.
fn designator_len(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() && (b[i].is_ascii_digit() || b[i].is_ascii_alphabetic() || b[i] == b'.') {
        i += 1;
        if i > 12 {
            return None;
        }
    }
    if i == 0 {
        return None;
    }
    // A designator is a number, or up to four letters (roman, "IV").
    let d = &s[..i];
    let letters = d.chars().filter(|c| c.is_alphabetic()).count();
    if letters > 4 {
        return None;
    }
    if i < b.len() && !b[i].is_ascii_whitespace() {
        return None;
    }
    Some(i)
}

fn starts_upper(text: &str) -> bool {
    text.chars()
        .next()
        .is_some_and(|c| c.is_uppercase() || c.is_ascii_digit())
}

// -------------------------------------------------- headers, footers, numbers

/// Lines repeated on page after page — a running title, a chapter name, a
/// footer — plus bare page numbers in the margin. Only what is repeated (or
/// is a bare number at the edge) is dropped, so a page whose first line is
/// real prose keeps it: prose does not repeat from page to page.
#[derive(Debug)]
struct Furniture {
    /// Fingerprints of the lines that repeat.
    texts: HashSet<String>,
    /// One real spelling per repeated fingerprint, longest first. Dropping a
    /// line that is nothing but furniture is not always enough: an extractor
    /// sometimes reads the header into the line below it, and then the header
    /// has to be cut out of the middle of a real line.
    full: Vec<String>,
    /// Whether the margin holds bare page numbers.
    numbers: bool,
}

/// A repeated line shorter than this is only ever dropped whole: a header is
/// long, and cutting a short repeat out of a line would eat ordinary prose.
const CUT_MIN: usize = 12;

impl Furniture {
    fn detect(pages: &[(usize, &Flow)]) -> Furniture {
        let mut texts = HashSet::new();
        let mut full: Vec<String> = vec![];
        let mut numbers = false;
        if pages.len() < 3 {
            return Furniture {
                texts,
                full,
                numbers,
            };
        }
        // Every line of every page, not only the edges: an extractor
        // sometimes reads a figure or a caption before the running header,
        // which pushes the header a few lines into the page.
        let mut votes: HashMap<String, usize> = HashMap::new();
        let mut edge_votes: HashMap<String, usize> = HashMap::new();
        let mut spellings: HashMap<String, Vec<String>> = HashMap::new();
        for (_, flow) in pages {
            let lines = flow_lines(flow);
            let edges: HashSet<i64> = edge_lines(&lines).iter().map(|l| y_key(l)).collect();
            let mut seen: HashSet<String> = HashSet::new();
            let mut seen_at_edge: HashSet<String> = HashSet::new();
            for line in &lines {
                let raw = line_text(line);
                let normalized = normalize(&raw);
                if normalized.is_empty() {
                    continue;
                }
                if is_page_number(&normalized) {
                    if edges.contains(&y_key(line)) {
                        numbers = true;
                    }
                    continue;
                }
                let canonical = strip_page_prefix(&normalized);
                if canonical.chars().count() > 120 {
                    continue;
                }
                let key = fingerprint(&canonical);
                // Every spelling of the line, so that the longest one can be
                // cut out of a real line later — the longest that is the same
                // line, not a paragraph that merely starts like it.
                spellings
                    .entry(key.clone())
                    .or_default()
                    .push(raw.trim().to_string());
                if edges.contains(&y_key(line)) {
                    seen_at_edge.insert(key.clone());
                }
                seen.insert(key);
            }
            for key in seen {
                *votes.entry(key).or_default() += 1;
            }
            for key in seen_at_edge {
                *edge_votes.entry(key).or_default() += 1;
            }
        }
        if pages.len() >= 4 {
            // A fifth of the pages: a run of pages that share a header, and
            // nothing a sentence of prose ever does.
            let need = pages.len().div_ceil(5);
            let need = need.max(3);
            for (key, count) in votes {
                // A running head need not be on a fifth of the pages: an
                // extractor may hand it to us as a line of its own on some
                // pages only. What does arrive has to sit in the margin, and
                // a line repeated there is a running head whatever the count.
                let at_edge = edge_votes.get(&key).copied().unwrap_or(0);
                let margin = at_edge >= 3 && at_edge * 2 > count;
                if count < need && !margin {
                    continue;
                }
                if let Some(rows) = spellings.get(&key) {
                    // The spelling that recurs is the head itself; a paragraph
                    // that happens to start with it shares the fingerprint but
                    // occurs once. Cutting *that* out of a line would eat the
                    // prose, and cutting a one-off short variant would leave a
                    // tail behind, so the yardstick is the length of the
                    // spelling that recurs, and only near-lengths of it are
                    // cut: the head varies by a page number or a dash.
                    let mut counts: HashMap<&str, usize> = HashMap::new();
                    for row in rows {
                        *counts.entry(row.as_str()).or_default() += 1;
                    }
                    let mode = counts
                        .iter()
                        .max_by_key(|(text, count)| (**count, text.chars().count()))
                        .map(|(text, _)| *text)
                        .unwrap_or_default();
                    let limit = mode.chars().count() * 5 / 4 + 8;
                    let pick = rows
                        .iter()
                        .filter(|row| row.chars().count() <= limit)
                        .max_by_key(|row| row.chars().count());
                    if let Some(raw) = pick {
                        if raw.chars().count() >= CUT_MIN {
                            full.push(raw.clone());
                        }
                    }
                }
                texts.insert(key);
            }
            full.sort_by_key(|line| std::cmp::Reverse(line.chars().count()));
        }
        Furniture {
            texts,
            full,
            numbers,
        }
    }

    /// `text` with every repeated line it contains cut out of it; `None` when
    /// nothing but furniture is left, that is, when the text was a running
    /// header, a footer or a page number.
    fn scrub(&self, text: &str) -> Option<String> {
        let mut text = text.trim().to_string();
        let mut cut = false;
        for _ in 0..8 {
            let mut changed = false;
            for candidate in &self.full {
                if let Some(rest) = cut_once(&text, candidate) {
                    text = rest;
                    cut = true;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        if text.is_empty() {
            return None;
        }
        // A repeated line the cut list cannot reach is dropped whole, but only
        // when nothing was cut (an extractor that reads the running header into
        // the line below it must not cost us the prose that follows) and only
        // when it is long enough to be a running head: a short line repeated at
        // the top of every page is as likely a title ("Problem 1", "Chapter 4")
        // as furniture, and losing a title costs more than keeping a head.
        if !cut
            && text.chars().count() >= CUT_MIN
            && self
                .texts
                .contains(&fingerprint(&strip_page_prefix(&normalize(&text))))
        {
            return None;
        }
        // The number that sat beside a footer whose text was cut away.
        if cut && is_page_number(&normalize(&text)) {
            return None;
        }
        Some(text)
    }
}

/// `hay` with the first occurrence of `needle` removed, compared without
/// regard to case (the extractor sometimes sets a running title in small
/// caps on some pages), and the space it leaves behind tidied up.
fn cut_once(hay: &str, needle: &str) -> Option<String> {
    let (start, end) = find_ci(hay, needle)?;
    let mut out = String::with_capacity(hay.len());
    out.push_str(hay[..start].trim_end());
    let rest = hay[end..].trim_start();
    if !out.is_empty() && !rest.is_empty() && !out.ends_with(['.', ':', ';', ',', '!', '?']) {
        out.push(' ');
    }
    out.push_str(rest);
    Some(out)
}

/// Byte range of the first case-insensitive occurrence of `needle` in `hay`.
fn find_ci(hay: &str, needle: &str) -> Option<(usize, usize)> {
    let wanted: Vec<char> = needle.chars().map(|c| c.to_ascii_lowercase()).collect();
    if wanted.is_empty() {
        return None;
    }
    for (start, _) in hay.char_indices() {
        let mut end = start;
        let mut ok = true;
        for want in &wanted {
            match hay[end..].chars().next() {
                Some(c) if c.to_ascii_lowercase() == *want => end += c.len_utf8(),
                _ => {
                    ok = false;
                    break;
                }
            }
        }
        if ok {
            return Some((start, end));
        }
    }
    None
}

impl Furniture {
    fn page_filter<'a>(&'a self, flow: &Flow) -> PageFilter<'a> {
        let lines = flow_lines(flow);
        let edge_ys = edge_lines(&lines).iter().map(|line| y_key(line)).collect();
        PageFilter {
            furniture: self,
            edge_ys,
        }
    }
}

struct PageFilter<'a> {
    furniture: &'a Furniture,
    /// y of the lines in the top and bottom band of this page: only there is
    /// a bare number a page number rather than a list item.
    edge_ys: HashSet<i64>,
}

impl PageFilter<'_> {
    /// The text of a line with the running furniture cut out of it; `None`
    /// when the line was nothing but furniture.
    fn clean(&self, line: &Line) -> Option<String> {
        let text = line_text(line);
        let normalized = normalize(&text);
        if normalized.is_empty() {
            return None;
        }
        let edge = self.edge_ys.contains(&y_key(line));
        if edge && self.furniture.numbers && is_page_number(&normalized) {
            return None;
        }
        self.furniture.scrub(&text)
    }
}

fn flow_lines(flow: &Flow) -> Vec<&Line> {
    flow.runs.iter().flat_map(|run| run.lines.iter()).collect()
}

/// The lines that a running header or footer can be made of: the top and the
/// bottom of the page. A page number and the first line of a footer often
/// share a line, so four lines are taken, not one.
fn edge_lines<'a>(lines: &[&'a Line]) -> Vec<&'a Line> {
    const BAND: usize = 4;
    let n = lines.len();
    if n == 0 {
        return vec![];
    }
    let mut out: Vec<&Line> = Vec::new();
    for line in lines.iter().take(BAND) {
        out.push(*line);
    }
    for line in lines.iter().skip(n.saturating_sub(BAND)) {
        out.push(*line);
    }
    out
}

fn y_key(line: &Line) -> i64 {
    (line_y(line) * 10.0).round() as i64
}

fn line_text(line: &Line) -> String {
    words_text(&line.words)
}

/// Digits become `#`, letters lowercase, runs of space one space: "Page 12"
/// and "Page 13" are the same footer.
fn normalize(text: &str) -> String {
    let mut s = String::new();
    let mut space = true;
    for c in text.chars() {
        if c.is_ascii_digit() {
            s.push('#');
            space = false;
            continue;
        }
        if c.is_whitespace() {
            if !space {
                s.push(' ');
                space = true;
            }
            continue;
        }
        for lower in c.to_lowercase() {
            s.push(lower);
        }
        space = false;
    }
    s.trim().to_string()
}

/// A line that is only a page number: `12`, `- 12 -`, `12 / 200`.
fn is_page_number(normalized: &str) -> bool {
    let t = normalized.trim();
    if t.is_empty() {
        return false;
    }
    let mut digits = 0;
    for c in t.chars() {
        match c {
            '#' => digits += 1,
            ' ' | '/' | '-' | '.' => {}
            _ => return false,
        }
    }
    digits > 0 && digits <= 4
}

/// A footer that begins with the number of the page it sits on ("2 Official
/// OSSTMM Certifications: …"): the number is the only part that changes from
/// page to page, so it is dropped before the lines are compared.
fn strip_page_prefix(normalized: &str) -> String {
    let t = normalized.trim();
    let t = t.trim_start_matches(['-', '–', '—', '|', '·', ' ']);
    let digits = t.chars().take_while(|c| *c == '#').count();
    if digits > 0 {
        let rest = t[digits..].trim_start_matches(['-', '–', '—', '|', '·', '.', ')', ':']);
        if rest.starts_with(' ') {
            return strip_page_suffix(rest.trim_start());
        }
        return strip_page_suffix(t);
    }
    strip_page_suffix(t)
}

/// The other side: "… www.trustanalyst.org 43" — the number printed after the
/// footer text.
fn strip_page_suffix(text: &str) -> String {
    if let Some(idx) = text.rfind(' ') {
        let tail = &text[idx + 1..];
        if !tail.is_empty() && tail.chars().all(|c| c == '#') {
            return text[..idx].trim_end().to_string();
        }
    }
    text.to_string()
}

/// What repeated lines are compared by: the first 30 characters. A running
/// header is recognised even when the extractor appends a page number to it,
/// wraps its last word onto a second line, or reads a different dash — the
/// beginning is what stays the same.
fn fingerprint(canonical: &str) -> String {
    canonical.chars().take(30).collect()
}

// -------------------------------------------------------------------- tables

/// A table's cells as escaped strings, row by row, with rows that hold no
/// text at all dropped and every row padded to `columns`.
fn table_rows(table: &TableRun, filter: &PageFilter) -> Vec<Vec<String>> {
    let columns = table.columns;
    let mut rows: Vec<Vec<String>> = vec![];
    for cells in cell_texts(table, filter) {
        if cells.iter().all(|c| c.is_empty()) {
            continue;
        }
        let mut cells: Vec<String> = cells.iter().map(|c| escape_cell(c)).collect();
        cells.resize(columns, String::new());
        rows.push(cells);
    }
    rows
}

/// The text of the table's cells, row by row, with running furniture cut out
/// of them: the line splitter reads a wide-gap header as a one-row table, and
/// a table never sees the page filter that prose does.
fn cell_texts(table: &TableRun, filter: &PageFilter) -> Vec<Vec<String>> {
    table
        .rows
        .iter()
        .map(|row| {
            (0..table.columns)
                .map(|c| {
                    row.get(c)
                        .and_then(|cell| cell.as_ref())
                        .and_then(|cell| filter.furniture.scrub(&cell.text))
                        .unwrap_or_default()
                })
                .collect()
        })
        .collect()
}

fn table_text(table: &TableRun, filter: &PageFilter) -> String {
    let mut s = String::new();
    for cells in cell_texts(table, filter) {
        for cell in cells {
            let text = cell.trim();
            if text.is_empty() {
                continue;
            }
            if !s.is_empty() {
                s.push(' ');
            }
            s.push_str(text);
        }
    }
    s
}

fn escape_cell(text: &str) -> String {
    let mut s = String::with_capacity(text.len());
    let mut space = false;
    for c in text.trim().chars() {
        match c {
            '|' => {
                if space && !s.is_empty() {
                    s.push(' ');
                }
                space = false;
                s.push_str("\\|");
            }
            c if c.is_whitespace() => space = true,
            c => {
                if space && !s.is_empty() {
                    s.push(' ');
                }
                space = false;
                s.push(c);
            }
        }
    }
    s
}

// -------------------------------------------------------------------- output

/// Render blocks as Markdown, page by page over `pages` (the page numbers the
/// blocks were built from, in order — empty pages included). A page whose text
/// was merged into the block before it is not marked separately: its comment
/// sits inside the merged text, where the page break fell.
pub(crate) fn render(blocks: &[Block], pages: &[usize], options: &Options) -> String {
    let mut out = String::new();
    let mut next = 0usize;
    for block in blocks {
        let Some(k) = pages[next..].iter().position(|p| *p == block.page) else {
            // A page the list does not name (should not happen): render the
            // text, skip the bookkeeping.
            render_block(&mut out, block, options);
            continue;
        };
        let k = next + k;
        mark_pages(&mut out, pages, next, k, options);
        render_block(&mut out, block, options);
        next = k + 1;
        // Pages this block swallowed: their comments are inside its text.
        while next < pages.len() && pages[next] <= block.end_page {
            next += 1;
        }
    }
    if next < pages.len() {
        mark_pages(&mut out, pages, next, pages.len() - 1, options);
    }
    let mut s = out.trim_end().to_string();
    if !s.is_empty() {
        s.push('\n');
    }
    s
}

/// Write the marks of pages `pages[from..=to]`: one page break per boundary
/// after the first page, and a comment per page when they are wanted.
fn mark_pages(out: &mut String, pages: &[usize], from: usize, to: usize, options: &Options) {
    for k in from..=to {
        if k > 0 {
            page_break_between(out, options.page_break);
        }
        if options.page_comments {
            let _ = writeln!(out, "<!-- page {} -->\n", pages[k]);
        }
    }
}

fn render_block(out: &mut String, block: &Block, options: &Options) {
    match &block.kind {
        Kind::Para => {
            inline(out, &block.text, &block.seams, options);
            out.push_str("\n\n");
        }
        Kind::Heading { level, .. } => {
            for _ in 0..*level {
                out.push('#');
            }
            out.push(' ');
            inline(out, &block.text, &block.seams, options);
            out.push_str("\n\n");
        }
        Kind::Table(table) => write_table(out, table),
    }
}

/// The text of a block, with a page comment where a swallowed page break fell
/// inside it. A break that a paragraph runs straight through is not a break in
/// the text, so no rule is written there either.
fn inline(out: &mut String, text: &str, seams: &[Seam], options: &Options) {
    let mut start = 0;
    for seam in seams {
        out.push_str(text[start..seam.at].trim());
        if options.page_comments {
            let _ = write!(out, " <!-- page {} --> ", seam.page);
        } else {
            out.push(' ');
        }
        start = seam.at;
    }
    out.push_str(text[start..].trim());
}

fn write_table(out: &mut String, table: &TableBlock) {
    if table.columns == 0 || table.rows.is_empty() {
        return;
    }
    write_row(out, &table.rows[0]);
    out.push('|');
    for _ in 0..table.columns {
        out.push_str(" --- |");
    }
    out.push('\n');
    for row in &table.rows[1..] {
        write_row(out, row);
    }
    out.push('\n');
}

fn write_row(out: &mut String, cells: &[String]) {
    out.push('|');
    for cell in cells {
        out.push(' ');
        out.push_str(cell);
        out.push_str(" |");
    }
    out.push('\n');
}

/// The most common glyph height of body text: the yardstick for heading sizes.
/// `0.0` when the document has no paragraphs at all.
fn body_height(pages: &[(usize, &Flow)]) -> f32 {
    let mut heights: Vec<f32> = pages
        .iter()
        .flat_map(|(_, flow)| flow.runs.iter())
        .filter(|run| {
            matches!(
                run.kind,
                RunType::Paragraph | RunType::ParagraphContinuation
            )
        })
        .flat_map(|run| run.lines.iter())
        .flat_map(|line| line.words.iter())
        .map(|w| w.rect.h)
        .filter(|h| h.is_finite() && *h > 0.0)
        .collect();
    if heights.is_empty() {
        return 0.0;
    }
    heights.sort_by(|a, b| a.partial_cmp(b).unwrap());
    heights[heights.len() / 2]
}

fn median_height(run: &Run) -> f32 {
    median_word_height(run.lines.iter().flat_map(|l| l.words.iter()))
}

/// The median glyph height of a run of words.
fn median_word_height<'a>(words: impl Iterator<Item = &'a Word>) -> f32 {
    let mut heights: Vec<f32> = words
        .map(|w| w.rect.h)
        .filter(|h| h.is_finite() && *h > 0.0)
        .collect();
    if heights.is_empty() {
        return 0.0;
    }
    heights.sort_by(|a, b| a.partial_cmp(b).unwrap());
    heights[heights.len() / 2]
}

/// The break put between two pages in the output.
pub(crate) fn page_break_between(out: &mut String, kind: PageBreak) {
    if let PageBreak::None = kind {
        return;
    }
    // A break before any text (the first pages held only an image) would be
    // a rule at the top of the document.
    if out.trim().is_empty() {
        return;
    }
    if !out.ends_with("\n\n") {
        out.push_str(if out.ends_with('\n') { "\n" } else { "\n\n" });
    }
    match kind {
        PageBreak::Rule => out.push_str("---\n\n"),
        PageBreak::Html => out.push_str("<div style=\"page-break-after: always\"></div>\n\n"),
        PageBreak::None => {}
    }
}
