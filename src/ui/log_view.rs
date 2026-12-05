//! Virtualized collapsible log viewer rendering only visible lines.
//! Avoids building/shaping 250 `Text` widgets and retaining megabytes of
//! cosmic-text glyph buffers when opening the log drawer.

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::text as adv_text;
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
const SCROLLBAR_WIDTH: f32 = 6.0;
const LH_11: adv_text::LineHeight = adv_text::LineHeight::Absolute(Pixels(LINE_HEIGHT));

#[derive(Debug, Default)]
struct LogViewState {
    scroll_y: f32,
    scrollbar_hovered: bool,
    scrollbar_drag_start: Option<(f32, f32)>,
}

impl LogViewState {
    fn max_scroll(&self, count: usize, viewport_h: f32) -> f32 {
        ((count as f32) * LINE_HEIGHT - viewport_h).max(0.0)
    }

    fn clamp(&mut self, count: usize, viewport_h: f32) {
        let max_s = self.max_scroll(count, viewport_h);
        self.scroll_y = self.scroll_y.clamp(0.0, max_s);
    }

    fn scrollbar_rect(&self, bounds: Rectangle, count: usize) -> Option<(Rectangle, Rectangle)> {
        let total_h = (count as f32) * LINE_HEIGHT;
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
        state.clamp(self.entries.len(), size.height);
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
        state.clamp(self.entries.len(), bounds.height);

        match event {
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                if cursor.is_over(visible) {
                    let dy = match delta {
                        mouse::ScrollDelta::Lines { y, .. } => y * 45.0,
                        mouse::ScrollDelta::Pixels { y, .. } => y,
                    };
                    if dy.abs() > 0.001 {
                        let old = state.scroll_y;
                        state.scroll_y = (state.scroll_y - dy)
                            .clamp(0.0, state.max_scroll(self.entries.len(), bounds.height));
                        if (state.scroll_y - old).abs() > 0.001 {
                            return iced::event::Status::Captured;
                        }
                    }
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                if let Some((start_y, start_scroll)) = state.scrollbar_drag_start {
                    if let Some((rail, scroller)) = state.scrollbar_rect(bounds, self.entries.len())
                    {
                        let track = (rail.height - scroller.height).max(1.0);
                        let max_s = state.max_scroll(self.entries.len(), bounds.height);
                        let delta_y = position.y - start_y;
                        state.scroll_y = (start_scroll + (delta_y / track) * max_s).clamp(0.0, max_s);
                        return iced::event::Status::Captured;
                    }
                }
                let over_sb = state
                    .scrollbar_rect(bounds, self.entries.len())
                    .is_some_and(|(rail, _)| rail.contains(position));
                if over_sb != state.scrollbar_hovered {
                    state.scrollbar_hovered = over_sb;
                }
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some(pos) = cursor.position() {
                    if let Some((rail, scroller)) = state.scrollbar_rect(bounds, self.entries.len())
                    {
                        if rail.contains(pos) {
                            if !scroller.contains(pos) {
                                let track = (rail.height - scroller.height).max(1.0);
                                let rel = (pos.y - rail.y - scroller.height * 0.5).clamp(0.0, track);
                                let max_s = state.max_scroll(self.entries.len(), bounds.height);
                                state.scroll_y = (rel / track) * max_s;
                            }
                            state.scrollbar_drag_start = Some((pos.y, state.scroll_y));
                            return iced::event::Status::Captured;
                        }
                    }
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if state.scrollbar_drag_start.take().is_some() {
                    return iced::event::Status::Captured;
                }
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
        if let Some(pos) = cursor.position() {
            if state
                .scrollbar_rect(layout.bounds(), self.entries.len())
                .is_some_and(|(rail, _)| rail.contains(pos))
            {
                return mouse::Interaction::Pointer;
            }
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
        let scroll_y = state
            .scroll_y
            .clamp(0.0, state.max_scroll(count, bounds.height));

        let first = (scroll_y / LINE_HEIGHT).floor().max(0.0) as usize;
        let last = (((scroll_y + visible.height) / LINE_HEIGHT).ceil().max(0.0) as usize + 1)
            .min(count);

        let font = Font::with_name(ThemeTokens::FONT_NAME);
        let text_w = (bounds.width - SCROLLBAR_WIDTH - 2.0).max(20.0);

        renderer.with_layer(visible, |renderer| {
            for idx in first..last {
                let entry = &self.entries[idx];
                let y = bounds.y + (idx as f32) * LINE_HEIGHT - scroll_y;
                let col = if entry.level == "ERROR" {
                    ThemeTokens::ACCENT
                } else {
                    ThemeTokens::MUTED
                };
                let line = format!("{} [{}] {}", entry.time, entry.level, entry.message);
                renderer.fill_text(
                    adv_text::Text {
                        content: line,
                        bounds: Size::new(text_w, LINE_HEIGHT),
                        size: Pixels(11.0),
                        line_height: LH_11,
                        font,
                        horizontal_alignment: Horizontal::Left,
                        vertical_alignment: Vertical::Top,
                        shaping: adv_text::Shaping::Basic,
                        wrapping: adv_text::Wrapping::None,
                    },
                    Point::new(bounds.x, y),
                    col,
                    visible,
                );
            }

            if let Some((_, scroller)) = state.scrollbar_rect(bounds, count) {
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
