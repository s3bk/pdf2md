//! Images out of real documents, written next to the test binary so they can
//! be looked at.
//!
//! The samples live in the pdf-rs checkout; when that is missing the test is
//! skipped rather than failed.

use std::path::{Path, PathBuf};

fn samples_dir() -> Option<PathBuf> {
    let dir = PathBuf::from(
        std::env::var("PDF2MD_SAMPLES")
            .unwrap_or_else(|_| "/home/hematite/task-clones/pdf/files".to_string()),
    );
    if dir.is_dir() {
        Some(dir)
    } else {
        None
    }
}

fn out_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/images")
        .join(name);
    std::fs::create_dir_all(&dir).expect("cannot create output dir");
    dir
}

#[test]
fn a_jpeg_stays_a_jpeg_and_a_png_is_a_png() {
    let Some(samples) = samples_dir() else {
        eprintln!("skipping: no samples");
        return;
    };
    let path = samples.join("jpeg.pdf");
    if !path.is_file() {
        eprintln!("skipping: no jpeg.pdf");
        return;
    }
    let images = pdf2md::images_file(&path, None).expect("cannot extract");
    assert!(!images.images.is_empty(), "no images in jpeg.pdf");
    assert_eq!(images.failed(), 0, "{:?}", images);
    let dir = out_dir("jpeg");
    for image in &images.images {
        assert!(image.page >= 1 && image.page <= images.pages);
        assert_eq!(image.width > 0 && image.height > 0, true);
        let bytes = image.data.as_ref().expect("decoded");
        if image.encoded {
            assert_eq!(&bytes[..2], &[0xFF, 0xD8], "not a JPEG");
            assert_eq!(image.mime, "image/jpeg");
            assert!(image.file_name.ends_with(".jpg"), "{}", image.file_name);
        } else {
            assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
            assert!(image.file_name.ends_with(".png"), "{}", image.file_name);
        }
        std::fs::write(dir.join(&image.file_name), bytes).expect("cannot write image");
    }
    // Names are unique within one call, so a writer does not overwrite.
    let mut names: Vec<&str> = images.images.iter().map(|i| i.file_name.as_str()).collect();
    names.sort();
    let before = names.len();
    names.dedup();
    assert_eq!(before, names.len(), "duplicate file names: {names:?}");
    assert_eq!(
        images.bytes(),
        images
            .images
            .iter()
            .map(|i| i.data.as_ref().unwrap().len())
            .sum::<usize>()
    );
}

#[test]
fn pages_select_what_is_extracted() {
    let Some(samples) = samples_dir() else {
        eprintln!("skipping: no samples");
        return;
    };
    let path = samples.join("ep2.pdf");
    if !path.is_file() {
        eprintln!("skipping: no ep2.pdf");
        return;
    }
    let all = pdf2md::images_file(&path, None).expect("cannot extract");
    assert!(all.pages > 1, "ep2.pdf should have more than one page");
    let first = pdf2md::images_file(&path, Some(&[1])).expect("cannot extract");
    assert_eq!(first.pages, all.pages, "the page count is the file's");
    assert!(
        first.images.iter().all(|i| i.page == 1),
        "{:?}",
        first.images
    );
    assert!(first.images.len() <= all.images.len());
    // Out-of-range pages are not an error: nothing is there to extract.
    let none = pdf2md::images_file(&path, Some(&[all.pages as u32 + 5])).expect("cannot extract");
    assert!(none.images.is_empty());
}

#[test]
fn samples_get_encoded_as_png() {
    let Some(samples) = samples_dir() else {
        eprintln!("skipping: no samples");
        return;
    };
    let path = samples.join("lossless.pdf");
    if !path.is_file() {
        eprintln!("skipping: no lossless.pdf");
        return;
    }
    let images = pdf2md::images_file(&path, None).expect("cannot extract");
    assert!(!images.images.is_empty(), "no images in lossless.pdf");
    let image = images.images.first().unwrap();
    let bytes = image.data.as_ref().expect("decoded");
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n", "not a PNG");
    assert!(!image.encoded);
    assert_eq!(image.mime, "image/png");
    assert!(image.file_name.ends_with(".png"), "{}", image.file_name);
    let dir = out_dir("lossless");
    std::fs::write(dir.join(&image.file_name), bytes).expect("cannot write image");
}

#[test]
fn a_document_without_images_reports_none() {
    let Some(samples) = samples_dir() else {
        eprintln!("skipping: no samples");
        return;
    };
    let path = samples.join("libreoffice.pdf");
    if !path.is_file() {
        eprintln!("skipping: no libreoffice.pdf");
        return;
    }
    let images = pdf2md::images_file(&path, None).expect("cannot extract");
    assert_eq!(images.pages, 3);
    assert!(images.images.is_empty(), "{:?}", images.images);
    assert!(images.warnings.is_empty(), "{:?}", images.warnings);
}
