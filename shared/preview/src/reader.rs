//! The process that reads a file, and talking to it.
//!
//! It gets the file through its input, so that text that is not saved yet can be shown too, and
//! then a page and a width at a time. It ends when its input does, and when something takes too
//! long.

use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::paint::{self, Open};
use crate::{MOST_BYTES, Picture, Preview};

/// Reading a file or painting a page takes no longer.
const LONGEST: Duration = Duration::from_secs(20);
/// How the process ends when it does.
const TOO_LONG: i32 = 3;
/// Files may nest things deeply.
const STACK: usize = 64 * 1024 * 1024;
/// More pixels than are ever painted: an answer that says more is broken.
const MOST_ANSWER: u64 = 256 * 1024 * 1024;

/// What there is to see.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct About {
    /// Width and height of each page. All but a PDF have one.
    pub pages: Vec<(f32, f32)>,
    /// For a moving picture, how many milliseconds each of its pictures stays.
    pub frames: Vec<u32>,
}

/// An open file. Its process ends with it.
pub struct Reader {
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
}

impl std::fmt::Debug for Reader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Reader({})", self.child.id())
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Reader {
    /// Reads a file with `hefest`, a program that calls [`main`] when started as
    /// `hefest look <kind>`. Takes a while, like [`Reader::paint`].
    pub fn open(hefest: &Path, kind: Preview, bytes: &[u8]) -> Result<(Self, About), String> {
        let (reader, about) = Self::start(hefest, kind, bytes)?;
        let about = serde_json::from_slice(&about).map_err(|e| e.to_string())?;
        Ok((reader, about))
    }

    /// A web page as Markdown: what it says, without how it looks. Takes a while.
    pub fn text(hefest: &Path, page: &[u8]) -> Result<String, String> {
        let (_, text) = Self::start(hefest, Preview::Html, page)?;
        String::from_utf8(text).map_err(|e| e.to_string())
    }

    /// The process, with the first thing it says.
    fn start(hefest: &Path, kind: Preview, bytes: &[u8]) -> Result<(Self, Vec<u8>), String> {
        if bytes.len() as u64 > MOST_BYTES {
            return Err("it is too large to show".into());
        }
        let mut child = hefest_sys::process::background_command(hefest)
            .args(["look", kind.name()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("cannot start its reader: {e}"))?;
        let pipes = child.stdin.take().zip(child.stdout.take());
        let Some((input, output)) = pipes else {
            let _ = child.kill();
            return Err("cannot talk to its reader".into());
        };
        let mut reader = Self {
            child,
            input: Some(input),
            output: BufReader::new(output),
        };
        let sent = reader.send(|w| {
            w.write_all(&(bytes.len() as u64).to_le_bytes())?;
            w.write_all(bytes)
        });
        let about = sent.and_then(|()| answer(&mut reader.output));
        let about = about.map_err(|e| reader.ended(&e))??;
        Ok((reader, about))
    }

    /// Paints a page, or a picture of a moving one, `width` pixels wide. One that would be too
    /// large comes smaller, and a picture never larger than it is.
    pub fn paint(&mut self, page: usize, width: u32) -> Result<Picture, String> {
        let sent = self.send(|w| {
            w.write_all(&(page as u32).to_le_bytes())?;
            w.write_all(&width.to_le_bytes())
        });
        let got = sent.and_then(|()| answer(&mut self.output));
        let mut bytes = got.map_err(|e| self.ended(&e))??;
        let number = |at: usize| {
            let four = bytes.get(at..at + 4)?.try_into().ok()?;
            Some(u32::from_le_bytes(four))
        };
        let (Some(width), Some(height)) = (number(0), number(4)) else {
            return Err("its reader gave no picture".into());
        };
        bytes.drain(..8);
        if bytes.len() as u64 != u64::from(width) * u64::from(height) * 4 {
            return Err("its reader gave half a picture".into());
        }
        Ok(Picture {
            width,
            height,
            rgba: bytes,
        })
    }

    fn send(&mut self, what: impl FnOnce(&mut ChildStdin) -> io::Result<()>) -> io::Result<()> {
        let Some(input) = &mut self.input else {
            return Err(io::ErrorKind::BrokenPipe.into());
        };
        what(input)?;
        input.flush()
    }

    /// Why there was no answer.
    fn ended(&mut self, e: &io::Error) -> String {
        self.input = None;
        let how = self.child.wait().ok().and_then(|s| s.code());
        match how {
            Some(TOO_LONG) => "it takes too long to show".into(),
            _ if e.kind() == io::ErrorKind::InvalidData => e.to_string(),
            _ => "it cannot be read: it may be damaged".into(),
        }
    }
}

/// `Ok(Err)`: the reader says why not.
fn answer(from: &mut impl Read) -> io::Result<Result<Vec<u8>, String>> {
    let mut good = [0];
    from.read_exact(&mut good)?;
    let bytes = block(from, MOST_ANSWER)?;
    Ok(match good {
        [1] => Ok(bytes),
        _ => Err(String::from_utf8_lossy(&bytes).into_owned()),
    })
}

fn block(from: &mut impl Read, most: u64) -> io::Result<Vec<u8>> {
    let mut len = [0; 8];
    from.read_exact(&mut len)?;
    let len = u64::from_le_bytes(len);
    if len > most {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "too much of it"));
    }
    let mut bytes = Vec::with_capacity(len as usize);
    from.take(len).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != len {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(bytes)
}

