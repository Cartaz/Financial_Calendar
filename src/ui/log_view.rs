//! Virtualized collapsible log viewer rendering only visible lines.
//! Avoids building/shaping 250 `Text` widgets and retaining megabytes of
//! cosmic-text glyph buffers when opening the log drawer. Long entries still word-wrap like the
//! former `text(...)` column: only entries that cannot provably fit on one line are shaped
//! (once per width) to learn their wrapped height.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::text::{self as adv_text, Paragraph as _};
use iced::advanced::widget::{Tree, tree};
use iced::advanced::{Clipboard, Shell, Widget};
use iced::alignment::{Horizontal, Vertical};
use iced::{
    Background, Border, Color, Element, Event, Font, Length, Pixels, Point, Rectangle, Shadow,
    Size, mouse,
};
use suite_platform::LogEntry;
use suite_ui::theme::ThemeTokens;

const LINE_HEIGHT: f32 = 15.0;
const FONT_SIZE: f32 = 11.0;
/// Upper bound of any single glyph advance at `FONT_SIZE` (1 em plus margin); a line whose byte
/// length times this fits the width cannot wrap, so it needs no shaping.
const MAX_GLYPH_ADVANCE: f32 = FONT_SIZE + 1.0;
const SCROLLBAR_WIDTH: f32 = 6.0;
const LH_11: adv_text::LineHeight = adv_text::LineHeight::Absolute(Pixels(LINE_HEIGHT));

#[derive(Debug, Default)]
struct LogViewState {
    scroll_y: f32,
    scrollbar_hovered: bool,
    scrollbar_drag_start: Option<(f32, f32)>,
    /// `tops[i]` is entry `i`'s y offset and `tops[len]` the content height (set in `layout`).
    tops: Vec<f32>,
    /// Wrapped line counts of long entries keyed by (content hash, wrap width bits).
    measured: HashMap<(u64, u32), u16>,
}

fn format_line(entry: &LogEntry) -> String {
    format!("{} [{}] {}", entry.time, entry.level, entry.message)
}

fn text_width(bounds_w: f32) -> f32 {
    (bounds_w - SCROLLBAR_WIDTH - 2.0).max(20.0)
}

fn log_text<T>(content: T, bounds: Size) -> adv_text::Text<T> {
    adv_text::Text {
        content,
        bounds,
        size: Pixels(FONT_SIZE),
        line_height: LH_11,
        font: Font::with_name(ThemeTokens::FONT_NAME),
        horizontal_alignment: Horizontal::Left,
        vertical_alignment: Vertical::Top,
        shaping: adv_text::Shaping::Basic,
        wrapping: adv_text::Wrapping::Word,
    }
}

impl LogViewState {
    fn total_h(&self) -> f32 {
        self.tops.last().copied().unwrap_or(0.0)
    }

    fn max_scroll(&self, viewport_h: f32) -> f32 {
        (self.total_h() - viewport_h).max(0.0)
    }

    fn clamp(&mut self, viewport_h: f32) {
        let max_s = self.max_scroll(viewport_h);
        self.scroll_y = self.scroll_y.clamp(0.0, max_s);
    }

    /// Recomputes per-entry offsets for `text_w`, shaping only entries that may wrap.
    fn measure(&mut self, entries: &[LogEntry], text_w: f32) {
        let fit_bytes = (text_w / MAX_GLYPH_ADVANCE).floor() as usize;
        let width_key = text_w.to_bits();
        let mut measured = HashMap::new();
        self.tops.clear();
        self.tops.reserve(entries.len() + 1);
        let mut y = 0.0;
        for entry in entries {
            self.tops.push(y);
            // `time + " [" + level + "] " + message`, in bytes (>= chars).
            let len = entry.time.len() + entry.level.len() + entry.message.len() + 4;
            let lines = if len <= fit_bytes && !entry.message.contains(['\n', '\r', '\t']) {
                1
            } else {
                let mut hasher = DefaultHasher::new();
                (&entry.time, &entry.level, &entry.message).hash(&mut hasher);
                let key = (hasher.finish(), width_key);
                let lines = self.measured.get(&key).copied().unwrap_or_else(|| {
                    let line = format_line(entry);
                    let paragraph = <iced::Renderer as adv_text::Renderer>::Paragraph::with_text(
                        log_text(&line, Size::new(text_w, f32::INFINITY)),
                    );
                    (paragraph.min_bounds().height / LINE_HEIGHT)
                        .round()
                        .clamp(1.0, f32::from(u16::MAX)) as u16
                });
                measured.insert(key, lines);
                lines
            };
            y += f32::from(lines) * LINE_HEIGHT;
        }
        self.tops.push(y);
        // Keep only entries still present so the map stays bounded by the log capacity.
        self.measured = measured;
    }

