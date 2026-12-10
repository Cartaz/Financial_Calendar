//! Exact text widths for the bundled Noto Sans.
//!
//! iced_tiny_skia 0.13 ignores the per-text clip rectangle passed to
//! `fill_text` (`clip_bounds: _, // TODO` in its engine), so canvas-drawn cell
//! text has to be elided to its column before drawing: overflowing glyphs
//! would paint over the next column, and `Text::visible_bounds` would keep
//! them out of the damage region, leaving stale fragments on partial redraws.
//!
//! `Shaping::Basic` in cosmic-text lays out each codepoint at its `hmtx`
//! advance from the primary font, with no kerning and no fallback, so summing
//! the same advances here reproduces the shaped width.

use std::sync::OnceLock;

use iced::advanced::graphics::text::cosmic_text::ttf_parser::{Face, GlyphId};

use crate::core::constants::NOTO_SANS_TTF;

/// Ink can overhang the last advance by a fraction of a pixel.
const SAFETY_PX: f32 = 1.0;

struct Metrics {
    face: Face<'static>,
    units_per_em: f32,
    /// Advances in em for U+0000..=U+00FF, the hot path for cell text.
    latin1: [f32; 256],
    ellipsis: f32,
}

impl Metrics {
    fn advance_em(&self, c: char) -> f32 {
        match usize::try_from(u32::from(c)) {
            Ok(i) if i < self.latin1.len() => self.latin1[i],
            _ => lookup(&self.face, self.units_per_em, c),
        }
    }
}

fn lookup(face: &Face<'_>, units_per_em: f32, c: char) -> f32 {
    let glyph = face.glyph_index(c).unwrap_or(GlyphId(0));
    f32::from(face.glyph_hor_advance(glyph).unwrap_or(0)) / units_per_em
}

fn metrics() -> &'static Metrics {
    static METRICS: OnceLock<Metrics> = OnceLock::new();
    METRICS.get_or_init(|| {
        let face = Face::parse(NOTO_SANS_TTF, 0).expect("bundled Noto Sans must parse");
        let units_per_em = f32::from(face.units_per_em());
        let mut latin1 = [0.0; 256];
        for (code, slot) in (0u8..=255).zip(latin1.iter_mut()) {
            *slot = lookup(&face, units_per_em, char::from(code));
        }
        let ellipsis = lookup(&face, units_per_em, '…');
        Metrics {
            face,
            units_per_em,
            latin1,
            ellipsis,
        }
    })
}

/// Width in pixels of `s` laid out on one line at `size_px`.
#[cfg(test)]
pub fn text_width(s: &str, size_px: f32) -> f32 {
    let m = metrics();
    s.chars().map(|c| m.advance_em(c)).sum::<f32>() * size_px
}

/// Returns `s` unchanged when it fits in `max_width_px` at `size_px`;
/// otherwise the longest prefix that fits together with a trailing `…`.
pub fn elide_right(s: &str, max_width_px: f32, size_px: f32) -> String {
    let m = metrics();
    let limit_em = (max_width_px - SAFETY_PX).max(0.0) / size_px;
    let keep_limit_em = limit_em - m.ellipsis;
    let mut width_em = 0.0;
    let mut keep = 0;
    for (i, c) in s.char_indices() {
        width_em += m.advance_em(c);
        if width_em > limit_em {
            let mut out = String::with_capacity(keep + '…'.len_utf8());
            out.push_str(&s[..keep]);
            out.push('…');
            return out;
        }
        if width_em <= keep_limit_em {
            keep = i + c.len_utf8();
        }
    }
    s.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_text_is_unchanged() {
        assert_eq!(elide_right("USD", 100.0, 12.0), "USD");
        assert_eq!(elide_right("", 10.0, 12.0), "");
    }

    #[test]
    fn elided_text_fits_the_column() {
        let wide = "WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW";
        for max in [20.0, 57.0, 140.0, 320.0] {
            let out = elide_right(wide, max, 12.0);
            assert!(out.ends_with('…'), "{max}: {out}");
            assert!(text_width(&out, 12.0) <= max - SAFETY_PX, "{max}: {out}");
            // One more character would not have fitted.
            let n = out.chars().count() - 1;
            let longer: String = wide.chars().take(n + 1).chain(['…']).collect();
            assert!(text_width(&longer, 12.0) > max - SAFETY_PX, "{max}: {out}");
        }
    }

    #[test]
    fn non_latin1_text_is_cut_on_char_boundaries() {
        let s = "Indice dei prezzi — consumo ↑ ↓ €€€€€€€€€€€€€€€€€€";
        let out = elide_right(s, 120.0, 12.0);
        assert!(out.ends_with('…'));
        assert!(text_width(&out, 12.0) <= 119.0);
    }

    /// The table relies on these widths matching what cosmic-text lays out.
    #[test]
    fn widths_match_cosmic_text_basic_shaping() {
        use iced::advanced::graphics::text::cosmic_text::{
            Attrs, Buffer, Family, Metrics as CtMetrics, Shaping,
        };
        use iced::advanced::graphics::text::font_system;

        let mut fs = font_system().write().expect("font system lock");
        fs.load_font(std::borrow::Cow::Borrowed(NOTO_SANS_TTF));
        let fs = fs.raw();
        for (s, size) in [
            ("Consumer Price Index ex Food & Energy (YoY)", 12.0),
            ("ECB PRESIDENT LAGARDE SPEAKS AT PARLIAMENT", 12.0),
            ("Indice dei prezzi al consumo (m/m) ↑", 13.0),
            ("2 giorni 03:15  ·  corrispondenza 7", 10.0),
            ("Bundesbank-Präsident Nagel spricht — Ö€", 12.0),
        ] {
            let mut buffer = Buffer::new(fs, CtMetrics::new(size, size * 1.4));
            buffer.set_size(fs, None, None);
            buffer.set_text(
                fs,
                s,
                Attrs::new().family(Family::Name("Noto Sans")),
                Shaping::Basic,
            );
            buffer.shape_until_scroll(fs, false);
            let shaped = buffer.layout_runs().map(|r| r.line_w).fold(0.0, f32::max);
            let ours = text_width(s, size);
            assert!(
                (shaped - ours).abs() < 0.01,
                "{s:?}: cosmic {shaped} vs ours {ours}"
            );
        }
    }
}
