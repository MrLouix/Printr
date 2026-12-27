//! Rendu d'un ticket entier en image, pour les imprimantes qui n'impriment pas de texte elles-mêmes
//! (étiqueteuses Brother QL, rouleau continu de 62 mm : 696 points à 300 dpi).
//!
//! Les blocs gardent leur mise en page de 512 points (42 colonnes) : on l'agrandit ici. Le texte est
//! dessiné directement à la taille finale, les dessins de 512 points sont agrandis, et les images
//! déjà préparées à la largeur finale (`raster::image_width`) sont reprises telles quelles.

use std::sync::OnceLock;

use ab_glyph::{Font, FontRef, PxScale, ScaleFont, point};
use anyhow::Result;
use image::imageops::{self, FilterType};
use image::{GrayImage, Luma};

use crate::doc::{Align, Doc, Op, Style};
use crate::draw::{BLACK, WHITE, fill_rect};
use crate::raster::{LABEL_WIDTH, PRINT_WIDTH};

/// Largeur de la zone de texte sur 512 points : 42 colonnes de 12, ou 56 de 9.
const TEXT_WIDTH: u32 = 504;
/// Interligne par défaut des imprimantes à tickets, en points de la mise en page.
const LINE_SPACING: u32 = 30;
/// Marge blanche autour d'un QR code, en modules.
const QUIET: u32 = 4;

/// Points de la mise en page (512 de large) convertis en points de l'image.
fn scaled(dots: f32) -> f32 {
    dots * LABEL_WIDTH as f32 / PRINT_WIDTH as f32
}

fn font(bold: bool) -> &'static FontRef<'static> {
    static REGULAR: OnceLock<FontRef<'static>> = OnceLock::new();
    static BOLD: OnceLock<FontRef<'static>> = OnceLock::new();
    let load = |bytes: &'static [u8]| FontRef::try_from_slice(bytes).expect("police embarquée");
    if bold {
        BOLD.get_or_init(|| load(include_bytes!("../assets/fonts/DejaVuSansMono-Bold.ttf")))
    } else {
        REGULAR.get_or_init(|| load(include_bytes!("../assets/fonts/DejaVuSansMono.ttf")))
    }
}

/// Dessine le ticket en noir et blanc pur, une image par morceau entre deux coupes.
pub fn render(doc: &Doc) -> Result<Vec<GrayImage>> {
    let mut pages = Vec::new();
    let mut strips = Vec::new();
    for op in &doc.ops {
        match op {
            Op::Line { text, style } => strips.extend(lines(text, style)),
            Op::Image(img) => strips.push(enlarge(img)),
            Op::Qr { data, size } => strips.push(qr(data, *size)?),
            Op::Feed(n) => strips.push(blank(scaled((LINE_SPACING * u32::from(*n)) as f32).round() as u32)),
            Op::Cut => pages.extend(stack(&std::mem::take(&mut strips))),
        }
    }
    pages.extend(stack(&strips));
    anyhow::ensure!(!pages.is_empty(), crate::i18n::t("ticket vide", "empty ticket"));
    Ok(pages)
}

fn blank(height: u32) -> GrayImage {
    GrayImage::from_pixel(LABEL_WIDTH, height, WHITE)
}

/// Met les bandes bout à bout ; rien si elles sont toutes blanches.
fn stack(strips: &[GrayImage]) -> Option<GrayImage> {
    if strips.iter().all(|s| s.pixels().all(|p| p.0[0] == 255)) {
        return None;
    }
    let mut page = blank(strips.iter().map(GrayImage::height).sum());
    let mut y = 0;
    for strip in strips {
        imageops::replace(&mut page, strip, 0, i64::from(y));
        y += strip.height();
    }
    Some(page)
}

/// Une image de la largeur finale est reprise telle quelle : l'agrandir abîmerait son tramage. Un
/// dessin au trait de 512 points est agrandi, puis ramené au noir et blanc.
fn enlarge(img: &GrayImage) -> GrayImage {
    let fitted = if img.width() == LABEL_WIDTH {
        img.clone()
    } else {
        let width = (scaled(img.width() as f32).round() as u32).clamp(1, LABEL_WIDTH);
        let height = (f64::from(img.height()) * f64::from(width) / f64::from(img.width())).round().max(1.0) as u32;
        let mut large = imageops::resize(img, width, height, FilterType::Triangle);
        threshold(&mut large);
        large
    };
    let mut strip = blank(fitted.height());
    imageops::replace(&mut strip, &fitted, i64::from((LABEL_WIDTH - fitted.width()) / 2), 0);
    strip
}

