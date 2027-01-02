//! Files read for a preview, by the real program in a process of its own.
#![allow(clippy::unwrap_used)]

use std::path::Path;

use hefest_core::model::preview::Preview;
use hefest_preview::Reader;

const HEFEST: &str = env!("CARGO_BIN_EXE_hefest");

#[test]
fn a_drawing_is_painted_by_another_process_and_a_broken_one_has_a_reason() {
    let hefest = Path::new(HEFEST);
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20">
        <rect width="20" height="20" fill="#ff0000"/></svg>"##;
    let (mut reader, about) = Reader::open(hefest, Preview::Vector, svg).unwrap();
    assert_eq!(about.pages, [(40., 20.)]);
    // As large as asked, one after the other.
    for width in [40, 200] {
        let p = reader.paint(0, width).unwrap();
        assert_eq!((p.width, p.height), (width, width / 2));
        assert_eq!(p.rgba[..4], [255, 0, 0, 255]);
        assert_eq!(p.rgba[(width as usize - 1) * 4 + 3], 0);
    }
    assert!(reader.paint(7, 40).is_err());
    for kind in [Preview::Picture, Preview::Vector, Preview::Pdf] {
        let failed = Reader::open(hefest, kind, b"nothing of the kind");
        assert!(!failed.err().unwrap().is_empty());
    }
    let nobody = Reader::open(Path::new("/no/such/hefest"), Preview::Pdf, b"");
    assert!(nobody.err().unwrap().contains("cannot start"));
}

#[test]
fn a_web_page_is_read_by_another_process_too() {
    let hefest = Path::new(HEFEST);
    let text = Reader::text(hefest, b"<h1>Shop</h1><p>Open <b>now</b>").unwrap();
    assert_eq!(text, "# Shop\n\nOpen **now**");
    // Nested without end: it costs that process at most.
    let deep = "<div>".repeat(4_000);
    if let Err(e) = Reader::text(hefest, deep.as_bytes()) {
        assert!(!e.is_empty());
    }
}
