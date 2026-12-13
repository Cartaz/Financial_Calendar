//! Virtualized table body widget rendering only visible rows & columns.
//! Eliminates O(N_rows * N_cols) widget-tree construction, text shaping, and
//! memory retention while keeping pixel-exact parity with the Dark Neumorphism layout.

use std::cell::Cell;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use iced::advanced::image as adv_image;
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
use suite_ui::theme::ThemeTokens;

use crate::core::calendar_view::ViewRow;
use crate::core::models::ImpactLevel;
use crate::ui::text_metrics::elide_right;

pub const ROW_HEIGHT: f32 = 48.0;
const SCROLLBAR_WIDTH: f32 = 6.0;
const LH_12: adv_text::LineHeight = adv_text::LineHeight::Absolute(Pixels(17.0));
const LH_10: adv_text::LineHeight = adv_text::LineHeight::Absolute(Pixels(14.0));

#[derive(Debug, Default)]
struct TableState {
    scroll_y: f32,
    scrollbar_hovered: bool,
    scrollbar_drag_start: Option<(f32, f32)>, // (cursor_y, initial_scroll_y)
    last_coalesce_sig: Cell<(u64, u32, u32)>, // (coalesce_rev, scroll_y_bits, viewport_x_bits)
    parity: Cell<u8>,
    /// Wheel transaction mirroring iced's `Scrollable`: right after a wheel scroll, further
    /// wheel events stay captured even at the ends, so momentum cannot spill into the outer
    /// horizontal `Scrollable` (which turns vertical wheel lines into sideways movement).
    last_scrolled: Option<Instant>,
}

impl TableState {
    fn max_scroll(&self, row_count: usize, viewport_h: f32) -> f32 {
        ((row_count as f32) * ROW_HEIGHT - viewport_h).max(0.0)
    }

    fn clamp(&mut self, row_count: usize, viewport_h: f32) {
        let max_s = self.max_scroll(row_count, viewport_h);
        self.scroll_y = self.scroll_y.clamp(0.0, max_s);
    }

    fn scrollbar_rect(
        &self,
        visible: Rectangle,
        row_count: usize,
    ) -> Option<(Rectangle, Rectangle)> {
        let total_h = (row_count as f32) * ROW_HEIGHT;
        if total_h <= visible.height || visible.height <= 1.0 {
            return None;
        }
        let rail = Rectangle {
            x: visible.x + visible.width - SCROLLBAR_WIDTH,
            y: visible.y,
            width: SCROLLBAR_WIDTH,
            height: visible.height,
        };
        let ratio = (visible.height / total_h).clamp(0.0, 1.0);
        let scroller_h = (visible.height * ratio).max(20.0).min(visible.height);
        let max_scroll = (total_h - visible.height).max(1.0);
        let progress = (self.scroll_y / max_scroll).clamp(0.0, 1.0);
        let scroller_y = visible.y + progress * (visible.height - scroller_h);
        let scroller = Rectangle {
            x: rail.x,
            y: scroller_y,
            width: SCROLLBAR_WIDTH,
            height: scroller_h,
        };
        Some((rail, scroller))
    }
}

pub struct VirtualTable<'a, Message> {
    rows: &'a [ViewRow],
    columns: &'a [&'static str],
    col_widths: Vec<f32>,
    table_w: f32,
    content_w: f32,
    selected_row: Option<usize>,
    coalesce_rev: u64,
    flag_handles: &'a HashMap<&'static str, adv_image::Handle>,
    on_select: fn(usize) -> Message,
}

impl<'a, Message> VirtualTable<'a, Message> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        rows: &'a [ViewRow],
        columns: &'a [&'static str],
        col_widths: Vec<f32>,
        table_w: f32,
        content_w: f32,
        selected_row: Option<usize>,
        coalesce_rev: u64,
        flag_handles: &'a HashMap<&'static str, adv_image::Handle>,
        on_select: fn(usize) -> Message,
    ) -> Self {
        Self {
            rows,
            columns,
            col_widths,
            table_w,
            content_w,
            selected_row,
            coalesce_rev,
            flag_handles,
            on_select,
        }
    }
}

