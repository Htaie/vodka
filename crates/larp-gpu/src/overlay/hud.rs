//! Text for F9. Rasterize into a private, top-down DIB on the sampler
//! worker. No window DC, font files or UI thread.
use std::sync::OnceLock;
use windows::Win32::Foundation::{COLORREF, RECT, SIZE};
use windows::Win32::Graphics::Gdi::*;
use windows::core::w;

use super::{Band, Look, OverlayPalette, Panel, Tone, row_height};

pub(super) const PALETTE: OverlayPalette = OverlayPalette {
    bg: [21, 23, 28],
    border: [54, 59, 67],
    surface: [58, 64, 74],
    fg: [248, 249, 252],
    fg_muted: [188, 195, 207],
    accent: [100, 205, 248],
    ok: [110, 229, 179],
    warn: [255, 183, 92],
    ..OverlayPalette::EMBER
};

pub(super) fn colour(tone: Tone) -> [u8; 3] {
    match tone {
        Tone::Heading | Tone::Text => PALETTE.fg,
        Tone::Dim => PALETTE.fg_muted,
        Tone::Value => PALETTE.accent,
        Tone::Now => PALETTE.ok,
        Tone::Fixed | Tone::Later => PALETTE.warn,
        Tone::Rgb(rgb) => rgb,
    }
}

fn russian() -> bool {
    static RU: OnceLock<bool> = OnceLock::new();
    *RU.get_or_init(|| {
        let locale = std::env::var("LARP_GAME_LANGUAGE").unwrap_or_default();
        let locale = locale.trim();
        if !["", "auto", "system", "default"].iter().any(|key| locale.eq_ignore_ascii_case(key))
            && locale.len() <= 32
            && locale.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return locale
                .split(['-', '_'])
                .next()
                .is_some_and(|lang| lang.eq_ignore_ascii_case("ru"));
        }
        // Match the title's automatic language selection.
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetUserDefaultLocaleName(name: *mut u16, count: i32) -> i32;
        }
        let mut name = [0u16; 85];
        // SAFETY: name has space for the given number of UTF-16 units.
        let n = unsafe { GetUserDefaultLocaleName(name.as_mut_ptr(), name.len() as i32) };
        n > 2 && name.starts_with(&[b'r' as u16, b'u' as u16])
    })
}

fn label(text: &str, ru: bool) -> &str {
    if !ru {
        return text;
    }
    match text {
        "Display incl. FG" => "С генерацией",
        "Render" => "Рендер",
        "longest" => "Долгий кадр",
        "Limiter" => "Предел",
        "GPU queues" => "Очереди GPU",
        "GPU power" => "Мощность GPU",
        "busiest thread" => "Пиковый поток",
        "VRAM / budget" => "VRAM / бюджет",
        "DXGI budget" => "Бюджет DXGI",
        "shared" => "Общая память",
        "pipelines" => "Конвейеры",
        "in progress" => "Сборка",
        "input age" => "Задержка ввода",
        "streamed textures" => "Потоковые текстуры",
        "texture objects" => "Текстуры",
        "title memory copies" => "Копии памяти игры",
        "fed graphics heap" => "Графическая куча",
        "geometry pieces" => "Геометрия",
        "ray tracing" => "Трассировка лучей",
        "bind scratch, tables" => "Таблицы привязок",
        "frame generation" => "Генерация кадров",
        "sharpening" => "Резкость",
        "ray reconstruction" => "Реконструкция лучей",
        "upload, staging" => "Загрузка",
        "read-backs" => "Чтение с GPU",
        "diagnostics" => "Диагностика",
        "alias pool, shared" => "Общая куча",
        "heaps' free space" => "Свободно в кучах",
        "named by no pool" => "Без категории",
        "the smaller ones" => "Мелкие пулы",
        _ => text,
    }
}

/// All handles stay local to one refresh. Destroying the private DC first
/// deselects its bitmap and font, including on an early return.
#[derive(Default)]
struct Canvas {
    dc: HDC,
    bitmap: HBITMAP,
    label: HFONT,
    value: HFONT,
    large: HFONT,
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: each handle was created by this canvas, or is null.
        unsafe {
            if !self.dc.is_invalid() {
                let _ = DeleteDC(self.dc);
            }
            for obj in [
                HGDIOBJ::from(self.bitmap),
                self.label.into(),
                self.value.into(),
                self.large.into(),
            ] {
                if !obj.is_invalid() {
                    let _ = DeleteObject(obj);
                }
            }
        }
    }
}

