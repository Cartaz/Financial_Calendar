//! Works around an `iced_tiny_skia` 0.13 compositor bug: when the damage computed against the
//! buffer being reused (buffer age > 1) is empty, `present()` returns without presenting, so the
//! window keeps showing a *different*, older frame. Toggling an overlay back and forth
//! (A -> B -> A) within the buffer age therefore left the modal or the log drawer on screen.
//! (Fixed upstream in iced 0.14, which always presents.)
//!
//! `PresentEpoch` wraps the root and emits an empty 1x1 layer at the window origin whose width encodes an epoch that
//! changes on every overlay toggle. The tiny bounds change guarantees non-empty damage, so the
//! frame is presented; the rest of the reused buffer already matches the current frame because
//! damage is always computed against that buffer's own contents.

use iced::advanced::layout::{self, Layout};
use iced::advanced::overlay;
use iced::advanced::renderer;
use iced::advanced::widget::{Operation, Tree};
use iced::advanced::{Clipboard, Renderer as _, Shell, Widget};
use iced::{Element, Event, Length, Rectangle, Size, Vector, event, mouse};

/// Transparent wrapper: lays out, routes events to and draws `content` unchanged, then emits
/// the epoch layer.
pub struct PresentEpoch<'a, Message> {
    content: Element<'a, Message>,
    epoch: u32,
}

impl<'a, Message> PresentEpoch<'a, Message> {
    pub fn new(content: impl Into<Element<'a, Message>>, epoch: u32) -> Self {
        Self {
            content: content.into(),
            epoch,
        }
    }
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for PresentEpoch<'_, Message> {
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
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
        let width = 1.0 + (self.epoch % 4096) as f32 / 4096.0;
        renderer.with_layer(
            Rectangle {
                x: 0.0,
                y: 0.0,
                width,
                height: 1.0,
            },
            |_| {},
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

impl<'a, Message: 'a> From<PresentEpoch<'a, Message>> for Element<'a, Message> {
    fn from(epoch: PresentEpoch<'a, Message>) -> Self {
        Self::new(epoch)
    }
}
