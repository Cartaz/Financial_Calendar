//! Makes a modal layer mouse-opaque for the layers below it in a `Stack`.
//!
//! iced 0.13 `Stack` delivers every mouse event to every layer (top first) until one captures
//! it, and only hides the cursor from lower layers for wheel events whose upper layer reports
//! a non-`None` interaction. Without this shield, the table behind the settings backdrop kept
//! scrolling and the header kept reacting to hover (even drawing its tooltip above the modal).
//!
//! The shield lets cursor motion through so the base layer, wrapped in [`ModalBase`], can drop
//! its hover state: while the modal is open the base sees the cursor as unavailable.

use iced::advanced::image as adv_image;
use iced::advanced::layout::{self, Layout};
use iced::advanced::overlay;
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget::{Operation, Tree};
use iced::advanced::{Clipboard, Renderer as _, Shell, Widget};
use iced::{
    Background, Border, Color, Element, Event, Length, Point, Rectangle, Shadow, Size, Vector,
    event, mouse,
};
use suite_ui::theme::ThemeTokens;

use super::styles;

/// Transparent wrapper that captures any mouse press, release or wheel event over its bounds.
pub struct ModalShield<'a, Message> {
    content: Element<'a, Message>,
}

impl<'a, Message> ModalShield<'a, Message> {
    pub fn new(content: impl Into<Element<'a, Message>>) -> Self {
        Self {
            content: content.into(),
        }
    }
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for ModalShield<'_, Message> {
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn layout(
        &self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn on_event(
        &mut self,
        tree: &mut Tree,
        event: Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) -> event::Status {
        // Motion goes on to the base layer, which sees it with an unavailable cursor.
        let is_mouse = matches!(event, Event::Mouse(_))
            && !matches!(
                event,
                Event::Mouse(mouse::Event::CursorMoved { .. } | mouse::Event::CursorLeft)
            );
        let status = self.content.as_widget_mut().on_event(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        if is_mouse && cursor.is_over(layout.bounds()) {
            event::Status::Captured
        } else {
            status
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        match self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        ) {
            mouse::Interaction::None if cursor.is_over(layout.bounds()) => mouse::Interaction::Idle,
            interaction => interaction,
        }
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
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        self.content
            .as_widget_mut()
            .overlay(&mut tree.children[0], layout, renderer, translation)
    }
}

impl<'a, Message: 'a> From<ModalShield<'a, Message>> for Element<'a, Message> {
    fn from(shield: ModalShield<'a, Message>) -> Self {
        Self::new(shield)
    }
}

/// Base layer under a modal: while `inert`, `content` sees the cursor as unavailable, so hover
/// state (shadows, tooltips, scrollbar highlight) clears on the next cursor move instead of
/// freezing under the backdrop. Always present so toggling the modal keeps the base widget tree.
pub struct ModalBase<'a, Message> {
    content: Element<'a, Message>,
    inert: bool,
}

impl<'a, Message> ModalBase<'a, Message> {
    pub fn new(content: impl Into<Element<'a, Message>>, inert: bool) -> Self {
        Self {
            content: content.into(),
            inert,
        }
    }

    fn cursor(&self, cursor: mouse::Cursor) -> mouse::Cursor {
        if self.inert {
            mouse::Cursor::Unavailable
        } else {
            cursor
        }
    }
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for ModalBase<'_, Message> {
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn layout(
        &self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn on_event(
        &mut self,
        tree: &mut Tree,
        event: Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) -> event::Status {
        let cursor = self.cursor(cursor);
        self.content.as_widget_mut().on_event(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        )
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
            layout,
            self.cursor(cursor),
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
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            self.cursor(cursor),
            viewport,
        );
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        self.content
            .as_widget_mut()
            .overlay(&mut tree.children[0], layout, renderer, translation)
    }
}

impl<'a, Message: 'a> From<ModalBase<'a, Message>> for Element<'a, Message> {
    fn from(base: ModalBase<'a, Message>) -> Self {
        Self::new(base)
    }
}

/// Full-viewport modal backdrop that centers an opaque rounded dialog (`content`) and paints
/// the translucent dim color as 4 non-overlapping quads strictly inside the layer bounds,
/// skipping the opaque interior of the dialog.
///
/// Keeping right/bottom coordinates inset by `1e-3` avoids an `iced_core` 0.13 `Rectangle::is_within`
/// strict-`<` miss that otherwise forces `tiny-skia` through its 2x slower masked pipeline on
/// every full-screen backdrop pixel, while leaving 1x/2x antialiased pixel output bit-identical.
pub struct ModalBackdrop<'a, Message> {
    content: Element<'a, Message>,
    color: Color,
    hole_radius: f32,
}

