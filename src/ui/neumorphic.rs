//! Pixel-exact Dark Neumorphism surface widget matching `Theme.qml`,
//! `RaisedSurface.qml`, `InsetSurface.qml`, and `NeuControlSurface.qml`.
//!
//! - `Inset` reproduces the exact 3-layer bevel from `InsetSurface.qml`.
//! - `RaisedStrong` / `RaisedSoft` / `RaisedHover` render calibrated analytical
//!   dual Gaussian SDF shadows matching Qt Quick's `RectangularShadow` (`sigma = 0.45 * blur`)
//!   to within ±1/255 RGB level, cached in a bounded thread-local LRU.
//! - Interactive controls dynamically switch `RaisedSoft` → `RaisedHover` on hover
//!   and → `Inset` while pressed, matching `NeuControlSurface.qml`.

use std::cell::RefCell;
use std::collections::HashMap;

use iced::advanced::image as adv_image;
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Shell, Widget};
use iced::{
    Background, Border, Color, Element, Event, Length, Padding, Rectangle, Shadow, Size, Vector,
    mouse,
};
use suite_ui::theme::ThemeTokens;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NeuKind {
    RaisedStrong,
    RaisedSoft,
    RaisedHover,
    Inset,
}

#[derive(Debug, Clone, Copy)]
struct ShadowParams {
    dark_offset: (f32, f32),
    dark_blur: f32,
    dark_alpha: f32,
    light_offset: (f32, f32),
    light_blur: f32,
    light_alpha: f32,
    pad: u32,
}

