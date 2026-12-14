//! Keeps keys pressed in a text field away from the terminal.
//!
//! Text inputs ignore keys they have no use for (Tab, Up/Down, Ctrl+D, ...), and
//! ignored keys are what the app sends to the active pane. This wrapper captures
//! them while a text field inside it has the focus and reports them instead.

use iced::advanced::widget::{operation::Focusable, tree, Id, Operation, Tree, Widget};
use iced::advanced::{layout, mouse, overlay, renderer, Clipboard, Layout, Shell};
use iced::{keyboard, Element, Event, Length, Rectangle, Size, Vector};

/// A key the focused text field didn't use.
#[derive(Debug, Clone)]
pub struct FieldKey {
    /// The focused field.
    pub field: Option<Id>,
    pub key: keyboard::Key,
    pub modifiers: keyboard::Modifiers,
}

pub struct FieldKeys<'a, Message, Theme, Renderer> {
    content: Element<'a, Message, Theme, Renderer>,
    on_key: fn(FieldKey) -> Message,
}

pub fn field_keys<'a, Message, Theme, Renderer>(
    content: impl Into<Element<'a, Message, Theme, Renderer>>,
    on_key: fn(FieldKey) -> Message,
) -> FieldKeys<'a, Message, Theme, Renderer> {
    FieldKeys { content: content.into(), on_key }
}

/// Finds the focused widget: `Some(id)` if there is one (which may have no id).
#[derive(Default)]
struct FindFocused(Option<Option<Id>>);

impl Operation for FindFocused {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn focusable(&mut self, id: Option<&Id>, _bounds: Rectangle, state: &mut dyn Focusable) {
        if state.is_focused() {
            self.0 = Some(id.cloned());
        }
    }
}

impl<Message, Theme, Renderer> Widget<Message, Theme, Renderer> for FieldKeys<'_, Message, Theme, Renderer>
where
    Renderer: iced::advanced::Renderer,
{
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        self.content.as_widget_mut().update(tree, event, layout, cursor, renderer, clipboard, shell, viewport);
        if shell.is_event_captured() {
            return;
        }
        let Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) = event else { return };
        let mut find = FindFocused::default();
        self.content.as_widget_mut().operate(tree, layout, renderer, &mut find);
        if let Some(field) = find.0 {
            shell.publish((self.on_key)(FieldKey { field, key: key.clone(), modifiers: *modifiers }));
            shell.capture_event();
        }
    }

    // Everything else is passed straight through to the content.

    fn tag(&self) -> tree::Tag {
        self.content.as_widget().tag()
    }

    fn state(&self) -> tree::State {
        self.content.as_widget().state()
    }

    fn children(&self) -> Vec<Tree> {
        self.content.as_widget().children()
    }

    fn diff(&self, tree: &mut Tree) {
        self.content.as_widget().diff(tree);
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        self.content.as_widget_mut().layout(tree, renderer, limits)
    }

    fn operate(&mut self, tree: &mut Tree, layout: Layout<'_>, renderer: &Renderer, operation: &mut dyn Operation) {
        self.content.as_widget_mut().operate(tree, layout, renderer, operation);
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content.as_widget().draw(tree, renderer, theme, style, layout, cursor, viewport);
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(tree, layout, cursor, viewport, renderer)
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        self.content.as_widget_mut().overlay(tree, layout, renderer, viewport, translation)
    }
}

impl<'a, Message, Theme, Renderer> From<FieldKeys<'a, Message, Theme, Renderer>> for Element<'a, Message, Theme, Renderer>
where
    Message: 'a,
    Theme: 'a,
    Renderer: iced::advanced::Renderer + 'a,
{
    fn from(w: FieldKeys<'a, Message, Theme, Renderer>) -> Self {
        Element::new(w)
    }
}