fn threshold(img: &mut GrayImage) {
    for p in img.pixels_mut() {
        p.0[0] = if p.0[0] < 128 { 0 } else { 255 };
    }
}

/// QR code centré, au plus grand module entier qui respecte la taille demandée et la largeur.
fn qr(data: &str, size: u8) -> Result<GrayImage> {
    let code = qrcode::QrCode::with_error_correction_level(data.as_bytes(), qrcode::EcLevel::M)
        .map_err(|e| anyhow::anyhow!("QR code impossible : {e}"))?;
    let modules = code.width() as u32;
    let total = modules + 2 * QUIET;
    let module = (scaled(f32::from(size)).round() as u32).clamp(1, (LABEL_WIDTH / total).max(1));
    let mut strip = blank(total * module);
    let left = (LABEL_WIDTH.saturating_sub(modules * module)) / 2;
    let side = i64::from(module);
    for (i, color) in code.to_colors().into_iter().enumerate() {
        if color == qrcode::Color::Dark {
            let (mx, my) = (i as u32 % modules, i as u32 / modules);
            fill_rect(&mut strip, i64::from(left + mx * module), i64::from((QUIET + my) * module), side, side);
        }
    }
    Ok(strip)
}

/// Une ligne de texte, repliée comme le ferait l'imprimante si elle dépasse la largeur du style.
fn lines(text: &str, style: &Style) -> Vec<GrayImage> {
    let chars: Vec<char> = text.chars().collect();
    let columns = (TEXT_WIDTH / cell(style).0).max(1) as usize;
    if chars.is_empty() {
        return vec![line(&[], style)];
    }
    chars.chunks(columns).map(|part| line(part, style)).collect()
}

/// Case d'un caractère sur la mise en page : police A 12 × 24, police B 9 × 17, agrandies.
fn cell(style: &Style) -> (u32, u32) {
    let size = u32::from(style.size.max(1));
    if style.small { (9 * size, 17 * size) } else { (12 * size, 24 * size) }
}

fn line(chars: &[char], style: &Style) -> GrayImage {
    let (cell_w, cell_h) = cell(style);
    let height = scaled((cell_h + 6).max(LINE_SPACING) as f32).round() as u32;
    let mut strip = blank(height);

    let advance = scaled(cell_w as f32);
    let width = advance * chars.len() as f32;
    let area = scaled(TEXT_WIDTH as f32);
    let margin = (LABEL_WIDTH as f32 - area) / 2.0;
    let left = margin
        + match style.align {
            Align::Left => 0.0,
            Align::Center => (area - width) / 2.0,
            Align::Right => area - width,
        };

    // Corps qui donne à la police la chasse d'une case.
    let font = font(style.bold);
    let em = advance / (font.h_advance_unscaled(font.glyph_id('0')) / font.units_per_em().unwrap_or(2048.0));
    let scale = PxScale::from(em * font.height_unscaled() / font.units_per_em().unwrap_or(2048.0));
    let metrics = font.as_scaled(scale);
    let box_h = scaled(cell_h as f32);
    let baseline = (box_h - metrics.height()) / 2.0 + metrics.ascent();

    // Bandeau inversé : la case entière, comme sur l'imprimante.
    if style.reverse {
        let (x0, x1) = (left.round() as i64, (left + width).round() as i64);
        fill_rect(&mut strip, x0, 0, x1 - x0, i64::from(height));
    }
    let ink = if style.reverse { WHITE } else { BLACK };
    let drop = if style.reverse { (height as f32 - box_h) / 2.0 } else { 0.0 };
    for (i, &c) in chars.iter().enumerate() {
        let glyph = font.glyph_id(c).with_scale_and_position(scale, point(left + i as f32 * advance, baseline + drop));
        let Some(outline) = font.outline_glyph(glyph) else { continue };
        let bounds = outline.px_bounds();
        outline.draw(|x, y, coverage| {
            let (px, py) = (bounds.min.x as i64 + i64::from(x), bounds.min.y as i64 + i64::from(y));
            if coverage >= 0.5 && (0..i64::from(LABEL_WIDTH)).contains(&px) && (0..i64::from(height)).contains(&py) {
                strip.put_pixel(px as u32, py as u32, ink);
            }
        });
    }
    if style.underline {
        let (x0, x1) = (left.round() as i64, (left + width).round() as i64);
        let y = (box_h.round() as i64).min(i64::from(height) - 2);
        for py in y..y + 2 {
            for px in x0.max(0)..x1.min(i64::from(LABEL_WIDTH)) {
                strip.put_pixel(px as u32, py as u32, ink);
            }
        }
    }
    if style.upside_down { imageops::rotate180(&strip) } else { strip }
}

