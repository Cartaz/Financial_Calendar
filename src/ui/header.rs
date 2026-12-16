//! Consolidated single-widget table header bar (`NeuHeaderDelegate` parity).
//! Collapses 8-10 separate `NeuSurface` + `tooltip` + `mouse_area` layers into a fixed
//! 2-layer widget (shadows + plates/labels) across all sources (FF / FXS / Combined),
//! preventing layer-index shifts and scattered header damage rects on source switches
//! and coalescing horizontal scroll damage cleanly.

use std::cell::Cell;

use iced::advanced::image as adv_image;
use iced::advanced::layout::{self, Layout};
use iced::advanced::overlay;
use iced::advanced::renderer::{self, Quad};
use iced::advanced::text as adv_text;
use iced::advanced::widget::{Tree, tree};
use iced::advanced::{Clipboard, Shell, Widget};
use iced::alignment::{Horizontal, Vertical};
use iced::{
    Background, Border, Color, Element, Event, Font, Length, Pixels, Point, Rectangle, Shadow,
    Size, Vector, mouse,
};
use suite_ui::theme::ThemeTokens;

use crate::core::constants::column_label;
use crate::ui::neumorphic::{NeuKind, small_shadow_for, transparent_placeholder};
use crate::ui::text_metrics::elide_right;

pub const HEADER_HEIGHT: f32 = 42.0;
const CELL_PAD: f32 = 3.0;
const LH_13: adv_text::LineHeight = adv_text::LineHeight::Absolute(Pixels(18.0));
const LH_11: adv_text::LineHeight = adv_text::LineHeight::Absolute(Pixels(15.0));
const TOOLTIP_TEXT: &str = "Ordina · Alt+← / Alt+→ sposta la colonna";
const TOOLTIP_BG: Color = Color::from_rgb(26.0 / 255.0, 26.0 / 255.0, 26.0 / 255.0);

#[derive(Debug, Default)]
struct HeaderState {
    hovered_col: Option<usize>,
    last_sig: Cell<(usize, u32)>, // (col_count, viewport_x_bits)
    parity: Cell<u8>,
}

pub struct TableHeader<'a, Message> {
    columns: &'a [&'static str],
    col_widths: Vec<f32>,
    content_w: f32,
    sort_key: &'a str,
    sort_direction: &'a str,
    focused_header: Option<usize>,
    dragging_header: Option<usize>,
    on_drag_start: fn(usize) -> Message,
    on_hover: fn(usize) -> Message,
    on_drag_end: fn() -> Message,
}

impl<'a, Message> TableHeader<'a, Message> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        columns: &'a [&'static str],
        col_widths: Vec<f32>,
        content_w: f32,
        sort_key: &'a str,
        sort_direction: &'a str,
        focused_header: Option<usize>,
        dragging_header: Option<usize>,
        on_drag_start: fn(usize) -> Message,
        on_hover: fn(usize) -> Message,
        on_drag_end: fn() -> Message,
    ) -> Self {
        Self {
            columns,
            col_widths,
            content_w,
            sort_key,
            sort_direction,
            focused_header,
            dragging_header,
            on_drag_start,
            on_hover,
            on_drag_end,
        }
    }

    fn hit_col(&self, bounds: Rectangle, pos: Point) -> Option<usize> {
        if pos.y < bounds.y || pos.y >= bounds.y + bounds.height {
            return None;
        }
        let mut x = bounds.x;
        for (idx, &w) in self.col_widths.iter().enumerate() {
            if pos.x >= x && pos.x < x + w {
                return Some(idx);
            }
            x += w;
        }
        None
    }

    fn col_rect(&self, bounds: Rectangle, col_idx: usize) -> Option<Rectangle> {
        if col_idx >= self.col_widths.len() {
            return None;
        }
        let x: f32 = bounds.x + self.col_widths[..col_idx].iter().sum::<f32>();
        Some(Rectangle {
            x,
            y: bounds.y,
            width: self.col_widths[col_idx],
            height: HEADER_HEIGHT,
        })
    }
}

