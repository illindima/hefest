//! Reading the files and painting them. Runs in the process of a [`crate::Reader`] only.

use std::io::Cursor;

use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::{LoadPdfError, Pdf};
use hayro::{PixmapSettings, RenderCache, RenderSettings, render};
use image::codecs::gif::GifDecoder;
use image::codecs::png::PngDecoder;
use image::codecs::webp::WebPDecoder;
use image::metadata::Orientation;
use image::{
    AnimationDecoder, DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, RgbaImage,
};
use resvg::{tiny_skia, usvg};

use crate::{About, Picture, Preview};

/// The most pixels painted at once.
const MOST_PIXELS: f32 = 24e6;
/// The longest side of what is painted: graphics cards take no more.
const LONGEST: f32 = 8192.;
/// The longest side of a picture file.
const LONGEST_FILE: u32 = 30_000;
/// The memory a picture file may take.
const MEMORY: u64 = 768 * 1024 * 1024;
/// The most pixels and pictures of an animation. What comes after is left out.
const MOVING: usize = 40_000_000;
const MOST_FRAMES: usize = 600;

/// A file that was read, ready to paint.
pub enum Open {
    Pictures(Vec<(RgbaImage, u32)>),
    Vector(Box<usvg::Tree>),
    Pdf(Pdf),
}

impl Open {
    pub fn read(kind: Preview, bytes: Vec<u8>) -> Result<Self, String> {
        match kind {
            Preview::Picture => pictures(&bytes).map(Open::Pictures),
            Preview::Vector => vector(&bytes).map(|t| Open::Vector(Box::new(t))),
            Preview::Pdf => {
                let pdf = Pdf::new(bytes).map_err(|e| match e {
                    LoadPdfError::Decryption(_) => "it is locked with a password".to_string(),
                    LoadPdfError::Invalid => "it is not a PDF, or damaged".to_string(),
                })?;
                if pdf.pages().is_empty() {
                    return Err("it has no pages".into());
                }
                Ok(Open::Pdf(pdf))
            }
            Preview::Markdown | Preview::Html => Err("text is not painted".into()),
        }
    }

    pub fn about(&self) -> About {
        match self {
            Open::Pictures(all) => About {
                pages: all.first().map(|(p, _)| of(p)).into_iter().collect(),
                frames: match all.as_slice() {
                    [_] => Vec::new(),
                    all => all.iter().map(|(_, ms)| *ms).collect(),
                },
            },
            Open::Vector(tree) => About {
                pages: vec![(tree.size().width(), tree.size().height())],
                frames: Vec::new(),
            },
            Open::Pdf(pdf) => About {
                pages: pdf.pages().iter().map(|p| p.render_dimensions()).collect(),
                frames: Vec::new(),
            },
        }
    }
}

fn of(p: &RgbaImage) -> (f32, f32) {
    (p.width() as f32, p.height() as f32)
}

/// Paints one after the other. `asks` gives a page (or a picture of an animation) and the
/// width it should have, until there is nothing more to paint.
pub fn paint(
    open: &Open,
    mut asks: impl FnMut() -> Option<(usize, u32)>,
    mut done: impl FnMut(Result<Picture, String>),
) {
    // Fonts and shapes are used again from page to page.
    let cache = RenderCache::new();
    while let Some((page, width)) = asks() {
        done(match open {
            Open::Pictures(all) => match all.get(page) {
                Some((p, _)) => Ok(smaller(p, width)),
                None => Err("no such picture".into()),
            },
            Open::Vector(_) if page > 0 => Err("no such page".into()),
            Open::Vector(tree) => {
                let scale = scale((tree.size().width(), tree.size().height()), width);
                paint_vector(tree, scale)
            }
            Open::Pdf(pdf) => paint_page(pdf, page, width, &cache),
        });
    }
}

/// How much to enlarge something so that it is `width` wide, within reason.
fn scale((w, h): (f32, f32), width: u32) -> f32 {
    let (w, h) = (w.max(1e-3), h.max(1e-3));
    let wanted = width.max(1) as f32 / w;
    let most = (MOST_PIXELS / (w * h)).sqrt().min(LONGEST / w.max(h));
    wanted.min(most)
}

fn smaller(p: &RgbaImage, width: u32) -> Picture {
    let scale = scale(of(p), width).min(1.);
    let side = |n: u32| ((n as f32 * scale).round() as u32).max(1);
    let (w, h) = (side(p.width()), side(p.height()));
    let small = if (w, h) == p.dimensions() {
        p.clone()
    } else {
        image::imageops::thumbnail(p, w, h)
    };
    Picture {
        width: small.width(),
        height: small.height(),
        rgba: small.into_raw(),
    }
}

