//! Shows the two versions of a changed image in place of a text diff.

use std::io::Cursor;

use eframe::egui::{self, pos2, vec2, Align, Color32, ColorImage, Layout, Painter, Rect, RichText, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, UiBuilder, Vec2};
use gc_git::BinarySide;
use image::{DynamicImage, ImageDecoder, ImageReader, Limits};

use crate::i18n::t;
use crate::tf;
use crate::theme;

/// Larger images are scaled down before they go to the graphics card.
const MAX_TEXTURE: usize = 2048;
/// Memory that decoding one image may take.
const MAX_DECODED: u64 = 256 * 1024 * 1024;
/// Images up to this size, such as icons, are shown enlarged.
const SMALL: f32 = 64.0;
const ENLARGE: f32 = 4.0;
const GAP: f32 = 12.0;

pub struct Picture {
    /// Size of the image itself, not of the texture.
    size: Vec2,
    /// The image, then ever smaller copies of it: scaling far down in one step while drawing looks jagged.
    textures: Vec<TextureHandle>,
    transparent: bool,
}

pub struct Side {
    bytes: u64,
    /// `None`: not an image we can read, or too large.
    picture: Option<Picture>,
}

pub struct ImageDiff {
    old: Option<Side>,
    new: Option<Side>,
    /// The files differ, but not in what they show.
    same_pixels: bool,
}

fn decode(data: &[u8]) -> Option<DynamicImage> {
    let mut reader = ImageReader::new(Cursor::new(data)).with_guessed_format().ok()?;
    let mut limits = Limits::default();
    limits.max_alloc = Some(MAX_DECODED);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().ok()?;
    // Photos are often stored on their side, with a note on how to turn them.
    let orientation = decoder.orientation().ok();
    let mut image = DynamicImage::from_decoder(decoder).ok()?;
    if let Some(o) = orientation {
        image.apply_orientation(o);
    }
    // The graphics card refuses an empty texture.
    (image.width() > 0 && image.height() > 0).then_some(image)
}

fn picture(ctx: &egui::Context, image: DynamicImage) -> Picture {
    let size = vec2(image.width() as f32, image.height() as f32);
    let max = ctx.input(|i| i.max_texture_side).min(MAX_TEXTURE) as u32;
    let mut image = if image.width().max(image.height()) > max { image.thumbnail(max, max) } else { image }.into_rgba8();
    let transparent = image.pixels().any(|p| p.0[3] < 255);
    let mut textures = Vec::new();
    loop {
        let (w, h) = image.dimensions();
        let color = ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &image);
        let options = TextureOptions { magnification: egui::TextureFilter::Nearest, ..TextureOptions::LINEAR };
        textures.push(ctx.load_texture("image_diff", color, options));
        if w.max(h) <= 256 {
            return Picture { size, textures, transparent };
        }
        image = image::imageops::thumbnail(&image, (w / 2).max(1), (h / 2).max(1));
    }
}

/// Decodes the two versions of a binary file; `None` if neither is an image we can show. Slow, not for the UI thread.
pub fn load(ctx: &egui::Context, old: Option<BinarySide>, new: Option<BinarySide>) -> Option<ImageDiff> {
    let image = |s: &Option<BinarySide>| s.as_ref().and_then(|s| decode(s.data.as_deref()?));
    let (old_image, new_image) = (image(&old), image(&new));
    if old_image.is_none() && new_image.is_none() {
        return None;
    }
    let same_pixels = old_image.is_some() && old_image == new_image && old != new;
    let side = |s: Option<BinarySide>, image: Option<DynamicImage>| s.map(|s| Side { bytes: s.size, picture: image.map(|i| picture(ctx, i)) });
    Some(ImageDiff { old: side(old, old_image), new: side(new, new_image), same_pixels })
}

fn file_size(bytes: u64) -> String {
    match bytes as f64 {
        b if b < 1000.0 => format!("{bytes} B"),
        b if b < 999_950.0 => format!("{:.1} KB", b / 1000.0),
        b => format!("{:.1} MB", b / 1_000_000.0),
    }
}

/// How much to scale images of these sizes so that each fits into `space`. Both get the same scale, so that a change
/// in size can be seen.
fn scale(sizes: &[Vec2], space: Vec2) -> f32 {
    let largest = sizes.iter().fold(Vec2::ZERO, |a, b| a.max(*b));
    let limit = if largest.max_elem() <= SMALL { ENLARGE } else { 1.0 };
    (space.x / largest.x).min(space.y / largest.y).clamp(0.0, limit)
}

