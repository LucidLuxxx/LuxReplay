//! Draws the overlay: a panel of dark glass. Done by the processor, once a second, so that it takes nothing from the
//! graphics card the game needs.

use windows::core::{w, Result};
use windows::Win32::Foundation::{COLORREF, SIZE};
use windows::Win32::Graphics::Gdi::*;

pub type Color = [u8; 3];
pub const WHITE: Color = [255, 255, 255];
/// Less important.
pub const DIM: Color = [175, 175, 175];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Size {
    Big,
    Normal,
    Small,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Span {
    pub text: String,
    pub size: Size,
    pub color: Color,
}

pub fn span(text: impl Into<String>, size: Size, color: Color) -> Span {
    Span { text: text.into(), size, color }
}

#[derive(Clone, PartialEq, Debug)]
pub enum Row {
    /// What stands on the left, and on the right.
    Text(Vec<Span>, Vec<Span>),
    /// A line of a table: what it is about, and three columns on the right.
    Cells([Span; 4]),
    /// A thin line between two groups.
    Line,
}

/// Blue, green, red, alpha; the colours are multiplied with alpha already, as Windows wants them.
pub struct Image {
    pub width: i32,
    pub height: i32,
    /// Room around the panel for its shadow.
    pub margin: i32,
    pub pixels: Vec<u32>,
}

/// Letters are drawn so many times as large and then reduced: Windows' own small letters look jagged.
const FINE: i32 = 4;

/// Distance to the edge of the panel, in pixels; negative inside.
fn rounded(p: (f32, f32), half: (f32, f32), radius: f32) -> f32 {
    let (x, y) = (p.0.abs() - half.0 + radius, p.1.abs() - half.1 + radius);
    x.max(0.0).hypot(y.max(0.0)) + x.max(y).min(0.0) - radius
}

/// Colour (multiplied with alpha) and alpha of the panel at this distance from its edge.
fn glass(d: f32) -> [f32; 4] {
    let mut out = [0.0, 0.0, 0.0, 0.35 * (-d.max(0.0) * 0.12).exp()];
    over(&mut out, [0.035, 0.045, 0.075], 0.8 * (0.5 - d).clamp(0.0, 1.0));
    over(&mut out, [1.0; 3], 0.16 * (1.0 - (d + 1.0).abs()).clamp(0.0, 1.0));
    out
}

fn over(under: &mut [f32; 4], color: [f32; 3], alpha: f32) {
    for (u, c) in under.iter_mut().zip([color[0], color[1], color[2], 1.0]) {
        *u = *u * (1.0 - alpha) + c * alpha;
    }
}

/// A span in its place, in fine pixels.
struct Placed<'a> {
    span: &'a Span,
    x: i32,
    y: i32,
    size: SIZE,
}

/// `screen_height` decides how large everything is.
pub fn render(rows: &[Row], screen_height: u32) -> Result<Image> {
    // (Never narrower than this, so that the panel doesn't change its size with every figure.)
    render_from(24, rows, screen_height)
}

