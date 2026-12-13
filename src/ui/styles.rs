//! Exact `iced` widget styles matching `ui/qml/*.qml`.

use std::cell::Cell;

use iced::widget::{button, container, pick_list, scrollable, text_input};
use iced::{Background, Border, Color, Shadow, Theme};
use suite_ui::theme::ThemeTokens;

thread_local! {
    static PICK_LIST_OPENED: Cell<bool> = const { Cell::new(false) };
}

pub fn reset_pick_list_opened() {
    PICK_LIST_OPENED.with(|flag| flag.set(false));
}

pub fn take_pick_list_opened() -> bool {
    PICK_LIST_OPENED.with(|flag| flag.replace(false))
}

/// Transparent button style when wrapped inside `NeuSurface`.
pub fn neu_button_inner(
    emphasized: bool,
    checked: bool,
    enabled: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let mut text_color = if checked || emphasized {
            ThemeTokens::ACCENT
        } else {
            ThemeTokens::TEXT
        };
        if !enabled || matches!(status, button::Status::Disabled) {
            text_color.a *= 0.4;
        }
        button::Style {
            background: None,
            text_color,
            border: Border::default(),
            shadow: Shadow::default(),
        }
    }
}

pub fn neu_pick_list(_theme: &Theme, status: pick_list::Status) -> pick_list::Style {
    let focused_or_open = matches!(status, pick_list::Status::Opened);
    pick_list::Style {
        text_color: ThemeTokens::TEXT,
        placeholder_color: ThemeTokens::MUTED,
        handle_color: ThemeTokens::MUTED,
        background: Background::Color(Color::TRANSPARENT),
        border: Border {
            color: if focused_or_open {
                ThemeTokens::ACCENT
            } else {
                Color::TRANSPARENT
            },
            width: if focused_or_open { 1.0 } else { 0.0 },
            radius: ThemeTokens::CONTROL_RADIUS.into(),
        },
    }
}

/// Variant of `neu_pick_list` for 1x baked-plate combos: reports `Opened` via thread-local
/// flag so `ComboChevron` draws the 1px accent ring on top of the baked plate only while open,
/// avoiding an occluded rounded-rect border pass and keeping closed combos layer-free.
pub fn neu_pick_list_baked(_theme: &Theme, status: pick_list::Status) -> pick_list::Style {
    if matches!(status, pick_list::Status::Opened) {
        PICK_LIST_OPENED.with(|flag| flag.set(true));
    }
    pick_list::Style {
        text_color: ThemeTokens::TEXT,
        placeholder_color: ThemeTokens::MUTED,
        handle_color: ThemeTokens::MUTED,
        background: Background::Color(Color::TRANSPARENT),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: ThemeTokens::CONTROL_RADIUS.into(),
        },
    }
}

pub fn neu_pick_list_menu(_theme: &Theme) -> iced::overlay::menu::Style {
    iced::overlay::menu::Style {
        background: Background::Color(ThemeTokens::SURFACE),
        border: Border {
            color: ThemeTokens::COMBO_POPUP_BORDER,
            width: 1.0,
            radius: ThemeTokens::SMALL_RADIUS.into(),
        },
        text_color: ThemeTokens::TEXT,
        selected_text_color: ThemeTokens::ACCENT,
        selected_background: Background::Color(ThemeTokens::INSET_DARK),
    }
}

/// Transparent text input placed inside a `NeuSurface::Inset` wrapper,
/// showing the 1px `Theme.accent` focus ring matching `NeuTextField.qml:16`.
pub fn neu_text_input(_theme: &Theme, status: text_input::Status) -> text_input::Style {
    let focused = matches!(status, text_input::Status::Focused);
    text_input::Style {
        background: Background::Color(Color::TRANSPARENT),
        border: Border {
            color: if focused {
                ThemeTokens::ACCENT
            } else {
                Color::TRANSPARENT
            },
            width: if focused { 1.0 } else { 0.0 },
            radius: ThemeTokens::CONTROL_RADIUS.into(),
        },
        icon: ThemeTokens::MUTED,
        placeholder: ThemeTokens::MUTED,
        value: ThemeTokens::TEXT,
        selection: ThemeTokens::ACCENT,
    }
}

pub fn tooltip_box(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(Color::from_rgb(
            26.0 / 255.0,
            26.0 / 255.0,
            26.0 / 255.0,
        ))),
        text_color: Some(ThemeTokens::TEXT),
        border: Border {
            color: ThemeTokens::POPUP_BORDER,
            width: 1.0,
            radius: 8.0.into(),
        },
        shadow: Shadow::default(),
    }
}

/// Exact match to `Main.qml:474`:
/// `background: Rectangle { color: Theme.surface; radius: Theme.panelRadius; border.color: "#363636" }`
pub fn modal_box(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(ThemeTokens::SURFACE)),
        text_color: Some(ThemeTokens::TEXT),
        border: Border {
            color: ThemeTokens::POPUP_BORDER,
            width: 1.0,
            radius: ThemeTokens::PANEL_RADIUS.into(),
        },
        shadow: Shadow::default(),
    }
}

/// Auto-hiding scrollbar matching Qt Quick's `ScrollBar`: invisible until the
/// user hovers or drags the scrollbar rail itself, so idle tables stay spotless.
pub fn neu_scrollbar(_theme: &Theme, status: scrollable::Status) -> scrollable::Style {
    let (v_color, h_color) = match status {
        scrollable::Status::Active => (Color::TRANSPARENT, Color::TRANSPARENT),
        scrollable::Status::Hovered {
            is_horizontal_scrollbar_hovered,
            is_vertical_scrollbar_hovered,
        } => (
            if is_vertical_scrollbar_hovered {
                ThemeTokens::MUTED
            } else {
                Color::TRANSPARENT
            },
            if is_horizontal_scrollbar_hovered {
                ThemeTokens::MUTED
            } else {
                Color::TRANSPARENT
            },
        ),
        scrollable::Status::Dragged {
            is_horizontal_scrollbar_dragged,
            is_vertical_scrollbar_dragged,
        } => (
            if is_vertical_scrollbar_dragged {
                ThemeTokens::TEXT
            } else {
                Color::TRANSPARENT
            },
            if is_horizontal_scrollbar_dragged {
                ThemeTokens::TEXT
            } else {
                Color::TRANSPARENT
            },
        ),
    };

    let make_rail = |color: Color| scrollable::Rail {
        background: None,
        border: Border::default(),
        scroller: scrollable::Scroller {
            color,
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 4.0.into(),
            },
        },
    };

    scrollable::Style {
        container: container::Style::default(),
        vertical_rail: make_rail(v_color),
        horizontal_rail: make_rail(h_color),
        gap: None,
    }
}
