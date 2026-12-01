//! PDF → Markdown.
//!
//! The heavy lifting (page interpretation, text spans, line/paragraph/table
//! segmentation) is done by [`pdf_text`]; [`blocks`] puts the pages together
//! into a document (running headers dropped, paragraphs and tables joined
//! across page breaks, heading levels graded) and this crate turns that into
//! Markdown.
//!
//! ```no_run
//! let file = pdf::file::FileOptions::cached().open("input.pdf")?;
//! let md = pdf2md::to_markdown(&file, &pdf2md::Options::default())?;
//! std::fs::write("out.md", md)?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod blocks;
mod images;

use pdf::backend::Backend;
use pdf::file::CachedFile;
use pdf::object::{Page, Resolve};
use pdf::PdfError;
use pdf_text::entry::{Flow, Run};

pub use images::{images_file, to_images, Image, Images};
pub use pdf_text::entry::{Line, Word};

/// How the end of a PDF page is marked in the output.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum PageBreak {
    /// Nothing at all: the page ends with a blank line like any paragraph.
    None,
    /// A thematic break (`---`), so a page boundary is visible in the text.
    Rule,
    /// A break that HTML/CSS renderers honour.
    Html,
}

/// Conversion settings.
#[derive(Clone, Debug)]
pub struct Options {
    pub page_break: PageBreak,
    /// Emit `<!-- page N -->` before each page's content.
    pub page_comments: bool,
    /// The page number of the first flow handed to [`flows_to_markdown`], so
    /// that the comments name the pages of the file even when only a slice of
    /// it was converted (`--pages 28-32`). Only used by `page_comments`.
    pub first_page: usize,
    /// Never emit a heading deeper than this level; deeper ones are clamped.
    pub max_heading_level: u8,
    /// Join words split by a line-end hyphen ("exam-" / "ple").
    pub dehyphenate: bool,
    /// Join a paragraph, heading or table that a page break cut in two. A
    /// page break inside a paragraph is not a break in the text, so no page
    /// mark is written at such a boundary (a `<!-- page N -->` comment is,
    /// when `page_comments` is on). Turn this off to keep every page's text
    /// as it was extracted, one block per page.
    pub merge_pages: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            page_break: PageBreak::Rule,
            page_comments: false,
            first_page: 1,
            max_heading_level: 3,
            dehyphenate: true,
            merge_pages: true,
        }
    }
}

/// Convert every page of `file` to one Markdown document.
pub fn to_markdown<B: Backend>(
    file: &CachedFile<B>,
    options: &Options,
) -> Result<String, PdfError> {
    let pages = to_flows(file)?;
    Ok(flows_to_markdown(&pages, options))
}

/// Convert a PDF on disk, optionally only the pages listed in `pages`
/// (1-based; `None` = all, unsorted and repeated numbers are fine).
///
/// Returns the document's page count and the Markdown. This is the entry point
/// for callers that hold a path rather than a `pdf::file::File` — an agent
/// tool, say — so they do not have to depend on `pdf` themselves.
pub fn to_markdown_file(
    path: impl AsRef<std::path::Path>,
    options: &Options,
    pages: Option<&[u32]>,
) -> Result<(usize, String), PdfError> {
    let file = pdf::file::FileOptions::cached().open(path)?;
    let flows = to_flows(&file)?;
    let total = flows.len();
    let Some(pages) = pages else {
        return Ok((total, flows_to_markdown(&flows, options)));
    };
    // Heading levels are judged against the body size of the whole document,
    // so the yardstick is measured over every page, not the chosen ones.
    let chosen: Vec<(usize, &Flow)> = pages
        .iter()
        .copied()
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .filter_map(|nr| {
            nr.checked_sub(1)
                .and_then(|i| flows.get(i as usize))
                .map(|flow| (nr as usize, flow))
        })
        .collect();
    let blocks = blocks::build(&chosen, options);
    let numbers: Vec<usize> = chosen.iter().map(|(nr, _)| *nr).collect();
    Ok((total, blocks::render(&blocks, &numbers, options)))
}

/// Convert a single page.
pub fn page_to_markdown<B: Backend>(
    file: &CachedFile<B>,
    page: &Page,
    resolve: &impl Resolve,
    options: &Options,
) -> Result<String, PdfError> {
    prepare();
    let flow = pdf_text::run(file, page, resolve)?;
    Ok(flows_to_markdown(std::slice::from_ref(&flow), options))
}

/// Extract the text structure of every page, without rendering Markdown.
pub fn to_flows<B: Backend>(file: &CachedFile<B>) -> Result<Vec<Flow>, PdfError> {
    prepare();
    let resolver = file.resolver();
    let mut pages = vec![];
    let mut document = pdf_text::text::Stats::new();
    let cache = pdf_text::new_trace_cache();
    for page in file.pages() {
        let page = page?;
        pages.push(pdf_text::run_cached(
            file,
            &page,
            &resolver,
            &mut document,
            &cache,
        )?);
    }
    Ok(pages)
}

/// `pdf_render` refuses to render a page that uses one of the standard 14
/// fonts unless `$STANDARD_FONTS` points at a directory holding substitutes
/// (`fonts.json` plus the font files). Text extraction needs none of the
/// outlines, but it goes through the same font loader, so point the variable
/// at a usable directory when the caller has not. Called for you by
/// [`to_markdown`] and [`to_flows`]; call it directly before running
/// [`pdf_text::run`] yourself.
pub fn prepare() {
    use std::sync::Once;
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        if std::env::var_os("STANDARD_FONTS").is_some() {
            return;
        }
        let candidates = [
            // compile-time override
            option_env!("PDF2MD_STANDARD_FONTS").unwrap_or(""),
            "standard_fonts",
            "../pdf_render/standard_fonts",
            // the local pdf_render checkout this crate is developed against
            "/home/hematite/task-clones/pdf_render/standard_fonts",
        ];
        for dir in candidates {
            if dir.is_empty() {
                continue;
            }
            let dir = std::path::Path::new(dir);
            if dir.join("fonts.json").is_file() {
                std::env::set_var("STANDARD_FONTS", dir);
                return;
            }
        }
    });
}

/// Render already extracted pages as Markdown.
pub fn flows_to_markdown(pages: &[Flow], options: &Options) -> String {
    blocks::flows_to_markdown(pages, options)
}

/// The text of a run: its lines joined, with line-end hyphens undone.
pub fn run_text(run: &Run, options: &Options) -> String {
    let mut s = String::new();
    for line in &run.lines {
        let text = blocks::words_text(&line.words);
        if text.is_empty() {
            continue;
        }
        if s.is_empty() {
            s.push_str(&text);
        } else if options.dehyphenate && blocks::ends_with_hyphenation(&s) {
            s.pop();
            s.push_str(&text);
        } else {
            s.push(' ');
            s.push_str(&text);
        }
    }
    s
}