/// `split`: the versions next to each other, otherwise one above the other.
pub fn show(ui: &mut egui::Ui, diff: &ImageDiff, split: bool) {
    if diff.same_pixels {
        egui::Panel::top("same_pixels").frame(egui::Frame::NONE.inner_margin(10)).show(ui, |ui| {
            let text = t("Both versions show the same picture; only other data in the file changed, such as its compression or metadata.");
            ui.label(RichText::new(text).color(theme::c().text_dim));
        });
    }
    let area = ui.available_rect_before_wrap().shrink(GAP);
    let sides: Vec<(&str, Color32, &Side)> = match (&diff.old, &diff.new) {
        (Some(old), Some(new)) => vec![(t("Before"), theme::c().red, old), (t("After"), theme::c().green, new)],
        (None, Some(new)) => vec![(t("New image"), theme::c().green, new)],
        (Some(old), None) => vec![(t("Deleted image"), theme::c().red, old)],
        (None, None) => return,
    };
    let caption = ui.spacing().interact_size.y + 6.0;
    let n = sides.len() as f32;
    let step = if split { vec2((area.width() + GAP) / n, 0.0) } else { vec2(0.0, (area.height() + GAP) / n) };
    let cell = if split { vec2(step.x - GAP, area.height()) } else { vec2(area.width(), step.y - GAP) }.max(vec2(1.0, caption + 1.0));
    let sizes: Vec<Vec2> = sides.iter().filter_map(|s| Some(s.2.picture.as_ref()?.size)).collect();
    let scale = scale(&sizes, cell - vec2(0.0, caption));

    for (i, (title, color, side)) in sides.into_iter().enumerate() {
        let rect = Rect::from_min_size(area.min + step * i as f32, cell);
        let mut info = file_size(side.bytes);
        if let Some(p) = &side.picture {
            info = format!("{} × {} px · {info}", p.size.x, p.size.y);
        }
        let top = rect.with_max_y(rect.top() + caption);
        ui.scope_builder(UiBuilder::new().max_rect(top).layout(Layout::left_to_right(Align::Center)), |ui| {
            ui.label(RichText::new(title).font(theme::semibold(13.5)).color(color));
            ui.add(egui::Label::new(RichText::new(&info).color(theme::c().text_dim)).truncate());
        });
        let space = rect.with_min_y(top.bottom());
        let Some(p) = &side.picture else {
            ui.scope_builder(UiBuilder::new().max_rect(space), |ui| {
                ui.label(RichText::new(t("This version can't be shown: it is too large or not a supported image.")).color(theme::c().text_dim));
            });
            continue;
        };
        let shown = Rect::from_center_size(space.center(), (p.size * scale).max(Vec2::splat(1.0)));
        let resp = ui.interact(shown, ui.scope_id().with(("image", i)), Sense::hover());
        crate::rows::name(&resp, &tf!("{title}: image", title));
        let painter = ui.painter_at(space.expand(1.0));
        if p.transparent {
            checkerboard(&painter, shown);
        }
        let pixels = shown.size() * ui.ctx().pixels_per_point();
        let enough = |t: &&TextureHandle| t.resolution()[0] as f32 >= pixels.x && t.resolution()[1] as f32 >= pixels.y;
        let texture = p.textures.iter().rev().find(enough).unwrap_or(&p.textures[0]);
        painter.image(texture.id(), shown, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        painter.rect_stroke(shown, 0.0, Stroke::new(1.0, theme::c().border), StrokeKind::Outside);
    }
}

/// The usual sign for transparency.
fn checkerboard(p: &Painter, r: Rect) {
    const TILE: f32 = 10.0;
    let p = p.with_clip_rect(p.clip_rect().intersect(r));
    p.rect_filled(r, 0.0, theme::c().panel);
    for y in 0..(r.height() / TILE).ceil() as usize {
        for x in (y % 2..(r.width() / TILE).ceil() as usize).step_by(2) {
            p.rect_filled(Rect::from_min_size(r.min + vec2(x as f32, y as f32) * TILE, Vec2::splat(TILE)), 0.0, theme::c().panel_hi);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageFormat, RgbaImage};

    fn file(w: u32, h: u32, color: [u8; 4], format: ImageFormat) -> Option<BinarySide> {
        let image = DynamicImage::from(RgbaImage::from_pixel(w, h, image::Rgba(color)));
        let mut data = Cursor::new(Vec::new());
        if format == ImageFormat::Jpeg { image.into_rgb8().write_to(&mut data, format) } else { image.write_to(&mut data, format) }.unwrap();
        raw(data.into_inner())
    }

    fn raw(data: Vec<u8>) -> Option<BinarySide> {
        Some(BinarySide { size: data.len() as u64, data: Some(data) })
    }

    #[test]
    fn reads_every_supported_format() {
        let ctx = egui::Context::default();
        for format in [ImageFormat::Png, ImageFormat::Jpeg, ImageFormat::Bmp, ImageFormat::Ico] {
            let d = load(&ctx, None, file(20, 10, [200, 0, 0, 255], format)).unwrap_or_else(|| panic!("{format:?}"));
            assert!(d.old.is_none() && !d.same_pixels);
            let p = d.new.unwrap().picture.unwrap();
            assert_eq!((p.size, p.transparent), (vec2(20.0, 10.0), false), "{format:?}");
        }
        assert!(load(&ctx, None, file(2, 2, [0, 0, 0, 100], ImageFormat::Png)).unwrap().new.unwrap().picture.unwrap().transparent);
    }

    #[test]
    fn leaves_other_files_alone_and_shows_the_readable_side() {
        let ctx = egui::Context::default();
        let png = file(4, 4, [1, 2, 3, 255], ImageFormat::Png);
        let mut broken = png.clone().unwrap().data.unwrap();
        broken.truncate(40);
        let large = Some(BinarySide { size: 1 << 30, data: None });
        assert!(load(&ctx, raw(vec![0, 1, 2]), raw(broken.clone())).is_none());
        assert!(load(&ctx, None, large.clone()).is_none());
        for unreadable in [raw(broken), large, raw(Vec::new())] {
            let d = load(&ctx, unreadable, png.clone()).unwrap();
            assert!(d.old.unwrap().picture.is_none() && d.new.unwrap().picture.is_some());
        }
    }

    #[test]
    fn notices_when_only_the_file_data_changed() {
        let ctx = egui::Context::default();
        let png = file(4, 4, [1, 2, 3, 255], ImageFormat::Png);
        let bmp = file(4, 4, [1, 2, 3, 255], ImageFormat::Ico);
        assert!(load(&ctx, png.clone(), bmp).unwrap().same_pixels);
        assert!(!load(&ctx, png.clone(), png.clone()).unwrap().same_pixels, "only the file mode changed");
        assert!(!load(&ctx, png, file(4, 4, [9, 2, 3, 255], ImageFormat::Png)).unwrap().same_pixels);
    }

    #[test]
    fn turns_a_photo_the_way_it_was_taken() {
        let mut data = file(20, 10, [1, 2, 3, 255], ImageFormat::Jpeg).unwrap().data.unwrap();
        // An EXIF block that holds only "orientation 6": turn clockwise.
        let exif = b"\xff\xe1\x00\x22Exif\0\0MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0";
        data.splice(2..2, exif.iter().copied());
        let d = load(&egui::Context::default(), None, raw(data)).unwrap();
        assert_eq!(d.new.unwrap().picture.unwrap().size, vec2(10.0, 20.0));
    }

    #[test]
    fn an_empty_bitmap_is_not_an_image() {
        let mut data = file(4, 4, [1, 2, 3, 255], ImageFormat::Bmp).unwrap().data.unwrap();
        data[18..22].fill(0);
        assert!(load(&egui::Context::default(), None, raw(data)).is_none());
    }

    #[test]
    fn large_and_thin_images_fit_a_texture() {
        let ctx = egui::Context::default();
        let p = load(&ctx, None, file(5000, 1, [1, 2, 3, 255], ImageFormat::Png)).unwrap().new.unwrap().picture.unwrap();
        assert_eq!(p.size, vec2(5000.0, 1.0));
        assert!(p.textures.iter().all(|t| t.resolution()[0] <= MAX_TEXTURE && t.resolution()[1] >= 1));
        assert!(p.textures.last().unwrap().resolution()[0] <= 256);
    }

    #[test]
    fn both_versions_get_the_same_scale() {
        let space = vec2(400.0, 300.0);
        assert_eq!(scale(&[vec2(800.0, 100.0), vec2(100.0, 600.0)], space), 0.5);
        assert_eq!(scale(&[vec2(200.0, 100.0)], space), 1.0, "never blown up");
        assert_eq!(scale(&[vec2(16.0, 16.0)], space), ENLARGE, "but icons are");
        assert_eq!(scale(&[vec2(16.0, 16.0), vec2(300.0, 300.0)], space), 1.0);
    }

    #[test]
    fn names_file_sizes() {
        assert_eq!([0, 999, 1000, 999_949, 999_950, 12_340_000].map(file_size), ["0 B", "999 B", "1.0 KB", "999.9 KB", "1.0 MB", "12.3 MB"]);
    }
}