    fn scrollbar_rect(&self, bounds: Rectangle) -> Option<(Rectangle, Rectangle)> {
        let total_h = self.total_h();
        if total_h <= bounds.height || bounds.height <= 1.0 {
            return None;
        }
        let rail = Rectangle {
            x: bounds.x + bounds.width - SCROLLBAR_WIDTH,
            y: bounds.y,
            width: SCROLLBAR_WIDTH,
            height: bounds.height,
        };
        let ratio = (bounds.height / total_h).clamp(0.0, 1.0);
        let scroller_h = (bounds.height * ratio).max(20.0).min(bounds.height);
        let max_scroll = (total_h - bounds.height).max(1.0);
        let progress = (self.scroll_y / max_scroll).clamp(0.0, 1.0);
        let scroller_y = bounds.y + progress * (bounds.height - scroller_h);
        let scroller = Rectangle {
            x: rail.x,
            y: scroller_y,
            width: SCROLLBAR_WIDTH,
            height: scroller_h,
        };
        Some((rail, scroller))
    }
}

pub struct VirtualLogView {
    entries: Vec<LogEntry>,
}

impl VirtualLogView {
    pub fn new(entries: Vec<LogEntry>) -> Self {
        Self { entries }
    }
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for VirtualLogView {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<LogViewState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(LogViewState::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &self,
        tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let size = limits.resolve(Length::Fill, Length::Fill, Size::ZERO);
        let state = tree.state.downcast_mut::<LogViewState>();
        state.measure(&self.entries, text_width(size.width));
        state.clamp(size.height);
        layout::Node::new(size)
    }

    fn on_event(
        &mut self,
        tree: &mut Tree,
        event: Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
        _clipboard: &mut dyn Clipboard,
        _shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) -> iced::event::Status {
        let bounds = layout.bounds();
        let visible = bounds.intersection(viewport).unwrap_or(bounds);
        let state = tree.state.downcast_mut::<LogViewState>();
        state.clamp(bounds.height);

        match event {
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                if cursor.is_over(visible) {
                    let dy = match delta {
                        mouse::ScrollDelta::Lines { y, .. } => y * 60.0,
                        mouse::ScrollDelta::Pixels { y, .. } => y,
                    };
                    if dy.abs() > 0.001 {
                        let old = state.scroll_y;
                        state.scroll_y =
                            (state.scroll_y - dy).clamp(0.0, state.max_scroll(bounds.height));
                        if (state.scroll_y - old).abs() > 0.001 {
                            return iced::event::Status::Captured;
                        }
                    }
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                // `cursor` (not the raw event position) honours parent translation and
                // `Cursor::Unavailable`, like the wheel and press handlers.
                let Some(position) = cursor.position() else {
                    state.scrollbar_hovered = false;
                    return iced::event::Status::Ignored;
                };
                if let Some((start_y, start_scroll)) = state.scrollbar_drag_start
                    && let Some((rail, scroller)) = state.scrollbar_rect(bounds)
                {
                    let track = (rail.height - scroller.height).max(1.0);
                    let max_s = state.max_scroll(bounds.height);
                    let delta_y = position.y - start_y;
                    state.scroll_y = (start_scroll + (delta_y / track) * max_s).clamp(0.0, max_s);
                    return iced::event::Status::Captured;
                }
                let over_sb = state
                    .scrollbar_rect(bounds)
                    .is_some_and(|(rail, _)| rail.contains(position));
                if over_sb != state.scrollbar_hovered {
                    state.scrollbar_hovered = over_sb;
                }
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some(pos) = cursor.position()
                    && let Some((rail, scroller)) = state.scrollbar_rect(bounds)
                    && rail.contains(pos)
                {
                    if !scroller.contains(pos) {
                        let track = (rail.height - scroller.height).max(1.0);
                        let rel = (pos.y - rail.y - scroller.height * 0.5).clamp(0.0, track);
                        let max_s = state.max_scroll(bounds.height);
                        state.scroll_y = (rel / track) * max_s;
                    }
                    state.scrollbar_drag_start = Some((pos.y, state.scroll_y));
                    return iced::event::Status::Captured;
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
                if state.scrollbar_drag_start.take().is_some() =>
            {
                return iced::event::Status::Captured;
            }
            _ => {}
        }

        iced::event::Status::Ignored
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        let state = tree.state.downcast_ref::<LogViewState>();
        if state.scrollbar_drag_start.is_some() {
            return mouse::Interaction::Grabbing;
        }
        if let Some(pos) = cursor.position()
            && state
                .scrollbar_rect(layout.bounds())
                .is_some_and(|(rail, _)| rail.contains(pos))
        {
            return mouse::Interaction::Pointer;
        }
        mouse::Interaction::default()
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        _theme: &iced::Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        use iced::advanced::Renderer as _;
        use iced::advanced::text::Renderer as _;

        let bounds = layout.bounds();
        let Some(visible) = bounds.intersection(viewport) else {
            return;
        };
        if visible.width <= 0.0 || visible.height <= 0.0 {
            return;
        }

        let state = tree.state.downcast_ref::<LogViewState>();
        let count = self.entries.len();
        // `tops` is rebuilt by `layout` for these exact entries; bail out on a stale tree.
        if state.tops.len() != count + 1 {
            return;
        }
        let scroll_y = state.scroll_y.clamp(0.0, state.max_scroll(bounds.height));
        let starts = &state.tops[..count];
        let first = starts.partition_point(|&t| t <= scroll_y).saturating_sub(1);
        let last = starts.partition_point(|&t| t < scroll_y + visible.height);
        let text_w = text_width(bounds.width);

        renderer.with_layer(visible, |renderer| {
            for (idx, entry) in self.entries.iter().enumerate().take(last).skip(first) {
                let top = state.tops[idx];
                let height = state.tops[idx + 1] - top;
                let col = if entry.level == "ERROR" {
                    ThemeTokens::ACCENT
                } else {
                    ThemeTokens::MUTED
                };
                renderer.fill_text(
                    log_text(format_line(entry), Size::new(text_w, height)),
                    Point::new(bounds.x, bounds.y + top - scroll_y),
                    col,
                    visible,
                );
            }

            if let Some((_, scroller)) = state.scrollbar_rect(bounds) {
                let sb_color = if state.scrollbar_drag_start.is_some() {
                    Some(ThemeTokens::TEXT)
                } else if state.scrollbar_hovered {
                    Some(ThemeTokens::MUTED)
                } else {
                    None
                };
                if let Some(color) = sb_color {
                    renderer.fill_quad(
                        Quad {
                            bounds: scroller,
                            border: Border {
                                color: Color::TRANSPARENT,
                                width: 0.0,
                                radius: 4.0.into(),
                            },
                            shadow: Shadow::default(),
                        },
                        Background::Color(color),
                    );
                }
            }
        });
    }
}

impl<'a, Message: 'a> From<VirtualLogView> for Element<'a, Message> {
    fn from(view: VirtualLogView) -> Self {
        Self::new(view)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(message: &str) -> LogEntry {
        LogEntry {
            time: "12:00:00".to_string(),
            level: "ERROR",
            message: message.to_string(),
        }
    }

    #[test]
    fn long_entries_wrap_and_short_ones_stay_single_line() {
        let long = "GET https://example.invalid/api/v1/calendar?from=2026-01-01 failed: ".repeat(6);
        let entries = vec![entry("ok"), entry(&long), entry("a\nb"), entry("done")];
        let mut state = LogViewState::default();
        state.measure(&entries, 300.0);

        assert_eq!(state.tops.len(), entries.len() + 1);
        assert_eq!(state.tops[1] - state.tops[0], LINE_HEIGHT);
        assert!(state.tops[2] - state.tops[1] >= 4.0 * LINE_HEIGHT);
        assert_eq!(state.tops[3] - state.tops[2], 2.0 * LINE_HEIGHT);
        assert_eq!(state.tops[4] - state.tops[3], LINE_HEIGHT);
        // Only entries that may wrap are shaped and cached.
        assert_eq!(state.measured.len(), 2);

        // Wider viewport: fewer wrapped lines, cache rekeyed by width and kept bounded.
        let narrow = state.total_h();
        state.measure(&entries, 1200.0);
        assert!(state.total_h() < narrow);
        assert_eq!(state.measured.len(), 2);
    }
}
