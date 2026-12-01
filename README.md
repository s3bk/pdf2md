# pdf2md

PDF → Markdown, built on [`pdf_text`](https://github.com/pdf-rs/pdf_text) (page
interpretation, line/paragraph/table segmentation) and
[`pdf_render`](https://github.com/pdf-rs/pdf_render) (tracing a page's content
streams) from the [pdf-rs](https://github.com/pdf-rs/pdf) family.

Still early: the output is plain Markdown with headings, paragraphs and pipe
tables. No bold/italic (font names are not mapped to emphasis yet), no lists, no
links. Images are extracted separately (see [Images](#images)), not placed in
the Markdown.

## Library

```rust
let file = pdf::file::FileOptions::cached().open("input.pdf")?;
let md = pdf2md::to_markdown(&file, &pdf2md::Options::default())?;
std::fs::write("out.md", md)?;
```

* `to_markdown(&file, &options)` — the whole document as one string.
* `to_flows(&file)` — the extracted structure ([`pdf_text::entry::Flow`] per
  page), if you want to do your own rendering.
* `page_to_markdown(&file, &page, &resolver, &options)` — a single page.
* `flows_to_markdown(&pages, &options)` — render pages you already extracted.
* `prepare()` — sets `$STANDARD_FONTS` to a usable substitute-font directory if
  the caller did not; called automatically by the functions above.

### Options

| field | default | meaning |
|---|---|---|
| `page_break` | `Rule` | `---`, an HTML page-break div, or nothing between pages |
| `page_comments` | `false` | emit `<!-- page N -->` before each page |
| `max_heading_level` | `3` | heading levels are clamped to this |
| `dehyphenate` | `true` | join words split by a line-end hyphen |
| `merge_pages` | `true` | join a paragraph, heading or table that a page break cut in two |

### How runs become Markdown

* `Header` → `#`/`##`/`###`: numbered headings first (`Part` → 1, `Chapter` →
  2, `1.2 Title` → 3, `1.2.3 …` → 4, relative to the shallowest numbering in
  the document); otherwise the run's median glyph height against the
  document's median body-text height (≥1.7× → `#`, ≥1.3× → `##`, ≥1.1× →
  `###`); a heading set smaller than one before it is nested under it; levels
  are clamped to `max_heading_level`. A bold line that is a sentence rather
  than a title ("Designed for e-book readers or double-sided printing.") is
  emitted as a paragraph.
* A heading wrapped over two lines, or cut by a page break, is joined back into
  one heading.
* `Paragraph` starts a paragraph; `ParagraphContinuation` continues the
  previous one with a space. With `merge_pages`, a paragraph that ends without
  punctuation and continues on the next page is joined (a list item starting
  the next page is not), and a page comment, if wanted, is placed where the
  break fell inside the text.
* Line-end hyphens are removed when the line break split a word
  (`hyphen-` + `ation` → `hyphenation`), but not after a dash (`--`) or a
  capital.
* `Table` becomes a pipe table; the first row is the header. A "table" with
  only one row or one column is really a formula or a stray line, so it is
  emitted as text instead. A table continued on the next page is appended, and
  its repeated header row is dropped.
* Running headers and footers — lines repeated in the page margin, including
  footers that begin with the page number — are dropped, and such a header
  read into the line below it is cut out of it. A short repeated line is kept:
  it is as likely a title ("Problem 1", "Chapter 4") as furniture.

### Images

`images_file(path, pages)` and `to_images(&file, pages)` return the images of a
document or of the pages listed (`pages` is 1-based, like `Options::first_page`;
`None` = all):

```rust
let images = pdf2md::images_file("input.pdf", None)?;
for image in &images.images {
    println!("{} p.{} {}x{}", image.file_name, image.page, image.width, image.height);
    if let Ok(ref bytes) = image.data {
        std::fs::write(&image.file_name, bytes)?;
    }
}
```

```rust
pub struct Images {
    pub pages: usize,          // pages in the document
    pub images: Vec<Image>,
    pub warnings: Vec<String>, // pages whose images could not be walked
}

pub struct Image {
    pub page: usize,           // 1-based
    pub name: Option<String>,  // /XObject name, None for an inline image
    pub width: u32,
    pub height: u32,
    pub file_name: String,     // page0007-01-Im1.jpg, unique within one call
    pub mime: &'static str,
    pub encoded: bool,         // bytes are the image as stored
    pub data: Result<Vec<u8>, String>,
}
```

An image stored in a container is copied out as it is — a JPEG stays a JPEG,
JPEG 2000 and JBIG2 stay what they are — and raw samples are encoded to PNG.
An image that cannot be decoded is still listed, with the reason in `data`.
Placement, clipping and the transformation matrix are not applied, and a
stencil `/Mask` is ignored; images inside form XObjects are found, and an image
used on several pages is reported once per page.

## Binary

```text
pdf2md [--pages 2-5] [--page-break none|rule|html] [--page-comments]
       [--max-heading N] [--no-dehyphenate] [--no-merge-pages]
       [--images DIR]
       <input.pdf> [output.md]
```

Without `output.md` the Markdown goes to stdout. `--images DIR` writes the
images of the selected pages into `DIR`; names and failures go to stderr.

## Requirements

`pdf_render` needs substitute fonts for the standard 14 (Helvetica, Times,
Courier, Symbol, ZapfDingbats) in `$STANDARD_FONTS` — see
[pdf_render's README](https://github.com/pdf-rs/pdf_render#fonts). `prepare()`
looks for `standard_fonts/`, `../pdf_render/standard_fonts` and a local
development checkout, in that order, and does nothing if the variable is set.

## Building elsewhere (and on macOS)

Nothing here is platform-specific: no `cfg(unix)`, no C dependencies, no
system libraries. Two things are about *reaching* the sources, not compiling:

* The crates come from the pdf-rs repositories and Sebastian's forks over
  **https** (`pdf` from `pdf-rs/pdf`; `pdf_text`, and `pdf_extract` from
  `s3bk/pdf`) and over **ssh** (`pdf_render`, and through it `font`). For the
  ssh part the machine needs a key GitHub accepts (`ssh -T git@github.com`).
* `.cargo/config.toml` sets `net.git-fetch-with-cli = true`. Cargo's built-in
  git client has no ssh-agent, so on macOS (key in the agent, or a passphrase)
  it cannot fetch `ssh://git@github.com/...` and the build stops at
  "failed to load source"; the `git` command handles the same URL fine.

On macOS that is usually the whole story. `cargo build` also needs a linker —
if Xcode's Command Line Tools are missing, `xcode-select --install` first.
`$STANDARD_FONTS` (see above) is a *runtime* requirement, not a build one.

## Known gaps

* No bold/italic: `pdf_text` reports bold in its run classification, but the
  classification is not exported per word.
* A page's tables are whatever `pdf_text`'s line splitter thinks a table is; a
  formula with wide gaps can come out as a one-row table. Rows/columns are not
  re-checked against column x positions.
* No lists, links or footnotes; images are extracted, not placed in the text.
* Text within a word can pick up a spurious space where glyph positions jump
  ("AMENDM ENTS").