impl<'a, Message> ModalBackdrop<'a, Message> {
    pub fn new(content: impl Into<Element<'a, Message>>, color: Color, hole_radius: f32) -> Self {
        Self {
            content: content.into(),
            color,
            hole_radius,
        }
    }
}

fn backdrop_quads(outer: Rectangle, child: Rectangle, hole_radius: f32) -> ([Rectangle; 4], usize) {
    // Inset right/bottom strictly below `outer.x + outer.width` (above 1 f32 ULP up to 8K)
    // so `physical_bounds.is_within(&clip_bounds)` holds at 1x and HiDPI scales.
    const EPS: f32 = 1e-3;
    let x0 = outer.x;
    let y0 = outer.y;
    let x1 = (outer.x + outer.width - EPS).max(x0);
    let y1 = (outer.y + outer.height - EPS).max(y0);
    let full = Rectangle {
        x: x0,
        y: y0,
        width: x1 - x0,
        height: y1 - y0,
    };

    // Stay >= 1 logical px inside vertical edges and >= corner radius inside rounded top/bottom
    // so the opaque dialog fills 100% of the skipped hole at both 1x and HiDPI scales.
    let hole_l = (child.x + 1.0).ceil().clamp(x0, x1);
    let hole_r = (child.x + child.width - 1.0).floor().clamp(x0, x1);
    let hole_t = (child.y + hole_radius).ceil().clamp(y0, y1);
    let hole_b = (child.y + child.height - hole_radius).floor().clamp(y0, y1);

    if hole_r <= hole_l || hole_b <= hole_t {
        return (
            [full, full, full, full],
            usize::from(full.width > 0.0 && full.height > 0.0),
        );
    }

    let mut out = [Rectangle::default(); 4];
    let mut n = 0;
    let mut push = |x: f32, y: f32, w: f32, h: f32| {
        if w > 0.0 && h > 0.0 {
            out[n] = Rectangle {
                x,
                y,
                width: w,
                height: h,
            };
            n += 1;
        }
    };
    push(x0, y0, x1 - x0, hole_t - y0);
    push(x0, hole_b, x1 - x0, y1 - hole_b);
    push(x0, hole_t, hole_l - x0, hole_b - hole_t);
    push(hole_r, hole_t, x1 - hole_r, hole_b - hole_t);
    (out, n)
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for ModalBackdrop<'_, Message> {
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let max = limits.resolve(Length::Fill, Length::Fill, Size::ZERO);
        let child_limits = layout::Limits::new(Size::ZERO, max);
        let mut child =
            self.content
                .as_widget()
                .layout(&mut tree.children[0], renderer, &child_limits);
        let child_size = child.size();
        let offset = Point::new(
            ((max.width - child_size.width) * 0.5).max(0.0),
            ((max.height - child_size.height) * 0.5).max(0.0),
        );
        child.move_to_mut(offset);
        layout::Node::with_children(max, vec![child])
    }

    fn operate(
        &self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content.as_widget().operate(
            &mut tree.children[0],
            layout.children().next().unwrap(),
            renderer,
            operation,
        );
    }

    fn on_event(
        &mut self,
        tree: &mut Tree,
        event: Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) -> event::Status {
        self.content.as_widget_mut().on_event(
            &mut tree.children[0],
            event,
            layout.children().next().unwrap(),
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        )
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
        let child_layout = layout.children().next().unwrap();
        let (quads, count) =
            backdrop_quads(layout.bounds(), child_layout.bounds(), self.hole_radius);
        for &bounds in &quads[..count] {
            renderer.fill_quad(
                Quad {
                    bounds,
                    border: Border::default(),
                    shadow: Shadow::default(),
                },
                Background::Color(self.color),
            );
        }
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            child_layout,
            cursor,
            viewport,
        );
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout.children().next().unwrap(),
            renderer,
            translation,
        )
    }
}