/// `least`: the least width, in small letters.
pub fn render_from(least: i32, rows: &[Row], screen_height: u32) -> Result<Image> {
    let h = screen_height as i32;
    let px = |s: Size| match s {
        Size::Big => (h / 34).max(20),
        Size::Normal => (h / 62).max(13),
        Size::Small => (h / 76).max(12),
    };
    let space = (px(Size::Normal), px(Size::Normal) * 3 / 4);
    let gap = px(Size::Small) / 5;
    let margin = 24;
    unsafe {
        let dc = CreateCompatibleDC(None);
        let old_font = GetCurrentObject(dc, OBJ_FONT);
        let fonts = [Size::Big, Size::Normal, Size::Small].map(|s| {
            let weight = if s == Size::Small { FW_NORMAL } else { FW_SEMIBOLD };
            let font = CreateFontW(-px(s) * FINE, 0, 0, 0, weight.0 as i32, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, ANTIALIASED_QUALITY, 0, w!("Segoe UI"));
            SelectObject(dc, font.into());
            let mut m = TEXTMETRICW::default();
            let _ = GetTextMetricsW(dc, &mut m);
            (font, m.tmAscent, m.tmHeight)
        });
        let font = |s: Size| &fonts[s as usize];
        let measure = |s: &Span| {
            SelectObject(dc, font(s.size).0.into());
            let wide: Vec<u16> = s.text.encode_utf16().collect();
            let mut size = SIZE::default();
            let _ = GetTextExtentPoint32W(dc, &wide, &mut size);
            size
        };
        let width_of = |spans: &[Span]| spans.iter().map(|s| measure(s).cx).sum::<i32>();

        let mut inner = px(Size::Small) * least * FINE;
        // Of a table: the widest name, and the widest cell with the room before it.
        let cells = || rows.iter().filter_map(|r| if let Row::Cells(c) = r { Some(c) } else { None });
        let name = cells().map(|c| measure(&c[0]).cx).max().unwrap_or(0);
        let column = cells().flat_map(|c| &c[1..]).map(|s| measure(s).cx).max().unwrap_or(0) + px(Size::Normal) * FINE;
        if name > 0 {
            inner = inner.max(name + 3 * column);
        }
        for r in rows {
            if let Row::Text(left, right) = r {
                let between = if left.is_empty() || right.is_empty() { 0 } else { px(Size::Normal) * FINE };
                inner = inner.max(width_of(left) + width_of(right) + between);
            }
        }
        let (mut placed, mut lines) = (Vec::new(), Vec::new());
        let mut y = (margin + space.1) * FINE;
        for (i, r) in rows.iter().enumerate() {
            if i > 0 {
                y += gap * FINE;
            }
            match r {
                Row::Line => {
                    y += gap * FINE;
                    lines.push(y / FINE);
                    y += (1 + gap) * FINE;
                }
                Row::Cells(c) => {
                    let ascent = c.iter().map(|s| font(s.size).1).max().unwrap_or(0);
                    let start = (margin + space.0) * FINE;
                    for (i, span) in c.iter().enumerate() {
                        let size = measure(span);
                        let x = if i == 0 { start } else { start + inner - (3 - i as i32) * column - size.cx };
                        placed.push(Placed { span, x, y: y + ascent - font(span.size).1, size });
                    }
                    y += c.iter().map(|s| font(s.size).2).max().unwrap_or(0);
                }
                Row::Text(left, right) => {
                    let all = || left.iter().chain(right);
                    let ascent = all().map(|s| font(s.size).1).max().unwrap_or(0);
                    let start = (margin + space.0) * FINE;
                    for (spans, mut x) in [(left, start), (right, start + inner - width_of(right))] {
                        for span in spans {
                            let size = measure(span);
                            placed.push(Placed { span, x, y: y + ascent - font(span.size).1, size });
                            x += size.cx;
                        }
                    }
                    y += all().map(|s| font(s.size).2).max().unwrap_or(0);
                }
            }
        }
        let width = inner / FINE + 1 + 2 * (space.0 + margin);
        let height = y / FINE + 1 + space.1 + margin;

        let result = letters(dc, &placed, |s| font(s).0, (width, height)).map(|cover| {
            let half = ((width - 2 * margin) as f32 / 2.0, (height - 2 * margin) as f32 / 2.0);
            let radius = h as f32 * 0.016;
            let mut picture: Vec<[f32; 4]> = (0..width * height)
                .map(|i| glass(rounded(((i % width) as f32 + 0.5 - width as f32 / 2.0, (i / width) as f32 + 0.5 - height as f32 / 2.0), half, radius)))
                .collect();
            for line in lines {
                for x in margin + space.0..width - margin - space.0 {
                    over(&mut picture[(line * width + x) as usize], [1.0; 3], 0.16);
                }
            }
            for p in &placed {
                let color = p.span.color.map(|c| c as f32 / 255.0);
                // (Two spans next to each other may share a column; each pixel belongs to the one that begins there.)
                for y in p.y / FINE..((p.y + p.size.cy) / FINE + 1).min(height) {
                    for x in p.x / FINE..((p.x + p.size.cx) / FINE).min(width) {
                        let i = (y * width + x) as usize;
                        over(&mut picture[i], color, cover[i]);
                    }
                }
            }
            let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
            let pixels = picture.iter().map(|&[r, g, b, a]| byte(a) << 24 | byte(r) << 16 | byte(g) << 8 | byte(b)).collect();
            Image { width, height, margin, pixels }
        });
        SelectObject(dc, old_font);
        for f in fonts {
            let _ = DeleteObject(f.0.into());
        }
        let _ = DeleteDC(dc);
        result
    }
}