/// Les morceaux d'un ticket l'un sous l'autre, séparés par un trait gris (option `--png`).
pub fn sheet(pages: &[GrayImage]) -> GrayImage {
    const GAP: u32 = 24;
    let height = pages.iter().map(|p| p.height() + GAP).sum::<u32>() - GAP;
    let mut sheet = GrayImage::from_pixel(LABEL_WIDTH, height, Luma([160]));
    let mut y = 0;
    for page in pages {
        imageops::replace(&mut sheet, page, 0, i64::from(y));
        y += page.height() + GAP;
    }
    sheet
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dark(img: &GrayImage) -> Vec<(u32, u32)> {
        img.enumerate_pixels().filter(|(_, _, p)| p.0[0] == 0).map(|(x, y, _)| (x, y)).collect()
    }

    fn one(build: impl FnOnce(&mut Doc)) -> GrayImage {
        let mut doc = Doc::new();
        build(&mut doc);
        render(&doc).unwrap().remove(0)
    }

    #[test]
    fn pages_are_black_and_white_at_label_width() {
        let page = one(|d| {
            d.header("Météo").text("Été à Noël, 12 €", Style::default()).qr("https://example.com", 4);
        });
        assert_eq!(page.width(), LABEL_WIDTH);
        assert!(page.pixels().all(|p| matches!(p.0[0], 0 | 255)));
    }

    #[test]
    fn each_cut_starts_a_page_and_blank_ones_are_dropped() {
        let mut doc = Doc::new();
        doc.line("un", Style::default()).cut().line("deux", Style::default()).cut().feed(3);
        assert_eq!(render(&doc).unwrap().len(), 2);
        assert!(render(&Doc::new()).is_err());
    }

    #[test]
    fn full_lines_fit_and_longer_ones_wrap() {
        for style in [Style::default(), Style::default().small(), Style::default().size(2)] {
            let columns = (TEXT_WIDTH / cell(&style).0) as usize;
            assert_eq!(lines(&"M".repeat(columns), &style).len(), 1);
            assert_eq!(lines(&"M".repeat(columns + 1), &style).len(), 2);
        }
    }

    #[test]
    fn alignment_places_the_text() {
        let xs = |align| {
            let page = one(|d| {
                d.line("MM", Style::default().align(align));
            });
            let dots = dark(&page);
            (dots.iter().map(|d| d.0).min().unwrap(), dots.iter().map(|d| d.0).max().unwrap())
        };
        assert!(xs(Align::Left).1 < 60);
        assert!(xs(Align::Right).0 > LABEL_WIDTH - 60);
        let (a, b) = xs(Align::Center);
        assert!((a + b).abs_diff(LABEL_WIDTH) <= 3);
    }

    #[test]
    fn upside_down_is_the_line_turned_around() {
        let plain = line(&['L'], &Style::default());
        assert_eq!(line(&['L'], &Style::default().upside_down()), imageops::rotate180(&plain));
    }

    #[test]
    fn printable_characters_all_have_a_glyph() {
        // Tout ce que `cp858::normalize` laisse passer doit exister dans les deux polices.
        for c in crate::cp858::printable() {
            for bold in [false, true] {
                assert_ne!(font(bold).glyph_id(c).0, 0, "{c:?} absent");
            }
        }
    }

    #[test]
    fn prepared_photos_are_kept_and_drawings_enlarged() {
        // Un damier d'un point, le pire tramage : il ne survivrait pas à un agrandissement.
        let photo = GrayImage::from_fn(LABEL_WIDTH, 8, |x, y| if (x + y) % 2 == 0 { BLACK } else { WHITE });
        assert_eq!(enlarge(&photo), photo);
        let drawing = GrayImage::from_pixel(PRINT_WIDTH, 100, BLACK);
        assert_eq!(enlarge(&drawing).dimensions(), (LABEL_WIDTH, 136));
    }
}