impl Canvas {
    fn new(look: Look, width: u32, height: u32) -> Option<(Self, *mut [u8; 4])> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                biHeight: -(height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let mut c = Canvas::default();
        // SAFETY: the DIB description and the font name live through the
        // calls. All GDI objects belong to this canvas until Drop.
        unsafe {
            c.dc = CreateCompatibleDC(None);
            if c.dc.is_invalid() {
                return None;
            }
            c.bitmap = CreateDIBSection(Some(c.dc), &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
            if bits.is_null() || SelectObject(c.dc, c.bitmap.into()).is_invalid() {
                return None;
            }
            let font = |px, weight: FONT_WEIGHT| {
                CreateFontW(
                    -(look.px(px) as i32),
                    0,
                    0,
                    0,
                    weight.0 as i32,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET,
                    OUT_DEFAULT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    ANTIALIASED_QUALITY,
                    0,
                    if weight == FW_SEMIBOLD {
                        w!("Segoe UI Semibold")
                    } else {
                        w!("Segoe UI")
                    },
                )
            };
            c.label = font(17, FW_NORMAL);
            c.value = font(17, FW_SEMIBOLD);
            c.large = font(32, FW_SEMIBOLD);
            if c.label.is_invalid() || c.value.is_invalid() || c.large.is_invalid() || SetBkMode(c.dc, TRANSPARENT) == 0
            {
                return None;
            }
        }
        Some((c, bits.cast()))
    }

    /// Return the width so the other column can be clipped before it.
    fn draw(&self, mut rect: RECT, font: HFONT, rgb: [u8; 3], text: &str, align: DRAW_TEXT_FORMAT) -> Option<i32> {
        if rect.left >= rect.right || text.is_empty() {
            return Some(0);
        }
        let mut wide: Vec<_> = text.encode_utf16().collect();
        let mut size = SIZE::default();
        let [r, g, b] = rgb;
        // SAFETY: a private DC with a live font; all buffers live through
        // the calls. No DT_MODIFYSTRING, so no extra text capacity needed.
        unsafe {
            if SelectObject(self.dc, font.into()).is_invalid()
                || !GetTextExtentPoint32W(self.dc, &wide, &mut size).as_bool()
            {
                return None;
            }
            SetTextColor(self.dc, COLORREF(u32::from_le_bytes([r, g, b, 0])));
            let flags = align | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS;
            if DrawTextW(self.dc, &mut wide, &mut rect, flags) == 0 {
                return None;
            }
        }
        Some(size.cx)
    }

    fn rows(&self, panel: &Panel, look: Look, width: u32, ru: bool) -> Option<()> {
        let margin = look.px(look.margin) as i32;
        let gap = look.px(8) as i32;
        let mut y = super::top(panel, &look);
        for row in &panel.rows {
            let top = look.px(y) as i32;
            y += row_height(&row.band, &look);
            let area = RECT {
                left: margin,
                right: width as i32 - margin,
                top,
                bottom: look.px(y) as i32,
            };
            match row.spans.as_slice() {
                [fps, unit, time] if row.band == Band::Head => {
                    let mid = width as i32 / 2;
                    let first = RECT { right: mid, ..area };
                    let at = self.draw(first, self.large, PALETTE.fg, &fps.text, DT_LEFT)?;
                    let unit_area = RECT {
                        left: margin + at + gap,
                        top: top + look.px(10) as i32,
                        ..first
                    };
                    self.draw(unit_area, self.value, PALETTE.fg_muted, &unit.text, DT_LEFT)?;
                    let second = RECT { left: mid, ..area };
                    let value = time.text.strip_suffix(" ms").unwrap_or(&time.text);
                    let unit = if ru { "мс" } else { "ms" };
                    let unit_area = RECT {
                        top: unit_area.top,
                        ..second
                    };
                    let at = self.draw(unit_area, self.value, PALETTE.fg_muted, unit, DT_RIGHT)?;
                    let number = RECT {
                        right: area.right - at - gap,
                        ..second
                    };
                    self.draw(number, self.large, PALETTE.fg, value, DT_RIGHT)?;
                }
                [key, val] => {
                    let mut text = val.text.clone();
                    if key.text == "Render" {
                        text = text.replace('x', "×").replace('>', "→");
                    }
                    if ru && key.text == "VRAM" {
                        text = text.replace("used ", "").replace("target", "цель");
                    }
                    if ru && text.ends_with(" ms") {
                        text = text.replace(" ms", " мс");
                    }
                    let name = if key.text == "Device" {
                        "GPU"
                    } else {
                        label(&key.text, ru)
                    };
                    let right = RECT {
                        left: area.left + look.px(if key.text == "Device" { 46 } else { 80 }) as i32,
                        ..area
                    };
                    let rgb = if val.tone == Tone::Value {
                        PALETTE.fg
                    } else {
                        colour(val.tone)
                    };
                    let n = self.draw(right, self.value, rgb, &text, DT_RIGHT)?;
                    let left = RECT {
                        right: (area.right - n).max(right.left) - gap,
                        ..area
                    };
                    self.draw(left, self.label, colour(key.tone), name, DT_LEFT)?;
                }
                [tip] => {
                    self.draw(area, self.label, colour(tip.tone), &tip.text, DT_RIGHT)?;
                }
                _ => {}
            }
        }
        Some(())
    }
}

pub(super) fn text(panel: &Panel, look: Look, width: u32, height: u32, pixels: &mut [[u8; 3]]) -> bool {
    if pixels.len() != width as usize * height as usize {
        return false;
    }
    // At small scales GDI may snap strokes to a single pixel. Rasterize
    // text at 2x and box-filter it, leaving the measured graph untouched.
    let samples = if look.scale < 1.25 { 2 } else { 1 };
    let look = Look {
        scale: look.scale * samples as f32,
        ..look
    };
    let (w, h) = (width * samples, height * samples);
    let Some((canvas, bits)) = Canvas::new(look, w, h) else {
        return false;
    };
    // SAFETY: a top-down 32-bit DIB has exactly width*height BGRA pixels.
    // No GDI drawing is outstanding when the CPU writes it.
    let [r, g, b] = PALETTE.bg;
    let len = w as usize * h as usize;
    unsafe { std::slice::from_raw_parts_mut(bits, len) }.fill([b, g, r, 0]);
    let drawn = canvas.rows(panel, look, w, russian());
    // SAFETY: flush this thread's GDI work before reading the DIB.
    if !unsafe { GdiFlush() }.as_bool() || drawn.is_none() {
        return false;
    }
    // SAFETY: as above. The canvas owns the live DIB through this copy.
    let src = unsafe { std::slice::from_raw_parts(bits, len) };
    for (dst, rows) in pixels
        .chunks_exact_mut(width as usize)
        .zip(src.chunks_exact((w * samples) as usize))
    {
        for (x, pixel) in dst.iter_mut().enumerate() {
            let rgb = if samples == 2 {
                let i = x * 2;
                let j = i + w as usize;
                std::array::from_fn(|c| {
                    let sum: u16 = [i, i + 1, j, j + 1].iter().map(|&at| u16::from(rows[at][2 - c])).sum();
                    ((sum + 2) / 4) as u8
                })
            } else {
                let [b, g, r, _] = rows[x];
                [r, g, b]
            };
            if rgb != PALETTE.bg {
                *pixel = rgb;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::{Row, Span};

    #[test]
    fn host_text_rasterizes_at_fractional_scales() {
        assert_eq!(label("Render", false), "Render");
        assert_eq!(label("Render", true), "Рендер");
        let row = Row {
            band: Band::Plain,
            spans: vec![
                Span {
                    column: 0,
                    text: "Устройство".into(),
                    tone: Tone::Dim,
                },
                Span {
                    column: 13,
                    text: "Example Graphics 7800".into(),
                    tone: Tone::Heading,
                },
            ],
        };
        let panel = Panel {
            columns: 30,
            rows: vec![row],
        };
        for scale in [0.5, 0.75, 0.9375, 1.5, 2.0] {
            let look = Look::corner(scale);
            let (w, h) = super::super::size(&panel, &look);
            let (w, h) = (look.px(w), look.px(h));
            let mut pixels = vec![PALETTE.bg; (w * h) as usize];
            assert!(text(&panel, look, w, h, &mut pixels));
            assert!(
                pixels
                    .chunks_exact(w as usize)
                    .any(|p| p[..w as usize / 4].iter().any(|&v| v != PALETTE.bg))
            );
            assert!(
                pixels
                    .chunks_exact(w as usize)
                    .any(|p| p[w as usize / 2..].iter().any(|&v| v != PALETTE.bg))
            );
            assert!(pixels[..w as usize].iter().all(|&v| v == PALETTE.bg));
        }
    }
}