impl<'a, Message: 'a> From<ModalBackdrop<'a, Message>> for Element<'a, Message> {
    fn from(backdrop: ModalBackdrop<'a, Message>) -> Self {
        Self::new(backdrop)
    }
}

/// Draws a dropdown chevron directly in the same layer as its wrapped `pick_list`, replacing
/// `stack![picker, chevron_overlay]` so each combo box avoids spawning an extra `with_layer`
/// (5 fewer full-viewport `clip_mask` clears on `settings-modal-open`).
pub struct ComboChevron<'a, Message> {
    content: Element<'a, Message>,
    chevron: adv_image::Handle,
    baked_open_border: bool,
}

impl<'a, Message> ComboChevron<'a, Message> {
    pub fn new(
        content: impl Into<Element<'a, Message>>,
        chevron: adv_image::Handle,
        baked_open_border: bool,
    ) -> Self {
        Self {
            content: content.into(),
            chevron,
            baked_open_border,
        }
    }
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for ComboChevron<'_, Message> {
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn layout(
        &self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn on_event(
        &mut self,
        tree: &mut Tree,
        event: Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) -> event::Status {
        self.content.as_widget_mut().on_event(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        )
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
            layout,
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
        use iced::advanced::image::Renderer as ImageRenderer;

        if self.baked_open_border {
            styles::reset_pick_list_opened();
        }
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
        let bounds = layout.bounds();
        let chevron_bounds = Rectangle {
            x: (bounds.x + bounds.width - 15.0 - 7.0).max(bounds.x),
            y: bounds.y + 22.0,
            width: 7.0,
            height: 4.0,
        };
        renderer.draw_image(
            adv_image::Image {
                handle: self.chevron.clone(),
                filter_method: adv_image::FilterMethod::Linear,
                rotation: iced::Radians(0.0),
                opacity: 1.0,
                snap: true,
            },
            chevron_bounds,
        );
        if self.baked_open_border && styles::take_pick_list_opened() {
            let expanded = Rectangle {
                x: bounds.x - 1.0,
                y: bounds.y - 1.0,
                width: bounds.width + 2.0,
                height: bounds.height + 2.0,
            };
            // Same clipping as NeuSurface: never draw the ring past the parent viewport.
            let Some(layer_bounds) = expanded.intersection(viewport) else {
                return;
            };
            renderer.with_layer(layer_bounds, |renderer| {
                renderer.fill_quad(
                    Quad {
                        bounds,
                        border: Border {
                            color: ThemeTokens::ACCENT,
                            width: 1.0,
                            radius: ThemeTokens::CONTROL_RADIUS.into(),
                        },
                        shadow: Shadow::default(),
                    },
                    Background::Color(Color::TRANSPARENT),
                );
            });
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        self.content
            .as_widget_mut()
            .overlay(&mut tree.children[0], layout, renderer, translation)
    }
}

impl<'a, Message: 'a> From<ComboChevron<'a, Message>> for Element<'a, Message> {
    fn from(combo: ComboChevron<'a, Message>) -> Self {
        Self::new(combo)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backdrop_quads_stay_strictly_within_outer_and_disjoint() {
        let outer = Rectangle::new(Point::ORIGIN, Size::new(1370.0, 820.0));
        let child = Rectangle::new(Point::new(455.0, 179.5), Size::new(460.0, 461.0));
        let (quads, count) = backdrop_quads(outer, child, 28.0);
        assert_eq!(count, 4);
        for &q in &quads[..count] {
            assert!(
                q.is_within(&outer),
                "{q:?} must satisfy iced_core is_within"
            );
            let scaled = q * iced::Transformation::scale(2.0);
            let outer_2x = outer * iced::Transformation::scale(2.0);
            assert!(
                scaled.is_within(&outer_2x),
                "{scaled:?} must satisfy is_within at 2x HiDPI"
            );
        }
        for i in 0..count {
            for j in (i + 1)..count {
                assert!(
                    quads[i].intersection(&quads[j]).is_none(),
                    "strips {i} and {j} must not overlap"
                );
            }
        }
    }
}
