//! Which files can be looked at as what they are, instead of as text.

use std::path::Path;

/// What a file shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Preview {
    Markdown,
    Picture,
    /// SVG.
    Vector,
    Pdf,
    /// A web page.
    Html,
}

impl Preview {
    /// Told by the ending of its name.
    pub fn of(path: &Path) -> Option<Preview> {
        let ending = path.extension()?.to_str()?.to_ascii_lowercase();
        Some(match ending.as_str() {
            "md" | "markdown" | "mdown" | "mkd" => Preview::Markdown,
            "png" | "apng" | "jpg" | "jpeg" | "jpe" | "jfif" | "gif" | "webp" | "bmp" | "ico"
            | "tif" | "tiff" => Preview::Picture,
            "svg" | "svgz" => Preview::Vector,
            "pdf" => Preview::Pdf,
            "html" | "htm" | "xhtml" => Preview::Html,
            _ => return None,
        })
    }

    /// Whether opening the file shows this first. Markdown and pages are opened to be written.
    pub fn comes_first(self) -> bool {
        !matches!(self, Preview::Markdown | Preview::Html)
    }

    /// Whether the file is text too, which can be edited.
    pub fn is_text(self) -> bool {
        matches!(self, Preview::Markdown | Preview::Vector | Preview::Html)
    }

    pub fn name(self) -> &'static str {
        match self {
            Preview::Markdown => "markdown",
            Preview::Picture => "picture",
            Preview::Vector => "vector",
            Preview::Pdf => "pdf",
            Preview::Html => "html",
        }
    }

    pub fn from_name(name: &str) -> Option<Preview> {
        let all = [
            Preview::Markdown,
            Preview::Picture,
            Preview::Vector,
            Preview::Pdf,
            Preview::Html,
        ];
        all.into_iter().find(|p| p.name() == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_told_by_its_ending() {
        let of = |name: &str| Preview::of(Path::new(name));
        assert_eq!(of("docs/README.MD"), Some(Preview::Markdown));
        assert_eq!(of("logo.svg"), Some(Preview::Vector));
        assert_eq!(of("a.b.jpeg"), Some(Preview::Picture));
        assert_eq!(of("paper.pdf"), Some(Preview::Pdf));
        assert_eq!(of("main.rs"), None);
        assert_eq!(of("png"), None);
        for p in [Preview::Markdown, Preview::Picture, Preview::Vector] {
            assert_eq!(Preview::from_name(p.name()), Some(p));
        }
    }
}