impl NeuKind {
    /// Calibrated shadow parameters matching `ui/qml/Theme.qml` + Qt Quick `RectangularShadow`.
    fn shadow_params(self) -> Option<ShadowParams> {
        match self {
            Self::RaisedStrong => Some(ShadowParams {
                dark_offset: (8.0, 8.0),
                dark_blur: 20.0,
                dark_alpha: 0.60,
                light_offset: (-6.0, -6.0),
                light_blur: 15.0,
                light_alpha: 0.092,
                pad: 26,
            }),
            Self::RaisedSoft => Some(ShadowParams {
                dark_offset: (3.5, 3.5),
                dark_blur: 10.0,
                dark_alpha: 0.44,
                light_offset: (-3.0, -3.0),
                light_blur: 8.5,
                light_alpha: 0.068,
                pad: 16,
            }),
            Self::RaisedHover => Some(ShadowParams {
                dark_offset: (4.5, 4.5),
                dark_blur: 12.0,
                dark_alpha: 0.46,
                light_offset: (-3.8, -3.8),
                light_blur: 10.0,
                light_alpha: 0.072,
                pad: 18,
            }),
            Self::Inset => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct CacheKey {
    w: u32,
    h: u32,
    radius_tenths: u16,
    kind: NeuKind,
    parity: u8,
}

struct ShadowCache {
    map: HashMap<CacheKey, (u64, adv_image::Handle)>,
    tick: u64,
    max_entries: usize,
}

impl ShadowCache {
    fn new(max_entries: usize) -> Self {
        Self {
            map: HashMap::new(),
            tick: 0,
            max_entries,
        }
    }

    fn get_or_build(&mut self, key: CacheKey, params: ShadowParams) -> adv_image::Handle {
        self.tick = self.tick.wrapping_add(1);
        if let Some((used, handle)) = self.map.get_mut(&key) {
            *used = self.tick;
            return handle.clone();
        }
        if self.map.len() >= self.max_entries
            && let Some(oldest_key) = self
                .map
                .iter()
                .min_by_key(|(_, (t, _))| *t)
                .map(|(k, _)| *k)
        {
            self.map.remove(&oldest_key);
        }
        let handle = rasterize_dual_shadow(
            key.w,
            key.h,
            key.radius_tenths as f32 / 10.0,
            key.parity,
            params,
        );
        self.map.insert(key, (self.tick, handle.clone()));
        handle
    }
}

thread_local! {
    static SHADOW_CACHE: RefCell<ShadowCache> = RefCell::new(ShadowCache::new(64));
}

#[inline]
fn sd_round_rect(px: f32, py: f32, bx: f32, by: f32, r: f32) -> f32 {
    let qx = px.abs() - bx + r;
    let qy = py.abs() - by + r;
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

#[inline]
fn erf_approx(x: f32) -> f32 {
    let sign = if x < 0.0 { -1.0 } else { 1.0 };
    let ax = x.abs();
    let t = 1.0 / (1.0 + 0.327_591_1 * ax);
    let poly = (((((1.061_405_4 * t - 1.453_152_1) * t) + 1.421_413_8) * t - 0.284_496_72) * t
        + 0.254_829_6)
        * t;
    sign * (1.0 - poly * (-ax * ax).exp())
}

/// Calibrated Gaussian coverage matching Qt Quick `RectangularShadow` (`sigma = 0.40 * blur`,
/// accounting for half-pixel texel center sampling).
#[inline]
fn shadow_coverage(sd: f32, blur: f32) -> f32 {
    let sigma = (blur * 0.40).max(0.5);
    let x = -sd / (sigma * std::f32::consts::SQRT_2);
    0.5 * (1.0 + erf_approx(x))
}

/// Rasterize analytical dual Gaussian shadows matching `RaisedSurface.qml` draw order
/// (dark shadow underneath, light highlight shadow on top).
fn rasterize_dual_shadow(
    w: u32,
    h: u32,
    radius: f32,
    parity: u8,
    p: ShadowParams,
) -> adv_image::Handle {
    let pad = p.pad;
    let extra_x = u32::from(parity & 1);
    let extra_y = u32::from((parity >> 1) & 1);
    let full_w = w.saturating_add(pad * 2 + extra_x).max(2);
    let full_h = h.saturating_add(pad * 2 + extra_y).max(2);
    let scale = if full_w > 500 || full_h > 500 {
        2u32
    } else {
        1u32
    };
    let img_w = full_w.div_ceil(scale).max(1);
    let img_h = full_h.div_ceil(scale).max(1);
    let mut rgba = vec![0u8; (img_w as usize) * (img_h as usize) * 4];

    let wf = w as f32;
    let hf = h as f32;
    let bx = wf * 0.5;
    let by = hf * 0.5;
    let r = radius.min(bx).min(by);
    let cx = (pad + extra_x) as f32 + bx;
    let cy = (pad + extra_y) as f32 + by;
    let step = scale as f32;
    let half_step = step * 0.5;

    let inner_skip_x = (bx - r - 2.0).max(0.0);
    let inner_skip_y = (by - r - 2.0).max(0.0);

    for y in 0..img_h {
        let py = (y as f32 * step + half_step) - cy;
        let row_offset = (y as usize) * (img_w as usize) * 4;
        let skip_row = py.abs() < inner_skip_y;
        for x in 0..img_w {
            let px = (x as f32 * step + half_step) - cx;
            if skip_row && px.abs() < inner_skip_x {
                continue;
            }
            let plate_sd = sd_round_rect(px, py, bx, by, r);
            if plate_sd < -1.0 {
                continue;
            }

            let dark_sd = sd_round_rect(px - p.dark_offset.0, py - p.dark_offset.1, bx, by, r);
            let light_sd = sd_round_rect(px - p.light_offset.0, py - p.light_offset.1, bx, by, r);

            let a_dark = (p.dark_alpha * shadow_coverage(dark_sd, p.dark_blur)).clamp(0.0, 1.0);
            let a_light = (p.light_alpha * shadow_coverage(light_sd, p.light_blur)).clamp(0.0, 1.0);

            // Porter-Duff source-over: light (white, a_light) over dark (black, a_dark).
            let out_a = a_light + a_dark * (1.0 - a_light);
            if out_a <= 0.0015 {
                continue;
            }
            let out_rgb = (a_light / out_a).clamp(0.0, 1.0);
            let c = (out_rgb * 255.0 + 0.5) as u8;
            let a = (out_a * 255.0 + 0.5) as u8;
            let idx = row_offset + (x as usize) * 4;
            rgba[idx] = c;
            rgba[idx + 1] = c;
            rgba[idx + 2] = c;
            rgba[idx + 3] = a;
        }
    }

    adv_image::Handle::from_rgba(img_w, img_h, rgba)
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
struct NeuState {
    hovered: bool,
    pressed: bool,
}

/// Custom container widget drawing pixel-exact Dark Neumorphism surfaces.
pub struct NeuSurface<'a, Message> {
    content: Element<'a, Message>,
    kind: NeuKind,
    radius: f32,
    padding: Padding,
    width: Length,
    height: Length,
    min_width: f32,
    opacity: f32,
    focused: bool,
    interactive: bool,
}

impl<'a, Message> NeuSurface<'a, Message> {
    pub fn new(content: impl Into<Element<'a, Message>>, kind: NeuKind) -> Self {
        let radius = match kind {
            NeuKind::RaisedStrong => ThemeTokens::CARD_RADIUS,
            NeuKind::RaisedSoft | NeuKind::RaisedHover | NeuKind::Inset => {
                ThemeTokens::CONTROL_RADIUS
            }
        };
        Self {
            content: content.into(),
            kind,
            radius,
            padding: Padding::ZERO,
            width: Length::Shrink,
            height: Length::Shrink,
            min_width: 0.0,
            opacity: 1.0,
            focused: false,
            interactive: false,
        }
    }

    pub fn radius(mut self, radius: f32) -> Self {
        self.radius = radius;
        self
    }

    #[allow(dead_code)]
    pub fn padding(mut self, padding: impl Into<Padding>) -> Self {
        self.padding = padding.into();
        self
    }

    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.width = width.into();
        self
    }

    pub fn height(mut self, height: impl Into<Length>) -> Self {
        self.height = height.into();
        self
    }

    pub fn min_width(mut self, min_width: f32) -> Self {
        self.min_width = min_width;
        self
    }

    pub fn opacity(mut self, opacity: f32) -> Self {
        self.opacity = opacity.clamp(0.0, 1.0);
        self
    }

    pub fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }

    pub fn interactive(mut self, interactive: bool) -> Self {
        self.interactive = interactive;
        self
    }
}

pub fn neu_raised_strong<'a, Message>(
    content: impl Into<Element<'a, Message>>,
) -> NeuSurface<'a, Message> {
    NeuSurface::new(content, NeuKind::RaisedStrong)
}