/// Ends this process when something takes too long. A thread that never comes back cannot be
/// stopped in any other way.
#[derive(Clone)]
struct Clock {
    start: Instant,
    /// Milliseconds after `start`; 0: nothing is being done.
    until: Arc<AtomicU64>,
}

impl Clock {
    fn start() -> Self {
        let clock = Clock {
            start: Instant::now(),
            until: Arc::default(),
        };
        let c = clock.clone();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_millis(200));
                let until = c.until.load(Ordering::Relaxed);
                if until != 0 && c.start.elapsed().as_millis() as u64 > until {
                    std::process::exit(TOO_LONG);
                }
            }
        });
        clock
    }

    fn busy(&self, yes: bool) {
        let until = self.start.elapsed() + LONGEST;
        let until = if yes { until.as_millis() as u64 } else { 0 };
        self.until.store(until, Ordering::Relaxed);
    }
}

/// Runs as the reader of a file of this kind, until its input ends.
pub fn main(kind: &str) {
    let Some(kind) = Preview::from_name(kind) else {
        return;
    };
    let work = std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || {
            // The other side is gone: so is the reason to be here.
            let _ = serve(kind, &mut io::stdin().lock(), io::stdout().lock());
        });
    if let Ok(work) = work {
        let _ = work.join();
    }
}

fn in_markdown(page: &[u8]) -> Result<String, String> {
    const SILENT: [&str; 8] = [
        "head", "script", "style", "noscript", "template", "svg", "canvas", "iframe",
    ];
    let reads = htmd::HtmlToMarkdown::builder().skip_tags(SILENT.to_vec());
    let text = reads.build().convert(String::from_utf8_lossy(page));
    text.map_err(|e| e.to_string())
}

