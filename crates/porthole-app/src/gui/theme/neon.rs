use iced::widget::{button, container};
use iced::{Border, Color};

mod dividers;
mod frame;
pub(crate) use dividers::{Boundary, Dividers, Seam, section};
pub(super) use dividers::{TubePalette, bend_distance};
pub(crate) use frame::{ModalFrame, framed, window_rim};

pub(crate) fn enabled() -> bool {
    active().tokens.neon
}

use super::{BackgroundSpec, Tokens, active, alpha, cached_backdrop};

pub(in crate::gui::theme) const PANEL_RADIUS: f32 = 22.0;

pub(super) fn base() -> Tokens {
    Tokens {
        neon: true,
        header_panel: true,
        gapless: true,
        radius_small: 5.0,
        radius_control: 10.0,
        radius_button: 12.0,
        radius_chip: 8.0,
        radius_panel: PANEL_RADIUS,
        ..Tokens::default()
    }
}

// A scheme's primary can be deep enough for white button labels. Lift the frame as emitted light.
pub(super) fn light(color: Color) -> Color {
    let (h, s, l) = super::to_hsl(color.r, color.g, color.b);
    let (r, g, b) = super::from_hsl(h, (1.3 * s).min(1.0), l.max(0.73));
    Color::from_rgb(r, g, b)
}

pub(super) fn tube_colors(t: &Tokens) -> [Color; 3] {
    [t.primary, t.name, t.support_strong].map(|c| alpha(c, t.tube_opacity))
}

pub(super) fn backdrop(t: &Tokens, scene: &super::Bundled) -> Option<BackgroundSpec> {
    let bg = t.background.to_string();
    let edge = t.primary.to_string();
    let light = t.name.to_string();
    let tip = t.support_strong.to_string();
    let svg = std::str::from_utf8(scene.picture.1).ok()?
        .replace("#000000", &bg)
        .replace("#69ecff", &edge)
        .replace("#ad81ff", &light)
        .replace("#ef84bc", &tip);
    let key = format!("{}-{}-{}-{}-{}.svg", scene.picture.0.trim_end_matches(".svg"), &bg[1..], &edge[1..], &light[1..], &tip[1..]);
    cached_backdrop(key, &svg, 0.0)
}

#[derive(Copy, Clone)]
pub(crate) enum Control {
    Neutral,
    Primary,
    Danger,
    Support,
}

pub(crate) fn button_style(status: button::Status, role: Control) -> Option<button::Style> {
    let t = &active().tokens;
    t.neon.then(|| control(t, status, role))
}

fn control(t: &Tokens, status: button::Status, role: Control) -> button::Style {
    let accent = match role {
        Control::Neutral => t.name,
        Control::Primary => t.primary,
        Control::Danger => t.danger,
        Control::Support => t.support,
    };
    let edge = match status {
        button::Status::Active | button::Status::Disabled => 0.0,
        button::Status::Hovered => 0.83,
        button::Status::Pressed => 1.0,
    };
    button::Style {
        background: None,
        text_color: match (status, role) {
            (button::Status::Disabled, _) => t.muted,
            (_, Control::Neutral) => t.text,
            _ => light(accent),
        },
        border: Border {
            color: alpha(accent, edge),
            width: if edge > 0.0 { 1.0 } else { 0.0 },
            radius: t.radius_button.into(),
        },
        ..Default::default()
    }
}

#[derive(Copy, Clone)]
pub(crate) enum Panel {
    Main,
    Inset,
}

pub(crate) fn panel(radius: f32, depth: Panel) -> Option<container::Style> {
    let t = &active().tokens;
    if !t.neon {
        return None;
    }
    let (fill, edge) = match depth {
        Panel::Main => (t.panel, alpha(t.primary, 0.23)),
        Panel::Inset => (Color::from_rgb8(10, 10, 12), alpha(t.name, 0.33)),
    };
    Some(container::Style {
        background: Some(fill.into()),
        border: Border { radius: radius.into(), width: 1.0, color: edge },
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::theme::{BUILT_IN, NEON, effective_colors, scheme_tokens, with_colors};

    #[test]
    fn neon_follows_the_background_until_a_scheme_is_chosen() {
        assert_eq!(effective_colors(NEON, ""), Some("neon"));
        assert_eq!(effective_colors(NEON, "default"), Some("default"));
        assert_eq!(effective_colors(BUILT_IN, ""), Some("default"));
        assert_eq!(effective_colors(BUILT_IN, "neon"), Some("neon"));
        let blue = with_colors(base(), &scheme_tokens("default"));
        assert!(blue.neon && blue.header_panel);
        assert_eq!(blue.primary, Tokens::default().primary);
        assert!(!with_colors(Tokens::default(), &scheme_tokens("neon")).neon);
    }

    #[test]
    fn neon_glass_uses_the_players_panel_opacity() {
        use crate::gui::theme::{Look, compose};
        let look = Look { theme: NEON, colors: "", panel_opacity: None, panel_blur: None, banner: "" };
        assert_eq!(compose(look).unwrap().1.panel.a, 0.78);
        let (_, clear) = compose(Look { panel_opacity: Some(0.25), panel_blur: Some(6.0), ..look }).unwrap();
        assert_eq!(clear.panel.a, 0.25);
        assert_eq!(clear.background_image.unwrap().panel_blur, 6.0);
    }

    #[test]
    fn neon_buttons_stay_transparent_and_respond_to_input_in_every_scheme() {
        for scheme in &crate::gui::theme::SCHEMES {
            let mut t = with_colors(base(), &scheme_tokens(scheme.key));
            t.primary = light(t.primary);
            t.panel.a = 0.1;
            for role in [Control::Neutral, Control::Primary, Control::Danger, Control::Support] {
                let active = control(&t, button::Status::Active, role);
                let hovered = control(&t, button::Status::Hovered, role);
                let pressed = control(&t, button::Status::Pressed, role);
                let disabled = control(&t, button::Status::Disabled, role);
                assert_eq!(active.text_color, hovered.text_color);
                if matches!(role, Control::Primary) {
                    assert_ne!(active.text_color, control(&t, button::Status::Active, Control::Neutral).text_color);
                }
                assert_ne!(hovered.border.color, pressed.border.color);
                assert_eq!(active.border.width, 0.0);
                assert_eq!(disabled.border.width, 0.0);
                assert!(hovered.border.width > 0.0 && hovered.border.color.a > 0.0);
                assert!(pressed.border.width > 0.0 && pressed.border.color.a > 0.0);
                for state in [active, hovered, pressed, disabled] {
                    assert!(state.background.is_none(), "{}", scheme.key);
                    assert!(state.text_color.relative_contrast(t.panel) >= 4.5, "{}", scheme.key);
                }
            }
        }
    }
}