/// A picture of 32 bits per pixel, top row first, that Windows can draw into.
pub unsafe fn bitmap(dc: HDC, width: i32, height: i32) -> Result<(HBITMAP, *mut u32)> {
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    let b = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
    Ok((b, bits as *mut u32))
}

/// How much of each pixel the letters cover, 0 to 1.
unsafe fn letters(dc: HDC, placed: &[Placed], font: impl Fn(Size) -> HFONT, (width, height): (i32, i32)) -> Result<Vec<f32>> {
    let (large, bits) = bitmap(dc, width * FINE, height * FINE)?;
    let old = SelectObject(dc, large.into());
    SetBkMode(dc, TRANSPARENT);
    SetTextColor(dc, COLORREF(0xFFFFFF));
    for p in placed {
        SelectObject(dc, font(p.span.size).into());
        let wide: Vec<u16> = p.span.text.encode_utf16().collect();
        let _ = TextOutW(dc, p.x, p.y, &wide);
    }
    let _ = GdiFlush();
    let (w, fine) = (width as usize, FINE as usize);
    let pixels = std::slice::from_raw_parts(bits, w * height as usize * fine * fine);
    let mut sums = vec![0u32; w * height as usize];
    for (y, row) in pixels.chunks_exact(w * fine).enumerate() {
        let to = &mut sums[y / fine * w..][..w];
        for (sum, block) in to.iter_mut().zip(row.chunks_exact(fine)) {
            *sum += block.iter().map(|p| p >> 8 & 0xFF).sum::<u32>();
        }
    }
    SelectObject(dc, old);
    let _ = DeleteObject(large.into());
    Ok(sums.iter().map(|&s| s as f32 / (255 * fine * fine) as f32).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panel_is_dark_glass_with_soft_edges() {
        assert!(glass(-20.0)[3] > 0.85 && glass(-20.0)[0] < 0.05);
        assert!(glass(10.0)[3] < 0.15 && glass(24.0)[3] < 0.03);
        assert!(glass(-1.0)[0] > glass(-5.0)[0], "a light edge");
    }

    #[test]
    fn text_stays_inside_and_sets_the_width() {
        let row = |t: &str| Row::Text(vec![span(t, Size::Normal, WHITE)], vec![span("12%", Size::Small, DIM)]);
        let short = render(&[row("x"), Row::Line, row("y")], 1080).unwrap();
        let other = render(&[row("xyz"), Row::Line, row("y")], 1080).unwrap();
        assert_eq!((short.width, short.height), (other.width, other.height), "it doesn't jump about");
        let long = render(&[row(&"long ".repeat(30))], 1080).unwrap();
        assert!(long.width > short.width && long.height < short.height);
        assert!(render(&[row("x")], 2160).unwrap().height > render(&[row("x")], 1080).unwrap().height);
        for i in [short, long] {
            assert_eq!(i.pixels.len(), (i.width * i.height) as usize);
            assert!(i.pixels.iter().any(|p| p & 0xFF > 200), "there are letters");
            assert!(i.pixels.iter().all(|p| [p >> 16 & 0xFF, p >> 8 & 0xFF, p & 0xFF].iter().all(|c| *c <= p >> 24)), "multiplied with alpha");
            let edge = (0..i.height).flat_map(|y| [i.pixels[(y * i.width) as usize], i.pixels[(y * i.width + i.width - 1) as usize]]);
            assert!(edge.into_iter().all(|p| p >> 24 < 12), "the shadow ends before the picture does");
        }
    }
}
