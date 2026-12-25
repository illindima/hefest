//! Files shown as what they are: pictures, vector graphics, PDF, and Markdown.
//!
//! The files may be anyone's, and what reads them is a lot of code. So pictures, SVG and PDF are
//! read by a process of their own ([`Reader`]): a file that breaks it, or keeps it busy for
//! good, costs that process and nothing else. Nothing is ever fetched, and an SVG cannot show
//! other files.

pub mod markdown;
mod paint;
mod picture;
mod reader;

pub use hefest_core::model::preview::Preview;
pub use picture::Picture;
pub use reader::{About, Reader, main};

/// Files larger than this are not shown.
pub const MOST_BYTES: u64 = 128 * 1024 * 1024;
