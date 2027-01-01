//! Shows pictures.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use super::groups::GroupId;
use super::{App, Hit};
use crate::files::Files;
use crate::gfx::{Bitmap, Color, Ink, Painter, Pointer, Rect};

pub struct ImageView {
    pub path: PathBuf,
    picture: Result<Rc<Bitmap>, String>,
    bytes: usize,
    /// `None` fits the picture into the view.
    pub zoom: Option<f32>,
}

/// Reads the common formats for a page, no larger than `most` pixels in either direction: what is
/// shown small should not take the memory of what it was.
pub fn decode(bytes: &[u8], most: u32) -> Option<Bitmap> {
    // Badges and diagrams are drawn rather than read.
    if bytes.iter().find(|b| !b.is_ascii_whitespace() && !matches!(b, 0xef | 0xbb | 0xbf)) == Some(&b'<') {
        let svg = crate::gfx::svg::Svg::parse(bytes)?;
        let (w, h) = svg.size();
        let scale = (most as f32 / w).min(most as f32 * 2.0 / h).min(1.0);
        return Some(svg.draw((w * scale).round() as u32, (h * scale).round() as u32));
    }
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(64 << 20);
    reader.limits(limits);
    let mut picture = reader.decode().ok()?;
    if picture.width() > most || picture.height() > most * 2 {
        picture = picture.thumbnail(most, most * 2);
    }
    let picture = picture.into_rgba8();
    Some(Bitmap { width: picture.width(), height: picture.height(), rgba: picture.into_raw() })
}

/// Draws a picture so many pixels wide, for icons.
pub fn icon(bytes: &[u8], width: u32) -> Option<Bitmap> {
    if let Some(svg) = crate::gfx::svg::Svg::parse(bytes) {
        let (w, h) = svg.size();
        return Some(svg.draw(width, (width as f32 * h / w).round().max(1.0) as u32));
    }
    let picture = decode(bytes, 512)?;
    let whole = image::RgbaImage::from_raw(picture.width, picture.height, picture.rgba)?;
    let height = (width * picture.height / picture.width.max(1)).max(1);
    let small = image::imageops::resize(&whole, width, height, image::imageops::FilterType::Triangle);
    Some(Bitmap { width, height, rgba: small.into_raw() })
}

impl ImageView {
    pub fn load(files: &Files, path: &Path) -> ImageView {
        let bytes = files.read(path);
        let size = bytes.as_ref().map_or(0, Vec::len);
        let picture = bytes.map_err(|e| e.to_string()).and_then(|bytes| {
            let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().map_err(|e| e.to_string())?;
            let mut limits = image::Limits::default();
            limits.max_alloc = Some(256 << 20);
            reader.limits(limits);
            let picture = reader.decode().map_err(|e| e.to_string())?.into_rgba8();
            Ok(Rc::new(Bitmap { width: picture.width(), height: picture.height(), rgba: picture.into_raw() }))
        });
        ImageView { path: path.to_path_buf(), picture, bytes: size, zoom: None }
    }
}

impl App {
    pub fn paint_image(&mut self, p: &mut Painter<Hit>, id: GroupId, body: Rect, view: &mut ImageView) {
        let theme = self.theme.clone();
        p.fill(body, theme.color("editor.background"));
        p.region(body, Hit::Page(id, 0), Pointer::Default);
        let ink = Ink::new(13.0, theme.color("editor.foreground"));
        let picture = match &view.picture {
            Ok(picture) => picture,
            Err(error) => {
                let text = format!("An error occurred while loading the image: {error}");
                return p.text_center(Rect::new(body.x + 20.0, body.y + body.h * 0.4, body.w - 40.0, 20.0), &text, ink);
            }
        };
        let (w, h) = (picture.width as f32 / p.scale, picture.height as f32 / p.scale);
        let fit = ((body.w - 40.0) / w).min((body.h - 60.0) / h).min(1.0);
        let zoom = view.zoom.unwrap_or(fit);
        let (w, h) = ((w * zoom).round().max(1.0), (h * zoom).round().max(1.0));
        let place = Rect::new((body.x + (body.w - w) / 2.0).round(), (body.y + (body.h - 24.0 - h) / 2.0).round(), w, h);
        // Squares show through where the picture is transparent.
        p.clipped(place.intersect(body), |p| {
            p.fill(place, Color::hex(0x808080).alpha(0.25));
            let step = 8.0;
            for row in 0..((h / step).ceil().min(400.0) as usize) {
                for column in (row % 2..(w / step).ceil().min(400.0) as usize).step_by(2) {
                    p.fill(Rect::new(place.x + column as f32 * step, place.y + row as f32 * step, step, step), Color::hex(0x808080).alpha(0.25));
                }
            }
            p.image(place, picture);
        });
        let size = if view.bytes > 1 << 20 { format!("{:.2}MB", view.bytes as f32 / 1_048_576.0) } else { format!("{:.2}KB", view.bytes as f32 / 1024.0) };
        let text = format!("{}x{}   {size}   {}%", picture.width, picture.height, (zoom * 100.0).round());
        p.text_center(Rect::new(body.x, body.bottom() - 24.0, body.w, 20.0), &text, Ink::new(12.0, theme.color("descriptionForeground")));
    }
}
