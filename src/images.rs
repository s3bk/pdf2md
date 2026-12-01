//! The images of a document, as files.
//!
//! [`pdf_extract`] does the walking and the decoding; this module turns what it
//! finds into something a caller can hand to a file — an encoded image stays in
//! its container (a JPEG is copied out as a JPEG), raw samples become a PNG —
//! and keeps a per-image failure a reportable fact instead of losing the rest
//! of the document to it.
//!
//! ```no_run
//! let images = pdf2md::images_file("input.pdf", None)?;
//! for image in images.images {
//!     println!("{} {}x{}", image.file_name, image.width, image.height);
//!     std::fs::write(&image.file_name, image.data?)?;
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use std::collections::BTreeSet;

use pdf::backend::Backend;
use pdf::file::CachedFile;
use pdf::object::Resolve;
use pdf::PdfError;
use pdf_extract::{ExtractedImage, ImageData};

/// One image of a document.
#[derive(Debug, Clone)]
pub struct Image {
    /// The page it was found on, 1-based.
    pub page: usize,
    /// The `/XObject` name it is used under; `None` for an inline image.
    pub name: Option<String>,
    pub width: u32,
    pub height: u32,
    /// A stable suggested file name, `page0007-03-Im1.jpg`; unique within one
    /// call.
    pub file_name: String,
    pub mime: &'static str,
    /// `true` when [`Image::data`] is the image as stored (a JPEG stays a
    /// JPEG), `false` when the samples were encoded to PNG.
    pub encoded: bool,
    /// The bytes of a file of [`Image::mime`]. An image that could not be
    /// decoded (an unusual filter, a missing JBIG2 decoder) is still listed;
    /// this is where it says why.
    pub data: Result<Vec<u8>, String>,
}

/// What a document holds.
#[derive(Debug, Clone, Default)]
pub struct Images {
    /// Pages in the document, whether or not they were asked for.
    pub pages: usize,
    pub images: Vec<Image>,
    /// A page whose images could not be walked at all, with the reason. One
    /// image that fails does not end up here — it stays in `images` with its
    /// own error.
    pub warnings: Vec<String>,
}

impl Images {
    /// Total size of the images that did decode.
    pub fn bytes(&self) -> usize {
        self.images
            .iter()
            .filter_map(|i| i.data.as_ref().ok())
            .map(Vec::len)
            .sum()
    }

    /// How many images could not be decoded.
    pub fn failed(&self) -> usize {
        self.images.iter().filter(|i| i.data.is_err()).count()
    }
}

/// Every image of every page, or of the pages listed in `pages` (1-based; `None`
/// = all).
pub fn to_images<B: Backend>(
    file: &CachedFile<B>,
    pages: Option<&[u32]>,
) -> Result<Images, PdfError> {
    let wanted: Option<BTreeSet<usize>> =
        pages.map(|p| p.iter().map(|&n| n as usize).collect::<BTreeSet<_>>());
    let resolver = file.resolver();
    let mut out = Images::default();
    for (index, page) in file.pages().enumerate() {
        out.pages = index + 1;
        if let Some(ref wanted) = wanted {
            if !wanted.contains(&(index + 1)) {
                continue;
            }
        }
        let page = page?;
        match pdf_extract::page_images(&resolver, &page, index as u32) {
            Ok(found) => {
                for (i, image) in found.into_iter().enumerate() {
                    out.images.push(convert(&resolver, image, i + 1));
                }
            }
            Err(e) => out.warnings.push(format!("page {}: {e}", index + 1)),
        }
    }
    Ok(out)
}

/// The images of a PDF on disk; see [`to_images`]. Returns the page count and
/// the images, and is the entry point for callers that hold a path rather than
/// a `pdf::file::File`.
pub fn images_file(
    path: impl AsRef<std::path::Path>,
    pages: Option<&[u32]>,
) -> Result<Images, PdfError> {
    let file = pdf::file::FileOptions::cached().open(path)?;
    to_images(&file, pages)
}

fn convert<R: Resolve>(resolve: &R, image: ExtractedImage, seq: usize) -> Image {
    let file_name = image.file_name(seq);
    let mime = image.mime();
    let encoded = image.is_encoded();
    let data = match &image.data {
        ImageData::Encoded { bytes, .. } => Ok(bytes.to_vec()),
        ImageData::Samples(_) => image
            .to_png(resolve)
            .map_err(|e| format!("could not encode {}: {e}", file_name)),
    };
    Image {
        page: image.page as usize + 1,
        name: image.name.as_ref().map(|n| n.to_string()),
        width: image.width,
        height: image.height,
        file_name,
        mime,
        encoded,
        data,
    }
}
