//! Works around an `iced_tiny_skia` 0.13 compositor bug: when the damage computed against the
//! buffer being reused (buffer age > 1) is empty, `present()` returns without presenting, so the
//! window keeps showing a *different*, older frame. Toggling an overlay back and forth
//! (A -> B -> A) within the buffer age therefore left the modal or the log drawer on screen.
//! (Fixed upstream in iced 0.14, which always presents.)
//!
//! The same happens when an iced overlay (pick_list menu, tooltip) is dismissed without any
//! application message.
//!
//! `PresentEpoch` wraps the root and appends a fully transparent 1px quad at the window origin
//! whose width encodes an epoch. It lives in the root layer rather than in a layer of its own:
//! an extra layer would add per-frame layer bookkeeping and one more full clip-mask pass
//! whenever a damage region touches the origin. The epoch lives in the widget's own tree state and advances whenever the
//! caller's overlay `signature` changes or a child overlay opens, so no toggle path can forget
//! it. The tiny bounds change guarantees non-empty damage, so the frame is presented; the rest
//! of the reused buffer already matches the current frame because damage is always computed
//! against that buffer's own contents.

use std::cell::Cell;

use iced::advanced::layout::{self, Layout};
use iced::advanced::overlay;
use iced::advanced::renderer;
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Renderer as _, Shell, Widget};
use iced::{Background, Border, Color, Shadow};
use iced::{Element, Event, Length, Rectangle, Size, Vector, event, mouse};

/// Transparent wrapper: lays out, routes events to and draws `content` unchanged, then emits
/// the epoch quad.
pub struct PresentEpoch<'a, Message> {
    content: Element<'a, Message>,
    signature: u64,
}

impl<'a, Message> PresentEpoch<'a, Message> {
    /// `signature` encodes the app-level overlay state (e.g. modal/drawer visibility); any
    /// change to it advances the epoch.
    pub fn new(content: impl Into<Element<'a, Message>>, signature: u64) -> Self {
        Self {
            content: content.into(),
            signature,
        }
    }
}

#[derive(Default)]
struct EpochState {
    /// `draw` only gets `&Tree`, hence the cells.
    signature: Cell<Option<u64>>,
    epoch: Cell<u32>,
    overlay_open: bool,
}

impl EpochState {
    fn bump(&self) {
        self.epoch.set(self.epoch.get().wrapping_add(1));
    }
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for PresentEpoch<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<EpochState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(EpochState::default())
    }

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
        let state = tree.state.downcast_ref::<EpochState>();
        if state.signature.get() != Some(self.signature) {
            state.signature.set(Some(self.signature));
            state.bump();
        }
        let width = 1.0 + (state.epoch.get() % 4096) as f32 / 4096.0;
        renderer.fill_quad(
            renderer::Quad {
                bounds: Rectangle {
                    x: 0.0,
                    y: 0.0,
                    width,
                    height: 1.0,
                },
                border: Border::default(),
                shadow: Shadow::default(),
            },
            Background::Color(Color::TRANSPARENT),
        );
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        let Tree {
            state, children, ..
        } = tree;
        let overlay =
            self.content
                .as_widget_mut()
                .overlay(&mut children[0], layout, renderer, translation);
        // Advance on every open so the frame after the overlay closes differs from the one
        // before it opened.
        let state = state.downcast_mut::<EpochState>();
        if overlay.is_some() && !state.overlay_open {
            state.bump();
        }
        state.overlay_open = overlay.is_some();
        overlay
    }
}

impl<'a, Message: 'a> From<PresentEpoch<'a, Message>> for Element<'a, Message> {
    fn from(epoch: PresentEpoch<'a, Message>) -> Self {
        Self::new(epoch)
    }
}