impl<'a, Message> Widget<Message, iced::Theme, iced::Renderer> for TableHeader<'a, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<HeaderState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(HeaderState::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(self.content_w), Length::Fixed(HEADER_HEIGHT))
    }

    fn layout(
        &self,
        _tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let size = limits.resolve(
            Length::Fixed(self.content_w),
            Length::Fixed(HEADER_HEIGHT),
            Size::new(self.content_w, HEADER_HEIGHT),
        );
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
        let visible = bounds.intersection(viewport);
        let state = tree.state.downcast_mut::<HeaderState>();

        match event {
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                // The header lives inside the horizontal Scrollable, which translates `cursor`
                // but forwards the event's raw window `position` untouched.
                let new_col = cursor
                    .position()
                    .filter(|&p| visible.is_some_and(|v| v.contains(p)))
                    .and_then(|p| self.hit_col(bounds, p));
                if new_col != state.hovered_col {
                    state.hovered_col = new_col;
                    if let Some(idx) = new_col {
                        shell.publish((self.on_hover)(idx));
                    }
                }
            }
            // A wheel over the header scrolls the columns under a still cursor, and the new
            // offset is only applied after this event; drop the hover (shadow and tooltip)
            // until the next CursorMoved re-hits instead of leaving it on a moved column.
            Event::Mouse(mouse::Event::CursorLeft | mouse::Event::WheelScrolled { .. }) => {
                state.hovered_col = None;
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some(pos) = cursor.position()
                    && visible.is_some_and(|v| v.contains(pos))
                    && let Some(idx) = self.hit_col(bounds, pos)
                {
                    shell.publish((self.on_drag_start)(idx));
                    return iced::event::Status::Captured;
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
                if (self.dragging_header.is_some()
                    || cursor
                        .position()
                        .is_some_and(|p| visible.is_some_and(|v| v.contains(p)))) =>
            {
                shell.publish((self.on_drag_end)());
                return iced::event::Status::Captured;
            }
            _ => {}
        }

        iced::event::Status::Ignored
    }

    fn mouse_interaction(
        &self,
        _tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        _renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        let bounds = layout.bounds();
        if let Some(pos) = cursor.position()
            && bounds
                .intersection(viewport)
                .is_some_and(|v| v.contains(pos))
            && self.hit_col(bounds, pos).is_some()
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
        if visible.width <= 0.0 || visible.height <= 0.0 {
            return;
        }

        let state = tree.state.downcast_ref::<HeaderState>();
        let sig = (self.columns.len(), viewport.x.to_bits());
        if state.last_sig.get() != sig {
            state.last_sig.set(sig);
            state.parity.set((state.parity.get() + 1) % 3);
        }
        let eps = (state.parity.get() % 3) as f32 * 0.001;

        // Shadow layer extends 8px below the 42px header (into the 10px gap above VirtualTable)
        // so soft drop shadows render cleanly while never overlapping VirtualTable at y+52.
        // Adding 0.01px lets vertically pre-cropped shadows satisfy `iced_core::Rectangle::is_within`
        // (which uses strict `<` on bottom edge) without altering the integer clip mask.
        let shadow_clip_max_h = (viewport.y + viewport.height - visible.y).max(0.0);
        let shadow_visible_h = (visible.height + 8.0).min(shadow_clip_max_h);
        let shadow_clip = Rectangle {
            x: visible.x,
            y: visible.y,
            width: visible.width,
            height: (shadow_visible_h + 0.01 + eps).min(shadow_clip_max_h),
        };
        let shadow_y_min = visible.y;
        let shadow_y_max = visible.y + shadow_visible_h;
        let plate_clip = Rectangle {
            x: visible.x,
            y: visible.y,
            width: visible.width,
            height: visible.height + eps,
        };

        let placeholder = transparent_placeholder();
        let r = ThemeTokens::CONTROL_RADIUS;

        // Layer 1: All visible header drop shadows in one fixed layer.
        renderer.with_layer(shadow_clip, |renderer| {
            let mut col_x = bounds.x;
            for (col_idx, &w) in self.col_widths.iter().enumerate() {
                let cell_right = col_x + w;
                let surf = Rectangle {
                    x: (col_x + CELL_PAD).round(),
                    y: (bounds.y + CELL_PAD).round(),
                    width: (w - CELL_PAD * 2.0).max(1.0).round(),
                    height: (HEADER_HEIGHT - CELL_PAD * 2.0).round(),
                };
                let is_pressed = self.dragging_header == Some(col_idx);
                let is_hovered = !is_pressed && state.hovered_col == Some(col_idx);
                let kind = if is_pressed {
                    NeuKind::Inset
                } else if is_hovered {
                    NeuKind::RaisedHover
                } else {
                    NeuKind::RaisedSoft
                };
                if let Some((handle, shadow_bounds, uses_half_scale)) =
                    small_shadow_for(surf, r, kind, shadow_y_min, shadow_y_max)
                {
                    let (filter_method, snap) = if uses_half_scale {
                        (adv_image::FilterMethod::Linear, false)
                    } else {
                        (adv_image::FilterMethod::Linear, true)
                    };
                    renderer.draw_image(
                        adv_image::Image {
                            handle,
                            filter_method,
                            rotation: iced::Radians(0.0),
                            opacity: 1.0,
                            snap,
                        },
                        shadow_bounds,
                    );
                } else {
                    renderer.draw_image(
                        adv_image::Image {
                            handle: placeholder.clone(),
                            filter_method: adv_image::FilterMethod::Linear,
                            rotation: iced::Radians(0.0),
                            opacity: 1.0,
                            snap: true,
                        },
                        Rectangle {
                            x: surf.x,
                            y: surf.y,
                            width: 1.0,
                            height: 1.0,
                        },
                    );
                }
                col_x = cell_right;
            }
        });

        // Layer 2: All header plates, borders, and labels in one fixed layer strictly above shadows.
        let font = Font::with_name(ThemeTokens::FONT_NAME);
        renderer.with_layer(plate_clip, |renderer| {
            let mut col_x = bounds.x;
            for (col_idx, &col_key) in self.columns.iter().enumerate() {
                let w = self.col_widths[col_idx];
                let cell_right = col_x + w;
                if cell_right <= visible.x || col_x >= visible.x + visible.width {
                    col_x = cell_right;
                    continue;
                }

                let surf = Rectangle {
                    x: (col_x + CELL_PAD).round(),
                    y: (bounds.y + CELL_PAD).round(),
                    width: (w - CELL_PAD * 2.0).max(1.0).round(),
                    height: (HEADER_HEIGHT - CELL_PAD * 2.0).round(),
                };
                let is_focused =
                    self.focused_header == Some(col_idx) || self.dragging_header == Some(col_idx);
                let is_pressed = self.dragging_header == Some(col_idx);
                let border_color = if is_focused {
                    ThemeTokens::ACCENT
                } else {
                    ThemeTokens::DIVIDER
                };

                if is_pressed {
                    // Exact 3-layer inset bevel matching NeuSurface(Inset)
                    renderer.fill_quad(
                        Quad {
                            bounds: surf,
                            border: Border {
                                color: Color::TRANSPARENT,
                                width: 0.0,
                                radius: r.into(),
                            },
                            shadow: Shadow::default(),
                        },
                        Background::Color(ThemeTokens::INSET_DARK),
                    );
                    if surf.width > 4.0 && surf.height > 4.0 {
                        renderer.fill_quad(
                            Quad {
                                bounds: Rectangle {
                                    x: surf.x + 2.0,
                                    y: surf.y + 2.0,
                                    width: surf.width - 2.0,
                                    height: surf.height - 2.0,
                                },
                                border: Border {
                                    color: Color::TRANSPARENT,
                                    width: 0.0,
                                    radius: (r - 1.0).max(0.0).into(),
                                },
                                shadow: Shadow::default(),
                            },
                            Background::Color(ThemeTokens::INSET_LIGHT),
                        );
                        renderer.fill_quad(
                            Quad {
                                bounds: Rectangle {
                                    x: surf.x + 3.0,
                                    y: surf.y + 3.0,
                                    width: (surf.width - 4.0).max(0.0),
                                    height: (surf.height - 4.0).max(0.0),
                                },
                                border: Border {
                                    color: Color::TRANSPARENT,
                                    width: 0.0,
                                    radius: (r - 2.0).max(0.0).into(),
                                },
                                shadow: Shadow::default(),
                            },
                            Background::Color(ThemeTokens::SURFACE),
                        );
                    }
                    if is_focused {
                        renderer.fill_quad(
                            Quad {
                                bounds: surf,
                                border: Border {
                                    color: ThemeTokens::ACCENT,
                                    width: 1.0,
                                    radius: r.into(),
                                },
                                shadow: Shadow::default(),
                            },
                            Background::Color(Color::TRANSPARENT),
                        );
                    }
                } else {
                    renderer.fill_quad(
                        Quad {
                            bounds: surf,
                            border: Border {
                                color: border_color,
                                width: 1.0,
                                radius: r.into(),
                            },
                            shadow: Shadow::default(),
                        },
                        Background::Color(ThemeTokens::SURFACE),
                    );
                }

                let suffix = if self.sort_key == col_key {
                    if self.sort_direction == "asc" {
                        " ↑"
                    } else {
                        " ↓"
                    }
                } else {
                    ""
                };
                let label = format!("{}{suffix}", column_label(col_key));
                let label_color = if is_focused {
                    ThemeTokens::ACCENT
                } else {
                    ThemeTokens::TEXT
                };
                let text_clip = Rectangle {
                    x: surf.x + 8.0,
                    y: surf.y,
                    width: (surf.width - 16.0).max(0.0),
                    height: surf.height,
                };
                renderer.fill_text(
                    adv_text::Text {
                        content: elide_right(&label, text_clip.width, 13.0),
                        bounds: Size::new(text_clip.width.max(1.0), 18.0),
                        size: Pixels(13.0),
                        line_height: LH_13,
                        font,
                        horizontal_alignment: Horizontal::Center,
                        vertical_alignment: Vertical::Center,
                        shaping: adv_text::Shaping::Basic,
                        wrapping: adv_text::Wrapping::None,
                    },
                    Point::new(surf.x + surf.width * 0.5, surf.y + surf.height * 0.5),
                    label_color,
                    text_clip,
                );

                col_x = cell_right;
            }
        });
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'_>,
        _renderer: &iced::Renderer,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        if self.dragging_header.is_some() {
            return None;
        }
        let state = tree.state.downcast_ref::<HeaderState>();
        let col_idx = state.hovered_col?;
        let col_rect = self.col_rect(layout.bounds(), col_idx)?;
        let anchor = Rectangle {
            x: col_rect.x + translation.x,
            y: col_rect.y + translation.y,
            width: col_rect.width,
            height: col_rect.height,
        };
        Some(overlay::Element::new(Box::new(HeaderTooltipOverlay {
            anchor,
        })))
    }
}