fn paint_vector(tree: &usvg::Tree, scale: f32) -> Result<Picture, String> {
    let side = |n: f32| ((n * scale).ceil() as u32).max(1);
    let (w, h) = (side(tree.size().width()), side(tree.size().height()));
    let mut map = tiny_skia::Pixmap::new(w, h).ok_or("it is too large")?;
    let at = tiny_skia::Transform::from_scale(scale, scale);
    resvg::render(tree, at, &mut map.as_mut());
    let rgba = map.pixels().iter().flat_map(|p| {
        let p = p.demultiply();
        [p.red(), p.green(), p.blue(), p.alpha()]
    });
    Ok(Picture {
        width: w,
        height: h,
        rgba: rgba.collect(),
    })
}

fn paint_page<'a>(
    pdf: &'a Pdf,
    page: usize,
    width: u32,
    cache: &RenderCache<'a>,
) -> Result<Picture, String> {
    let page = pdf.pages().get(page).ok_or("no such page")?;
    let scale = scale(page.render_dimensions(), width);
    let size = PixmapSettings {
        x_scale: scale,
        y_scale: scale,
        bg_color: hayro::vello_cpu::color::palette::css::WHITE,
    };
    let (w, h) = page.render_dimensions();
    if w * scale < 1. || h * scale < 1. {
        return Err("the page is too narrow to show".into());
    }
    let settings = InterpreterSettings::default();
    let map = render(page, cache, &settings, &RenderSettings::default(), &size);
    Ok(Picture {
        width: map.width().into(),
        height: map.height().into(),
        // The paper is white and hides all, so there is nothing to divide.
        rgba: map.data_as_u8_slice().to_vec(),
    })
}

fn vector(bytes: &[u8]) -> Result<usvg::Tree, String> {
    let mut options = usvg::Options::default();
    // By default it shows other files of this computer, wherever they are.
    options.image_href_resolver.resolve_string = Box::new(|_, _| None);
    let packed = bytes.starts_with(&[0x1f, 0x8b]);
    // Looking for the fonts of the system takes a while.
    if packed || bytes.windows(5).any(|w| w == b"<text") {
        options.fontdb_mut().load_system_fonts();
    }
    usvg::Tree::from_data(bytes, &options).map_err(|e| e.to_string())
}

fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(LONGEST_FILE);
    limits.max_image_height = Some(LONGEST_FILE);
    limits.max_alloc = Some(MEMORY);
    limits
}

fn pictures(bytes: &[u8]) -> Result<Vec<(RgbaImage, u32)>, String> {
    let said = |e: image::ImageError| e.to_string();
    // Told by what is in it: endings lie.
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    reader.limits(limits());
    let format = reader.format().ok_or("it is not a picture Hefest knows")?;
    if let Some(moving) = moving(format, bytes).filter(|m| m.len() > 1) {
        return Ok(moving);
    }
    let mut decoder = reader.into_decoder().map_err(said)?;
    // Cameras lay pictures on their side and note which one is up.
    let up = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut picture = DynamicImage::from_decoder(decoder).map_err(said)?;
    picture.apply_orientation(up);
    Ok(vec![(picture.into_rgba8(), 0)])
}

fn moving(format: ImageFormat, bytes: &[u8]) -> Option<Vec<(RgbaImage, u32)>> {
    let input = Cursor::new(bytes);
    let frames = match format {
        ImageFormat::Gif => {
            let mut d = GifDecoder::new(input).ok()?;
            d.set_limits(limits()).ok()?;
            d.into_frames()
        }
        ImageFormat::WebP => {
            let mut d = WebPDecoder::new(input).ok()?;
            d.set_limits(limits()).ok()?;
            if !d.has_animation() {
                return None;
            }
            d.into_frames()
        }
        ImageFormat::Png => {
            let d = PngDecoder::with_limits(input, limits()).ok()?;
            if !d.is_apng().ok()? {
                return None;
            }
            d.apng().ok()?.into_frames()
        }
        _ => return None,
    };
    let mut room = MOVING;
    let mut out = Vec::new();
    // Whatever comes before a damaged one is shown.
    for frame in frames.take(MOST_FRAMES).map_while(Result::ok) {
        let (n, d) = frame.delay().numer_denom_ms();
        let pixels = frame.buffer().len() / 4;
        if pixels > room && !out.is_empty() {
            break;
        }
        room = room.saturating_sub(pixels);
        // Browsers take no wait at all for a tenth of a second.
        let ms = match n / d.max(1) {
            0..=10 => 100,
            ms => ms,
        };
        out.push((frame.into_buffer(), ms));
    }
    Some(out)
}