fn serve(kind: Preview, from: &mut impl Read, to: impl Write) -> io::Result<()> {
    let mut to = BufWriter::new(to);
    let mut say = |good: bool, parts: &[&[u8]]| {
        let len: usize = parts.iter().map(|p| p.len()).sum();
        to.write_all(&[u8::from(good)])?;
        to.write_all(&(len as u64).to_le_bytes())?;
        parts.iter().try_for_each(|p| to.write_all(p))?;
        to.flush()
    };
    let bytes = block(from, MOST_BYTES)?;
    let clock = Clock::start();
    clock.busy(true);
    if kind == Preview::Html {
        return match in_markdown(&bytes) {
            Ok(text) => say(true, &[text.as_bytes()]),
            Err(e) => say(false, &[e.as_bytes()]),
        };
    }
    let open = match Open::read(kind, bytes) {
        Ok(open) => open,
        Err(e) => return say(false, &[e.as_bytes()]),
    };
    let about = serde_json::to_vec(&open.about())?;
    clock.busy(false);
    say(true, &[&about])?;
    let mut gone = Ok(());
    paint::paint(
        &open,
        || {
            let mut ask = [0; 8];
            from.read_exact(&mut ask).ok()?;
            clock.busy(true);
            let [a, b, c, d, rest @ ..] = ask;
            Some((
                u32::from_le_bytes([a, b, c, d]) as usize,
                u32::from_le_bytes(rest),
            ))
        },
        |painted| {
            clock.busy(false);
            let said = match painted {
                Ok(p) => say(
                    true,
                    &[&p.width.to_le_bytes(), &p.height.to_le_bytes(), &p.rgba],
                ),
                Err(e) => say(false, &[e.as_bytes()]),
            };
            if said.is_err() {
                gone = said;
            }
        },
    );
    gone
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// What the reader answers, without a process.
    fn look(kind: Preview, file: &[u8], asks: &[(u32, u32)]) -> Vec<Result<Vec<u8>, String>> {
        let mut input = (file.len() as u64).to_le_bytes().to_vec();
        input.extend(file);
        for (page, width) in asks {
            input.extend(page.to_le_bytes());
            input.extend(width.to_le_bytes());
        }
        let mut out = Vec::new();
        serve(kind, &mut input.as_slice(), &mut out).unwrap();
        let mut out = out.as_slice();
        std::iter::from_fn(|| answer(&mut out).ok()).collect()
    }

    fn about(said: &Result<Vec<u8>, String>) -> About {
        serde_json::from_slice(said.as_ref().unwrap()).unwrap()
    }

    fn picture(said: &Result<Vec<u8>, String>) -> Picture {
        let b = said.as_ref().unwrap();
        let n = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
        Picture {
            width: n(0),
            height: n(4),
            rgba: b[8..].to_vec(),
        }
    }

    fn file(format: image::ImageFormat, w: u32, h: u32) -> Vec<u8> {
        let p = image::RgbImage::from_fn(w, h, |x, _| image::Rgb([(x * 20) as u8, 0, 200]));
        let mut out = std::io::Cursor::new(Vec::new());
        p.write_to(&mut out, format).unwrap();
        out.into_inner()
    }

    #[test]
    fn pictures_come_as_wide_as_asked_but_never_larger_than_they_are() {
        for format in [image::ImageFormat::Png, image::ImageFormat::Bmp] {
            let said = look(
                Preview::Picture,
                &file(format, 8, 4),
                &[(0, 4), (0, 900), (1, 4)],
            );
            assert_eq!(about(&said[0]).pages, [(8., 4.)]);
            let small = picture(&said[1]);
            assert_eq!((small.width, small.height), (4, 2));
            let large = picture(&said[2]);
            assert_eq!((large.width, large.height), (8, 4));
            assert_eq!(large.rgba[4..8], [20, 0, 200, 255]);
            assert!(said[3].is_err(), "there is no second one");
        }
    }

    #[test]
    fn moving_pictures_say_how_long_each_stays() {
        let mut bytes = Vec::new();
        {
            let mut gif = image::codecs::gif::GifEncoder::new(&mut bytes);
            for (c, ms) in [(0, 200), (250, 0)] {
                let p = image::RgbaImage::from_pixel(3, 3, image::Rgba([c, c, c, 255]));
                let wait = image::Delay::from_numer_denom_ms(ms, 1);
                gif.encode_frame(image::Frame::from_parts(p, 0, 0, wait))
                    .unwrap();
            }
        }
        let said = look(Preview::Picture, &bytes, &[(1, 3)]);
        assert_eq!(about(&said[0]).frames, [200, 100]);
        assert!(picture(&said[1]).rgba[0] > 200);
    }

    #[test]
    fn vector_graphics_are_painted_at_any_size_and_show_no_other_files() {
        let dir = std::env::temp_dir().join(format!("hefest-look-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let secret = dir.join("secret.png");
        std::fs::write(&secret, file(image::ImageFormat::Png, 10, 10)).unwrap();
        let svg = format!(
            "<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'>\
             <rect width='5' height='10' fill='#ff0000'/>\
             <image x='5' width='5' height='10' href='{}'/></svg>",
            secret.display()
        );
        let said = look(Preview::Vector, svg.as_bytes(), &[(0, 100)]);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(about(&said[0]).pages, [(10., 10.)]);
        let p = picture(&said[1]);
        assert_eq!((p.width, p.height), (100, 100));
        assert_eq!(p.rgba[..4], [255, 0, 0, 255]);
        assert_eq!(p.rgba[90 * 4 + 3], 0, "nothing of the other file");
    }

    /// A page of 200×100 points with a blue square at its lower left.
    fn pdf() -> Vec<u8> {
        let draw = "0 0 1 rg 0 0 50 50 re f";
        let parts = [
            "<</Type/Catalog/Pages 2 0 R>>".to_string(),
            "<</Type/Pages/Kids[3 0 R 5 0 R]/Count 2>>".to_string(),
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Contents 4 0 R>>".to_string(),
            format!("<</Length {}>>stream\n{draw}\nendstream", draw.len()),
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Contents 4 0 R>>".to_string(),
        ];
        let mut out = "%PDF-1.4\n".to_string();
        let mut at = Vec::new();
        for (i, p) in parts.iter().enumerate() {
            at.push(out.len());
            out += &format!("{} 0 obj{p}endobj\n", i + 1);
        }
        let start = out.len();
        out += "xref\n0 6\n0000000000 65535 f \n";
        for a in at {
            out += &format!("{a:010} 00000 n \n");
        }
        out += &format!("trailer<</Size 6/Root 1 0 R>>\nstartxref\n{start}\n%%EOF");
        out.into_bytes()
    }

    #[test]
    fn pages_of_a_pdf_are_painted_on_white_paper() {
        let said = look(Preview::Pdf, &pdf(), &[(1, 400), (7, 400)]);
        assert_eq!(about(&said[0]).pages, [(200., 100.), (200., 100.)]);
        let p = picture(&said[1]);
        assert_eq!((p.width, p.height), (400, 200));
        assert_eq!(p.rgba[..4], [255, 255, 255, 255]);
        let blue = (190 * 400 + 10) * 4;
        assert_eq!(p.rgba[blue..blue + 4], [0, 0, 255, 255]);
        assert!(said[2].is_err());
    }

    #[test]
    fn a_web_page_is_read_as_text() {
        let page = b"<!doctype html><title>t</title><style>p{}</style><script>let a</script>\
            <h1>Shop</h1><p>Open <b>now</b>, <a href='a.html'>see</a></p><ul><li>one</ul>";
        let said = look(Preview::Html, page, &[]);
        let text = String::from_utf8(said[0].clone().unwrap()).unwrap();
        let text = text.replace("*   one", "* one");
        assert_eq!(text, "# Shop\n\nOpen **now**, [see](a.html)\n\n* one");
    }

    #[test]
    fn broken_and_boundless_files_are_answered_with_a_reason() {
        for kind in [Preview::Picture, Preview::Vector, Preview::Pdf] {
            let said = look(kind, b"not what it says", &[(0, 10)]);
            assert_eq!(said.len(), 1);
            assert!(!said[0].as_ref().unwrap_err().is_empty(), "{kind:?}");
        }
        // A picture that says it is 60000 × 60000.
        let mut huge = file(image::ImageFormat::Bmp, 2, 2);
        huge[18..22].copy_from_slice(&60_000i32.to_le_bytes());
        huge[22..26].copy_from_slice(&60_000i32.to_le_bytes());
        assert!(look(Preview::Picture, &huge, &[])[0].is_err());
        // An SVG as wide as a town, painted within reason.
        let svg = "<svg xmlns='http://www.w3.org/2000/svg' width='1e6' height='1e6'/>";
        let said = look(Preview::Vector, svg.as_bytes(), &[(0, 4_000_000)]);
        let p = picture(&said[1]);
        assert!(p.width <= 8192 && p.rgba.len() <= 100_000_000, "{p:?}");
    }
}