impl<'a, Message: 'a> Widget<Message, iced::Theme, iced::Renderer> for VirtualTable<'a, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<TableState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(TableState::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(self.content_w), Length::Fill)
    }

    fn layout(
        &self,
        tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let size = limits.resolve(Length::Fixed(self.content_w), Length::Fill, Size::ZERO);
        let state = tree.state.downcast_mut::<TableState>();
        state.clamp(self.rows.len(), size.height);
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
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) -> iced::event::Status {
        let bounds = layout.bounds();
        let Some(visible) = bounds.intersection(viewport) else {
            return iced::event::Status::Ignored;
        };
        let state = tree.state.downcast_mut::<TableState>();
        state.clamp(self.rows.len(), bounds.height);

        if let Some(last) = state.last_scrolled {
            let ends_transaction = match &event {
                Event::Mouse(
                    mouse::Event::ButtonPressed(_)
                    | mouse::Event::ButtonReleased(_)
                    | mouse::Event::CursorLeft,
                ) => true,
                Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                    last.elapsed() > Duration::from_millis(100)
                }
                _ => last.elapsed() > Duration::from_millis(1500),
            };
            if ends_transaction {
                state.last_scrolled = None;
            }
        }

        let sb = state.scrollbar_rect(visible, self.rows.len());

        match event {
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                if !cursor.is_over(visible) {
                    return iced::event::Status::Ignored;
                }
                let dy = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => -y * 60.0,
                    mouse::ScrollDelta::Pixels { y, .. } => -y,
                };
                if dy.abs() < f32::EPSILON {
                    return iced::event::Status::Ignored;
                }
                let prev = state.scroll_y;
                let max_s = state.max_scroll(self.rows.len(), bounds.height);
                state.scroll_y = (prev + dy).clamp(0.0, max_s);
                if (state.scroll_y - prev).abs() > f32::EPSILON {
                    state.last_scrolled = Some(Instant::now());
                    return iced::event::Status::Captured;
                }
                if state.last_scrolled.is_some() {
                    iced::event::Status::Captured
                } else {
                    iced::event::Status::Ignored
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                if let Some((start_y, start_scroll)) = state.scrollbar_drag_start
                    && let (Some(pos), Some((_, scroller))) = (cursor.position(), sb)
                {
                    let travel = (visible.height - scroller.height).max(1.0);
                    let max_s = state.max_scroll(self.rows.len(), bounds.height);
                    let delta_y = pos.y - start_y;
                    state.scroll_y = (start_scroll + (delta_y / travel) * max_s).clamp(0.0, max_s);
                    return iced::event::Status::Captured;
                }
                state.scrollbar_hovered = sb.is_some_and(|(rail, _)| cursor.is_over(rail));
                iced::event::Status::Ignored
            }
            Event::Mouse(mouse::Event::CursorLeft) => {
                state.scrollbar_hovered = false;
                iced::event::Status::Ignored
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let Some(pos) = cursor.position_over(visible) else {
                    return iced::event::Status::Ignored;
                };
                if let Some((rail, scroller)) = sb
                    && rail.contains(pos)
                {
                    if scroller.contains(pos) {
                        state.scrollbar_drag_start = Some((pos.y, state.scroll_y));
                    } else {
                        let travel = (visible.height - scroller.height).max(1.0);
                        let max_s = state.max_scroll(self.rows.len(), bounds.height);
                        let target =
                            ((pos.y - visible.y - scroller.height * 0.5) / travel).clamp(0.0, 1.0);
                        state.scroll_y = target * max_s;
                        state.scrollbar_drag_start = Some((pos.y, state.scroll_y));
                    }
                    return iced::event::Status::Captured;
                }
                if pos.x <= bounds.x + self.table_w {
                    let rel_y = (pos.y - bounds.y) + state.scroll_y;
                    if rel_y >= 0.0 {
                        let idx = (rel_y / ROW_HEIGHT).floor() as usize;
                        if idx < self.rows.len() {
                            shell.publish((self.on_select)(idx));
                            return iced::event::Status::Captured;
                        }
                    }
                }
                iced::event::Status::Ignored
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if state.scrollbar_drag_start.take().is_some() {
                    return iced::event::Status::Captured;
                }
                iced::event::Status::Ignored
            }
            _ => iced::event::Status::Ignored,
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        _renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        let state = tree.state.downcast_ref::<TableState>();
        if state.scrollbar_drag_start.is_some() {
            return mouse::Interaction::Grabbing;
        }
        if let Some(visible) = layout.bounds().intersection(viewport)
            && let Some((rail, _)) = state.scrollbar_rect(visible, self.rows.len())
            && cursor.is_over(rail)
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
        use iced::advanced::image::Renderer as ImageRenderer;
        use iced::advanced::text::Renderer as TextRenderer;

        let bounds = layout.bounds();
        let Some(visible) = bounds.intersection(viewport) else {
            return;
        };
        let state = tree.state.downcast_ref::<TableState>();
        let max_s = state.max_scroll(self.rows.len(), bounds.height);
        let scroll_y = state.scroll_y.clamp(0.0, max_s);

        let sig = (self.coalesce_rev, scroll_y.to_bits(), viewport.x.to_bits());
        let mut parity = state.parity.get();
        if state.last_coalesce_sig.get() != sig {
            state.last_coalesce_sig.set(sig);
            parity = (parity + 1) % 3;
            state.parity.set(parity);
        }

        // Single clipped layer for the table body (replaces Scrollable's layer, zero extra layers).
        // Sub-pixel parity collapses scattered cell diffs into 1 union damage rect on scroll/filter/sort
        // while keeping bit-identical clip mask (`anti_alias = false`) and 0 damage rects when idle.
        let layer_bounds = Rectangle {
            width: visible.width + (parity as f32) * 0.001,
            ..visible
        };

        let first_row = (scroll_y / ROW_HEIGHT).floor().max(0.0) as usize;
        let last_row = (((scroll_y + visible.height) / ROW_HEIGHT).ceil().max(0.0) as usize)
            .min(self.rows.len());

        let font = Font::with_name(ThemeTokens::FONT_NAME);

        renderer.with_layer(layer_bounds, |renderer| {
            // Window clear color is already `ThemeTokens::SURFACE`, so no redundant full-table
            // background quad is needed here.
            for row_idx in first_row..last_row {
                let row_data = &self.rows[row_idx];
                let row_y = bounds.y + (row_idx as f32) * ROW_HEIGHT - scroll_y;
                let is_selected = self.selected_row == Some(row_idx);
                let is_next_high = row_data.next_high;

                // Clamp separator quads strictly inside `visible` (eps=1e-3 on right edge) so
                // iced_core 0.13's strict-`<` `is_within` skips masked fill_path on every row.
                let line_x0 = bounds.x.max(visible.x);
                let line_x1 = (bounds.x + self.table_w).min(visible.x + visible.width - 1e-3);
                let line_w = (line_x1 - line_x0).max(0.0);

                // 1px top border (selected only)
                let top_y0 = row_y.max(visible.y);
                let top_y1 = (row_y + 1.0).min(visible.y + visible.height - 1e-3);
                if is_selected && line_w > 0.0 && top_y1 > top_y0 {
                    renderer.fill_quad(
                        Quad {
                            bounds: Rectangle {
                                x: line_x0,
                                y: top_y0,
                                width: line_w,
                                height: top_y1 - top_y0,
                            },
                            border: Border::default(),
                            shadow: Shadow::default(),
                        },
                        Background::Color(ThemeTokens::INSET_DARK),
                    );
                }

                // 1px bottom border (nextHigh -> accent, selected -> insetLight, else divider)
                let bottom_color = if is_next_high {
                    ThemeTokens::ACCENT
                } else if is_selected {
                    ThemeTokens::INSET_LIGHT
                } else {
                    ThemeTokens::DIVIDER
                };
                let bot_y = row_y + ROW_HEIGHT - 1.0;
                let bot_y0 = bot_y.max(visible.y);
                let bot_y1 = (bot_y + 1.0).min(visible.y + visible.height - 1e-3);
                if line_w > 0.0 && bot_y1 > bot_y0 {
                    renderer.fill_quad(
                        Quad {
                            bounds: Rectangle {
                                x: line_x0,
                                y: bot_y0,
                                width: line_w,
                                height: bot_y1 - bot_y0,
                            },
                            border: Border::default(),
                            shadow: Shadow::default(),
                        },
                        Background::Color(bottom_color),
                    );
                }

                let content_y = row_y + 1.0;
                let content_h = ROW_HEIGHT - 2.0; // 46px
                let mut col_x = bounds.x;

                for (col_idx, &col_key) in self.columns.iter().enumerate() {
                    let w = self.col_widths[col_idx];
                    let cell_right = col_x + w;
                    if cell_right <= visible.x || col_x >= visible.x + visible.width {
                        col_x = cell_right;
                        continue;
                    }

                    let display = row_data.display_value(col_key);
                    let txt_color = if is_selected
                        || (col_key == "impact" && row_data.impact == ImpactLevel::High)
                    {
                        ThemeTokens::ACCENT
                    } else if row_data.past {
                        ThemeTokens::MUTED
                    } else {
                        ThemeTokens::TEXT
                    };

                    let cell_clip = Rectangle {
                        x: col_x + 10.0,
                        y: content_y,
                        width: (w - 20.0).max(0.0),
                        height: content_h,
                    };

                    if col_key == "country" {
                        let mut text_x = col_x + 10.0;
                        if let Some(handle) = self.flag_handles.get(row_data.country.as_str()) {
                            renderer.draw_image(
                                adv_image::Image {
                                    handle: handle.clone(),
                                    filter_method: adv_image::FilterMethod::Linear,
                                    rotation: iced::Radians(0.0),
                                    opacity: 1.0,
                                    snap: true,
                                },
                                Rectangle {
                                    x: text_x.round(),
                                    y: (content_y + (content_h - 16.0) * 0.5).round(),
                                    width: 22.0,
                                    height: 16.0,
                                },
                            );
                            text_x += 22.0 + 7.0;
                        }
                        let country_w = (cell_clip.x + cell_clip.width - text_x).max(0.0);
                        renderer.fill_text(
                            adv_text::Text {
                                content: elide_right(display, country_w, 12.0),
                                bounds: Size::new(4096.0, 17.0),
                                size: Pixels(12.0),
                                line_height: LH_12,
                                font,
                                horizontal_alignment: Horizontal::Left,
                                vertical_alignment: Vertical::Top,
                                shaping: adv_text::Shaping::Basic,
                                wrapping: adv_text::Wrapping::None,
                            },
                            Point::new(text_x, content_y + (content_h - 17.0) * 0.5),
                            txt_color,
                            cell_clip,
                        );
                    } else if col_key == "event_name"
                        && (!row_data.countdown.is_empty() || !row_data.duplicate_group.is_empty())
                    {
                        let sub = if row_data.duplicate_group.is_empty() {
                            row_data.countdown.clone()
                        } else if row_data.countdown.is_empty() {
                            format!("corrispondenza {}", row_data.duplicate_group)
                        } else {
                            format!(
                                "{}  ·  corrispondenza {}",
                                row_data.countdown, row_data.duplicate_group
                            )
                        };
                        let name_elided = elide_right(display, cell_clip.width, 12.0);
                        let top_y = content_y + (content_h - (17.0 + 14.0)) * 0.5;
                        renderer.fill_text(
                            adv_text::Text {
                                content: name_elided,
                                bounds: Size::new(4096.0, 17.0),
                                size: Pixels(12.0),
                                line_height: LH_12,
                                font,
                                horizontal_alignment: Horizontal::Left,
                                vertical_alignment: Vertical::Top,
                                shaping: adv_text::Shaping::Basic,
                                wrapping: adv_text::Wrapping::None,
                            },
                            Point::new(col_x + 10.0, top_y),
                            txt_color,
                            cell_clip,
                        );
                        renderer.fill_text(
                            adv_text::Text {
                                content: elide_right(&sub, cell_clip.width, 10.0),
                                bounds: Size::new(4096.0, 14.0),
                                size: Pixels(10.0),
                                line_height: LH_10,
                                font,
                                horizontal_alignment: Horizontal::Left,
                                vertical_alignment: Vertical::Top,
                                shaping: adv_text::Shaping::Basic,
                                wrapping: adv_text::Wrapping::None,
                            },
                            Point::new(col_x + 10.0, top_y + 17.0),
                            ThemeTokens::MUTED,
                            cell_clip,
                        );
                    } else {
                        let text_elided = elide_right(display, cell_clip.width, 12.0);
                        renderer.fill_text(
                            adv_text::Text {
                                content: text_elided,
                                bounds: Size::new(4096.0, 17.0),
                                size: Pixels(12.0),
                                line_height: LH_12,
                                font,
                                horizontal_alignment: Horizontal::Left,
                                vertical_alignment: Vertical::Top,
                                shaping: adv_text::Shaping::Basic,
                                wrapping: adv_text::Wrapping::None,
                            },
                            Point::new(col_x + 10.0, content_y + (content_h - 17.0) * 0.5),
                            txt_color,
                            cell_clip,
                        );
                    }

                    col_x = cell_right;
                }
            }

            // Auto-hiding vertical scrollbar matching styles::neu_scrollbar
            if let Some((_, scroller)) = state.scrollbar_rect(visible, self.rows.len()) {
                let sb_color = if state.scrollbar_drag_start.is_some() {
                    Some(ThemeTokens::TEXT)
                } else if state.scrollbar_hovered {
                    Some(ThemeTokens::MUTED)
                } else {
                    None
                };
                if let Some(color) = sb_color {
                    // Own layer: within one layer tiny-skia paints quads before images and
                    // text, so row glyphs/flags would otherwise cover the thumb. Only pushed
                    // while the thumb is visible (hover/drag), so steady frames keep the same
                    // layer count.
                    renderer.with_layer(scroller, |renderer| {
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
                    });
                }
            }
        });
    }
}

impl<'a, Message: 'a> From<VirtualTable<'a, Message>> for Element<'a, Message> {
    fn from(table: VirtualTable<'a, Message>) -> Self {
        Self::new(table)
    }
}