struct HeaderTooltipOverlay {
    anchor: Rectangle,
}

impl<Message> overlay::Overlay<Message, iced::Theme, iced::Renderer> for HeaderTooltipOverlay {
    fn layout(&mut self, _renderer: &iced::Renderer, bounds: Size) -> layout::Node {
        use iced::advanced::text::Paragraph as _;

        let font = Font::with_name(ThemeTokens::FONT_NAME);
        let para = <iced::Renderer as adv_text::Renderer>::Paragraph::with_text(adv_text::Text {
            content: TOOLTIP_TEXT,
            bounds: Size::INFINITY,
            size: Pixels(11.0),
            line_height: LH_11,
            font,
            horizontal_alignment: Horizontal::Left,
            vertical_alignment: Vertical::Top,
            shaping: adv_text::Shaping::Basic,
            wrapping: adv_text::Wrapping::None,
        });
        let text_size = para.min_bounds();
        let box_w = (text_size.width.ceil() + 16.0).min(bounds.width);
        let box_h = text_size.height.ceil() + 10.0;
        let x = (self.anchor.x + (self.anchor.width - box_w) * 0.5)
            .clamp(4.0, (bounds.width - box_w - 4.0).max(4.0))
            .round();
        let y = (self.anchor.y + self.anchor.height + 5.0)
            .min((bounds.height - box_h - 4.0).max(4.0))
            .round();
        layout::Node::new(Size::new(box_w, box_h)).move_to(Point::new(x, y))
    }