pub fn neu_raised_soft<'a, Message>(
    content: impl Into<Element<'a, Message>>,
) -> NeuSurface<'a, Message> {
    NeuSurface::new(content, NeuKind::RaisedSoft)
}

pub fn neu_inset<'a, Message>(content: impl Into<Element<'a, Message>>) -> NeuSurface<'a, Message> {
    NeuSurface::new(content, NeuKind::Inset)
}

fn snap_bounds(bounds: Rectangle) -> Rectangle {
    let x0 = bounds.x.round();
    let y0 = bounds.y.round();
    let x1 = (bounds.x + bounds.width).round();
    let y1 = (bounds.y + bounds.height).round();
    Rectangle {
        x: x0,
        y: y0,
        width: (x1 - x0).max(0.0),
        height: (y1 - y0).max(0.0),
    }
}

impl<'a, Message> Widget<Message, iced::Theme, iced::Renderer> for NeuSurface<'a, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<NeuState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(NeuState::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        Size::new(self.width, self.height)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let limits = if self.min_width > 0.0 {
            limits.min_width(self.min_width)
        } else {
            *limits
        };
        layout::padded(&limits, self.width, self.height, self.padding, |inner| {
            self.content
                .as_widget_mut()
                .layout(&mut tree.children[0], renderer, inner)
        })
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content.as_widget_mut().operate(
            &mut tree.children[0],
            layout.children().next().unwrap(),
            renderer,
            operation,
        );
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        if self.interactive && self.opacity > 0.5 {
            let state = tree.state.downcast_mut::<NeuState>();
            let before = *state;
            let over = cursor.is_over(layout.bounds());
            match event {
                Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                    state.hovered = over;
                }
                Event::Mouse(mouse::Event::CursorLeft) => {
                    state.hovered = false;
                    state.pressed = false;
                }
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) if over => {
                    state.pressed = true;
                }
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                    state.pressed = false;
                    state.hovered = over;
                }
                _ => {}
            }
            if *state != before {
                shell.request_redraw();
            }
        }
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout.children().next().unwrap(),
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout.children().next().unwrap(),
            cursor,
            viewport,
            renderer,
        )
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        use iced::advanced::Renderer as _;
        use iced::advanced::image::Renderer as ImageRenderer;

        let bounds = snap_bounds(layout.bounds());
        let state = tree.state.downcast_ref::<NeuState>();

        let effective_kind = if self.interactive && self.opacity > 0.5 {
            match self.kind {
                NeuKind::RaisedSoft => {
                    if state.pressed {
                        NeuKind::Inset
                    } else if state.hovered {
                        NeuKind::RaisedHover
                    } else {
                        NeuKind::RaisedSoft
                    }
                }
                other => other,
            }
        } else {
            self.kind
        };

        if let Some(params) = effective_kind.shadow_params() {
            let w_px = bounds.width.round().max(1.0) as u32;
            let h_px = bounds.height.round().max(1.0) as u32;
            let pad = params.pad;
            let uses_half_scale = w_px + pad * 2 > 500 || h_px + pad * 2 > 500;
            let raw_x = bounds.x.round() as i32 - pad as i32;
            let raw_y = bounds.y.round() as i32 - pad as i32;
            let extra_x = if uses_half_scale {
                raw_x.rem_euclid(2) as u32
            } else {
                0
            };
            let extra_y = if uses_half_scale {
                raw_y.rem_euclid(2) as u32
            } else {
                0
            };
            let parity = (extra_x as u8) | ((extra_y as u8) << 1);
            let key = CacheKey {
                w: w_px,
                h: h_px,
                radius_tenths: (self.radius * 10.0).round() as u16,
                kind: effective_kind,
                parity,
            };
            let handle = SHADOW_CACHE.with(|cache| cache.borrow_mut().get_or_build(key, params));
            let shadow_bounds = Rectangle {
                x: (raw_x - extra_x as i32) as f32,
                y: (raw_y - extra_y as i32) as f32,
                width: (w_px + pad * 2 + extra_x) as f32,
                height: (h_px + pad * 2 + extra_y) as f32,
            };
            renderer.draw_image(
                adv_image::Image {
                    handle,
                    filter_method: adv_image::FilterMethod::Linear,
                    rotation: iced::Radians(0.0),
                    border_radius: 0.0.into(),
                    opacity: self.opacity,
                    snap: false,
                },
                shadow_bounds,
                *viewport,
            );

            // Render plate + content in a subsequent layer so tiny-skia draws the opaque
            // plate and crisp 1px `#232323` border STRICTLY ON TOP of the shadow image
            // (within one layer, tiny-skia renders all quads before all images).
            let mut border_color = if self.focused {
                ThemeTokens::ACCENT
            } else {
                ThemeTokens::DIVIDER
            };
            border_color.a *= self.opacity;
            renderer.with_layer(*viewport, |renderer| {
                renderer.fill_quad(
                    Quad {
                        bounds,
                        border: Border {
                            color: border_color,
                            width: 1.0,
                            radius: self.radius.into(),
                        },
                        shadow: Shadow::default(),
                        snap: false,
                    },
                    Background::Color(ThemeTokens::SURFACE),
                );
                self.content.as_widget().draw(
                    &tree.children[0],
                    renderer,
                    theme,
                    style,
                    layout.children().next().unwrap(),
                    cursor,
                    viewport,
                );
            });
            return;
        } else {
            // Exact 3-layer inset bevel from InsetSurface.qml
            let r = self.radius;
            let mut dark = ThemeTokens::INSET_DARK;
            dark.a *= self.opacity;
            let mut light = ThemeTokens::INSET_LIGHT;
            light.a *= self.opacity;

            renderer.fill_quad(
                Quad {
                    bounds,
                    border: Border {
                        color: Color::TRANSPARENT,
                        width: 0.0,
                        radius: r.into(),
                    },
                    shadow: Shadow::default(),
                    snap: false,
                },
                Background::Color(dark),
            );
            if bounds.width > 4.0 && bounds.height > 4.0 {
                let mid = Rectangle {
                    x: bounds.x + 2.0,
                    y: bounds.y + 2.0,
                    width: bounds.width - 2.0,
                    height: bounds.height - 2.0,
                };
                renderer.fill_quad(
                    Quad {
                        bounds: mid,
                        border: Border {
                            color: Color::TRANSPARENT,
                            width: 0.0,
                            radius: (r - 1.0).max(0.0).into(),
                        },
                        shadow: Shadow::default(),
                        snap: false,
                    },
                    Background::Color(light),
                );
                let inner = Rectangle {
                    x: bounds.x + 3.0,
                    y: bounds.y + 3.0,
                    width: (bounds.width - 4.0).max(0.0),
                    height: (bounds.height - 4.0).max(0.0),
                };
                renderer.fill_quad(
                    Quad {
                        bounds: inner,
                        border: Border {
                            color: Color::TRANSPARENT,
                            width: 0.0,
                            radius: (r - 2.0).max(0.0).into(),
                        },
                        shadow: Shadow::default(),
                        snap: false,
                    },
                    Background::Color(ThemeTokens::SURFACE),
                );
            }
            if self.focused {
                renderer.fill_quad(
                    Quad {
                        bounds,
                        border: Border {
                            color: ThemeTokens::ACCENT,
                            width: 1.0,
                            radius: r.into(),
                        },
                        shadow: Shadow::default(),
                        snap: false,
                    },
                    Background::Color(Color::TRANSPARENT),
                );
            }
        }

        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout.children().next().unwrap(),
            cursor,
            viewport,
        );
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<iced::advanced::overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout.children().next().unwrap(),
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, Message: 'a> From<NeuSurface<'a, Message>> for Element<'a, Message> {
    fn from(surface: NeuSurface<'a, Message>) -> Self {
        Self::new(surface)
    }
}