    fn draw(
        &self,
        renderer: &mut iced::Renderer,
        _theme: &iced::Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
    ) {
        use iced::advanced::Renderer as _;
        use iced::advanced::text::Renderer as TextRenderer;

        let bounds = layout.bounds();
        let font = Font::with_name(ThemeTokens::FONT_NAME);
        renderer.fill_quad(
            Quad {
                bounds,
                border: Border {
                    color: ThemeTokens::POPUP_BORDER,
                    width: 1.0,
                    radius: 8.0.into(),
                },
                shadow: Shadow::default(),
            },
            Background::Color(TOOLTIP_BG),
        );
        renderer.fill_text(
            adv_text::Text {
                content: TOOLTIP_TEXT.to_string(),
                bounds: Size::new((bounds.width - 16.0).max(1.0), 15.0),
                size: Pixels(11.0),
                line_height: LH_11,
                font,
                horizontal_alignment: Horizontal::Left,
                vertical_alignment: Vertical::Top,
                shaping: adv_text::Shaping::Basic,
                wrapping: adv_text::Wrapping::None,
            },
            Point::new(bounds.x + 8.0, bounds.y + 5.0),
            ThemeTokens::TEXT,
            bounds,
        );
    }
}

impl<'a, Message: 'a> From<TableHeader<'a, Message>> for Element<'a, Message> {
    fn from(header: TableHeader<'a, Message>) -> Self {
        Self::new(header)
    }
}
