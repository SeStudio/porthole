mod banner_motion;

use iced::widget::{
    Space, button, center, checkbox as iced_checkbox, column, combo_box, container, mouse_area, opaque, pick_list,
    responsive, row, scrollable, stack, text, text_editor, text_input, tooltip,
};
use iced::{Center, Color, Element, Fill, Length, Right};
use porthole_core::protocol::PortProto;

use porthole_steam::transport::FriendStatus;

use super::config::{
    BroadcastMode, CloseAction, Config, IgnoreProto, SavePorts, UI_SCALE_MAX, UI_SCALE_MIN,
    UI_SCALE_STEP, Visibility,
};
use super::i18n::{LangChoice, tr};
use super::theme::neon::{self, Control, Panel};
use super::theme::{
    alpha, avatar_frame, frame_face, masked_avatar, name_style_color, placeholder_avatar, background_dim, background_image, background_layer, supporter_banner, Anchor, danger, danger_surface, icon_tint, muted, name_accent, overlay,
    panel, panel_opaque, primary, radius_button, radius_chip, radius_control, radius_panel, radius_small, scrim, success,
    support, support_strong, text as text_color, ui_font, warning,
};
use super::{
    App, ConnectionDraft, ConnectionMethod, TurnField, Friend, HostPort, JoinView, MemberModeration, Message, OfferedPort, PortState, Popup, ProtoChoice, Reveal,
    Role, Status, BandwidthPreset, proto_str, reachable_host,
};

// Lucide icons (ISC licensed), tinted monochrome to follow the UI color.
const ICON_COPY: &[u8] = include_bytes!("../../assets/icons/copy.svg");
const ICON_CHECK: &[u8] = include_bytes!("../../assets/icons/check.svg");
const ICON_MINIMIZE: &[u8] = include_bytes!("../../assets/icons/minimize.svg");
const ICON_MAXIMIZE: &[u8] = include_bytes!("../../assets/icons/maximize.svg");
const ICON_CLOSE: &[u8] = include_bytes!("../../assets/icons/close.svg");
const ICON_HEART: &[u8] = include_bytes!("../../assets/icons/heart.svg");
const ICON_DISCORD: &[u8] = include_bytes!("../../assets/icons/discord.svg");
const ICON_BELL: &[u8] = include_bytes!("../../assets/icons/bell.svg");
const ICON_EYE: &[u8] = include_bytes!("../../assets/icons/eye.svg");
const ICON_EYE_OFF: &[u8] = include_bytes!("../../assets/icons/eye-off.svg");
const ICON_WIFI: &[u8] = include_bytes!("../../assets/icons/wifi.svg");
const ICON_PENCIL: &[u8] = include_bytes!("../../assets/icons/pencil.svg");
const ICON_ROTATE_CW: &[u8] = include_bytes!("../../assets/icons/rotate-cw.svg");
const ICON_TRASH: &[u8] = include_bytes!("../../assets/icons/trash.svg");
const ICON_BAN: &[u8] = include_bytes!("../../assets/icons/ban.svg");
const ICON_LOGOUT: &[u8] = include_bytes!("../../assets/icons/log-out.svg");
const ICON_USER_PLUS: &[u8] = include_bytes!("../../assets/icons/user-plus.svg");
const ICON_USER_MINUS: &[u8] = include_bytes!("../../assets/icons/user-minus.svg");
const ICON_USER: &[u8] = include_bytes!("../../assets/icons/user.svg");
const ICON_LOCK: &[u8] = include_bytes!("../../assets/icons/lock.svg");
const ICON_PLUS: &[u8] = include_bytes!("../../assets/icons/plus.svg");
const ICON_LOGIN: &[u8] = include_bytes!("../../assets/icons/log-in.svg");
const ICON_SEND: &[u8] = include_bytes!("../../assets/icons/send.svg");
const ICON_LIST: &[u8] = include_bytes!("../../assets/icons/list.svg");
const ICON_SHIELD: &[u8] = include_bytes!("../../assets/icons/shield.svg");
const ICON_NETWORK: &[u8] = include_bytes!("../../assets/icons/network.svg");
const ICON_LAN: &[u8] = include_bytes!("../../assets/icons/lan.svg");
const ICON_CROWN: &[u8] = include_bytes!("../../assets/icons/crown.svg");
const ICON_DIRECT: &[u8] = include_bytes!("../../assets/icons/direct.svg");
const ICON_RELAYED: &[u8] = include_bytes!("../../assets/icons/relayed.svg");
const ICON_MIC: &[u8] = include_bytes!("../../assets/icons/mic.svg");
const ICON_MIC_OFF: &[u8] = include_bytes!("../../assets/icons/mic-off.svg");
const ICON_HEADPHONES: &[u8] = include_bytes!("../../assets/icons/headphones.svg");
const ICON_HEADPHONES_OFF: &[u8] = include_bytes!("../../assets/icons/headphones-off.svg");
#[cfg(feature = "addons")]
const ICON_SLIDERS: &[u8] = include_bytes!("../../assets/icons/sliders.svg");
const ICON_PALETTE: &[u8] = include_bytes!("../../assets/icons/palette.svg");
const ICON_PACKAGE: &[u8] = include_bytes!("../../assets/icons/package.svg");
const ICON_CHEVRON_RIGHT: &[u8] = include_bytes!("../../assets/icons/chevron-right.svg");
const ICON_CART: &[u8] = include_bytes!("../../assets/icons/shopping-cart.svg");
const ICON_TRACK: &[u8] = include_bytes!("../../assets/icons/crosshair.svg");

// Buttons use the regular-weight family, not Bold: DejaVu Bold overflows button rows on Windows and broke Cyrillic spacing.

fn chip_button_style(_theme: &iced::Theme, status: button::Status) -> button::Style {
    if let Some(style) = neon::button_style(status, Control::Neutral) {
        return style;
    }
    let fill = match status {
        button::Status::Hovered | button::Status::Pressed => 0.12,
        button::Status::Disabled => 0.03,
        _ => 0.06,
    };
    button::Style {
        background: Some(overlay(fill).into()),
        text_color: icon_tint(),
        border: iced::Border { radius: radius_button().into(), ..Default::default() },
        ..Default::default()
    }
}

fn primary_round(theme: &iced::Theme, status: button::Status) -> button::Style {
    if let Some(style) = neon::button_style(status, Control::Primary) {
        return style;
    }
    // iced picks black text on a light primary; filled buttons stay white-on-colour.
    let base = button::primary(theme, status);
    button::Style {
        text_color: Color::WHITE,
        border: iced::Border { radius: radius_button().into(), ..base.border },
        ..base
    }
}

fn danger_round(theme: &iced::Theme, status: button::Status) -> button::Style {
    if let Some(style) = neon::button_style(status, Control::Danger) {
        return style;
    }
    let base = button::danger(theme, status);
    button::Style {
        text_color: Color::WHITE,
        border: iced::Border { radius: radius_button().into(), ..base.border },
        ..base
    }
}

fn glyph(bytes: &'static [u8], size: f32) -> Element<'static, Message> {
    tinted_glyph(bytes, size, icon_tint())
}

fn tinted_glyph(bytes: &'static [u8], size: f32, color: Color) -> Element<'static, Message> {
    iced::widget::svg(iced::widget::svg::Handle::from_memory(bytes))
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .style(move |_theme, _status| iced::widget::svg::Style { color: Some(color) })
        .into()
}

fn spinner(phase: f32, size: f32) -> Element<'static, Message> {
    iced::widget::svg(iced::widget::svg::Handle::from_memory(ICON_ROTATE_CW))
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .rotation(iced::Radians(phase * std::f32::consts::TAU))
        .style(|_theme, _status| iced::widget::svg::Style { color: Some(icon_tint()) })
        .into()
}

fn copy_button(msg: Message, copied: bool) -> Element<'static, Message> {
    let g = if copied { ICON_CHECK } else { ICON_COPY };
    button(glyph(g, 15.0)).on_press(msg).style(chip_button_style).padding(6).into()
}

// The size the body is really laid out at, in UI units, taken each frame. Resize events alone are
// not enough: a fullscreen Game Mode window never sends one, and a UI scale change resizes nothing.
// Thread-local is safe: the view is single-threaded.
thread_local! {
    static LAID_OUT: std::cell::Cell<Option<(f32, f32)>> = const { std::cell::Cell::new(None) };
}

/// The body's width and height as last laid out, once a frame has been built.
pub(super) fn laid_out() -> Option<(f32, f32)> {
    LAID_OUT.with(std::cell::Cell::get)
}

// Modal scrolling-body cap: the visible area minus backdrop/card padding, gaps, head and footer, so
// the footer never clips off-screen.
fn modal_body_max() -> f32 {
    (MODAL_AREA_H.with(|c| c.get()) - 182.0).max(140.0)
}

// Hard cap for a whole modal card; past this the backdrop scrolls it. Guarantees no modal is ever clipped off-screen, at any UI scale.
fn modal_max_h() -> f32 {
    (MODAL_AREA_H.with(|c| c.get()) - 48.0).max(160.0)
}

thread_local! {
    /// The visible height the modal layer gets: the window less the title bar and notice bars.
    static MODAL_AREA_H: std::cell::Cell<f32> = const { std::cell::Cell::new(f32::MAX) };
}

// Window-wide scroll overflow tolerance: absorbs sub-pixel rounding and the at-minimum boundary, which else flash a scrollbar with a near-invisible thumb.
const SCROLL_TOL: f32 = 4.0;

// Fill the viewport (a hair under, so an exact fit never flickers a phantom scrollbar); grow past it to scroll only when the window is below the layout minimum.
fn scroll_dim(avail: f32, min: f32) -> f32 {
    if avail >= min - SCROLL_TOL { avail - 1.0 } else { min }
}

// Main view minimum; below it the whole view scrolls both ways instead of clipping.
fn main_min_w(app: &App) -> f32 {
    super::MEMBERS_W_MIN + super::MEMBERS_DIVIDER_SPAN + super::CHAT_MIN_W + app.members_row_chrome()
}
const MAIN_MIN_H: f32 = 440.0;

pub fn main(app: &App) -> Element<'_, Message> {
    // Error/toast bars stay fixed above the scrolling body and modal layer.
    let mut top = column![].width(Fill).height(Fill);
    if let Some(err) = &app.error {
        let frac = app
            .error_at
            .filter(|_| app.window_focused)
            .map(|t| 1.0 - t.elapsed().as_secs_f32() / super::TOAST_SHOWN.as_secs_f32())
            .unwrap_or(1.0);
        top = top.push(dimmed_under_modal(app, error_bar(err, frac)));
    }
    if let Some((id, since)) = app.toast {
        if let Some(n) = app.notif_log.iter().find(|n| n.id == id) {
            // Its time runs only while focused (see WindowFocus).
            let frac = if app.window_focused { 1.0 - since.elapsed().as_secs_f32() / super::TOAST_SHOWN.as_secs_f32() } else { 1.0 };
            top = top.push(dimmed_under_modal(app, notice_bar(app, n, frac)));
        }
    }

    // The page scrolls as a whole when the window is below its minimum. A modal sits over that
    // at the visible size, never inside it: inside, it was centred in the taller scrolled page, ran
    // off the bottom and brought the page's scrollbar alongside its own.
    let min_w = main_min_w(app);
    let scrolled = responsive(move |size| {
        let w = scroll_dim(size.width, min_w);
        let h = scroll_dim(size.height, MAIN_MIN_H);
        MODAL_AREA_H.with(|c| c.set(size.height));
        LAID_OUT.with(|c| c.set(Some((size.width, size.height))));
        let dividers = neon::Dividers::new(app.gapless());
        let (base, overlay) = compose_body(app, &dividers);
        // The scrollable reserves one pixel at rest. Paint the frame at viewport size there.
        // When it actually scrolls, keep the light with the translated controls.
        let fits = w <= size.width && h <= size.height;
        let base = if fits { base } else { dividers.finish(base, neon::Boundary::Scrolled) };
        let rail = if overlay.is_some() { scrollable::Scrollbar::hidden() } else { scrollable::Scrollbar::default() };
        let page = scrollable(container(base).width(Length::Fixed(w)).height(Length::Fixed(h)))
            .direction(scrollable::Direction::Both {
                vertical: rail,
                horizontal: rail,
            })
            .width(Fill)
            .height(Fill);
        // One shape with or without a modal: a changed tree would throw away the page's focus and
        // every list's scroll position each time a modal opens or closes.
        let page = if fits { dividers.finish(page.into(), neon::Boundary::Window) } else { neon::window_rim(page.into(), app.gapless()) };
        let open = overlay.is_some();
        let overlay = overlay.unwrap_or_else(|| Space::new().width(0).height(0).into());
        stack![super::focus_nav::inert_if(open, page), overlay].width(Fill).height(Fill).into()
    });
    let content: Element<'_, Message> = top.push(scrolled).into();

    let root = if app.config.custom_titlebar {
        // The window controls stay mouse-only: a first Down or Tab must land in the page, not on Minimize.
        resize_handles(column![super::focus_nav::inert(title_bar()), content].width(Fill).height(Fill).into())
    } else {
        content
    };
    // Over everything, modals too, and laid out apart from them: it moves nothing and takes no
    // clicks. Always there (empty when hidden), so the tree keeps its shape for focus and scroll.
    stack![with_background(app, root), pad_hints(app), super::pad_pointer::layer()].width(Fill).height(Fill).into()
}

/// The buttons a controller presses here, in Steam's own pictures of them: only while Steam Input
/// sees the controller (through its layout or not) and the last move came from it.
fn pad_hints(app: &App) -> Element<'_, Message> {
    use porthole_steam::input::Action;
    let seen = porthole_steam::input::sees_controller();
    let shown = app.pad_active && seen && iced::widget::focus::visible();
    let glyph = |action: Action| {
        app.pad_glyphs.1.iter().find(|(a, _)| *a == action).map(|(_, handle)| iced::widget::image(handle.clone()).height(20))
    };
    let mut hints = row![].spacing(18).align_y(Center);
    let groups: [(&[Action], &'static str); 4] = [
        (&[Action::Select], "pad_select"),
        (&[Action::Back], "pad_back"),
        (&[Action::Previous, Action::Next], "pad_step"),
        (&[Action::Scroll], "pad_scroll"),
    ];
    let mut any = false;
    for (actions, key) in groups.into_iter().filter(|_| shown) {
        let glyphs: Vec<_> = actions.iter().filter_map(|a| glyph(*a)).collect();
        if glyphs.is_empty() {
            continue;
        }
        any = true;
        let item = glyphs.into_iter().fold(row![].spacing(4).align_y(Center), |item, g| item.push(g));
        hints = hints.push(item.push(text(tr(key)).size(12).style(colored(muted()))));
    }
    if !any {
        return Space::new().width(0).height(0).into();
    }
    let pill = container(hints).padding([5, 14]).style(tip_style);
    container(pill).center_x(Fill).align_bottom(Fill).padding(iced::Padding { bottom: 14.0, ..Default::default() }).into()
}

fn with_background<'a>(app: &App, ui: Element<'a, Message>) -> Element<'a, Message> {
    let Some(handle) = background_image() else { return stack![corner_glow(), ui].width(Fill).height(Fill).into() };
    let art = if app.effects_active()
        && let Some((sheet, region)) = super::theme::motion_frame((app.motion_frame % 60) as u8) {
        iced::widget::image(sheet).crop(region)
    } else {
        iced::widget::image(handle)
    }.width(Fill).height(Fill).content_fit(iced::ContentFit::Cover);
    let mut picture = stack![art].width(Fill).height(Fill);
    if let Some(weather) = super::theme::weather() {
        picture = picture.push(Element::new(super::theme::weather::Drawing(weather, app.motion_frame)));
    }
    let dim = background_dim();
    let scrim = container(Space::new().width(Fill).height(Fill)).style(move |_| container::Style {
        background: Some(dim.into()),
        ..container::Style::default()
    });
    stack![picture, scrim, ui].width(Fill).height(Fill).into()
}

/// Accent glow from the top-left corner, shaped for the window's own size so it stays round and
/// in place whatever the shape.
fn corner_glow() -> Element<'static, Message> {
    responsive(|size| {
        iced::widget::image(super::theme::corner_glow(size.width, size.height))
            .width(Fill)
            .height(Fill)
            .content_fit(iced::ContentFit::Fill)
            .into()
    })
    .into()
}

/// The page and, when one is open, the modal layer drawn over it at the visible size.
fn compose_body<'a>(app: &'a App, dividers: &neon::Dividers) -> (Element<'a, Message>, Option<Element<'a, Message>>) {
    // Per-build flag so the shared card header can show a back arrow without threading it through every card constructor (UI is single-threaded).
    CAN_GO_BACK.with(|c| c.set(!app.popup_back.is_empty()));
    let panes = split_view(app, dividers);
    let page = container(panes).width(Fill).height(Fill).padding(app.margin());
    let page = if app.gapless() && neon::enabled() {
        frosted(app, page.style(|_| container::Style { background: Some(panel().into()), ..Default::default() }).into(), 0.0)
    } else {
        page.into()
    };
    let base = page;
    let overlay = match app.popup {
        Popup::None => None,
        Popup::Create => Some(modal(create_card(app))),
        Popup::Join => Some(modal(join_card(app))),
        Popup::JoinPassword => Some(modal(join_password_card(app))),
        Popup::Settings => Some(modal(settings_card(app))),
        #[cfg(feature = "addons")]
        Popup::Addons => Some(modal(addons_card(app))),
        #[cfg(feature = "addons")]
        Popup::AddonPrompt => Some(modal(addon_prompt_card(app))),
        #[cfg(feature = "addons")]
        Popup::AddonRequirement => Some(modal(addon_requirement_card(app))),
        #[cfg(feature = "addons")]
        Popup::AddonsBeforeJoin => Some(modal(addons_before_join_card(app))),
        #[cfg(feature = "addons")]
        Popup::AddonConsent => Some(modal(addon_consent_card(app))),
        #[cfg(feature = "addons")]
        Popup::AddonSettings => Some(modal(addon_settings_card(app))),
        Popup::Detect => Some(modal(detect_card(app))),
        Popup::Remap => Some(modal(remap_card(app))),
        Popup::Addresses => Some(modal(addresses_card(app))),
        Popup::Friends => Some(modal(friends_card(app))),
        Popup::Banned => Some(modal(banned_card(app))),
        Popup::MemberActions(member) => Some(modal(member_card(app, member))),
        Popup::MemberModeration(member, action) => Some(modal(member_moderation_card(app, member, action))),
        Popup::SessionApprovals => Some(modal(session_approvals_card(app))),
        Popup::Reconnecting => Some(blocking_modal(reconnecting_card(app))),
        Popup::Notifications => Some(modal(notifications_card(app))),
        Popup::Help => Some(modal(help_card(app))),
        Popup::VlanOffer => Some(modal(vlan_offer_card(app))),
        Popup::IssueReport => Some(modal(issue_report_card(app))),
        Popup::Credits => Some(modal(credits_card())),
        Popup::LobbyConfig => Some(modal(lobby_config_card(app))),
        Popup::Supporter => Some(modal(supporter_card(app))),
        Popup::Appearance => Some(opaque(mouse_area(modal_backdrop(appearance_card(app), false)).on_press(Message::ClosePopup))),
        Popup::Discord => Some(modal(discord_card(app))),
        Popup::AnonName => Some(blocking_modal(anon_name_card(app))),
        Popup::SteamChoice => Some(modal(steam_choice_card(app))),
        Popup::GpuCrashed => Some(modal(gpu_crashed_card())),
        Popup::FlatpakSealed => Some(modal(flatpak_sealed_card(app))),
        Popup::SendReport => app.report_offer.as_ref().map(|r| modal(send_report_card(r, app.report_text.as_deref()))),
        Popup::Diagnostics => Some(modal(diagnostics_card(app))),
        Popup::Hint { title, body } => Some(modal(card(tr(title), text(tr(body)).size(13)))),
        Popup::ConnectionMethod => app.connection_draft.as_ref().map(|draft| modal(connection_method_card(draft))),
        Popup::RelayLocation => Some(modal(card(tr("settings_relay_location"), relay_location_list(app, 420.0)))),
        Popup::Firewall => Some(modal(firewall_card(app))),
        Popup::FwElevate => Some(modal(firewall_elevate_card(app))),
        Popup::FirewallDiscovery => Some(modal(firewall_discovery_card(app))),
        Popup::CloseConfirm => Some(modal(close_confirm_card(app))),
        Popup::RouteThroughConfirm(member) => Some(modal(route_confirm_card(app, member))),
        Popup::RouteSuggest { via, now_ms, via_ms } => Some(modal(route_suggest_card(app, via, now_ms, via_ms))),
        Popup::PadLayoutOffer => Some(modal(pad_layout_offer_card())),
    };
    (base.into(), overlay)
}

const TITLEBAR_H: f32 = 32.0;

fn title_bar() -> Element<'static, Message> {
    // Title fills the strip (drags the window); controls sit on top at the right so the rest stays draggable.
    let title = mouse_area(center(text("Porthole").size(13))).on_press(Message::WindowDrag);
    let controls = row![
        win_button(ICON_MINIMIZE, Message::WindowMinimize, false),
        win_button(ICON_MAXIMIZE, Message::WindowToggleMaximize, false),
        win_button(ICON_CLOSE, Message::WindowCloseClicked, true),
    ];
    container(stack![title, row![Space::new().width(Fill), controls]])
        .width(Fill)
        .height(Length::Fixed(TITLEBAR_H))
        .style(|_| container::Style {
            background: Some(panel().into()),
            ..Default::default()
        })
        .into()
}

fn win_button(icon: &'static [u8], msg: Message, danger: bool) -> Element<'static, Message> {
    let style = if danger { close_button_style } else { win_button_style };
    button(center(glyph(icon, 14.0)))
        .on_press(msg)
        .width(Length::Fixed(46.0))
        .height(Length::Fixed(TITLEBAR_H))
        .padding(0)
        .style(style)
        .into()
}

fn win_button_style(_t: &iced::Theme, status: button::Status) -> button::Style {
    if let Some(style) = neon::button_style(status, Control::Neutral) {
        return style;
    }
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    button::Style {
        background: hovered.then(|| overlay(0.10).into()),
        text_color: icon_tint(),
        ..Default::default()
    }
}

fn close_button_style(_t: &iced::Theme, status: button::Status) -> button::Style {
    if let Some(style) = neon::button_style(status, Control::Danger) {
        return style;
    }
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    button::Style {
        background: hovered.then(|| danger().into()),
        text_color: icon_tint(),
        ..Default::default()
    }
}

fn resize_handles<'a>(content: Element<'a, Message>) -> Element<'a, Message> {
    use iced::mouse::Interaction as I;
    use iced::window::Direction as D;
    const T: f32 = 5.0;
    fn grip<'a>(dir: D, cursor: I, w: Length, h: Length) -> Element<'a, Message> {
        mouse_area(container(Space::new()).width(w).height(h))
            .on_press(Message::WindowResize(dir))
            .interaction(cursor)
            .into()
    }
    let t = Length::Fixed(T);
    let overlay = column![
        row![
            grip(D::NorthWest, I::ResizingDiagonallyDown, t, t),
            grip(D::North, I::ResizingVertically, Fill, t),
            grip(D::NorthEast, I::ResizingDiagonallyUp, t, t),
        ],
        row![
            grip(D::West, I::ResizingHorizontally, t, Fill),
            Space::new().width(Fill).height(Fill),
            grip(D::East, I::ResizingHorizontally, t, Fill),
        ]
        .height(Fill),
        row![
            grip(D::SouthWest, I::ResizingDiagonallyUp, t, t),
            grip(D::South, I::ResizingVertically, Fill, t),
            grip(D::SouthEast, I::ResizingDiagonallyDown, t, t),
        ],
    ]
    .width(Fill)
    .height(Fill);
    stack![content, overlay].into()
}

fn error_bar(msg: &str, fraction: f32) -> Element<'_, Message> {
    let fg = text_color();
    container(
        row![
            text(msg.to_owned()).style(colored(fg)).width(Fill),
            radial(fraction, fg),
            button(text(tr("action_dismiss")).size(13))
                .on_press(Message::DismissError)
                .style(ghost_button_style),
        ]
        .spacing(8)
        .align_y(Center)
        .padding([6, 12]),
    )
    .style(|_| container::Style {
        background: Some(danger_surface().into()),
        ..Default::default()
    })
    .width(Fill)
    .into()
}

fn notice_bar<'a>(app: &App, n: &'a super::Notification, fraction: f32) -> Element<'a, Message> {
    let (tint, fg) = notice_colors(n.level);
    let content = row![]
        .spacing(8)
        .align_y(Center)
        .push(container(notice_line(app, n, 12.0)).width(Fill))
        .push(radial(fraction, fg))
        .push(button(text(tr("action_dismiss")).size(12)).on_press(Message::DismissToast).style(ghost_button_style))
        .padding([5, 10]);
    // A panel of its own, frosted like the others, with the level's tint over the glass.
    let glass = container(content).width(Fill).style(move |_: &iced::Theme| container::Style {
        background: Some(tint.into()),
        border: iced::Border { radius: radius_chip().into(), ..Default::default() },
        ..Default::default()
    });
    // Without frost behind it, glass would let the page show through and the text get lost.
    let frost = super::theme::background_frost();
    let base = if frost.is_some() { panel() } else { panel_opaque() };
    let glass = container(glass).width(Fill).style(move |_: &iced::Theme| container::Style {
        background: Some(base.into()),
        border: iced::Border { radius: radius_chip().into(), ..Default::default() },
        ..Default::default()
    });
    let glass: Element<'_, Message> = match frost {
        Some(frost) => stack![glass].push_under(super::frost::frost(frost, radius_chip()).for_window(iced::Size::new(app.window_w, app.window_h), if app.config.static_blur { 0 } else { app.motion_frame }, app.effects_active())).into(),
        None => glass.into(),
    };
    container(glass).width(Fill).padding([4, 12]).into()
}

// Countdown ring drawn as a generated SVG (Porthole enables the svg backend, not canvas); fraction 1.0 is full, 0.0 empty.
fn radial(fraction: f32, color: Color) -> Element<'static, Message> {
    let f = fraction.clamp(0.0, 1.0);
    let r = 6.5_f32;
    let circ = 2.0 * std::f32::consts::PI * r;
    let off = circ * (1.0 - f);
    let (cr, cg, cb) =
        ((color.r * 255.0) as u8, (color.g * 255.0) as u8, (color.b * 255.0) as u8);
    let doc = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"16\" height=\"16\" viewBox=\"0 0 16 16\">\
<circle cx=\"8\" cy=\"8\" r=\"{r}\" fill=\"none\" stroke=\"rgba({cr},{cg},{cb},0.25)\" stroke-width=\"2\"/>\
<circle cx=\"8\" cy=\"8\" r=\"{r}\" fill=\"none\" stroke=\"rgb({cr},{cg},{cb})\" stroke-width=\"2\" stroke-linecap=\"round\" \
stroke-dasharray=\"{circ:.2}\" stroke-dashoffset=\"{off:.2}\" transform=\"rotate(-90 8 8)\"/>\
</svg>"
    );
    iced::widget::svg(iced::widget::svg::Handle::from_memory(doc.into_bytes()))
        .width(Length::Fixed(16.0))
        .height(Length::Fixed(16.0))
        .into()
}

/// A warning or error says so in its own colour first; the message stays in the text colour, so
/// it reads on every theme.
fn notice_line<'a>(app: &App, n: &super::Notification, size: f32) -> Element<'a, Message> {
    let tag = match n.level {
        super::NoticeLevel::Error => Some(("notice_tag_error", danger())),
        super::NoticeLevel::Warn => Some(("notice_tag_warning", warning())),
        super::NoticeLevel::Info => None,
    };
    let bold = iced::Font { weight: iced::font::Weight::Bold, ..iced::Font::with_name("DejaVu Sans") };
    let mut line = row![].spacing(6);
    if let Some((key, color)) = tag {
        line = line.push(text(tr(key)).size(size).font(bold).style(colored(color)));
    }
    line.push(text(notice_text(app, n)).size(size).width(Fill)).into()
}

fn notice_colors(level: super::NoticeLevel) -> (Color, Color) {
    match level {
        super::NoticeLevel::Error => (danger_surface(), danger()),
        super::NoticeLevel::Warn => (alpha(warning(), 0.16), warning()),
        super::NoticeLevel::Info => (overlay(0.08), text_color()),
    }
}

/// The addon's own title, not its folder name, in front of what it says.
fn notice_text(app: &App, n: &super::Notification) -> String {
    let base = format!("{}: {}", app.addon_title(&n.addon), n.message);
    if n.count > 1 { format!("{base} (x{})", n.count) } else { base }
}

// ---- always-visible split view ----

fn split_view<'a>(app: &'a App, dividers: &neon::Dividers) -> Element<'a, Message> {
    let header = status_bar(app);
    if app.role == Role::Idle {
        let body = column![];
        #[cfg(not(feature = "steam-edition"))]
        let body = match app.updater.banner() {
            Some(banner) => body.push(banner.map(Message::ReleaseUpdate)),
            None => body,
        };
        let home = body.push(home(app)).height(Fill);
        if app.gapless() && neon::enabled() {
            return column![dividers.header(header, app.gap()), dividers.slot(neon::Seam::Header, app.gap()), home].into();
        }
        return column![header, home].spacing(app.gap()).into();
    }
    let joined = app.gapless();
    let members_chat: Element<'_, Message> = if app.chat_hidden {
        row![members(app, Fill), members_resize_divider(None)].spacing(8).height(Fill).into()
    } else {
        let members_w = match app.members_w {
            Some(w) => Length::Fixed(w.clamp(super::MEMBERS_W_MIN, app.max_members_with_chat())),
            None if app.members_row_w() * 0.4 < super::MEMBERS_W_MIN => Length::Fixed(super::MEMBERS_W_MIN),
            None => Length::FillPortion(2),
        };
        row![members(app, members_w), members_resize_divider(joined.then_some(dividers)), chat(app)]
            .spacing(if joined { 0 } else { 8 })
            .height(Fill)
            .into()
    };
    if !joined {
        let panes = column![header, members_chat, resize_divider(None)].spacing(app.gap());
        return if app.sharing_hidden { panes.into() } else { panes.push(ports(app)).into() };
    }
    // The separator occupies the existing gutter so switching layouts never moves a control.
    let header = if super::theme::header_panel() {
        column![dividers.header(header, app.gap()), dividers.slot(neon::Seam::Header, app.gap())]
    } else {
        column![header, Space::new().height(app.gap())]
    };
    let panes = column![header, members_chat];
    if app.sharing_hidden {
        return panes.push(Space::new().height(app.gap())).push(resize_divider(None)).into();
    }
    let panes = panes.push(resize_divider(Some((dividers, app.gap())))).push(ports(app));
    panes.into()
}

/// Out of a lobby: the two ways in and the hosts joined before, with the news beside them when
/// the window has room (one height, lists scrolling inside), else stacked and the page scrolls.
fn home(app: &App) -> Element<'_, Message> {
    responsive(move |size| {
        let dividers = neon::Dividers::new(app.gapless());
        let avail = size.width - 2.0 * HOME_GUTTER;
        let side = !app.news.is_empty() && avail >= HOME_SIDE_MIN_W;
        let card_w = if side {
            (avail.min(HOME_CARD_W + HOME_SPACING + HOME_NEWS_W) - HOME_SPACING) * 5.0 / 8.0
        } else {
            avail.min(HOME_CARD_W)
        };
        let tiles_in_row = card_w >= home_tiles_row_min_w();
        if side {
            let h = (size.height - 2.0 * HOME_GUTTER).clamp(HOME_MIN_H, HOME_MAX_H);
            let mut both = row![container(welcome_card(app, tiles_in_row, true)).width(Length::FillPortion(5))];
            if app.gapless() {
                both = both.push(dividers.slot(neon::Seam::Members, HOME_SPACING));
            } else {
                both = both.spacing(HOME_SPACING);
            }
            let both = both.push(container(news_card(app, true)).width(Length::FillPortion(3))).height(Length::Fixed(h));
            let both = container(dividers.finish(both.into(), neon::Boundary::Panels)).max_width(HOME_CARD_W + HOME_SPACING + HOME_NEWS_W);
            let outer_h = size.height.max(h + 2.0 * HOME_GUTTER);
            return scrollable(container(both).center_x(Fill).center_y(Length::Fixed(outer_h)).padding([0.0, HOME_GUTTER]))
                .height(Fill)
                .into();
        }
        let mut stack = column![welcome_card(app, tiles_in_row, false)];
        if !app.news.is_empty() {
            if app.gapless() {
                stack = stack.push(dividers.slot(neon::Seam::Sharing, HOME_SPACING));
            } else {
                stack = stack.spacing(HOME_SPACING);
            }
            stack = stack.push(news_card(app, false));
        }
        scrollable(container(container(dividers.finish(stack.into(), neon::Boundary::Panels)).max_width(HOME_CARD_W)).center_x(Fill).padding(HOME_GUTTER))
            .height(Fill)
            .into()
    })
    .into()
}

/// `fill`: as tall as its slot, the recent list scrolling inside; else as tall as its content.
/// `tiles_in_row`: the two tiles side by side, else one above the other.
fn welcome_card(app: &App, tiles_in_row: bool, fill: bool) -> Element<'_, Message> {
    let tile = |icon: &'static [u8], key: &'static str, hint: &'static str, press: Message, primary: bool| {
        let (title, sub, glyph_tint) =
            if primary { (Color::WHITE, alpha(Color::WHITE, 0.78), Color::WHITE) } else { (text_color(), muted(), icon_tint()) };
        let body = row![
            tinted_glyph(icon, 22.0, glyph_tint),
            column![
                text(tr(key)).size(15).font(ui_font()).color(title).wrapping(text::Wrapping::WordOrGlyph),
                text(tr(hint)).size(12).color(sub).wrapping(text::Wrapping::WordOrGlyph),
            ]
            .spacing(4),
        ]
        .spacing(12);
        let tile = button(body).on_press(press).padding(14).width(Fill);
        if primary { tile.style(primary_round).id(super::focus_nav::PRIMARY) } else { tile.style(chip_button_style) }
    };
    let host = tile(ICON_PLUS, "welcome_host", "welcome_host_hint", Message::HomeHost, true);
    let join = tile(ICON_LOGIN, "welcome_join", "welcome_join_hint", Message::OpenJoin, false);
    let tiles: Element<'_, Message> =
        if tiles_in_row { row![host, join].spacing(12).into() } else { column![host, join].spacing(12).into() };
    let recent: Element<'_, Message> = if app.config.recent_hosts.is_empty() {
        container(text(tr("home_recent_empty")).size(12).style(colored(muted())).align_x(Center).width(Fill))
            .center_x(Fill)
            .padding(16)
            .style(|_| neon::panel(radius_control(), Panel::Inset).unwrap_or_else(|| container::Style {
                background: Some(overlay(0.04).into()),
                border: iced::Border { radius: radius_control().into(), ..Default::default() },
                ..Default::default()
            }))
            .into()
    } else {
        let rows = app.config.recent_hosts.iter().fold(column![].spacing(10), |col, host| col.push(recent_host_row(app, host)));
        if fill { scrollable(rows).height(Fill).into() } else { rows.into() }
    };
    let card = column![section_title(tr("card_welcome"))].spacing(14);
    #[cfg(not(feature = "steam-edition"))]
    let card = card.push(text(tr("welcome_intro")).size(13).style(colored(muted())));
    #[cfg(feature = "steam-edition")]
    let card = {
        let link = |label: &'static str, url: &str| {
            button(text(label).size(12))
                .style(chip_button_style)
                .padding([5, 9])
                .on_press(Message::OpenLink(url.to_owned()))
        };
        card.push(text(tr("steam_relay_notice")).size(13)).push(row![
            link("porthole.sestudio.org", "https://porthole.sestudio.org/"),
            link("GitHub Releases", "https://github.com/SeStudio/porthole/releases"),
        ].spacing(6).wrap())
    };
    let card = card.push(tiles).push(hairline()).push(section_title(tr("home_recent"))).push(recent);
    let card = container(card).style(pane_style(app)).padding(24).width(Fill);
    let card = if fill { card.height(Fill) } else { card };
    under_glass(app, card.into(), Anchor::Members, Some(Anchor::Chat))
}

fn diagnostics_card(app: &App) -> Element<'_, Message> {
    let copied = app.copied_flash.as_deref() == Some("diagnostics");
    let copy = button(labeled(if copied { ICON_CHECK } else { ICON_COPY }, "diag_copy", 12.0, icon_tint()))
        .on_press(Message::CopyDiagnostics)
        .style(chip_button_style)
        .padding([5, 11]);
    let c = &app.config;
    let lan = app.lan_ping_mode();
    let (role, link) = match (app.role, app.joined_host) {
        (super::Role::Joined, Some(host)) => {
            let link = app.first_hop(host).filter(|h| !h.unknown).map_or_else(
                || tr("route_hop_unknown").to_string(),
                |h| {
                    let how = if h.relayed() { h.places().join(" \u{2192} ") } else { tr("route_hop_direct").to_string() };
                    match h.ms {
                        Some(ms) => format!("{how} \u{b7} {ms} ms"),
                        None => how,
                    }
                },
            );
            (tr("status_connected").to_string(), link)
        }
        (super::Role::Hosting, _) => (tr("status_hosting").to_string(), tr("status_hosting").to_string()),
        _ => (tr("status_offline").to_string(), tr("status_offline").to_string()),
    };
    let tiles = row![
        stat_tile(ICON_PACKAGE, "Porthole", format!("{} \u{b7} {}", app.own_version, std::env::consts::OS)),
        stat_tile(ICON_USER, tr("diag_tile_role"), role),
        stat_tile(ICON_USER, tr("diag_members"), app.members.len().to_string()),
        stat_tile(ICON_DIRECT, tr("diag_your_link"), link),
        stat_tile(if lan { ICON_LAN } else { ICON_LIST }, tr("diag_tile_ping_from"), tr(if lan { "diag_rel_you" } else { "diag_rel_host" }).to_string()),
    ]
    .spacing(8)
    .wrap();

    let selected = app.diag_target;
    let via_now = app.joined_host.and_then(|h| app.member_via.get(&h)).copied();
    let mut members = column![].spacing(2);
    for m in app.members_in_order().into_iter().filter(|m| !m.is_you) {
        let hop = app.first_hop(m.steam_id).filter(|h| !h.unknown);
        let icon: Element<'_, Message> = match &hop {
            Some(h) => tinted_glyph(if h.relayed() { ICON_RELAYED } else { ICON_DIRECT }, 13.0, icon_tint()),
            None => Space::new().width(Length::Fixed(13.0)).into(),
        };
        let ping = app.member_ping(m.steam_id, lan);
        let shown_name: Element<'_, Message> = if porthole_steam::transport::is_game_server(m.steam_id) {
            with_tip_text(text(app.shown_name(m.steam_id, &m.name)).size(13).into(), m.steam_id.to_string())
        } else {
            text(app.shown_name(m.steam_id, &m.name)).size(13).into()
        };
        let mut line = row![icon, container(shown_name).width(Fill)].spacing(8).align_y(Center);
        if m.is_owner {
            line = line.push(tinted_glyph(ICON_CROWN, 12.0, warning()));
        }
        if m.has_link && m.relayed {
            line = line.push(text(m.relay_location.clone().unwrap_or_default()).size(11).style(colored(muted())));
        }
        line = line.push(text(ping.map_or("?".to_owned(), |ms| format!("{ms} ms"))).size(12).style(colored(ping_tier(ping))));
        let mut entry = row![button(line)
            .on_press(Message::DiagnosticsSelect(m.steam_id))
            .width(Fill)
            .padding([4, 8])
            .style(relay_row_style(selected == Some(m.steam_id)))]
        .spacing(8)
        .align_y(Center);
        if let Some(mv) = app.route_move.filter(|mv| mv.member == m.steam_id) {
            let (key, color) = match mv.outcome {
                None => ("route_switching", muted()),
                Some((true, _)) => ("route_switched", success()),
                Some((false, _)) => ("route_switch_failed", danger()),
            };
            let label = text(tr(key)).size(12).style(colored(color));
            entry = entry.push(if matches!(mv.outcome, Some((false, _))) {
                with_tip(label.into(), "route_failed")
            } else {
                label.into()
            });
        } else if app.role == super::Role::Joined && !m.is_owner {
            let id = m.steam_id;
            let can = m.relays;
            entry = entry.push(with_tip(
                checkbox(via_now == Some(id))
                    .label(tr("diag_route_through"))
                    .on_toggle_maybe(can.then_some(move |on: bool| if on { Message::AskRouteThrough(id) } else { Message::RouteThrough(None) }))
                    .size(14)
                    .text_size(12)
                    .into(),
                if can { "diag_route_through_hint" } else { "diag_route_unavailable" },
            ));
        }
        members = members.push(entry);
    }
    if app.members.values().all(|m| m.is_you) {
        members = members.push(text(tr("diag_not_in_lobby")).size(12).style(colored(muted())));
    }

    let location = match app.relay_pings.iter().find(|r| r.code == c.relay_cluster.trim()) {
        Some(r) => r.name.clone(),
        None if c.relay_cluster.trim().is_empty() => tr("relay_mode_default").to_string(),
        None => c.relay_cluster.trim().to_string(),
    };
    let arrow = iced::widget::svg(iced::widget::svg::Handle::from_memory(ICON_CHEVRON_RIGHT))
        .width(Length::Fixed(10.0))
        .height(Length::Fixed(10.0))
        .style(|t, _| iced::widget::svg::Style { color: Some(round_pick_style(t, pick_list::Status::Active).handle_color) });
    let name = container(text(location).wrapping(text::Wrapping::None)).width(Fill).clip(true);
    let location = button(row![name, arrow].spacing(6).align_y(Center))
        .on_press(Message::OpenRelayLocation)
        .style(pick_like_button_style)
        .padding([5, 10])
        .width(Fill);
    let settings_left = column![
        connection_method_setting(app),
        setting_row_hint(tr("settings_relay_location"), location.into(), "settings_relay_location", "settings_relay_location_hint"),
    ]
    .spacing(8)
    .width(Length::FillPortion(1));
    let settings_right = column![
        setting_row_hint(
            tr("settings_relay_through_me"),
            pick_list(super::config::RelayRule::ALL, Some(c.relay_through_me), Message::RelayRuleChanged)
                .style(round_pick_style)
                .padding([5, 10])
                .width(Fill)
                .into(),
            "settings_relay_through_me",
            "settings_relay_through_me_hint",
        ),
        setting_row_hint(
            tr("settings_group_packets"),
            pick_list([YesNo(true), YesNo(false)], Some(YesNo(c.group_packets)), |v: YesNo| Message::GroupPacketsToggled(v.0))
                .style(round_pick_style)
                .padding([5, 10])
                .width(Fill)
                .into(),
            "settings_group_packets",
            "settings_group_packets_hint",
        ),
    ]
    .spacing(8)
    .width(Length::FillPortion(1));
    let mut settings = column![row![settings_left, settings_right].spacing(18)].spacing(8);
    if let Some(bar) = redial_bar(app, 12) {
        settings = settings.push(bar);
    }
    let left = container(scrollable(members)).max_height(320.0).width(Length::FillPortion(2));

    let mut right = column![].spacing(10).width(Length::FillPortion(3));
    match selected {
        Some(target) => {
            right = right.push(route_chain(app, target));
            let samples: Vec<super::history::Sample> = app.history.series(target).map(|s| s.iter().copied().collect()).unwrap_or_default();
            let marks: Vec<(f64, bool)> = app.history.marks().map(|(at, m)| (*at, *m == super::history::Mark::Joined)).collect();
            if samples.is_empty() {
                right = right.push(text(tr("diag_no_data")).size(12).style(colored(muted())));
            } else {
                let series = |f: fn(&super::history::Sample) -> Option<f64>| -> Vec<(f64, f64)> {
                    samples.iter().filter_map(|s| f(s).map(|v| (s.at, v))).collect()
                };
                let graph = |kind: u8, title: &str, points: Vec<(f64, f64)>, unit: &'static str, color: Color| {
                    let hover = app.graph_hover.filter(|(k, _)| *k == kind).map(|(_, x)| x);
                    container(history_graph(kind, title, points, marks.clone(), unit, color, hover)).width(Length::FillPortion(1))
                };
                let ping = series(|s| (s.ping_ms >= 0).then_some(f64::from(s.ping_ms)));
                let loss = series(|s| match (s.loss_up, s.loss_down) {
                    (Some(u), Some(d)) => Some(f64::from(u.max(d))),
                    _ => None,
                });
                if loss.is_empty() {
                    right = right.push(graph(0, tr("diag_graph_ping"), ping, "ms", primary()));
                } else {
                    let up = series(|s| s.up_bps.map(|b| b as f64 / 1024.0));
                    let down = series(|s| s.down_bps.map(|b| b as f64 / 1024.0));
                    right = right
                        .push(row![graph(0, tr("diag_graph_ping"), ping, "ms", primary()), graph(1, tr("diag_graph_loss"), loss, "%", warning())].spacing(12))
                        .push(row![graph(2, tr("diag_graph_up"), up, "KB/s", success()), graph(3, tr("diag_graph_down"), down, "KB/s", name_accent())].spacing(12));
                }
            }
        }
        None => right = right.push(text(tr("diag_pick_member")).size(12).style(colored(muted()))),
    }

    let body = column![
        row![section_title(tr("diag_summary")), Space::new().width(Fill), copy].spacing(8).align_y(Center),
        tiles,
        section_title(tr("diag_settings_all")),
        container(settings).padding([10, 12]).width(Fill).style(relay_panel_style),
        section_title(tr("diag_members_history")),
        container(row![left, right].spacing(18)).padding([10, 12]).width(Fill).style(relay_panel_style),
    ]
    .spacing(12);
    let body = container(scrollable(scroll_padded(body))).max_height(modal_body_max());
    modal_panel(column![card_head(tr("card_diagnostics")), body].spacing(12), 1100.0)
}

fn route_chain(app: &App, target: u64) -> Element<'_, Message> {
    let node = |label: String, me: bool| -> Element<'_, Message> {
        container(text(label).size(12).wrapping(text::Wrapping::None))
            .padding([3, 9])
            .style(move |_: &iced::Theme| container::Style {
                background: Some(if me { alpha(primary(), 0.25) } else { overlay(0.08) }.into()),
                border: iced::Border { radius: radius_chip().into(), ..Default::default() },
                ..Default::default()
            })
            .into()
    };
    let mut chain = row![node(tr("route_you").to_string(), true)].spacing(6).align_y(Center);
    for hop in app.route_hops(target) {
        let how = if hop.unknown {
            "?".to_owned()
        } else if hop.relayed() {
            hop.places().join(" \u{2192} ")
        } else {
            tr("route_hop_direct").to_string()
        };
        let ms = hop.ms.filter(|ms| *ms > 0).map(|ms| format!(" \u{b7} {ms} ms")).unwrap_or_default();
        let icon = if hop.relayed() { ICON_RELAYED } else { ICON_DIRECT };
        chain = chain.push(
            row![
                tinted_glyph(icon, 12.0, icon_tint()),
                text(format!("{how}{ms}")).size(11).style(colored(muted())),
                text("\u{2192}").size(12).style(colored(muted())),
            ]
            .spacing(4)
            .align_y(Center),
        );
        let name = app.members.get(&hop.member).map(|m| app.shown_name(hop.member, &m.name)).unwrap_or_else(|| hop.member.to_string());
        let crown = app.members.get(&hop.member).is_some_and(|m| m.is_owner);
        chain = chain.push(node(if crown { format!("{name} \u{265b}") } else { name }, false));
    }
    chain.wrap().into()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct YesNo(bool);

impl std::fmt::Display for YesNo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(tr(if self.0 { "option_yes" } else { "option_no" }))
    }
}

fn stat_tile<'a>(icon: &'static [u8], label: &str, value: String) -> Element<'a, Message> {
    container(
        column![
            row![tinted_glyph(icon, 11.0, muted()), text(label.to_owned()).size(10).style(colored(muted()))].spacing(5).align_y(Center),
            text(value).size(13).wrapping(text::Wrapping::None),
        ]
        .spacing(3),
    )
    .padding([6, 10])
    .style(relay_panel_style)
    .into()
}

fn history_graph<'a>(
    kind: u8,
    title: &str,
    points: Vec<(f64, f64)>,
    marks: Vec<(f64, bool)>,
    unit: &'static str,
    color: Color,
    hover: Option<f32>,
) -> Element<'a, Message> {
    const H: f32 = 52.0;
    // Whole seconds, so every rebuild within one history tick yields the same SVG and the renderer reuses it.
    let now = super::history::now().floor();
    let start = points.first().map_or(now, |p| p.0).max(now - super::history::KEEP_SECS).min(now - 60.0);
    let highest = points.iter().map(|p| p.1).fold(0.0f64, f64::max);
    let (lo, hi) = (0.0, (highest * 1.15).max(1.0));
    let fmt = |v: f64| if v >= 100.0 || v == v.trunc() { format!("{v:.0}") } else { format!("{v:.1}") };
    let at = |frac: f32| start + f64::from(frac.clamp(0.0, 1.0)) * (now - start);
    let picked = hover.and_then(|x| {
        let t = at(x);
        points.iter().min_by(|a, b| (a.0 - t).abs().total_cmp(&(b.0 - t).abs())).copied()
    });
    let reading = match picked {
        Some((t, v)) => format!("{} \u{b7} {} {unit}", ago(now - t), fmt(v)),
        None => points.last().map_or(String::new(), |p| format!("{} {unit}", fmt(p.1))),
    };
    let head = row![text(title.to_owned()).size(12).width(Fill), text(reading).size(12).color(color)].spacing(8).align_y(Center);
    let rgb = |c: Color| ((c.r * 255.0) as u8, (c.g * 255.0) as u8, (c.b * 255.0) as u8);
    let (r, g, b) = rgb(color);
    let (jr, jg, jb) = rgb(primary());
    let (mr, mg, mb) = rgb(muted());
    let plot = responsive(move |size| {
        let w = f64::from(size.width.max(1.0));
        let h = f64::from(H);
        let x = |t: f64| (t - start) / (now - start).max(1.0) * w;
        let y = |v: f64| h - 2.0 - (v - lo) / (hi - lo).max(1e-6) * (h - 4.0);
        let mut svg = format!("<line x1=\"0\" y1=\"{0}\" x2=\"{w}\" y2=\"{0}\" stroke=\"rgba({mr},{mg},{mb},0.35)\" stroke-width=\"1\"/>", h - 0.5);
        let mut run: Vec<(f64, f64)> = Vec::new();
        let flush = |run: &mut Vec<(f64, f64)>, svg: &mut String| {
            match run.as_slice() {
                [] => {}
                [(px, py)] => svg.push_str(&format!("<circle cx=\"{px:.1}\" cy=\"{py:.1}\" r=\"2\" fill=\"rgb({r},{g},{b})\"/>")),
                _ => {
                    let pts: Vec<String> = run.iter().map(|(px, py)| format!("{px:.1},{py:.1}")).collect();
                    svg.push_str(&format!("<polyline points=\"{}\" fill=\"none\" stroke=\"rgb({r},{g},{b})\" stroke-width=\"1.5\"/>", pts.join(" ")));
                }
            }
            run.clear();
        };
        let mut prev: Option<f64> = None;
        for &(t, v) in points.iter().filter(|(t, _)| *t >= start) {
            if prev.is_some_and(|p| t - p > 60.0) {
                flush(&mut run, &mut svg);
            }
            run.push((x(t), y(v)));
            prev = Some(t);
        }
        flush(&mut run, &mut svg);
        for &(t, joined) in &marks {
            if t >= start {
                let (cr, cg, cb) = if joined { (jr, jg, jb) } else { (mr, mg, mb) };
                let dash = if joined { "" } else { " stroke-dasharray=\"3 3\"" };
                svg.push_str(&format!("<line x1=\"{0:.1}\" y1=\"0\" x2=\"{0:.1}\" y2=\"{h}\" stroke=\"rgb({cr},{cg},{cb})\" stroke-width=\"1\"{dash}/>", x(t)));
            }
        }
        if let Some((t, v)) = picked {
            svg.push_str(&format!(
                "<line x1=\"{0:.1}\" y1=\"0\" x2=\"{0:.1}\" y2=\"{h}\" stroke=\"rgba({mr},{mg},{mb},0.8)\" stroke-width=\"1\"/><circle cx=\"{0:.1}\" cy=\"{1:.1}\" r=\"3\" fill=\"rgb({r},{g},{b})\"/>",
                x(t),
                y(v)
            ));
        }
        let doc = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\">{svg}</svg>");
        let picture: Element<'_, Message> = iced::widget::svg(iced::widget::svg::Handle::from_memory(doc.into_bytes())).width(Fill).height(Length::Fixed(H)).into();
        let width = size.width.max(1.0);
        mouse_area(picture)
            .on_move(move |p| Message::GraphHover(Some((kind, p.x / width))))
            .on_exit(Message::GraphHover(None))
            .into()
    });
    let axis = |v: f64| text(format!("{} {unit}", fmt(v))).size(9).style(colored(muted()));
    let values = column![axis(hi), Space::new().height(Fill), axis(lo)].height(Length::Fixed(H)).padding([1, 3]);
    let span_min = ((now - start) / 60.0).round() as i64;
    let times = row![
        text(format!("\u{2212}{span_min} min")).size(9).style(colored(muted())),
        Space::new().width(Fill),
        text(tr("diag_now")).size(9).style(colored(muted())),
    ];
    column![head, stack![container(plot).height(Length::Fixed(H)).width(Fill), values], times].spacing(3).into()
}

fn ago(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    format!("\u{2212}{}:{:02}", s / 60, s % 60)
}

fn steam_choice_card(app: &App) -> Element<'_, Message> {
    let chip = |label: &'static str, msg: Message| button(text(tr(label)).size(13)).on_press(msg).style(chip_button_style).padding([7, 13]);
    let choices = row![
        chip("action_open_with_steam", Message::OpenWithSteam),
        chip("action_go_anonymous", Message::GoAnonymous),
    ].spacing(8);
    let mut body = column![].spacing(12);
    if app.steam_missing {
        body = body.push(warning_label(tr("steam_missing")));
    }
    card(
        tr("card_steam_choice"),
        body.push(choices.wrap())
            .push(text(tr("steam_missing_anon_note")).size(12).style(colored(muted())))
            .push(hairline())
            .push(field_stacked(tr("settings_outside_steam"), outside_steam_pick(app))),
    )
}

fn gpu_crashed_card<'a>() -> Element<'a, Message> {
    card(
        tr("card_gpu_crashed"),
        column![
            text(tr("gpu_crashed_body")).size(13),
            warning_label(tr("gpu_crashed_cpu_note")),
            row![
                button(text(tr("action_keep_gpu")).size(14)).on_press(Message::PopupBack).style(ghost_button_style),
                Space::new().width(Fill),
                button(text(tr("action_use_software")).size(14)).on_press(Message::UseSoftwareRendering).style(primary_round).id(super::focus_nav::PRIMARY),
            ]
            .spacing(8)
            .align_y(Center),
        ]
        .spacing(12),
    )
}

/// Porthole in a Flatpak Steam that cannot reach the host: what stays off, and the one command
/// that lets the sandbox start programs outside it, ready to copy, with what that costs.
fn flatpak_sealed_card(app: &App) -> Element<'_, Message> {
    let copied = app.copied_flash.as_deref() == Some("flatpak");
    let copy = button(labeled(if copied { ICON_CHECK } else { ICON_COPY }, if copied { "action_copied" } else { "action_copy" }, 12.0, icon_tint()))
        .on_press(Message::CopyFlatpakCommand)
        .style(chip_button_style)
        .padding([5, 11]);
    card(
        tr("card_flatpak"),
        column![
            warning_label(tr("flatpak_not_recommended")),
            text(tr("flatpak_body")).size(13),
            container(text(crate::hostside::FLATPAK_OVERRIDE).font(iced::Font::MONOSPACE).size(12)).padding(8).width(Fill).style(panel_style),
            text(tr("flatpak_security")).size(12).style(colored(warning())),
            row![
                copy,
                Space::new().width(Fill),
                button(text(tr("action_done")).size(14)).on_press(Message::PopupBack).style(primary_round).id(super::focus_nav::PRIMARY),
            ]
            .spacing(8)
            .align_y(Center),
        ]
        .spacing(12),
    )
}

fn send_report_card<'a>(report: &crate::reports::Pending, shown: Option<&'a str>) -> Element<'a, Message> {
    let body = match (report.kind, report.memory_mb) {
        (crate::reports::Kind::Crash, _) => tr("report_crash_body").to_string(),
        _ if report.requested => tr("report_snapshot_body").to_string(),
        (_, Some(mb)) if !report.handles => tr("report_memory_body").replace("{size}", &crate::output::human(mb * 1024 * 1024)),
        _ => tr("report_handles_body").to_string(),
    };
    let mut top = column![text(body).size(13), text(tr("report_contents")).size(12).color(muted())].spacing(12);
    if let Some(shown) = shown {
        top = top.push(super::focus_nav::reader(container(scrollable(text(shown).size(11)).width(Fill)).height(Length::Fixed(220.0)).width(Fill).padding(8).style(panel_style)));
    }
    card(
        tr("card_send_report"),
        column![
            top,
            row![
                button(text(tr("report_show")).size(14)).on_press(Message::ShowReport).style(ghost_button_style),
                Space::new().width(Fill),
                button(text(tr("report_never")).size(14)).on_press(Message::NeverReport).style(ghost_button_style),
                button(text(tr("report_not_now")).size(14)).on_press(Message::PopupBack).style(ghost_button_style),
                button(text(tr("action_send")).size(14)).on_press(Message::SendReport).style(primary_round).id(super::focus_nav::PRIMARY),
            ]
            .spacing(8)
            .align_y(Center),
        ]
        .spacing(12),
    )
}

fn anon_name_card(app: &App) -> Element<'_, Message> {
    let ready = !app.anon_name_input.trim().is_empty();
    let input = text_input(tr("settings_anonymous_name"), &app.anon_name_input)
        .style(round_input_style)
        .on_input(Message::AnonNameInput)
        .on_submit_maybe(ready.then_some(Message::SaveAnonName))
        .size(16)
        .width(Fill);
    let save = button(text(tr("action_save")).color(Color::WHITE))
        .on_press_maybe(ready.then_some(Message::SaveAnonName))
        .style(primary_round).id(super::focus_nav::PRIMARY);
    modal_panel(
        column![
            section_title(tr("card_anon_name")),
            text(tr("anon_name_hint")).size(13).style(colored(muted())),
            input,
            row![Space::new().width(Fill), save],
        ]
        .spacing(14),
        460.0,
    )
}

/// Steam events, newest first; major updates and releases in the accent colour. `fill`: as tall
/// as its slot with the list scrolling inside; else the first few, as tall as they are.
fn news_card(app: &App, fill: bool) -> Element<'_, Message> {
    let shown = if fill { app.news.len() } else { app.news.len().min(HOME_NEWS_STACKED) };
    let fresh = app.news.iter().take(shown).filter(|item| app.news_is_new(item)).count();
    let items = app.news.iter().take(shown).enumerate().fold(column![].spacing(4), |col, (i, item)| {
        // Newest first: the posts that came since the last visit sit between the two lines.
        let col = match i {
            0 if fresh > 0 => col.push(new_line()),
            _ if fresh > 0 && i == fresh => col.push(container(hairline()).padding([4, 10])),
            _ => col,
        };
        let title_color = if item.major { primary() } else { text_color() };
        let mut body = column![
            text(item.title.clone()).size(14).font(ui_font()).color(title_color),
            text(ymd(item.date)).size(11).style(colored(muted())),
        ]
        .spacing(4);
        if !item.summary.is_empty() {
            body = body.push(text(item.summary.clone()).size(12).style(colored(muted())));
        }
        col.push(button(body).on_press(Message::OpenNews(i)).padding(10).width(Fill).style(ghost_button_style))
    });
    let more = button(text(tr("home_news_more")).size(12))
        .on_press(Message::OpenAllNews)
        .style(chip_button_style)
        .padding([7, 13]);
    let items = items.push(container(more).center_x(Fill).padding([8, 0]));
    let list: Element<'_, Message> = if fill { scrollable(items).height(Fill).into() } else { items.into() };
    let card = container(column![section_title(tr("home_news")), list].spacing(10)).style(pane_style(app)).padding(18).width(Fill);
    let card = if fill { card.height(Fill) } else { card };
    under_glass(app, card.into(), Anchor::Chat, None)
}

/// Heads the posts not seen before.
fn new_line<'a>() -> Element<'a, Message> {
    let rule = || {
        container(Space::new().width(Fill).height(Length::Fixed(1.0)))
            .style(|_: &iced::Theme| container::Style { background: Some(primary().into()), ..Default::default() })
            .width(Fill)
    };
    row![rule(), text(tr("news_new")).size(11).font(ui_font()).color(primary()), rule()]
        .spacing(8)
        .align_y(iced::Alignment::Center)
        .padding([2, 10])
        .into()
}

const HOME_CARD_W: f32 = 640.0;
const HOME_NEWS_W: f32 = 340.0;
const HOME_GUTTER: f32 = 24.0;
const HOME_SPACING: f32 = 16.0;
const HOME_MIN_H: f32 = 360.0;
const HOME_MAX_H: f32 = 560.0;
/// Below this the two tiles go one above the other.
/// Tile text never wraps, so tiles sit side by side only when both fit.
fn home_tiles_row_min_w() -> f32 {
    let widest = ["welcome_host", "welcome_join"]
        .iter()
        // Wider than Latin to fit Cyrillic and Greek.
        .map(|k| text_cols(tr(k)) * 9.5)
        .chain(["welcome_host_hint", "welcome_join_hint"].iter().map(|k| text_cols(tr(k)) * 7.4))
        .fold(0.0, f32::max);
    // Card and tile padding, glyph and gap per tile, plus the gap between.
    2.0 * (widest + 96.0) + 12.0
}
/// Below this the news goes under the welcome card.
const HOME_SIDE_MIN_W: f32 = 900.0;
const HOME_NEWS_STACKED: usize = 4;

fn recent_host_row<'a>(app: &App, host: &'a crate::config::RecentHost) -> Element<'a, Message> {
    let avatar = app
        .avatar_cache
        .get(&host.steam_id)
        .cloned()
        .unwrap_or_else(|| placeholder_avatar(0, placeholder_tint(host.steam_id), ICON_USER, icon_tint()));
    let when = tr("home_last_joined").replace("{date}", &ymd(host.joined_at));
    let busy = app.status != Status::Idle;
    let rejoin = button(labeled(ICON_LOGIN, "home_rejoin", 13.0, icon_tint()))
        .on_press_maybe((!busy).then_some(Message::Rejoin(host.steam_id)))
        .style(chip_button_style)
        .padding([7, 13]);
    let forget = with_tip_below(
        icon_button(tinted_glyph(ICON_CLOSE, 12.0, muted()), Message::ForgetRecent(host.steam_id)),
        "home_forget",
    );
    row![
        avatar_face(&Some(avatar), 32.0, None),
        column![
            text(host.name.clone()).size(14).wrapping(text::Wrapping::None),
            text(when).size(11).style(colored(muted())),
        ]
        .spacing(2)
        .width(Fill),
        rejoin,
        forget,
    ]
    .spacing(10)
    .align_y(Center)
    .into()
}

fn warning_label<'a>(s: &str) -> Element<'a, Message> {
    warning_box(text(s.to_owned()).size(12).style(colored(warning())).into())
}

/// A feature the Flatpak sandbox cuts off: why, and the way to the fix.
fn flatpak_fix_row<'a>(hint: &str) -> Element<'a, Message> {
    if crate::hostside::standalone_flatpak() {
        return warning_label(tr("flatpak_portable_hint"));
    }
    warning_box(
        row![
            text(hint.to_owned()).size(12).style(colored(warning())).width(Fill),
            button(text(tr("flatpak_see_fix")).size(13).font(ui_font())).on_press(Message::OpenFlatpakFix).style(chip_button_style).padding([4, 12]),
        ]
        .spacing(10)
        .align_y(Center)
        .into(),
    )
}

fn warning_box<'a>(content: Element<'a, Message>) -> Element<'a, Message> {
    container(content)
        .style(|_: &iced::Theme| container::Style {
            background: Some(alpha(warning(), 0.10).into()),
            border: iced::Border {
                radius: radius_control().into(),
                width: 1.0,
                color: alpha(warning(), 0.30),
            },
            ..Default::default()
        })
        .padding([6, 10])
        .width(Fill)
        .into()
}

fn resize_divider<'a>(joined: Option<(&neon::Dividers, f32)>) -> Element<'a, Message> {
    let handle = container(Space::new().width(Length::Fixed(44.0)).height(Length::Fixed(3.0)))
        .style(|_| container::Style {
            background: Some(overlay(0.16).into()),
            border: iced::Border { radius: radius_small().into(), ..Default::default() },
            ..Default::default()
        });
    let span = 9.0 + 2.0 * joined.map_or(0.0, |(_, gap)| gap);
    let grip = container(handle).center_x(Fill).center_y(Length::Fixed(span));
    let grip: Element<'_, Message> = if let Some((dividers, _)) = joined {
        stack![grip].push_under(dividers.slot(neon::Seam::Sharing, span)).into()
    } else {
        grip.into()
    };
    mouse_area(grip)
        .interaction(iced::mouse::Interaction::ResizingVertically)
        .on_press(Message::PanelResizeStart)
        .into()
}

fn members_resize_divider<'a>(joined: Option<&neon::Dividers>) -> Element<'a, Message> {
    let handle = container(Space::new().width(Length::Fixed(3.0)).height(Length::Fixed(44.0)))
        .style(|_| container::Style {
            background: Some(overlay(0.16).into()),
            border: iced::Border { radius: radius_small().into(), ..Default::default() },
            ..Default::default()
        });
    let span = if joined.is_some() { super::MEMBERS_DIVIDER_SPAN } else { 9.0 };
    let grip = container(handle).center_y(Fill).center_x(Length::Fixed(span));
    let grip: Element<'_, Message> = if let Some(dividers) = joined {
        stack![grip].push_under(dividers.slot(neon::Seam::Members, span)).into()
    } else {
        grip.into()
    };
    mouse_area(grip)
        .interaction(iced::mouse::Interaction::ResizingHorizontally)
        .on_press(Message::MembersResizeStart)
        .into()
}

fn status_bar(app: &App) -> Element<'_, Message> {
    let (dot, label) = match app.status {
        Status::Running => {
            let key = if app.role == Role::Hosting { "status_hosting" } else { "status_connected" };
            let label = match app.host_relay_name() {
                Some(name) => format!("{} via {name}", tr(key)),
                None => tr(key).to_string(),
            };
            (success(), label)
        }
        Status::Starting => (warning(), tr("status_connecting").to_string()),
        Status::Reconnecting => (warning(), tr("status_reconnecting").to_string()),
        Status::Idle => (muted(), tr("status_offline").to_string()),
    };

    // Narrowest left side (password wrapped), so Support us folds only when even that overflows.
    let mut left_min = text_cols(&label) * 8.5 + 60.0;
    let logo = iced::widget::image(super::theme::logo())
        .width(Length::Fixed(22.0))
        .height(Length::Fixed(22.0));
    let label: Element<'_, Message> = match app.relay_chain_text() {
        Some(chain) => tooltip(
            shadowed(label, 15.0, super::theme::text(), None),
            container(text(chain).size(11)).padding(8).max_width(360).style(tip_style),
            tooltip::Position::Bottom,
        )
        .into(),
        None => shadowed(label, 15.0, super::theme::text(), None),
    };
    let status = row![logo, shadowed("\u{25cf}".to_owned(), 14.0, dot, None), label].spacing(8).align_y(Center);
    let mut status_row = row![status].spacing(8).align_y(Center);
    if app.role != Role::Idle {
        let mut keys = vec!["action_leave"];
        if app.role == Role::Hosting {
            keys.push("action_lobby_config");
        }
        if !app.anonymous {
            keys.push("action_friends");
        }
        // The group never splits: lobby_chip's padding, icon and gaps per button.
        left_min = left_min.max(keys.iter().map(|k| text_cols(tr(k)) * 7.0 + 46.0).sum::<f32>());
        let mut actions = row![].spacing(6).align_y(Center);
        if app.role == Role::Hosting {
            actions = actions.push(frosted(app, lobby_chip(ICON_LIST, "action_lobby_config", text_color(), Message::OpenLobbyConfig, glass_button_style), radius_button()));
        }
        if !app.anonymous {
            actions = actions.push(lobby_chip(ICON_USER_PLUS, "action_friends", Color::WHITE, Message::OpenFriends, primary_round));
        }
        let actions = actions.push(lobby_chip(ICON_LOGOUT, "action_leave", Color::WHITE, Message::Stop, danger_round));
        status_row = status_row.push(actions.wrap().vertical_spacing(6));
    } else if app.shows_quit_button() {
        left_min = left_min.max(text_cols(tr("close_action_quit")) * 7.0 + 46.0);
        status_row = status_row.push(lobby_chip(ICON_LOGOUT, "close_action_quit", Color::WHITE, Message::QuitClicked, danger_round));
    }

    let mut left = column![status_row.wrap().vertical_spacing(6)].spacing(6);
    // An invite-only Steam lobby is joined through Steam's invite; one without Steam only by its code.
    let show_code = app.role != Role::Idle && (app.anonymous || app.lobby_visibility != Some(Visibility::Private));
    if show_code
        && let Some(code) = app.current_share_code()
    {
        // Hidden by default so the code does not leak on a stream/screenshot; copy still works while hidden.
        let shown = if app.reveal_code {
            code.clone()
        } else {
            "\u{2022}".repeat(code.chars().count())
        };
        left_min = left_min.max(text_cols(&shown) * 9.1 + 80.0);
        let eye = if app.reveal_code { ICON_EYE_OFF } else { ICON_EYE };
        let code_copied = app.copied_flash.as_deref() == Some("code");
        let cg = if code_copied { ICON_CHECK } else { ICON_COPY };
        let copy = button(tinted_glyph(cg, 15.0, icon_tint())).on_press(Message::CopyCode).padding(6);
        let copy = if app.highlight_copy { copy.style(primary_round).id(super::focus_nav::PRIMARY) } else { copy.style(chip_button_style) };
        let code_row = row![
            with_tip_below(shadowed(shown, 15.0, super::theme::text(), Some(iced::Font::with_name("DejaVu Sans Mono"))), "tip_share_code"),
            with_tip_below(
                button(glyph(eye, 15.0)).on_press(Message::ToggleReveal(Reveal::Code)).style(chip_button_style).padding(6).into(),
                "tip_reveal_code",
            ),
            with_tip_below(copy.into(), "tip_copy_code"),
        ]
        .spacing(6)
        .align_y(Center);
        // Temp code embeds a refreshable token so people join without the password (which never leaves this machine); refresh revokes codes already handed out.
        let mut temp = row![].spacing(6).align_y(Center);
        if app.temp_code_available() {
            temp = temp.push(with_tip_below(
                checkbox(app.temp_share_code).label(tr("share_temp_code")).on_toggle(Message::ToggleTempShareCode).size(16).text_size(13).into(),
                "tip_temp_code",
            ));
            if app.temp_share_code {
                temp = temp.push(with_tip_below(
                    button(glyph(ICON_ROTATE_CW, 15.0)).on_press(Message::RefreshTempCode).style(chip_button_style).padding(6).into(),
                    "tip_refresh_temp",
                ));
            }
        }
        // 14 px from the code instead of the column's 6.
        if app.role != Role::Idle {
            left = left.push(Space::new().height(Length::Fixed(2.0)));
        }
        left = left.push(code_row.push(temp).wrap().vertical_spacing(6));
    }

    let shown = |key: &str| !app.config.hidden_header.iter().any(|k| k == key);
    let mut icons: Vec<Element<'_, Message>> = Vec::new();
    if shown("notifications") {
        icons.push(with_tip_below(notifications_button(app), "header_notifications"));
    }
    if shown("help") {
        icons.push(with_tip_below(help_button(), "header_help"));
    }
    icons.push(with_tip_below(settings_button(), "card_settings"));
    if shown("appearance") {
        let appearance = with_tip_below(appearance_button(), "header_appearance");
        icons.push(with_dot(appearance, app.appearance_news().then_some(app.attention_phase)));
    }
    #[cfg(feature = "addons")]
    if shown("addons") {
        icons.push(with_dot(with_tip_below(addons_button(), "header_addons"), app.addons_news().then_some(app.attention_phase)));
    }
    if shown("discord") {
        icons.push(with_tip_below(discord_button(), "header_discord"));
    }

    let cols = icons.len().div_ceil(2) as f32;
    let grid_w = cols * HEADER_CELL + (cols - 1.0) * 4.0;
    let support_w = support_button_w(false);
    // Margins, header padding and gap, both sides' padding, gap before the grid.
    let avail = laid_out().map_or(app.window_w, |(w, _)| w) - 2.0 * app.margin() - 82.0;
    let narrow = avail < left_min + support_w + grid_w;
    // Not gated on Steam login: the store page works in a browser.
    let support = (!app.hide_dlc).then(|| {
        let support = if app.owns_any_dlc() {
            with_tip_below(header_icon(tinted_glyph(ICON_HEART, 17.0, support()), Message::OpenSupporterStore), "action_support")
        } else {
            support_button(narrow, app.attention_phase)
        };
        with_dot(support, app.dlc_news().then_some(app.attention_phase))
    });
    let mut right = row![].spacing(10).align_y(Center);
    if let Some(support) = support {
        right = right.push(support);
    }
    let right = header_strip(right.push(icon_grid(icons, 2)), [6, 10]);

    let header = container(
        row![container(header_strip(left, [6, 10])).width(Fill), right].spacing(8).align_y(Center).padding([8, 12]),
    )
    .style(if super::theme::header_panel() { pane_style(app) } else { bare_style })
    .width(Fill);
    if app.gapless() { header.into() } else { neon::framed(header.into(), None) }
}

const HEADER_CELL: f32 = 44.0;

fn icon_grid<'a>(items: Vec<Element<'a, Message>>, rows: usize) -> Element<'a, Message> {
    const CELL: f32 = HEADER_CELL;
    const GAP: f32 = 4.0;
    let cols = items.len().div_ceil(rows.max(1)).max(1);
    let mut grid = column![].spacing(GAP);
    let mut items = items.into_iter().peekable();
    while items.peek().is_some() {
        let mut line = row![].spacing(GAP).align_y(Center);
        for _ in 0..cols {
            line = match items.next() {
                Some(item) => line.push(container(item).center_x(Length::Fixed(CELL))),
                None => line.push(Space::new().width(Length::Fixed(CELL))),
            };
        }
        grid = grid.push(line);
    }
    grid.into()
}

/// Fixed box so the press animation shrinks inside it without moving the layout.
fn support_button_w(narrow: bool) -> f32 {
    let label = if narrow { 0.0 } else { text_cols(tr("action_support")) * 8.8 + 6.0 };
    label + 14.0 + 2.0 * HEADER_BUTTON_PAD[1] as f32 + 8.0
}

fn support_button(narrow: bool, phase: f32) -> Element<'static, Message> {
    const PRESS: f32 = 0.24;
    let squeeze = if phase < PRESS { (2.0 * std::f32::consts::PI * phase / PRESS).sin().powi(2) * 2.5 } else { 0.0 };
    let w = support_button_w(narrow);
    let mut inner = row![tinted_glyph(ICON_HEART, 14.0, Color::WHITE)].spacing(6).align_y(Center);
    if !narrow {
        inner = inner.push(text(tr("action_support")).size(14).font(ui_font()).wrapping(text::Wrapping::None));
    }
    let b = button(container(inner).center_x(Fill).center_y(Fill))
        .on_press(Message::OpenSupporterStore)
        .style(|t, s| raised(support_button_style(t, s)))
        .padding(0)
        .width(Length::Fixed(w - 2.0 * squeeze))
        .height(Length::Fixed(HEADER_BUTTON_H - squeeze));
    let b: Element<'static, Message> = if narrow { with_tip_below(b.into(), "action_support") } else { b.into() };
    container(b).center_x(Length::Fixed(w)).center_y(Length::Fixed(HEADER_BUTTON_H)).into()
}

fn glass_button_style(_theme: &iced::Theme, status: button::Status) -> button::Style {
    if let Some(style) = neon::button_style(status, Control::Neutral) {
        return style;
    }
    let p = panel();
    let lift = |c: f32| c + (1.0 - c) * 0.08;
    let background = match status {
        button::Status::Hovered | button::Status::Pressed => Color { r: lift(p.r), g: lift(p.g), b: lift(p.b), a: (p.a + 0.15).min(1.0) },
        _ => p,
    };
    button::Style {
        background: Some(background.into()),
        text_color: text_color(),
        border: iced::Border { radius: radius_button().into(), ..Default::default() },
        ..Default::default()
    }
}

fn frosted<'a>(app: &App, el: Element<'a, Message>, radius: f32) -> Element<'a, Message> {
    match super::theme::background_frost() {
        Some(frost) => stack![el].push_under(super::frost::frost(frost, radius).for_window(iced::Size::new(app.window_w, app.window_h), if app.config.static_blur { 0 } else { app.motion_frame }, app.effects_active())).into(),
        None => el,
    }
}

fn lobby_chip(
    icon: &'static [u8],
    key: &'static str,
    tint: Color,
    msg: Message,
    style: fn(&iced::Theme, button::Status) -> button::Style,
) -> Element<'static, Message> {
    let inner = row![
        tinted_glyph(icon, 12.0, tint),
        text(tr(key)).size(12).font(ui_font()).wrapping(text::Wrapping::None).style(colored(tint))
    ]
    .spacing(6)
    .align_y(Center);
    button(container(inner).center_y(Fill)).on_press(msg).style(style).padding([0, 11]).height(Length::Fixed(28.0)).into()
}

fn discord_button() -> Element<'static, Message> {
    header_icon(glyph(ICON_DISCORD, 18.0), Message::OpenDiscord)
}

fn notifications_button(app: &App) -> Element<'_, Message> {
    let bell = header_icon(glyph(ICON_BELL, 18.0), Message::OpenNotifications);
    let unread = app.notif_unread();
    if unread == 0 {
        return bell;
    }
    let label = if unread > 9 { "9+".to_string() } else { unread.to_string() };
    let badge = container(text(label).size(9).style(colored(Color::WHITE)))
        .padding([0, 4])
        .style(|_: &iced::Theme| container::Style {
            background: Some(danger().into()),
            border: iced::Border { radius: radius_control().into(), ..Default::default() },
            ..Default::default()
        });
    stack![
        bell,
        container(badge).width(Fill).height(Fill).align_x(Right).align_y(iced::Top),
    ]
    .into()
}

fn labeled(icon: &'static [u8], key: &'static str, size: f32, color: Color) -> Element<'static, Message> {
    row![
        tinted_glyph(icon, size - 1.0, color),
        text(tr(key)).size(size).font(ui_font()).wrapping(text::Wrapping::None).style(colored(color))
    ]
    .spacing(7)
    .align_y(Center)
    .into()
}

fn tool_row(icon: Element<'static, Message>, key: &'static str, msg: Message) -> Element<'static, Message> {
    button(
        row![icon, text(tr(key)).size(14).font(ui_font()).style(colored(icon_tint()))]
            .spacing(8)
            .align_y(Center),
    )
    .on_press(msg)
    .style(chip_button_style)
    .padding([9, 13])
    .width(Fill)
    .into()
}

fn header_icon_style(_theme: &iced::Theme, status: button::Status) -> button::Style {
    if let Some(style) = neon::button_style(status, Control::Neutral) {
        return style;
    }
    let fill = match status {
        button::Status::Hovered => 0.18,
        button::Status::Pressed => 0.26,
        _ => 0.0,
    };
    button::Style {
        background: (fill > 0.0).then(|| overlay(fill).into()),
        text_color: icon_tint(),
        border: iced::Border { radius: radius_button().into(), ..Default::default() },
        ..Default::default()
    }
}

fn header_strip<'a>(content: impl Into<Element<'a, Message>>, padding: [u16; 2]) -> Element<'a, Message> {
    container(content).padding(padding).into()
}

const HEADER_BUTTON_PAD: [u16; 2] = [0, 13];
const HEADER_BUTTON_H: f32 = 32.0;

fn raised(mut style: button::Style) -> button::Style {
    style.shadow = iced::Shadow { color: Color::from_rgba(0.0, 0.0, 0.0, 0.45), offset: iced::Vector::new(0.0, 1.0), blur_radius: 6.0 };
    style
}

fn header_icon(content: Element<'static, Message>, msg: Message) -> Element<'static, Message> {
    button(content).on_press(msg).style(header_icon_style).padding([6, 12]).into()
}

fn icon_button(content: Element<'static, Message>, msg: Message) -> Element<'static, Message> {
    button(content).on_press(msg).style(icon_button_style).padding([6, 12]).into()
}

fn icon_button_style(_theme: &iced::Theme, status: button::Status) -> button::Style {
    if let Some(style) = neon::button_style(status, Control::Neutral) {
        return style;
    }
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    button::Style {
        background: hovered.then(|| overlay(0.10).into()),
        text_color: icon_tint(),
        border: iced::Border { radius: radius_button().into(), ..Default::default() },
        ..Default::default()
    }
}

// UI rule: plain text is a label and never clickable (a checkbox's own label aside); anything clickable is a button and shows this hover feedback.
fn ghost_button_style(theme: &iced::Theme, status: button::Status) -> button::Style {
    if let Some(style) = neon::button_style(status, Control::Neutral) {
        return style;
    }
    // Resting text color for every non-disabled state so the label never dims under the hover fill; only the background reacts.
    let base = match status {
        button::Status::Disabled => button::text(theme, status),
        _ => button::text(theme, button::Status::Active),
    };
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    button::Style {
        background: hovered.then(|| overlay(0.10).into()),
        border: iced::Border { radius: radius_button().into(), ..Default::default() },
        ..base
    }
}

fn outline_button_style(theme: &iced::Theme, status: button::Status) -> button::Style {
    if let Some(style) = neon::button_style(status, Control::Neutral) {
        return style;
    }
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    button::Style {
        border: iced::Border {
            radius: radius_button().into(),
            width: 1.0,
            color: overlay(if hovered { 0.24 } else { 0.15 }),
        },
        ..ghost_button_style(theme, status)
    }
}

// Resting fill + full outline (not ghost) so the clickable process header reads as a button and stays distinct from the port chips below, which people mistook it for.
fn process_button_style(theme: &iced::Theme, status: button::Status) -> button::Style {
    if let Some(style) = neon::button_style(status, Control::Neutral) {
        return style;
    }
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    button::Style {
        background: Some(overlay(if hovered { 0.14 } else { 0.07 }).into()),
        border: iced::Border {
            radius: radius_button().into(),
            width: 1.0,
            color: overlay(if hovered { 0.30 } else { 0.18 }),
        },
        ..ghost_button_style(theme, status)
    }
}

fn process_button_selected_style(theme: &iced::Theme, status: button::Status) -> button::Style {
    if let Some(style) = neon::button_style(status, Control::Primary) {
        return style;
    }
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    button::Style {
        background: Some(alpha(primary(), if hovered { 0.85 } else { 0.70 }).into()),
        border: iced::Border {
            radius: radius_button().into(),
            width: 1.0,
            color: alpha(name_accent(), 0.9),
        },
        text_color: iced::Color::WHITE,
        ..ghost_button_style(theme, status)
    }
}

fn support_button_style(theme: &iced::Theme, status: button::Status) -> button::Style {
    if let Some(style) = neon::button_style(status, Control::Support) {
        return style;
    }
    let bg = match status {
        button::Status::Hovered | button::Status::Pressed => support_strong(),
        _ => support(),
    };
    button::Style {
        background: Some(bg.into()),
        text_color: Color::WHITE,
        border: iced::Border { radius: radius_button().into(), ..Default::default() },
        ..button::primary(theme, status)
    }
}

fn banner_art(style: u8, tint: u8, w: f32, h: f32, room: (f32, f32), phase: f32) -> Option<Element<'static, Message>> {
    if style == super::theme::UNDERGROUND { return banner_motion::train(tint, w, h, phase); }
    // Shift the strand one bulb forward and back on alternating beats.
    let alternate = style == super::theme::FAIRY_LIGHTS && (phase * 6.0) as u32 % 2 == 1;
    let handle = supporter_banner(style, tint, w / h.max(1.0), w, room, alternate)?;
    let court = iced::widget::image(handle).width(w).height(h)
        .content_fit(iced::ContentFit::Fill).border_radius(radius_chip());
    if style == super::theme::EQUALIZER { return Some(banner_motion::equalizer(court.into(), tint, w, h, phase)); }
    if style == super::theme::GLOBAL_WARMING { return Some(banner_motion::thaw(court.into(), w, h, phase)); }
    if style != super::theme::PING_PONG { return Some(court.into()); }

    // Use the free span between the badge and stats where the row has room for a rally.
    let (left, right) = if room.1 - room.0 >= 0.22 { room } else { (0.18, 0.92) };
    let left = w * (left + 0.06 * (right - left));
    let right = w * right - (w * right - left) * 0.06;
    let size = (h * 0.105).clamp(2.4, 7.0);
    let travel = |p: f32| 1.0 - (2.0 * p.rem_euclid(1.0) - 1.0).abs();
    let t = phase + 0.22;
    let ball_x = left + size + (right - left - 2.0 * size) * travel(t);
    let height_at = |p| h * (0.26 + 0.48 * travel(p));
    let ball_y = height_at(t + 0.14);
    let sprite = |x: f32, y: f32, width: f32, height: f32, color: Color, paddle: bool| {
        let (svg, halo_h): (&'static [u8], f32) = if paddle {
            (include_bytes!("../../assets/banners/arcade-paddle.svg"), height * 52.0 / 28.0)
        } else {
            (include_bytes!("../../assets/banners/arcade-pixel.svg"), height * 4.0)
        };
        let halo_w = width * 4.0;
        let halo = iced::widget::svg(iced::widget::svg::Handle::from_memory(svg))
            .width(halo_w).height(halo_h).content_fit(iced::ContentFit::Fill)
            .style(move |_, _| iced::widget::svg::Style { color: Some(color) });
        let core = container(Space::new()).width(width * 0.56).height(height * 0.88)
            .style(move |_| container::Style::default().background(iced::theme::palette::mix(color, Color::WHITE, 0.85)));
        stack![
            iced::widget::pin(halo).x(x - halo_w * 0.5).y(y - halo_h * 0.5),
            iced::widget::pin(core).x(x - width * 0.28).y(y - height * 0.44)
        ]
    };
    let bat_h = h * 0.40;
    let left_y = height_at(0.14) + h * 0.19 * travel(t);
    let right_y = height_at(0.64) - h * 0.14 * (1.0 - travel(t));
    let cyan = super::theme::banner_tint_color(tint).unwrap_or(Color::from_rgb8(22, 247, 245));
    let pink = super::theme::banner_tint_color(tint).unwrap_or(Color::from_rgb8(255, 45, 156));
    let net = iced::widget::svg(iced::widget::svg::Handle::from_memory(include_bytes!("../../assets/banners/arcade-net.svg")))
        .width((h * 0.033).max(1.0)).height(h * 0.72).content_fit(iced::ContentFit::Fill);
    let net = iced::widget::pin(net).x((left + right) * 0.5).y(h * 0.14);
    Some(stack![court, net, sprite(left, left_y, size, bat_h, cyan, true), sprite(right, right_y, size, bat_h, pink, true),
        sprite(ball_x, ball_y, size * 1.15, size * 1.15, Color::from_rgb8(255, 193, 55), false)].width(w).height(h).into())
}

fn members(app: &App, width: Length) -> Element<'_, Message> {
    // Control (kick/ban) follows the tunnel role, not Steam lobby ownership: Steam migrates ownership to a peer on a host blip, which used to hand it kick/ban (the "peer became host" bug).
    let am_owner = app.role == Role::Hosting;
    // Banned members linger in the Steam lobby (no force-kick), so filter them out here; managed from the ban list.
    let visible: Vec<&super::Member> =
        app.members_in_order().into_iter().filter(|m| !app.banned.contains_key(&m.steam_id)).collect();

    let inner: Element<'_, Message> = if visible.is_empty() {
        let key = if app.role == Role::Idle { "members_empty_idle" } else { "members_empty_waiting" };
        placeholder(tr(key))
    } else {
        let copied = app.copied_flash.as_deref();
        // Narrow panel (the default window gives Members ~280 px): names truncate sooner.
        let panel_w = app.members_panel_w();
        let rows = visible
            .iter()
            .fold(column![].spacing(12), |col, m| {
                col.push(member_row(
                    m,
                    app.anon_slot(m.steam_id),
                    app.addons.member_highlighted(m.steam_id),
                    Some(Message::OpenMemberActions(m.steam_id)),
                    am_owner,
                    copied,
                    app.addons.member_fields(m.steam_id),
                    link_info(app, m.steam_id),
                    app.member_warnings(m, false),
                    app.attention_phase,
                    app.addons.member_actions(m.steam_id),
                    m.supporter_banner,
                    panel_w,
                    app.glow_phase,
                ))
            });
        scrollable(rows).height(Fill).into()
    };

    // Host sees count/cap; max_peers is the whole lobby (host included), shown as-is. A joiner does not know the cap, so just the count.
    let title = if app.role == Role::Hosting {
        format!("{} ({} / {})", tr("members_title"), visible.len(), app.config.max_peers)
    } else {
        format!("{} ({})", tr("members_title"), visible.len())
    };
    let title_row = section_title(&title);
    let mut col = column![title_row, inner].spacing(8);
    if am_owner && !app.banned.is_empty() {
        let label = tr("banned_manage").replace("{count}", &app.banned.len().to_string());
        col = col.push(
            button(text(label).size(12)).on_press(Message::OpenBanned).style(chip_button_style),
        );
    }
    if app.role != Role::Idle {
        for section in app.addons.tabs("members_footer") {
            col = col.push(iced::widget::rule::horizontal(1));
            col = col.push(addon_tree(section.addon, section.section, &section.addon_name, &section.tree));
        }
    }
    let fallback = if app.chat_hidden { Some(Anchor::Chat) } else { None };
    under_glass(app, panel_fill(app, col).width(width).into(), Anchor::Members, fallback)
}

/// A wide CJK glyph counts as two columns.
fn truncate_name(s: &str, max: usize) -> String {
    if text_cols(s) <= max as f32 {
        return s.to_string();
    }
    let mut kept = String::new();
    let mut cols = 0.0;
    for c in s.chars() {
        let w = if is_wide_char(c) { 2.0 } else { 1.0 };
        if cols + w > max as f32 - 1.0 {
            break;
        }
        cols += w;
        kept.push(c);
    }
    format!("{}\u{2026}", kept.trim_end())
}

fn member_row<'a>(
    m: &'a super::Member,
    anon: Option<usize>,
    highlighted: bool,
    open_details: Option<Message>,
    am_owner: bool,
    copied: Option<&str>,
    addon_fields: Vec<super::addons::MemberField>,
    link: Option<LinkInfo>,
    warnings: Vec<String>,
    attention: f32,
    actions: Vec<(usize, String)>,
    banner: bool,
    panel_w: f32,
    glow: f32,
) -> Element<'a, Message> {
    let compact = panel_w < 520.0;
    // Anonymizing hides who someone is, not what they wear: the frame, banner, badge and name
    // design stay on the colour swatch.
    let face = if m.supporter_frame {
        framed_face(m, anon, m.frame_style, None)
    } else {
        match anon {
            Some(slot) => avatar_swatch(26.0, slot, None),
            None => avatar_face(&m.avatar, 26.0, None),
        }
    };
    // Every face sits in the same box, framed or not, so rows keep one height.
    let face = container(face).center(Length::Fixed(FACE_BOX));
    let name_color = if m.supporter_name { name_style_color(m.name_style, glow) } else { name_accent() };
    let shown = match anon {
        Some(slot) => super::i18n::tr_key(&super::palette::name_key(slot)),
        None => truncate_name(&m.name, if compact { 11 } else { 18 }),
    };
    let name_text = decorated_name(shown, 14.0, name_color, m.supporter_name.then_some(m.name_style), glow);
    let name = if let Some(message) = open_details.clone() {
        with_tip(button(name_text).on_press(message).style(ghost_button_style).padding([1, 4]).into(), "member_details")
    } else {
        container(name_text).padding([1, 4]).into()
    };
    let warned = !warnings.is_empty();
    let name: Element<'a, Message> = if warnings.is_empty() {
        name
    } else {
        row![name, warn_dot(warnings, attention)].spacing(4).align_y(Center).into()
    };
    let mut badges = row![].spacing(6).align_y(Center);
    // Badge myself as host only if I am the tunnel host: Steam can hand a peer lobby ownership on a blip, and self-labelling "host" then is the confusing part.
    let show_host = if m.is_you { am_owner } else { m.is_owner };
    if m.supporter {
        badges = badges.push(member_badge(m.badge_style, m.supporter_since));
    }
    let link_w = if m.is_you { 0.0 } else { link_block_w(m, link.as_ref()) };
    let mut tail = row![].spacing(6).align_y(Center);
    if !m.is_you {
        // No plate: the banner's own dimming on the right keeps them readable.
        tail = tail.push(link_block(m, link));
    }
    // Rows without a crown keep its width so the stats line up.
    if show_host {
        tail = tail.push(with_tip(tinted_glyph(ICON_CROWN, 15.0, warning()), "badge_host"));
    } else if !m.is_you {
        tail = tail.push(Space::new().width(Length::Fixed(15.0)));
    }
    // Roughly where the name and badges end, for a banner to keep its figure clear of them.
    let shown_cols = text_cols(&match anon {
        Some(slot) => super::i18n::tr_key(&super::palette::name_key(slot)).to_string(),
        None => truncate_name(&m.name, if compact { 11 } else { 18 }),
    });
    // Generous widths: overestimating only costs a stacked line.
    let name_end = 10.0 + FACE_BOX + 6.0 + shown_cols * 9.0 + 8.0 + 6.0 + if warned { 20.0 } else { 0.0 };
    let badge_label = if m.supporter { member_badge_label(m.badge_style as u8, m.supporter_since) } else { String::new() };
    let badge_icon_w = if m.badge_style.to_le_bytes()[1] == super::theme::NO_BADGE_ICON { 0.0 } else { 15.0 };
    let badge_w = if m.supporter { text_cols(&badge_label) * 7.0 + 20.0 + badge_icon_w } else { 0.0 };
    // Addon fields can be far wider than the name.
    let fields_end = if addon_fields.is_empty() {
        0.0
    } else {
        10.0 + FACE_BOX
            + 6.0
            + addon_fields.iter().map(|f| text_cols(&f.value) * 6.8 + 40.0).sum::<f32>()
            + 10.0 * (addon_fields.len() - 1) as f32
    };
    let content_end = if m.supporter { name_end + 6.0 + badge_w } else { name_end }.max(fields_end);
    let column_end = name_end.max(fields_end).max(10.0 + FACE_BOX + 6.0 + badge_w);
    // When the name, badges and the controls and stats beside them do not fit the panel, the row
    // stacks: face and name, then the badges wrapping, then the rest at the right; nothing is cut.
    let stats_w = link_w + if show_host { 22.0 } else { 0.0 } + 16.0;
    let badges_below = panel_w - 20.0 < content_end + stats_w;
    let stacked = panel_w - 20.0 < column_end + stats_w;
    let cramped = panel_w - 20.0 < name_end.max(fields_end) + stats_w;
    // Realistic widths, unlike the generous ones above, so the banner figure gets all the room.
    let name_real = 10.0 + FACE_BOX + 6.0 + shown_cols * 8.0 + 8.0 + if warned { 18.0 } else { 0.0 };
    let badge_real = if m.supporter { text_cols(&badge_label) * 6.0 + 14.0 + badge_icon_w } else { 0.0 };
    let clear_end = if badges_below || stacked { name_real.max(10.0 + FACE_BOX + 6.0 + badge_real) } else { name_real + 6.0 + badge_real };
    let controls_w = if cramped { 0.0 } else { stats_w } + 10.0;
    let badges = container(badges.wrap().vertical_spacing(4))
        .width(if badges_below && !stacked { Length::Shrink } else { Fill });
    // Addon fields (a virtual LAN address) sit under the name, inside the strip.
    let fields: Option<Element<'a, Message>> = (!addon_fields.is_empty()).then(|| {
        addon_fields
            .iter()
            .fold(row![].spacing(10).align_y(Center), |line, f| {
                let lead: Element<'a, Message> = match f.icon.as_str() {
                    "network" => with_tip_text(tinted_glyph(ICON_NETWORK, 11.0, icon_tint()), f.label.clone()),
                    _ => shadowed(format!("{}:", f.label), 11.0, muted(), None),
                };
                let glyph = if copied == Some(f.value.as_str()) { ICON_CHECK } else { ICON_COPY };
                let value = button(row![shadowed(f.value.clone(), 11.0, super::theme::text(), None), tinted_glyph(glyph, 10.0, icon_tint())].spacing(4).align_y(Center))
                    .on_press(Message::CopyLocal(f.value.clone()))
                    .style(ghost_button_style)
                    .padding([0, 2]);
                line.push(row![lead, value].spacing(3).align_y(Center))
            })
            .wrap()
            .into()
    });
    let with_fields = |top: Element<'a, Message>| -> Element<'a, Message> {
        match fields {
            Some(f) => column![top, container(f).padding(iced::Padding { left: 4.0, ..Default::default() })].spacing(1).into(),
            None => top,
        }
    };
    let head: Element<'a, Message> = if stacked {
        let left = with_fields(name);
        let mut col = if cramped {
            column![row![face, container(left).width(Fill)].spacing(6).align_y(Center), container(tail).width(Fill).align_x(Right)].spacing(4)
        } else {
            column![row![face, container(left).width(Fill), tail].spacing(6).align_y(Center)].spacing(4)
        };
        if m.supporter {
            col = col.push(container(badges).padding(iced::Padding { left: FACE_BOX + 6.0, ..Default::default() }).width(Fill));
        }
        col.into()
    } else if badges_below {
        // Let the measured name and badge share the space left by the avatar and controls.
        let labels = row![name, badges].spacing(6).align_y(Center).wrap().vertical_spacing(2);
        row![face, container(with_fields(labels.into())).width(Fill), tail].spacing(6).align_y(Center).into()
    } else {
        row![face, with_fields(row![name, badges].spacing(6).align_y(Center).into()), tail].spacing(6).align_y(Center).into()
    };
    // The banner is a strip behind the name line only; stats and controls below stay plain.
    // Rows share the side margin so names line up whether or not a banner sits behind them.
    let head = container(head).padding(if banner { [6, 10] } else { [3, 10] }).width(Fill);
    let head: Element<'a, Message> = if !banner && !m.is_you {
        head.into()
    } else {
        let mut layers = stack![head].width(Fill).height(Length::Shrink);
        // Mark a plain self row. A banner already distinguishes the decorated row.
        if m.is_you && !banner {
            let tint = alpha(primary(), 0.4);
            layers = layers.push_under(self_bracket(tint));
        }
        if banner {
            let style = m.banner_style;
            let tint = m.banner_tint;
            // Darkens the art behind the face, name and badges on the left and behind the link
            // stats on the right, so both read on any banner in any colours; the middle stays clear.
            if style != super::theme::PING_PONG {
                let scrim_base = Color { a: 1.0, ..panel_opaque() };
                layers = layers.push_under(container(Space::new().width(Fill).height(Fill)).width(Fill).height(Fill).style(move |_| container::Style {
                    background: Some(iced::Background::Gradient(iced::Gradient::Linear(
                        iced::gradient::Linear::new(iced::Radians(std::f32::consts::FRAC_PI_2))
                            .add_stop(0.0, Color { a: 0.7, ..scrim_base })
                            .add_stop(0.3, Color { a: 0.45, ..scrim_base })
                            .add_stop(0.55, Color { a: 0.0, ..scrim_base })
                            .add_stop(0.62, Color { a: 0.0, ..scrim_base })
                            .add_stop(0.8, Color { a: 0.55, ..scrim_base })
                            .add_stop(1.0, Color { a: 0.8, ..scrim_base }),
                    ))),
                    border: iced::Border { radius: radius_chip().into(), ..Default::default() },
                    ..Default::default()
                }));
            }
            let art = responsive(move |size| {
                let room = (clear_end / size.width.max(1.0), 1.0 - controls_w / size.width.max(1.0));
                banner_art(style, tint, size.width, size.height, room, glow).unwrap_or_else(|| Space::new().into())
            });
            layers = layers.push_under(art);
            if !matches!(style, super::theme::PING_PONG | super::theme::SYNTHWAVE_BANNER) {
                layers = layers.push_under(container(Space::new().width(Fill).height(Fill)).width(Fill).height(Fill).style(|_| container::Style {
                    background: Some(Color { a: 1.0, ..panel_opaque() }.into()),
                    border: iced::Border { radius: radius_chip().into(), ..Default::default() },
                    ..Default::default()
                }));
            }
        }
        layers.into()
    };

    let mut layers = stack![head];
    if highlighted {
        let bar = container(Space::new().width(3).height(18)).style(|_| container::Style {
            background: Some(success().into()),
            border: iced::Border { radius: 2.0.into(), ..Default::default() },
            ..Default::default()
        });
        layers = layers.push(container(bar).padding(iced::Padding { left: 3.0, ..Default::default() }).center_y(Fill));
    }
    let head: Element<'a, Message> = layers.into();
    let head = match open_details {
        Some(message) => mouse_area(head).interaction(iced::mouse::Interaction::Pointer).on_press(message).into(),
        None => head,
    };
    let mut item = column![head].spacing(4);
    if !actions.is_empty() {
        let member = m.steam_id;
        let mut acts = row![].spacing(6);
        for (addon, label) in actions {
            acts = acts.push(
                button(text(label).size(12).font(ui_font()))
                    .on_press(Message::AddonMemberAction { addon, member })
                    .style(chip_button_style)
                    .padding([4, 10]),
            );
        }
        item = item.push(indented(acts.into()));
    }
    item.into()
}

/// A `[` down the left edge of our own row: a bar with short ticks, filling the strip's height.
fn self_bracket<'a>(tint: Color) -> Element<'a, Message> {
    let stroke = |w: f32, h: Length| {
        container(Space::new().width(Length::Fixed(w)).height(h)).style(move |_| container::Style {
            background: Some(tint.into()),
            ..Default::default()
        })
    };
    column![stroke(4.0, Length::Fixed(1.0)), stroke(1.0, Fill), stroke(4.0, Length::Fixed(1.0))]
        .width(Length::Fixed(4.0))
        .height(Fill)
        .into()
}

/// One orange dot for everything to warn about on a member; it hops once every few seconds and
/// lists the reasons on hover.
/// The "something new" dot: it hops now and then, the same way a member's warning dot does.
fn news_dot<'a>(phase: f32) -> Element<'a, Message> {
    let lift = if phase < 0.12 { ((phase / 0.12) * std::f32::consts::PI).sin() * 3.0 } else { 0.0 };
    let dot = container(Space::new().width(Length::Fixed(9.0)).height(Length::Fixed(9.0))).style(|_| container::Style {
        background: Some(support().into()),
        border: iced::Border { radius: 4.5.into(), width: 1.5, color: super::theme::window_background() },
        ..Default::default()
    });
    container(dot).padding(iced::Padding { top: 3.0 - lift, bottom: 3.0 + lift, left: 0.0, right: 0.0 }).into()
}

/// `base` with the news dot at its top right corner, when `phase` is given.
fn with_dot<'a>(base: Element<'a, Message>, phase: Option<f32>) -> Element<'a, Message> {
    match phase {
        // Shrink stops the dot's full-width layer from making the row fill.
        Some(phase) => stack![base, container(news_dot(phase)).width(Fill).align_x(Right).padding(iced::Padding { right: -2.0, ..Default::default() })]
            .width(Length::Shrink)
            .into(),
        None => base,
    }
}

fn warn_dot<'a>(lines: Vec<String>, phase: f32) -> Element<'a, Message> {
    let lift = if phase < 0.12 { ((phase / 0.12) * std::f32::consts::PI).sin() * 3.0 } else { 0.0 };
    let t = ((lines.len().max(1) - 1) as f32 / 2.0).min(1.0);
    let (a, b) = (warning(), danger());
    let fill = Color { r: a.r + (b.r - a.r) * t, g: a.g + (b.g - a.g) * t, b: a.b + (b.b - a.b) * t, a: 1.0 };
    let dot = container(Space::new()).width(Length::Fixed(12.0)).height(Length::Fixed(12.0)).style(move |_| container::Style {
        background: Some(fill.into()),
        border: iced::Border { radius: 6.0.into(), width: 1.5, color: Color::from_rgba(0.0, 0.0, 0.0, 0.85) },
        shadow: iced::Shadow { color: Color::from_rgba(0.0, 0.0, 0.0, 0.7), offset: iced::Vector::ZERO, blur_radius: 4.0 },
        ..Default::default()
    });
    // The padding shifts so the row keeps its height while the dot moves.
    with_tip_text(
        container(dot).padding(iced::Padding { top: 3.0 - lift, bottom: 3.0 + lift, left: 2.0, right: 2.0 }).into(),
        lines.join("\n"),
    )
}

pub(super) struct LinkInfo {
    pub ping: Option<i32>,
    /// Measured from this PC (Virtual LAN tab), else from the host.
    pub from_me: bool,
    pub relayed: Option<bool>,
    pub hop: Option<String>,
    /// Seconds since this member last answered.
    pub silent: u32,
}

fn link_info(app: &App, id: u64) -> Option<LinkInfo> {
    let from_me = app.lan_ping_mode();
    let hop = app.first_hop(id);
    Some(LinkInfo {
        ping: app.member_ping(id, from_me),
        from_me,
        relayed: hop.as_ref().filter(|h| !h.unknown).map(|h| h.relayed()),
        hop: app.first_hop_line(id),
        silent: if app.host_steam_id() == Some(id) { app.host_silent } else { app.peer_silent.get(&id).copied().unwrap_or(0) },
    })
}

fn link_block<'a>(m: &super::Member, link: Option<LinkInfo>) -> Element<'a, Message> {
    if m.connecting {
        return text(tr("status_connecting")).size(11).style(colored(warning())).into();
    }
    let Some(link) = link else { return text("\u{2013}").size(13).style(colored(muted())).into() };
    // Stale figures would read as a healthy link right up to the drop.
    if link.silent > 0 {
        let label = tr("link_silent").replace("{secs}", &link.silent.to_string());
        let panel = button(shadowed(label, 12.0, danger(), None)).on_press(Message::OpenDiagnostics(m.steam_id)).padding([2, 4]).style(ghost_button_style);
        return panel.into();
    }
    let own = m.has_link;
    let mut hover = vec![tr(if link.from_me { "ping_from_you" } else { "ping_from_host" }).to_string()];
    let color = if own { quality_tier(m.quality.min(m.quality_remote)) } else { ping_tier(link.ping) };
    let mut top = row![].spacing(6).align_y(Center);
    if let Some(relayed) = link.relayed {
        top = top.push(tinted_glyph(if relayed { ICON_RELAYED } else { ICON_DIRECT }, 12.0, alpha(text_color(), 0.6)));
    }
    if own {
        // Up = what the peer received, down = what we received.
        let up_loss = (1.0 - m.quality_remote).clamp(0.0, 1.0) * 100.0;
        let down_loss = (1.0 - m.quality).clamp(0.0, 1.0) * 100.0;
        if up_loss >= LOSS_SHOW_PCT || down_loss >= LOSS_SHOW_PCT {
            let worst = up_loss.max(down_loss);
            top = top.push(shadowed(format!("{} {worst:.0}%", tr("loss")), 11.0, loss_tier(worst), None));
            hover.push(format!("{} \u{2191}{up_loss:.0}% \u{2193}{down_loss:.0}%", tr("loss")));
        }
    }
    let shown = link.ping.or(own.then_some(m.ping_ms));
    let ping_text = shown.map_or("\u{2013}".to_owned(), |ms| format!("{ms} ms"));
    let mut ping = row![shadowed(ping_text, 13.0, color, None)].spacing(3).align_y(iced::alignment::Vertical::Bottom);
    if own {
        ping = ping.push(shadowed(format!("\u{00b1}{:.0}", m.jitter_ms), 10.0, alpha(color, 0.75), None));
    }
    top = top.push(ping);
    let mut block = column![top].spacing(1).align_x(iced::alignment::Horizontal::Right);
    if own {
        block = block.push(shadowed(format!("\u{2191}{}/s \u{2193}{}/s", speed(m.up_bps), speed(m.down_bps)), 10.0, muted(), None));
    }
    hover.extend(link.hop);
    hover.push(tr("tip_open_diagnostics").to_string());
    let panel = button(block).on_press(Message::OpenDiagnostics(m.steam_id)).padding([2, 4]).style(ghost_button_style);
    with_tip_text(panel.into(), hover.join("\n"))
}

/// Estimated width of link_block; keep in step with it.
fn link_block_w(m: &super::Member, link: Option<&LinkInfo>) -> f32 {
    if m.connecting {
        return text_cols(tr("status_connecting")) * 6.2 + 8.0;
    }
    let Some(link) = link else { return 16.0 };
    let own = m.has_link;
    let mut top = if link.relayed.is_some() { 18.0 } else { 0.0 };
    if own {
        let worst = (1.0 - m.quality.min(m.quality_remote)).clamp(0.0, 1.0) * 100.0;
        if worst >= LOSS_SHOW_PCT {
            top += text_cols(&format!("{} {worst:.0}%", tr("loss"))) * 6.4 + 6.0;
        }
    }
    let ping = link.ping.or(own.then_some(m.ping_ms)).map_or("\u{2013}".to_owned(), |ms| format!("{ms} ms"));
    top += text_cols(&ping) * 7.8 + if own { text_cols(&format!("\u{00b1}{:.0}", m.jitter_ms)) * 6.0 + 3.0 } else { 0.0 };
    let bottom = if own { text_cols(&format!("\u{2191}{}/s \u{2193}{}/s", speed(m.up_bps), speed(m.down_bps))) * 6.0 } else { 0.0 };
    top.max(bottom) + 8.0
}

fn ping_tier(ping: Option<i32>) -> Color {
    match ping {
        Some(ms) if ms <= 80 => success(),
        Some(ms) if ms <= 160 => warning(),
        Some(_) => danger(),
        None => muted(),
    }
}

/// A transfer rate without decimals, so the name line stays short.
fn speed(bps: u64) -> String {
    const K: f64 = 1024.0;
    let b = bps as f64;
    if b < K {
        format!("{bps} B")
    } else if b < K * K {
        format!("{:.0} KB", b / K)
    } else {
        format!("{:.1} MB", b / K / K)
    }
}

// Below this, no loss figure: sub-percent loss is normal jitter and showing it just worries people.
const LOSS_SHOW_PCT: f32 = 2.0;

// Calmer than quality_tier: muted until loss clearly degrades play, so a brief blip does not alarm.
fn loss_tier(loss_pct: f32) -> Color {
    if loss_pct >= 30.0 {
        danger()
    } else if loss_pct >= 10.0 {
        warning()
    } else {
        muted()
    }
}

// The transport holds the last real quality value (GNS reports -1 when idle), so there is no "unknown" tier.
fn quality_tier(q: f32) -> Color {
    if q >= 0.9 {
        success()
    } else if q >= 0.6 {
        warning()
    } else {
        danger()
    }
}

fn avatar_face(
    avatar: &Option<iced::widget::image::Handle>,
    size: f32,
    press: Option<Message>,
) -> Element<'static, Message> {
    let inner: Element<'static, Message> = match avatar {
        Some(handle) => iced::widget::image(handle.clone())
            .width(Length::Fixed(size))
            .height(Length::Fixed(size))
            .into(),
        // No avatar yet: a silhouette chip, not a coloured dot - a green dot here was mistaken for the connection-quality indicator.
        None => avatar_placeholder(size, press_id(press.as_ref())),
    };
    pressable(inner, press)
}

fn press_id(press: Option<&Message>) -> u64 {
    match press {
        Some(Message::OpenProfile(id) | Message::RevealPlayer(id)) => *id,
        _ => 0,
    }
}

fn pressable(inner: Element<'static, Message>, press: Option<Message>) -> Element<'static, Message> {
    match press {
        // A bare button rather than a mouse area, so the keyboard and a controller can reach it too.
        Some(press) => button(inner)
            .on_press(press)
            .padding(0)
            .style(|_, _| button::Style { background: None, ..button::Style::default() })
            .into(),
        None => inner,
    }
}

fn split_press(press: Option<(Message, &'static str)>) -> (Option<Message>, Option<&'static str>) {
    match press {
        Some((m, tip)) => (Some(m), Some(tip)),
        None => (None, None),
    }
}

fn avatar_swatch(size: f32, slot: usize, press: Option<Message>) -> Element<'static, Message> {
    let bg = super::palette::color(slot);
    let inner = container(tinted_glyph(ICON_USER, size * 0.6, alpha(Color::BLACK, 0.55)))
        .center_x(Length::Fixed(size))
        .center_y(Length::Fixed(size))
        .style(move |_: &iced::Theme| container::Style {
            background: Some(bg.into()),
            border: iced::Border { radius: (size * 0.15).into(), ..Default::default() },
            ..container::Style::default()
        });
    pressable(inner.into(), press)
}

// Square (not round like the status/quality dots, which it was confused with), per-user tint until the real Steam avatar loads.
fn avatar_placeholder(size: f32, steam_id: u64) -> Element<'static, Message> {
    let bg = placeholder_tint(steam_id);
    container(tinted_glyph(ICON_USER, size * 0.6, icon_tint()))
        .center_x(Length::Fixed(size))
        .center_y(Length::Fixed(size))
        .style(move |_: &iced::Theme| container::Style {
            background: Some(bg.into()),
            border: iced::Border { radius: (size * 0.15).into(), ..Default::default() },
            ..container::Style::default()
        })
        .into()
}

fn indented(content: Element<'_, Message>) -> Element<'_, Message> {
    row![Space::new().width(Length::Fixed(34.0)), content].align_y(Center).into()
}

// Thin accent bar down the left edge (not an indent, which reads as a stray tab-stop) to mark a block a checkbox reveals.
fn active_block(content: Element<'_, Message>) -> Element<'_, Message> {
    let bar = container(Space::new())
        .width(Length::Fixed(2.0))
        .height(Length::Fill)
        .style(|_: &iced::Theme| container::Style {
            background: Some(name_accent().into()),
            ..container::Style::default()
        });
    row![bar, content].spacing(12).into()
}

fn chat(app: &App) -> Element<'_, Message> {
    let connected = app.status != Status::Idle;

    let mut input = text_input(tr("chat_input"), &app.chat_input).style(round_input_style).width(Fill);
    if connected {
        input = input.on_input(Message::ChatChanged).on_submit(Message::SendChat);
    }
    let send_color = if connected { Color::WHITE } else { icon_tint() };
    let send_style: fn(&iced::Theme, button::Status) -> button::Style =
        if connected { primary_round } else { chip_button_style };
    let mut send = button(labeled(ICON_SEND, "action_send", 13.0, send_color)).style(send_style);
    if connected {
        send = send.on_press(Message::SendChat);
    }

    let mut lines = column![].spacing(8).width(Fill);
    for (i, line) in app.chat.iter().enumerate() {
        lines = lines.push(chat_message(app, i, line));
    }

    let glass = panel_fill(app,
        column![
            section_title(tr("chat_title")),
            scrollable(lines).height(Fill).width(Fill).anchor_bottom(),
            row![input, send].spacing(6).align_y(Center),
        ]
        .spacing(8),
    )
    .width(Length::FillPortion(3));
    under_glass(app, glass.into(), Anchor::Chat, None)
}

fn chat_message<'a>(app: &'a App, i: usize, line: &'a super::ChatLine) -> Element<'a, Message> {
    if line.system {
        let t = if line.count > 1 {
            format!("{} (x{})", line.text, line.count)
        } else {
            line.text.clone()
        };
        if line.steam_id != 0
            && !line.name.is_empty()
            && let Some((before, after)) = t.split_once(line.name.as_str())
        {
            let label = text(line.name.clone()).size(12).style(colored(text_color()));
            let name: Element<'a, Message> = if porthole_steam::transport::is_game_server(line.steam_id) {
                with_tip_text(label.into(), line.steam_id.to_string())
            } else {
                with_tip(
                    button(label).on_press(Message::OpenProfile(line.steam_id)).style(ghost_button_style).padding(0).into(),
                    "tip_open_profile",
                )
            };
            let muted_text = |s: &str| text(s.to_owned()).size(12).style(colored(muted()));
            return row![muted_text(before), name, muted_text(after)].align_y(Center).wrap().into();
        }
        return text(t).size(12).style(colored(muted())).into();
    }
    let member = app.members.get(&line.steam_id);
    let anon = app.anon_slot(line.steam_id);
    let gold = member.is_some_and(|m| m.supporter_name);
    let avatar = member.and_then(|m| m.avatar.clone());
    let name_color = if gold {
        name_style_color(member.map_or(0, |m| m.name_style), app.glow_phase)
    } else if line.is_you {
        name_accent()
    } else {
        icon_tint()
    };
    let shown = match anon {
        Some(slot) => super::i18n::tr_key(&super::palette::name_key(slot)),
        None => line.name.clone(),
    };
    // The id under the name, on hover: a name can be copied, the id cannot. A login without
    // Steam carries the same warning dot as on its member row.
    let mut name = row![with_tip_text(decorated_name(shown, 12.0, name_color, member.filter(|m| m.supporter_name).map(|m| m.name_style), app.glow_phase), tr("chat_sender_id").replace("{id}", &line.steam_id.to_string()))]
        .spacing(4)
        .align_y(Center);
    if !line.is_you && porthole_steam::transport::is_game_server(line.steam_id) {
        name = name.push(warn_dot(vec![tr("warn_anonymous").to_string()], app.attention_phase));
    }
    let body: Element<'a, Message> = match app.chat_editors.get(i) {
        Some(content) => text_editor(content)
            .on_action(move |a| Message::ChatAction(i, a))
            .padding(0)
            .size(13)
            .style(chat_log_style)
            .into(),
        None => text(line.text.as_str()).size(13).into(),
    };
    row![
        {
            let (press, tip) = split_press(app.avatar_press(line.steam_id));
            let face = match member.filter(|m| m.supporter_frame) {
                Some(m) => framed_face(m, anon, m.frame_style, press),
                None => match anon {
                    Some(slot) => avatar_swatch(26.0, slot, press),
                    None => avatar_face(&avatar, 26.0, press),
                },
            };
            with_tip_opt(container(face).center(Length::Fixed(FACE_BOX)).into(), tip)
        },
        column![name, body].spacing(1).width(Fill),
    ]
    .spacing(8)
    .align_y(iced::Top)
    .into()
}

fn chat_log_style(theme: &iced::Theme, _status: text_editor::Status) -> text_editor::Style {
    let palette = theme.extended_palette();
    text_editor::Style {
        background: iced::Background::Color(Color::TRANSPARENT),
        border: iced::Border::default(),
        placeholder: muted(),
        value: palette.background.base.text,
        selection: palette.primary.weak.color,
    }
}

fn ports(app: &App) -> Element<'_, Message> {
    let resized = app.ports_h.is_some();
    let strip_h = |natural: f32| if resized { Fill } else { Length::Fixed(natural) };
    let content: Element<'_, Message> = match app.role {
        Role::Hosting => {
            let copied = app.copied_flash.as_deref();
            let add = with_tip(
                action_btn(ICON_PENCIL, "action_configure", Message::OpenDetect, icon_tint(), Act::Neutral),
                "tip_configure",
            );
            // Broadcast to LAN is offered only for 0.0.0.0 games: it points them at the host's LAN address (Source servers ignore loopback). Purely an address switch, not a firewall change.
            // Count only wildcard ports that actually show a wifi (live host_ports, no stale entries; temp ports hidden on Linux), else the header reads "Broadcasting" with no wifi shown.
            let hide_eph = hide_ephemeral_broadcast(app);
            // Read the confirmed selection (shown_*), so the panel ignores edits staged in the still-open Select ports modal until Done.
            let bcastable: Vec<(PortProto, u16)> = app
                .shown_host_ports()
                .iter()
                .map(|p| (p.proto, p.port))
                .filter(|&(pr, po)| {
                    app.shown_host_wildcard().contains(&(pr, po))
                        && !(hide_eph && crate::procscan::is_ephemeral(po, pr))
                })
                .collect();
            let any_wildcard = !bcastable.is_empty();
            let all_bcast =
                any_wildcard && bcastable.iter().all(|k| app.shown_host_broadcast().contains(k));
            let broadcast = any_wildcard.then(|| {
                let (c, key, tip) = if all_bcast {
                    (success(), "action_broadcast_on", "broadcast_warn")
                } else {
                    (icon_tint(), "action_broadcast_lan", "tip_broadcast_off")
                };
                with_tip(action_btn(ICON_WIFI, key, Message::HostBroadcastAll, c, Act::Neutral), tip)
            });
            let firewall = (app.fw_should_manage() && !app.shown_host_ports().is_empty()).then(|| {
                with_tip(
                    action_btn(ICON_SHIELD, "action_firewall", Message::OpenFirewall, icon_tint(), Act::Neutral),
                    "tip_firewall",
                )
            });
            let strip = ports_strip(
                responsive(move |size| wrap_row(host_shared_cards(app, copied), size.width)),
                strip_h(HOST_ROW_H),
            );
            let mut header = row![text(tr("ports_sharing")).size(13).style(colored(muted()))]
                .spacing(8)
                .align_y(Center);
            header = header.push(Space::new().width(Fill));
            header = header.push(add);
            if let Some(b) = broadcast {
                header = header.push(b);
            }
            if let Some(f) = firewall {
                header = header.push(f);
            }
            let mut col = column![header, strip].spacing(6);
            if resized {
                col = col.height(Fill);
            }
            col.into()
        }
        Role::Joined => offered_ports(app, resized),
        Role::Idle => text(tr("ports_none")).size(13).style(colored(muted())).into(),
    };
    let toggles = app.addons.panel_toggles("ports");
    let content: Element<'_, Message> = if toggles.is_empty() {
        content
    } else {
        let mut col = column![content].spacing(6);
        for t in toggles {
            let (addon, slot) = (t.addon, t.slot);
            col = col.push(
                checkbox(t.on)
                    .label(t.label)
                    .on_toggle(move |on| Message::AddonToggle { addon, slot, on }),
            );
            if !t.description.is_empty() {
                col = col.push(indented(text(t.description).size(11).style(text::danger).into()));
            }
        }
        col.into()
    };
    let sections = app.sharing_sections();
    let content: Element<'_, Message> = if sections.len() <= 1 {
        content
    } else {
        let selected = app.sharing_selected(&sections).map(|s| s.id.clone()).unwrap_or_default();
        let mut bar = row![].spacing(4);
        for s in &sections {
            // The tab also picks where member pings are measured from.
            let (icon, tip) = match &s.kind {
                super::SharingKind::Native => (Some(ICON_LIST), Some("tab_ports_ping_hint")),
                _ if s.id.starts_with(&format!("{}/", super::VLAN_ADDON)) => (Some(ICON_LAN), Some("tab_lan_ping_hint")),
                _ => (None, None),
            };
            let mut label = row![].spacing(6).align_y(Center);
            if let Some(icon) = icon {
                label = label.push(tinted_glyph(icon, 12.0, icon_tint()));
            }
            label = label.push(text(s.title.clone()).size(12).font(ui_font()));
            let tab: Element<'_, Message> = button(label)
                .on_press(Message::SharingTab(s.id.clone()))
                .style(tab_button_style(s.id == selected))
                .padding([3, 10])
                .into();
            bar = bar.push(match tip {
                Some(key) => with_tip(tab, key),
                None => tab,
            });
        }
        let body: Element<'_, Message> = match sections.iter().find(|s| s.id == selected).map(|s| &s.kind) {
            Some(super::SharingKind::Addon { addon, section, addon_name, tree }) => {
                let tree = container(addon_tree(*addon, *section, addon_name, tree)).width(Fill).padding(iced::Padding { right: 12.0, ..Default::default() });
                scrollable(tree).width(Fill).into()
            }
            _ => content,
        };
        column![bar.wrap(), body].spacing(8).into()
    };
    let panel = container(content).style(pane_style(app)).width(Fill).padding([8, 12]);
    let glass: Element<'_, Message> = match app.ports_h {
        Some(h) => panel.height(Length::Fixed(h + app.sharing_tabs_h())).into(),
        None => panel.into(),
    };
    under_glass(app, glass, Anchor::Sharing, None)
}

fn tab_button_style(active: bool) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |theme, status| {
        if let Some(style) = neon::button_style(status, if active { Control::Primary } else { Control::Neutral }) {
            return style;
        }
        if active {
            button::Style {
                background: Some(alpha(primary(), 0.25).into()),
                text_color: text_color(),
                border: iced::Border { radius: radius_button().into(), ..Default::default() },
                ..Default::default()
            }
        } else {
            chip_button_style(theme, status)
        }
    }
}

// The tree is cloned into the widgets so the element can be 'static (outlives the section list it came from).
fn addon_tree(addon: usize, section: usize, addon_name: &str, node: &super::addons::Node) -> Element<'static, Message> {
    use super::addons::Node;
    let act = move |id: &str, value: Option<bool>| Message::AddonAction { addon, section, node: id.to_owned(), value };
    match node {
        Node::Column(children) => {
            column(children.iter().map(|c| addon_tree(addon, section, addon_name, c))).spacing(6).into()
        }
        Node::Row(children) => {
            row(children.iter().map(|c| addon_tree(addon, section, addon_name, c))).spacing(8).align_y(Center).wrap().into()
        }
        Node::Text { text: t, muted: m } => {
            text(t.clone()).size(12).style(colored(if *m { muted() } else { text_color() })).into()
        }
        Node::Status { level, text: t } => {
            let c = match level.as_str() {
                "ok" => success(),
                "warn" => warning(),
                "error" => danger(),
                _ => muted(),
            };
            let dot = container(Space::new().width(8.0).height(8.0)).style(move |_| container::Style {
                background: Some(c.into()),
                border: iced::Border { radius: radius_chip().into(), ..Default::default() },
                ..Default::default()
            });
            if t.is_empty() {
                dot.into()
            } else {
                row![dot, text(t.clone()).size(12).style(colored(c))].spacing(6).align_y(Center).into()
            }
        }
        Node::Toggle { id, label, on, description } => {
            let id = id.clone();
            let mut col = column![checkbox(*on).label(label.clone()).on_toggle(move |v| act(&id, Some(v)))].spacing(2);
            if !description.is_empty() {
                col = col.push(indented(text(description.clone()).size(11).style(colored(muted())).into()));
            }
            col.into()
        }
        Node::Button { id, label, primary: strong, icon } => {
            let glyph = match icon.as_str() {
                "mic" => Some((ICON_MIC, icon_tint())),
                "mic-off" => Some((ICON_MIC_OFF, danger())),
                "headphones" => Some((ICON_HEADPHONES, icon_tint())),
                "headphones-off" => Some((ICON_HEADPHONES_OFF, danger())),
                "join" => Some((ICON_LOGIN, icon_tint())),
                "leave" => Some((ICON_LOGOUT, icon_tint())),
                _ => None,
            };
            let press = act(id, None);
            if let Some((image, color)) = glyph {
                return with_tip_text(icon_button(tinted_glyph(image, 15.0, color), press), label.clone());
            }
            let b = button(text(label.clone()).size(13).font(ui_font())).on_press(press).padding([5, 10]);
            if *strong { b.style(primary_round).id(super::focus_nav::PRIMARY) } else { b.style(chip_button_style) }.into()
        }
        Node::Settings => {
            #[cfg(feature = "addons")]
            return with_tip(
                icon_button(tinted_glyph(ICON_SLIDERS, 15.0, icon_tint()), Message::OpenAddonSettings(addon_name.to_owned())),
                "addons_settings",
            );
            #[cfg(not(feature = "addons"))]
            Space::new().into()
        }
        Node::Chip { text: t } => badge(t),
        Node::Link { text: t, url } => button(text(t.clone()).size(12).style(colored(name_accent())))
            .on_press(Message::OpenLink(url.clone()))
            .style(ghost_button_style)
            .padding(0)
            .into(),
        Node::Progress { fraction, text: t } => {
            let mut col = column![iced::widget::progress_bar(0.0..=1.0, *fraction).girth(6.0)].spacing(2);
            if !t.is_empty() {
                col = col.push(text(t.clone()).size(11).style(colored(muted())));
            }
            col.into()
        }
    }
}

fn offered_ports(app: &App, resized: bool) -> Element<'_, Message> {
    if app.offered.is_empty() {
        let waiting = text(tr("ports_waiting_offer")).size(13).style(colored(muted()));
        // The host withdrew everything for now; what was approved can still be looked at and revoked.
        if app.session_approved.is_empty() {
            return waiting.into();
        }
        return column![waiting, session_approvals_button(app)].spacing(8).into();
    }
    let copied = app.copied_flash.as_deref();
    let strip = ports_strip(
        responsive(move |size| wrap_row(build_offered_cards(app, copied), size.width)),
        if resized { Fill } else { Length::Fixed(PEER_ROWS_H) },
    );
    // The main action first: when the buttons wrap on a narrow window it stays on the first line.
    let mut header = row![].spacing(8).align_y(Center);
    let any_pending = app.offered.values().any(|p| p.state == PortState::Pending);
    // "Active" includes Failed, so Revoke-all also clears a stuck bind-error card.
    let any_active = app
        .offered
        .values()
        .any(|p| matches!(p.state, PortState::Approved | PortState::Ready | PortState::Failed));
    // Counts only ports whose wifi is actually shown (temp ports hidden on Linux), else the button reads "Broadcasting" with no wifi shown.
    let hide_eph = hide_ephemeral_broadcast(app);
    let bcastable_ports: Vec<&OfferedPort> = app
        .offered
        .values()
        .filter(|p| {
            matches!(p.state, PortState::Pending | PortState::Approved | PortState::Ready)
                && !(hide_eph && crate::procscan::is_ephemeral(p.port, p.proto))
        })
        .collect();
    let broadcastable = bcastable_ports.len();
    let all_on = broadcastable > 0 && bcastable_ports.iter().all(|p| p.broadcast);
    let has_fw = app.fw_should_manage();
    if any_pending {
        header =
            header.push(pulse_button(ICON_CHECK, "action_approve_all", Message::ApproveAll, app.pulse_phase));
    } else if any_active {
        header = header.push(action_btn(
            ICON_CLOSE,
            "action_revoke_all",
            Message::RevokeAll,
            danger(),
            Act::Neutral,
        ));
    }
    if broadcastable > 0 {
        let (key, color, tip) = if all_on {
            ("action_broadcast_on", success(), "broadcast_warn")
        } else {
            ("action_broadcast_all", icon_tint(), "tip_peer_broadcast_off")
        };
        header = header.push(with_tip(
            action_btn(ICON_WIFI, key, Message::BroadcastAll, color, Act::Neutral),
            tip,
        ));
    }
    if has_fw {
        header = header.push(with_tip(
            action_btn(ICON_SHIELD, "action_firewall", Message::OpenFirewall, icon_tint(), Act::Neutral),
            "tip_firewall",
        ));
    }
    header = header.push(session_approvals_button(app));
    let mut col = column![
        text(tr("ports_lan_warning")).size(12).style(text::danger),
        text(tr("ports_point_game_here")).size(11).style(colored(muted())),
        header.wrap().vertical_spacing(6),
    ]
    .spacing(6);
    // A huge batch opens a local socket for each, so warn before Approve all (same threshold as the host's sharing warning).
    if app.offered.len() > MANY_PORTS_HINT {
        col = col.push(text(tr("ports_many_warn")).size(11).style(colored(warning())));
    }
    col = col.push(strip);
    if resized {
        col = col.height(Fill);
    }
    col.into()
}

/// Greyed, not hidden, while the setting is off, so the way to turn it on stays findable.
fn session_approvals_button(app: &App) -> Element<'_, Message> {
    let on = app.config.remember_session_approvals;
    let color = if on { icon_tint() } else { muted() };
    let label = tr("action_session_approvals").replace("{n}", &app.session_approved.len().to_string());
    let content = row![
        tinted_glyph(ICON_CHECK, 14.0, color),
        text(label).size(13).font(ui_font()).wrapping(text::Wrapping::None).style(colored(color)),
    ]
    .spacing(7)
    .align_y(Center);
    let b = button(content).style(chip_button_style).padding([5, 12]);
    let b = if on { b.on_press(Message::OpenSessionApprovals) } else { b };
    with_tip(b.into(), if on { "tip_session_approvals" } else { "tip_session_approvals_off" })
}

fn ports_strip<'a>(wrapped: impl Into<Element<'a, Message>>, height: Length) -> Element<'a, Message> {
    scrollable(wrapped.into()).height(height).width(Fill).into()
}

const PORT_CARD_W: f32 = 158.0;
const HOST_ROW_H: f32 = 46.0;
// Must be >= PEER_CARD_H so a full card row shows without the bottom control clipped below the scroll viewport.
const PEER_ROWS_H: f32 = 122.0;
// Uniform peer card height, sized to the tallest state and line-count driven so it never clips per language.
const PEER_CARD_H: f32 = 116.0;
const DETECT_CHIP_ROW_W: f32 = 456.0;

fn port_card<'a>(
    width: f32,
    label: Element<'a, Message>,
    controls: Element<'a, Message>,
) -> Element<'a, Message> {
    // Fixed height with the controls pushed to the bottom (Space fills between), so a one-line card lines up with a taller one.
    container(column![label, Space::new().height(Fill), controls].spacing(6))
        .width(Length::Fixed(width))
        .height(Length::Fixed(PEER_CARD_H))
        .padding([8, 10])
        .style(port_card_style)
        .into()
}

fn port_card_style(_t: &iced::Theme) -> container::Style {
    if let Some(style) = neon::panel(radius_button(), Panel::Inset) {
        return style;
    }
    container::Style {
        background: Some(overlay(0.04).into()),
        border: iced::Border { radius: radius_button().into(), width: 0.0, color: Color::TRANSPARENT },
        ..Default::default()
    }
}

fn port_head(proto: &str, port: &str) -> (f32, Element<'static, Message>) {
    let bold = iced::Font { weight: iced::font::Weight::Bold, ..iced::Font::with_name("DejaVu Sans") };
    let num = {
        // The theme's accent, lifted toward white so it reads on any panel.
        let accent = primary();
        let lifted = Color { r: accent.r + (1.0 - accent.r) * 0.35, g: accent.g + (1.0 - accent.g) * 0.35, b: accent.b + (1.0 - accent.b) * 0.35, a: 1.0 };
        shadowed(port.to_string(), 13.0, lifted, Some(bold))
    };
    let w = text_cols(proto) * 6.0 + 5.0 + text_cols(port) * 8.0;
    let r = row![text(proto.to_string()).size(10).style(colored(muted())), num]
        .spacing(4)
        .align_y(iced::alignment::Vertical::Bottom);
    (w, r.into())
}

fn host_group_card(
    g: PortGroup,
    copied: Option<&str>,
    wildcard: bool,
    broadcast: bool,
) -> (f32, Element<'static, Message>) {
    let proto = g.protos.label().to_uppercase();
    let port = g.port_text();
    let lan = wildcard.then(|| host_broadcast_toggle(g.start, g.end, broadcast));
    let extra = if wildcard { 27.0 } else { 0.0 };
    let port_head = |proto: &str, port: &str| {
        let (w, head) = port_head(proto, port);
        if g.tracked { (w + 18.0, row![tracked_mark(primary()), head].spacing(6).align_y(Center).into()) } else { (w, head) }
    };
    if g.start == g.end {
        let addr = format!("{}:{}", g.host, g.start);
        let is_copied = copied == Some(addr.as_str());
        let (head_w, head) = port_head(&proto, &port);
        let w = head_w.max(sub_width(&g.host)) + 34.0 + extra;
        let mut r = row![
            column![head, text(g.host.clone()).size(10).style(colored(muted()))].spacing(1),
            copy_button(Message::CopyLocal(addr), is_copied),
        ]
        .spacing(6)
        .align_y(Center);
        if let Some(lan) = lan {
            r = r.push(lan);
        }
        let card = container(r).padding([5, 10]).style(port_card_style).into();
        (w, card)
    } else {
        let count = (g.end as usize - g.start as usize + 1) * g.protos.protos().len();
        let count_text = tr("ports_group_count").replace("{n}", &count.to_string());
        let sub = format!("{}  ({count_text})", g.host);
        let (head_w, head) = port_head(&proto, &port);
        let w = head_w.max(sub_width(&sub)) + 20.0 + extra;
        let info = column![head, text(sub).size(10).style(colored(muted()))].spacing(1);
        let card = if let Some(lan) = lan {
            container(row![info, lan].spacing(6).align_y(Center))
        } else {
            container(info)
        }
        .padding([5, 10])
        .style(port_card_style)
        .into();
        (w, card)
    }
}

/// Marks a port that tracking added, with the same icon as the Track switch. White on a filled chip.
fn tracked_mark(color: Color) -> Element<'static, Message> {
    with_tip(tinted_glyph(ICON_TRACK, 12.0, color), "port_tracked_tip")
}

fn host_broadcast_toggle(start: u16, end: u16, on: bool) -> Element<'static, Message> {
    let color = if on { success() } else { muted() };
    let tip = if on { "tip_broadcast_on" } else { "tip_broadcast_off" };
    with_tip(
        button(tinted_glyph(ICON_WIFI, 15.0, color))
            .on_press(Message::ToggleHostBroadcast(start, end))
            .style(icon_button_style)
            .padding(4)
            .into(),
        tip,
    )
}

fn host_shared_cards<'a>(app: &'a App, copied: Option<&'a str>) -> Vec<(f32, Element<'a, Message>)> {
    let (ephemeral, main): (Vec<&HostPort>, Vec<&HostPort>) = app
        .shown_host_ports()
        .iter()
        .partition(|p| crate::procscan::is_ephemeral(p.port, p.proto));
    let hide_eph = hide_ephemeral_broadcast(app);
    let mut cards: Vec<(f32, Element<'a, Message>)> = Vec::new();
    for g in collapse_host_ports(main.iter().copied()) {
        let (wild, bcast) = (wildcard_of(app, &g), broadcast_of(app, &g));
        cards.push(host_group_card(g, copied, wild, bcast));
    }
    let mut order: Vec<&str> = Vec::new();
    let mut by_label: std::collections::HashMap<&str, Vec<&HostPort>> = std::collections::HashMap::new();
    for p in &ephemeral {
        let label = p.label.as_str();
        if !by_label.contains_key(label) {
            order.push(label);
        }
        by_label.entry(label).or_default().push(*p);
    }
    for label in order {
        let ports = &by_label[label];
        let collapsible = !label.is_empty() && ports.len() >= 3;
        let expanded = collapsible && app.expanded_processes.contains(label);
        if collapsible {
            cards.push(host_ephemeral_card(app, label, ports, hide_eph));
        }
        if !collapsible || expanded {
            for g in collapse_host_ports(ports.iter().copied()) {
                let (wild, bcast) = if hide_eph {
                    (false, false)
                } else {
                    (wildcard_of(app, &g), broadcast_of(app, &g))
                };
                cards.push(host_group_card(g, copied, wild, bcast));
            }
        }
    }
    cards
}

// Broadcastable if ANY of the group's ports is on 0.0.0.0 (not ALL), so a mixed TCP+UDP card still shows the toggle; it only ever moves the wildcard ports.
fn wildcard_of(app: &App, g: &PortGroup) -> bool {
    let protos = g.protos.protos();
    app.shown_host_ports().iter().any(|p| {
        p.port >= g.start && p.port <= g.end && protos.contains(&p.proto) && app.shown_host_wildcard().contains(&(p.proto, p.port))
    })
}

fn broadcast_of(app: &App, g: &PortGroup) -> bool {
    let protos = g.protos.protos();
    let wild: Vec<(PortProto, u16)> = app
        .shown_host_ports()
        .iter()
        .filter(|p| {
            p.port >= g.start && p.port <= g.end && protos.contains(&p.proto) && app.shown_host_wildcard().contains(&(p.proto, p.port))
        })
        .map(|p| (p.proto, p.port))
        .collect();
    !wild.is_empty() && wild.iter().all(|k| app.shown_host_broadcast().contains(k))
}

fn host_ephemeral_card<'a>(
    app: &'a App,
    label: &'a str,
    ports: &[&'a HostPort],
    hide_bcast: bool,
) -> (f32, Element<'a, Message>) {
    let bold = iced::Font { weight: iced::font::Weight::Bold, ..iced::Font::with_name("DejaVu Sans") };
    let expanded = app.expanded_processes.contains(label);
    let sub = tr("ports_group_count").replace("{n}", &ports.len().to_string());
    let wild: Vec<(PortProto, u16)> = if hide_bcast {
        Vec::new()
    } else {
        ports
            .iter()
            .filter(|p| app.shown_host_wildcard().contains(&(p.proto, p.port)))
            .map(|p| (p.proto, p.port))
            .collect()
    };
    let extra = if wild.is_empty() { 0.0 } else { 27.0 };
    let w = chip_width(label).max(sub_width(&sub)) + 14.0 + extra;
    // The whole card is a button (lights up on hover to show it expands); the inner wifi button captures its own clicks, so only the rest toggles.
    let name = text(label.to_string()).size(13).font(bold);
    let name = if expanded { name.style(colored(success())) } else { name };
    let mut r = row![column![name, text(sub).size(10).style(colored(muted()))].spacing(1)]
        .spacing(6)
        .align_y(Center);
    if !wild.is_empty() {
        let on = wild.iter().all(|k| app.shown_host_broadcast().contains(k));
        let color = if on { success() } else { muted() };
        let tip = if on { "tip_broadcast_on" } else { "tip_broadcast_off" };
        r = r.push(with_tip(
            button(tinted_glyph(ICON_WIFI, 15.0, color))
                .on_press(Message::BroadcastHostProcessToggle(label.to_string()))
                .style(icon_button_style)
                .padding(4)
                .into(),
            tip,
        ));
    }
    let card = button(r)
        .padding([5, 10])
        .on_press(Message::ToggleProcessCollapse(label.to_string()))
        .style(process_button_style);
    (w, card.into())
}

fn peer_port_card<'a>(
    p: &'a OfferedPort,
    copied: Option<&str>,
    lan: &[String],
    hide_bcast: bool,
) -> (f32, Element<'a, Message>) {
    let (proto, port) = (p.proto, p.port);
    let controls: Element<'a, Message> = match &p.state {
        PortState::Pending => {
            let actions = row![
                with_tip(action_btn(ICON_PENCIL, "action_remap", Message::OpenRemap(proto, port), icon_tint(), Act::Neutral), "tip_remap"),
                with_tip(action_btn(ICON_CHECK, "action_approve", Message::Approve(proto, port), success(), Act::Neutral), "tip_approve"),
            ]
            .spacing(6)
            .align_y(Center);
            if p.remap_input.is_empty() {
                actions.into()
            } else {
                column![
                    text(tr("port_remapped_to").replace("{port}", &p.remap_input))
                        .size(12)
                        .style(text::success),
                    actions,
                ]
                .spacing(4)
                .into()
            }
        }
        PortState::Approved => row![
            text(tr("port_approved")).size(12).style(colored(muted())),
            revoke_button(proto, port),
        ]
        .spacing(6)
        .align_y(Center)
        .into(),
        PortState::Rejected => text(tr("port_rejected")).size(12).style(text::danger).into(),
        PortState::Ready => row![
            with_tip(action_btn(ICON_PENCIL, "action_remap", Message::OpenRemap(proto, port), icon_tint(), Act::Neutral), "tip_remap"),
            revoke_button(proto, port),
        ]
        .spacing(6)
        .align_y(Center)
        .into(),
        PortState::Failed => column![
            text(&p.reason).size(11).style(text::danger),
            row![
                text_input(tr("ports_remap_any"), &p.remap_input).style(round_input_style)
                    .on_input(move |v| Message::PortRemapChanged(proto, port, v))
                    .on_submit(Message::RetryPort(proto, port))
                    .width(Length::Fixed(112.0)),
                action_btn(ICON_ROTATE_CW, "action_use_port", Message::RetryPort(proto, port), icon_tint(), Act::Neutral),
                revoke_button(proto, port),
            ]
            .spacing(4)
            .align_y(Center),
        ]
        .spacing(4)
        .into(),
    };
    // LAN toggle sits inline, not stacked below: the card has a fixed height and a Ready head is already three lines, so an extra row overflowed and clipped the icon (why it was invisible).
    // RULE: never silently hide a control the user could unlock. A port that cannot broadcast now (a temp port the firewall skips) shows the wifi greyed with a hover saying how, not a blank.
    let controls: Element<'a, Message> =
        if matches!(p.state, PortState::Pending | PortState::Approved | PortState::Ready) {
            let toggle = if hide_bcast { broadcast_toggle_disabled() } else { broadcast_toggle(p) };
            row![controls, toggle].spacing(8).align_y(Center).into()
        } else {
            controls
        };
    let bold = iced::Font { weight: iced::font::Weight::Bold, ..iced::Font::with_name("DejaVu Sans") };
    let mut head = column![row![
        text(proto_upper(proto)).size(13).font(bold),
        text(format!(" {port}")).size(13),
    ]
    .align_y(Center)]
    .spacing(2);
    if !p.label.is_empty() {
        head = head.push(text(&p.label).size(11).style(colored(muted())));
    }
    if p.state == PortState::Ready {
        // A 0.0.0.0 bind is not connectable as-is, so show a real LAN address and an "addresses" button listing every one it answers on.
        let local = p.local.clone().unwrap_or_default();
        let shown = display_local(&local, lan);
        let is_copied = copied == Some(shown.as_str());
        let mut addr = row![
            text(shown.clone()).size(12).style(text::success),
            copy_button(Message::CopyLocal(shown), is_copied),
        ]
        .spacing(6)
        .align_y(Center);
        if is_wildcard_local(&local) {
            addr = addr.push(action_btn(
                ICON_LIST,
                "action_all_addrs",
                Message::ShowAddresses(local),
                icon_tint(),
                Act::Neutral,
            ));
        }
        head = head.push(addr);
    }
    let mut head_px = label_px(&format!("{} {}", proto_upper(proto), port));
    if !p.label.is_empty() {
        head_px = head_px.max(label_px(&p.label));
    }
    if p.state == PortState::Ready {
        let local = p.local.as_deref().unwrap_or("");
        let mut addr = label_px(&display_local(local, lan)) + 6.0 + 34.0;
        if is_wildcard_local(local) {
            addr += 6.0 + action_px("action_all_addrs");
        }
        head_px = head_px.max(addr);
    }
    let controls_px = match &p.state {
        PortState::Pending => {
            let btns = action_px("action_remap") + 6.0 + action_px("action_approve");
            if p.remap_input.is_empty() {
                btns
            } else {
                btns.max(label_px(&tr("port_remapped_to").replace("{port}", &p.remap_input)))
            }
        }
        PortState::Approved => label_px(tr("port_approved")) + 6.0 + action_px("action_revoke"),
        PortState::Rejected => label_px(tr("port_rejected")),
        PortState::Ready => action_px("action_remap") + 6.0 + action_px("action_revoke"),
        PortState::Failed => {
            let ctl = 112.0
                + 6.0
                + action_px("action_use_port")
                + 6.0
                + action_px("action_revoke");
            label_px(&p.reason).max(ctl)
        }
    };
    // Reserve room for the inline wifi toggle (icon + its gap) so the wider control row never clips.
    // The toggle now shows for every offerable state (enabled, or greyed with a "how to enable"
    // hover), so reserve the width whenever the state carries it.
    let toggle_px =
        if matches!(p.state, PortState::Pending | PortState::Approved | PortState::Ready) {
            8.0 + 26.0
        } else {
            0.0
        };
    let w = (head_px.max(controls_px + toggle_px) + 20.0).max(PORT_CARD_W);
    (w, port_card(w, head.into(), controls))
}

/// When the firewall is managed and "do not open the firewall for temporary ports" is on, the
/// broadcast (wifi) toggle is hidden for those ports too: broadcasting one would ask to open a
/// firewall we were told to skip, which is confusing. When the firewall is not managed (Windows by
/// default, or a Linux box that filters nothing) there is no prompt to avoid, so the toggle shows.
fn hide_ephemeral_broadcast(app: &App) -> bool {
    app.fw_skip_ephemeral()
}

// offered is a BTreeMap, so values() is already sorted by (proto, port), which the run detection relies on.
fn build_offered_cards<'a>(app: &'a App, copied: Option<&'a str>) -> Vec<(f32, Element<'a, Message>)> {
    let hide_eph = hide_ephemeral_broadcast(app);
    let is_fold_eph = |p: &OfferedPort| {
        crate::procscan::is_ephemeral(p.port, p.proto)
            && matches!(p.state, PortState::Pending | PortState::Approved | PortState::Ready)
    };
    let non_eph: Vec<&OfferedPort> = app.offered.values().filter(|p| !is_fold_eph(p)).collect();
    let mut cards: Vec<(f32, Element<'a, Message>)> = Vec::new();
    push_offered_range(&non_eph, copied, app, false, &mut cards);
    let mut order: Vec<&str> = Vec::new();
    let mut by_label: std::collections::HashMap<&str, Vec<&OfferedPort>> = std::collections::HashMap::new();
    for p in app.offered.values().filter(|p| is_fold_eph(p)) {
        let label = p.label.as_str();
        if !by_label.contains_key(label) {
            order.push(label);
        }
        by_label.entry(label).or_default().push(p);
    }
    for label in order {
        let ports = &by_label[label];
        let collapsible = !label.is_empty() && ports.len() >= 3;
        let expanded = collapsible && app.expanded_processes.contains(label);
        if collapsible {
            cards.push(offered_ephemeral_card(app, label, ports, hide_eph));
        }
        if !collapsible || expanded {
            push_offered_range(ports, copied, app, hide_eph, &mut cards);
        }
    }
    cards
}

fn push_offered_range<'a>(
    ports: &[&'a OfferedPort],
    copied: Option<&str>,
    app: &'a App,
    hide_bcast: bool,
    cards: &mut Vec<(f32, Element<'a, Message>)>,
) {
    let lan = &app.lan_ips;
    let mut i = 0;
    while i < ports.len() {
        let p = ports[i];
        if !matches!(p.state, PortState::Pending | PortState::Ready) {
            cards.push(peer_port_card(p, copied, lan, hide_bcast));
            i += 1;
            continue;
        }
        let mut j = i + 1;
        while j < ports.len()
            && ports[j].proto == p.proto
            && ports[j].state == p.state
            && ports[j - 1].port.checked_add(1) == Some(ports[j].port)
        {
            j += 1;
        }
        let (start, end, count) = (p.port, ports[j - 1].port, j - i);
        if count == 1 {
            cards.push(peer_port_card(p, copied, lan, hide_bcast));
        } else if app.expanded_ports.contains(&(p.proto, start)) {
            cards.push(collapse_chip(p.proto, start, end));
            for &member in &ports[i..j] {
                cards.push(peer_port_card(member, copied, lan, hide_bcast));
            }
        } else {
            let all_broadcast = ports[i..j].iter().all(|p| p.broadcast);
            cards.push(group_card(p.proto, start, end, &p.state, count, all_broadcast, hide_bcast));
        }
        i = j;
    }
}

fn offered_ephemeral_card<'a>(
    app: &'a App,
    label: &'a str,
    ports: &[&'a OfferedPort],
    hide_bcast: bool,
) -> (f32, Element<'a, Message>) {
    let bold = iced::Font { weight: iced::font::Weight::Bold, ..iced::Font::with_name("DejaVu Sans") };
    let expanded = app.expanded_processes.contains(label);
    let count = ports.len();
    let any_pending = ports.iter().any(|p| p.state == PortState::Pending);
    let expand_key = if expanded { "action_collapse" } else { "action_expand" };
    let expand = button(text(tr(expand_key)).size(12))
        .on_press(Message::ToggleProcessCollapse(label.to_string()))
        .style(chip_button_style);
    // Greyed when disabled, never hidden (the RULE in peer_port_card).
    let wifi: Element<'a, Message> = if hide_bcast {
        broadcast_toggle_disabled()
    } else {
        let all_bcast = ports.iter().all(|p| p.broadcast);
        let color = if all_bcast { success() } else { icon_tint() };
        with_tip(
            button(tinted_glyph(ICON_WIFI, 16.0, color))
                .on_press(Message::BroadcastProcessToggle(label.to_string()))
                .style(icon_button_style)
                .padding(4)
                .into(),
            if all_bcast { "tip_peer_broadcast_on" } else { "tip_peer_broadcast_off" },
        )
    };
    let mut controls = row![].spacing(6).align_y(Center);
    let mut ctl_px = 0.0;
    if any_pending {
        controls = controls.push(action_btn(
            ICON_CHECK,
            "action_approve_all",
            Message::ApproveProcess(label.to_string()),
            success(),
            Act::Neutral,
        ));
        ctl_px += action_px("action_approve_all") + 6.0;
    }
    controls = controls.push(wifi);
    ctl_px += 26.0 + 6.0;
    controls = controls.push(expand);
    ctl_px += button_px(tr(expand_key));
    let subtitle = tr("ports_group_count").replace("{n}", &count.to_string());
    let head = column![
        text(label.to_string()).size(13).font(bold),
        text(subtitle).size(11).style(colored(muted())),
    ]
    .spacing(2);
    let w = (label_px(label).max(ctl_px) + 20.0).max(PORT_CARD_W);
    (w, port_card(w, head.into(), controls.into()))
}

fn group_card<'a>(
    proto: PortProto,
    start: u16,
    end: u16,
    state: &PortState,
    count: usize,
    all_broadcast: bool,
    hide_bcast: bool,
) -> (f32, Element<'a, Message>) {
    let title = format!("{} {}-{}", proto_str(proto), start, end);
    let expand = button(text(tr("action_expand")).size(12))
        .on_press(Message::ToggleExpandGroup { proto, start })
        .style(chip_button_style);
    // Greyed (not hidden) when the firewall skips the ports (the RULE in peer_port_card).
    let wifi: Element<'a, Message> = if hide_bcast {
        broadcast_toggle_disabled()
    } else {
        let color = if all_broadcast { success() } else { icon_tint() };
        with_tip(
            button(tinted_glyph(ICON_WIFI, 16.0, color))
                .on_press(Message::BroadcastGroup { proto, start, end })
                .style(icon_button_style)
                .padding(4)
                .into(),
            if all_broadcast { "tip_peer_broadcast_on" } else { "tip_peer_broadcast_off" },
        )
    };
    let ready_label = tr("ports_group_ready").replace("{n}", &count.to_string());
    let mut controls_row = row![].spacing(6).align_y(Center);
    let mut ctl_px = 0.0;
    match state {
        PortState::Pending => {
            controls_row = controls_row.push(action_btn(
                ICON_CHECK,
                "action_approve_all",
                Message::ApproveGroup { proto, start, end },
                success(),
                Act::Neutral,
            ));
            ctl_px += action_px("action_approve_all") + 6.0;
        }
        _ => {
            controls_row = controls_row.push(text(ready_label.clone()).size(12).style(text::success));
            ctl_px += label_px(&ready_label) + 6.0;
        }
    }
    controls_row = controls_row.push(wifi);
    ctl_px += 26.0 + 6.0;
    controls_row = controls_row.push(expand);
    ctl_px += button_px(tr("action_expand"));
    let controls: Element<'a, Message> = controls_row.into();
    let subtitle = tr("ports_group_count").replace("{n}", &count.to_string());
    let label = column![text(title.clone()).size(13), text(subtitle).size(11).style(colored(muted()))]
        .spacing(2);
    let w = (label_px(&title).max(ctl_px) + 20.0).max(PORT_CARD_W);
    (w, port_card(w, label.into(), controls))
}

fn collapse_chip<'a>(proto: PortProto, start: u16, end: u16) -> (f32, Element<'a, Message>) {
    let title = format!("{} {}-{}", proto_str(proto), start, end);
    let collapse = button(text(tr("action_collapse")).size(12))
        .on_press(Message::ToggleExpandGroup { proto, start })
        .style(chip_button_style);
    let w = (label_px(&title).max(button_px(tr("action_collapse"))) + 20.0).max(PORT_CARD_W);
    (w, port_card(w, text(title).size(13).into(), collapse.into()))
}

fn revoke_button<'a>(proto: PortProto, port: u16) -> Element<'a, Message> {
    with_tip(
        action_btn(ICON_CLOSE, "action_revoke", Message::Revoke(proto, port), danger(), Act::Neutral),
        "tip_revoke",
    )
}

fn addresses_card(app: &App) -> Element<'_, Message> {
    let local = app.addresses_target.as_deref().unwrap_or("");
    let copied = app.copied_flash.as_deref();
    let mut list = column![].spacing(8);
    for a in all_local_addrs(local, &app.lan_ips) {
        let is_copied = copied == Some(a.as_str());
        list = list.push(
            row![
                text(a.clone()).size(13),
                Space::new().width(Fill),
                copy_button(Message::CopyLocal(a), is_copied),
            ]
            .spacing(8)
            .align_y(Center),
        );
    }
    let body = column![text(tr("addresses_hint")).size(12).style(colored(muted())), list].spacing(12);
    card(tr("addresses_title"), body)
}

fn remap_card(app: &App) -> Element<'_, Message> {
    let (proto, port) = app.remap_target.unwrap_or((PortProto::Tcp, 0));
    let row = app.offered.get(&(proto, port));
    let label = row
        .map(|r| format!("{}/{} {}", proto_str(r.proto), r.port, r.label))
        .unwrap_or_default();
    let input_val = row.map(|r| r.remap_input.as_str()).unwrap_or("");
    let is_pending = row.map(|r| r.state == PortState::Pending).unwrap_or(false);
    // Bind options are built once when the modal opens (OpenRemap), so this render does not enumerate interfaces again.
    let bind_default = tr("remap_bind_default").to_string();
    let bind_selected =
        row.map(|r| if r.remap_bind.is_empty() { bind_default.clone() } else { r.remap_bind.clone() });
    let bind_pick = pick_list(app.remap_bind_opts.as_slice(), bind_selected, move |v| {
        Message::PortRemapBindChanged(proto, port, v)
    }).style(round_pick_style).padding([6, 10])
    .width(Fill);
    let bind_row: Element<'_, Message> =
        row![text(tr("remap_bind_label")).size(13).width(Length::Fixed(form_label_w())), bind_pick].spacing(8).align_y(Center).into();
    // The "any free port" hint applies only to rebinding a live port; a pending port is not bound yet, so blank keeps the offered port.
    let bind_row = if is_pending { bind_row } else { settings_item(app, bind_row, "remap_hint") };
    let mut body = column![
        text(label).size(14),
        text_input(tr("remap_placeholder"), input_val).style(round_input_style)
            .on_input(move |v| Message::PortRemapChanged(proto, port, v))
            .on_submit(Message::ConfirmRemap)
            .width(Fill),
        bind_row,
    ]
    .spacing(12);
    body = body.push(row![
        Space::new().width(Fill),
        button(text(tr("action_remap"))).on_press(Message::ConfirmRemap).style(primary_round).id(super::focus_nav::PRIMARY),
    ]);
    card(tr("card_remap"), body)
}

// ---- popups ----

fn manual_port_row(app: &App) -> Element<'_, Message> {
    let proto = pick_list(
        [
            ProtoPick(ProtoChoice::Tcp),
            ProtoPick(ProtoChoice::Udp),
            ProtoPick(ProtoChoice::Both),
        ],
        Some(ProtoPick(app.new_proto)),
        |p| Message::NewProtoChanged(p.0),
    ).style(round_pick_style).padding([6, 10])
    .width(Length::Fixed(110.0));
    let host_selection = (!app.new_host.is_empty()).then_some(&app.new_host);
    let host = combo_box(&app.host_combo, "127.0.0.1", host_selection, Message::NewHostChanged).input_style(round_input_style).padding([6, 10])
        .on_input(Message::NewHostChanged)
        .on_close(Message::ResolveNewHost)
        .width(Fill);
    // Field labels so it is obvious which box is which: people paste a friend's IP into the address box, thinking it is a VPN.
    let labels = row![
        text(tr("manual_label_proto")).size(10).style(colored(muted())).width(Length::Fixed(110.0)),
        text(tr("manual_label_address")).size(10).style(colored(muted())).width(Fill),
        text(tr("manual_label_port")).size(10).style(colored(muted())).width(Length::Fixed(110.0)),
    ]
    .spacing(6);
    let entry = row![
        proto,
        host,
        text_input(tr("placeholder_port"), &app.new_port).style(round_input_style)
            .on_input(Message::NewPortChanged)
            .on_submit(Message::AddPort)
            .width(Length::Fixed(110.0)),
        action_btn(ICON_PLUS, "action_add", Message::AddPort, icon_tint(), Act::Primary),
    ]
    .spacing(6)
    .align_y(Center);
    // Remap is single-port only, so the toggle is disabled (with a hint) when the port field holds a range/list, rather than silently no-opping. Blank offer means "same port".
    let is_range = app.new_port.contains(['-', ',']);
    let mut check = checkbox(app.new_remap).label(tr("manual_remap"));
    if !is_range {
        check = check.on_toggle(Message::NewRemapToggled);
    }
    let mut remap = column![check].spacing(4);
    if is_range && !app.new_remap {
        remap = remap.push(text(tr("manual_remap_range")).size(11).style(colored(muted())));
    }
    if app.new_remap {
        remap = remap
            .push(settings_item(
                app,
                row![
                    text(tr("manual_offer_label")).size(11).style(colored(muted())),
                    text_input(&app.new_port, &app.new_offer)
                        .style(round_input_style)
                        .on_input(Message::NewOfferChanged)
                        .on_submit(Message::AddPort)
                        .width(Length::Fixed(110.0)),
                ]
                .spacing(6)
                .align_y(Center)
                .into(),
                "manual_remap_hint",
            ));
    }
    column![
        text(tr("manual_ports_intro")).size(11).style(colored(muted())),
        labels,
        settings_item(app, entry.into(), "manual_ports_hint"),
        remap,
    ]
    .spacing(4)
    .into()
}

// Auto-approve allow-list editor; empty list = approve all.
fn allow_list_editor(app: &App) -> Element<'_, Message> {
    let proto = pick_list(
        [ProtoPick(ProtoChoice::Tcp), ProtoPick(ProtoChoice::Udp), ProtoPick(ProtoChoice::Both)],
        Some(ProtoPick(app.new_allow_proto)),
        |p| Message::AllowProtoChanged(p.0),
    ).style(round_pick_style).padding([6, 10])
    .width(Length::Fixed(110.0));
    let entry = row![
        proto,
        text_input(tr("placeholder_port"), &app.new_allow_port).style(round_input_style)
            .on_input(Message::AllowPortChanged)
            .on_submit(Message::AddAllowPort)
            .width(Fill),
        action_btn(ICON_PLUS, "action_add", Message::AddAllowPort, icon_tint(), Act::Primary),
    ]
    .spacing(6)
    .align_y(Center);
    // Reuse the staged-ports fold by faking loopback HostPorts (127.0.0.1 makes the label omit the host); clicking a chip clears the whole range.
    let as_ports: Vec<HostPort> = app
        .config
        .auto_approve_ports
        .iter()
        .map(|s| HostPort {
            proto: if s.proto == "udp" { PortProto::Udp } else { PortProto::Tcp },
            host: "127.0.0.1".to_string(),
            port: s.port,
            offer: s.port,
            label: String::new(),
            tracked: false,
            source: String::new(),
        })
        .collect();
    let chips: Vec<(f32, Element<'_, Message>)> = collapse_host_ports(as_ports.iter())
        .into_iter()
        .map(|g| {
            let label = format!("{}  \u{00d7}", g.label());
            let w = chip_width(&label);
            let chip: Element<'_, Message> = button(text(label).size(12))
                .on_press(Message::RemoveAllowGroup { protos: g.protos, start: g.start, end: g.end })
                .style(primary_round)
                .into();
            (w, chip)
        })
        .collect();
    let hint = if app.config.auto_approve_ports.is_empty() {
        tr("settings_allow_empty")
    } else {
        tr("settings_allow_hint")
    };
    // Height-capped scroll: an allow-list of many non-contiguous ports scrolls here
    // instead of pushing the rest of Settings down.
    let total: f32 = chips.iter().map(|(w, _)| w + 6.0).sum();
    let rows = (total / DETECT_CHIP_ROW_W).ceil().clamp(1.0, STAGED_MAX_ROWS);
    let list = scrollable(wrap_row(chips, DETECT_CHIP_ROW_W))
        .width(Fill)
        .height(Length::Fixed(rows * STAGED_CHIP_ROW_H));
    column![
        text(tr("settings_allow_label")).size(12),
        settings_item(app, entry.into(), "manual_ports_hint"),
        list,
        text(hint).size(11).style(colored(muted())),
    ]
    .spacing(6)
    .into()
}

fn port_in_detect_view(app: &App, hp: &HostPort) -> bool {
    let hide = app.config.hide_known_apps;
    app.detected.iter().any(|proc| {
        // Only a known app's whole card is hidden by "show background"; do not re-apply a per-port background test here (it counted shown ports as hidden and duplicated them into "Ports to share").
        if crate::procscan::is_known_app(&proc.name) && hide {
            return false;
        }
        proc.ports.iter().any(|port| {
            port.proto == hp.proto
                && port.port == hp.port
                && reachable_host(port.ip, &app.new_host, &app.lan_ips) == hp.host
        })
    })
}

fn has_unlisted_ports(app: &App) -> bool {
    app.host_ports.iter().any(|p| !port_in_detect_view(app, p))
}

fn proto_upper(p: PortProto) -> &'static str {
    match p {
        PortProto::Tcp => "TCP",
        PortProto::Udp => "UDP",
    }
}

fn display_local(local: &str, lan: &[String]) -> String {
    match local.parse::<std::net::SocketAddr>() {
        Ok(addr) if addr.ip().is_unspecified() => {
            let ip = lan.first().map(String::as_str).unwrap_or("127.0.0.1");
            format!("{ip}:{}", addr.port())
        }
        _ => local.to_string(),
    }
}

fn is_wildcard_local(local: &str) -> bool {
    local.parse::<std::net::SocketAddr>().map(|a| a.ip().is_unspecified()).unwrap_or(false)
}

fn all_local_addrs(local: &str, lan: &[String]) -> Vec<String> {
    match local.parse::<std::net::SocketAddr>() {
        Ok(addr) if addr.ip().is_unspecified() => {
            let port = addr.port();
            let mut out = vec![format!("127.0.0.1:{port}")];
            out.extend(lan.iter().map(|ip| format!("{ip}:{port}")));
            out
        }
        _ => vec![local.to_string()],
    }
}

// Source-engine dedicated server + LAN browser ports; the loopback heads-up and broadcast suggestion key off this, so other UDP ports are left alone.
const SOURCE_UDP_PORTS: std::ops::RangeInclusive<u16> = 27015..=27020;

// A Source UDP game port on a loopback backend: Source drops loopback unless net_usesocketsforloopback 1, so this drives a heads-up. Restricted to the Source range so unrelated UDP games do not trip it.
fn has_udp_loopback_backend(app: &App) -> bool {
    app.host_ports.iter().any(|hp| {
        hp.proto == PortProto::Udp
            && SOURCE_UDP_PORTS.contains(&hp.port)
            && hp.host.parse::<std::net::IpAddr>().map(|a| a.is_loopback()).unwrap_or(false)
    })
}

#[derive(Clone, Copy)]
enum Act {
    Primary,
    Neutral,
    Danger,
}

fn action_px(label_key: &'static str) -> f32 {
    button_px(tr(label_key)) + 22.0
}

fn action_btn(
    icon: &'static [u8],
    label_key: &'static str,
    msg: Message,
    color: Color,
    kind: Act,
) -> Element<'static, Message> {
    let content = match kind {
        Act::Primary => Color::WHITE,
        Act::Danger => danger(),
        Act::Neutral => color,
    };
    let style = move |t: &iced::Theme, s: iced::widget::button::Status| match kind {
        Act::Primary => primary_round(t, s),
        Act::Neutral | Act::Danger => chip_button_style(t, s),
    };
    button(
        row![
            tinted_glyph(icon, 14.0, content),
            text(tr(label_key))
                .size(13)
                .font(ui_font())
                .wrapping(text::Wrapping::None)
                .style(colored(content)),
        ]
        .spacing(7)
        .align_y(Center),
    )
    .on_press(msg)
    .style(style)
    .padding([5, 12])
    .into()
}

fn with_tip_text<'a>(el: Element<'a, Message>, tip: String) -> Element<'a, Message> {
    tooltip(el, container(text(tip).size(11)).padding(8).max_width(280).style(tip_style), tooltip::Position::Top).gap(4).into()
}

fn with_tip_opt<'a>(el: Element<'a, Message>, tip: Option<&'static str>) -> Element<'a, Message> {
    match tip {
        Some(tip) => with_tip(el, tip),
        None => el,
    }
}

fn with_tip<'a>(el: Element<'a, Message>, tip: &'static str) -> Element<'a, Message> {
    tooltip(
        el,
        container(text(tr(tip)).size(11)).padding(8).max_width(280).style(tip_style),
        tooltip::Position::Top,
    )
    .gap(4)
    .into()
}

/// The header sits at the window's top edge, so its tips open below it.
fn with_tip_below<'a>(el: Element<'a, Message>, tip: &'static str) -> Element<'a, Message> {
    tooltip(
        el,
        container(text(tr(tip)).size(11)).padding(8).max_width(280).style(tip_style),
        tooltip::Position::Bottom,
    )
    .gap(4)
    .into()
}

fn pulse_button(
    icon: &'static [u8],
    label_key: &'static str,
    msg: Message,
    phase: f32,
) -> Element<'static, Message> {
    let glow = 0.5 + 0.5 * (phase * std::f32::consts::TAU).sin();
    let style = move |t: &iced::Theme, s: button::Status| {
        neon::button_style(s, Control::Primary).unwrap_or_else(|| button::Style {
            border: iced::Border {
                radius: radius_button().into(),
                width: 2.0,
                color: alpha(name_accent(), 0.20 + 0.6 * glow),
            },
            ..button::primary(t, s)
        })
    };
    button(
        row![
            tinted_glyph(icon, 14.0, Color::WHITE),
            text(tr(label_key))
                .size(13)
                .font(ui_font())
                .wrapping(text::Wrapping::None)
                .style(colored(Color::WHITE)),
        ]
        .spacing(7)
        .align_y(Center),
    )
    .on_press(msg)
    .style(style)
    .padding([5, 12])
    .into()
}

// Greyed, inert wifi shown instead of hiding the toggle when a port cannot broadcast now (the RULE); a container, not a button, so it still shows its tooltip.
fn broadcast_toggle_disabled<'a>() -> Element<'a, Message> {
    with_tip(
        container(tinted_glyph(ICON_WIFI, 16.0, muted())).padding(4).into(),
        "tip_broadcast_unavailable",
    )
}

fn broadcast_toggle(p: &OfferedPort) -> Element<'_, Message> {
    // On binds the port to 0.0.0.0 so the game's LAN-discovery query is caught and the server shows in its LAN browser.
    let color = if p.broadcast { success() } else { icon_tint() };
    let icon = button(tinted_glyph(ICON_WIFI, 16.0, color))
        .on_press(Message::ToggleBroadcast(p.proto, p.port))
        .style(icon_button_style)
        .padding(4);
    tooltip(
        icon,
        container(text(tr("broadcast_help")).size(11))
            .padding(8)
            .max_width(260)
            .style(tip_style),
        tooltip::Position::Top,
    )
    .gap(4)
    .into()
}

fn tip_style(t: &iced::Theme) -> container::Style {
    if let Some(style) = neon::panel(radius_control(), Panel::Inset) {
        return style;
    }
    let pal = t.extended_palette();
    container::Style {
        background: Some(pal.background.weak.color.into()),
        text_color: Some(pal.background.weak.text),
        border: iced::Border {
            radius: radius_control().into(),
            width: 1.0,
            color: pal.background.strong.color,
        },
        ..Default::default()
    }
}

#[derive(Clone)]
struct PortGroup {
    host: String,
    protos: ProtoChoice,
    start: u16,
    end: u16,
    /// Remapped offer port, when it differs from the backend port. Only ever set on a single-port group (remapped ports never merge into a range).
    offer: Option<u16>,
    tracked: bool,
}

impl PortGroup {
    fn port_text(&self) -> String {
        match self.offer {
            Some(offer) => format!("{} -> {offer}", self.start),
            None if self.start == self.end => self.start.to_string(),
            None => format!("{}-{}", self.start, self.end),
        }
    }

    fn label(&self) -> String {
        format!("{} {}:{}", self.protos.label(), self.host, self.port_text())
    }
}

fn collapse_host_ports<'a>(ports: impl Iterator<Item = &'a HostPort>) -> Vec<PortGroup> {
    use std::collections::BTreeMap;
    let protos_of = |tcp: bool, udp: bool| match (tcp, udp) {
        (true, true) => Some(ProtoChoice::Both),
        (true, false) => Some(ProtoChoice::Tcp),
        (false, true) => Some(ProtoChoice::Udp),
        (false, false) => None,
    };
    // Plain ports (offer == port) fold into ranges keyed by (host, port); remapped ports never merge, so they key by (host, port, offer).
    let mut plain: BTreeMap<(&str, u16), (bool, bool, bool)> = BTreeMap::new();
    let mut remapped: BTreeMap<(&str, u16, u16), (bool, bool, bool)> = BTreeMap::new();
    for p in ports {
        let e = if p.offer == p.port {
            plain.entry((p.host.as_str(), p.port)).or_default()
        } else {
            remapped.entry((p.host.as_str(), p.port, p.offer)).or_default()
        };
        match p.proto {
            PortProto::Tcp => e.0 = true,
            PortProto::Udp => e.1 = true,
        }
        e.2 |= p.tracked;
    }
    let mut groups: Vec<PortGroup> = Vec::new();
    for ((host, port), (tcp, udp, tracked)) in plain {
        let Some(protos) = protos_of(tcp, udp) else { continue };
        match groups.last_mut() {
            Some(g)
                if g.offer.is_none()
                    && g.host == host
                    && g.protos == protos
                    && g.tracked == tracked
                    && g.end.checked_add(1) == Some(port) =>
            {
                g.end = port;
            }
            _ => groups.push(PortGroup {
                host: host.to_string(),
                protos,
                start: port,
                end: port,
                offer: None,
                tracked,
            }),
        }
    }
    for ((host, port, offer), (tcp, udp, tracked)) in remapped {
        if let Some(protos) = protos_of(tcp, udp) {
            groups.push(PortGroup { host: host.to_string(), protos, start: port, end: port, offer: Some(offer), tracked });
        }
    }
    groups
}

const STAGED_CHIP_ROW_H: f32 = 44.0;
const STAGED_MAX_ROWS: f32 = 3.0;
// Past this many staged ports, hint that each becomes a local socket per peer. Not a cap, just a nudge about the cost.
const MANY_PORTS_HINT: usize = 128;

// Height-capped: many ports scroll here instead of growing the block and pushing the process list and Done button off the modal.
fn shared_ports_list(app: &App) -> Element<'_, Message> {
    let unlisted = app.host_ports.iter().filter(|p| !port_in_detect_view(app, p));
    let bold = iced::Font { weight: iced::font::Weight::Bold, ..iced::Font::with_name("DejaVu Sans") };
    let chips: Vec<(f32, Element<'_, Message>)> = collapse_host_ports(unlisted)
        .into_iter()
        .map(|g| {
            let head = format!("{} {}", g.protos.label().to_uppercase(), g.port_text());
            let host = g.host.clone();
            let w = chip_width(&head).max(sub_width(&host)) + 22.0 + if g.tracked { 18.0 } else { 0.0 };
            let mut line1 = row![].spacing(6).align_y(Center);
            if g.tracked {
                line1 = line1.push(tracked_mark(Color::WHITE));
            }
            let content = column![
                line1.push(row![text(head).size(12).font(bold), text("  \u{00d7}").size(12)].align_y(Center)),
                text(host.clone()).size(10),
            ]
            .spacing(1);
            let chip: Element<'_, Message> = button(content)
                .on_press(Message::RemovePortGroup {
                    host,
                    protos: g.protos,
                    start: g.start,
                    end: g.end,
                    offer: g.offer,
                })
                .style(primary_round)
                .into();
            (w, chip)
        })
        .collect();
    let total: f32 = chips.iter().map(|(w, _)| w + 6.0).sum();
    let rows = (total / DETECT_CHIP_ROW_W).ceil().clamp(1.0, STAGED_MAX_ROWS);
    scrollable(wrap_row(chips, DETECT_CHIP_ROW_W))
        .width(Fill)
        .height(Length::Fixed(rows * STAGED_CHIP_ROW_H))
        .into()
}

fn create_card(app: &App) -> Element<'_, Message> {
    let n = app.host_ports.len();
    let select_label = if n == 0 {
        tr("card_select_ports").to_string()
    } else {
        format!("{} ({n})", tr("card_select_ports"))
    };
    let switches = app.addons.lobby_settings();
    // Select ports and each addon's lobby switch read as one control: the ways this lobby carries games.
    let joined = !switches.is_empty();
    let select = button(
        container(row![tinted_glyph(ICON_LIST, 13.0, icon_tint()), text(select_label).size(14)].spacing(8).align_y(Center))
            .center_x(Fill),
    )
    .on_press(Message::OpenDetect)
    .padding([8, 14])
    .width(Length::FillPortion(1))
    .style(move |t: &iced::Theme, st: button::Status| {
        let base = chip_button_style(t, st);
        if !joined {
            return base;
        }
        button::Style { border: iced::Border { radius: segment_radius(true, false), ..base.border }, ..base }
    });
    let mut top = row![select].spacing(1).align_y(Center);
    let last = switches.len().saturating_sub(1);
    for (i, s) in switches.iter().enumerate() {
        top = top.push(lobby_addon_chip(app, s, false, i == last));
    }
    let lan_on = switches.iter().any(|s| s.on && s.addon_name == super::VLAN_ADDON);
    // Ports and the LAN both work at once; with the LAN on, ports are usually extra, so say so
    // without stopping anyone.
    let lan_with_ports = lan_on && !app.host_ports.is_empty();
    let lan_alone = lan_on && app.host_ports.is_empty();

    let app_name_row = row![
        text(tr("create_app_name")).size(13).width(Length::Fixed(form_label_w())),
        text_input(tr("create_password_optional"), &app.host_game_input).style(round_input_style)
            .on_input(Message::NewHostGameChanged)
            .width(Fill),
    ]
    .spacing(8)
    .align_y(Center);

    let create = button(text(tr("action_create_lobby"))).on_press(Message::StartHost).style(primary_round).id(super::focus_nav::PRIMARY);
    let max_peers_block = max_players_row(&app.config.max_peers.to_string(), Message::MaxPeersChanged);

    // Pin the tools + Create as a footer so they never drop below the fold on a small window or high UI scale (users reported them vanishing); the form above scrolls.
    let mut actions = row![].spacing(8).align_y(Center);
    if app.config.remember_lobby {
        actions = actions.push(with_tip(
            button(text(tr("action_clear")).size(13)).on_press(Message::ClearLobbyDefaults).style(ghost_button_style).into(),
            "create_clear_hint",
        ));
    }
    // Seldom used, so it waits behind Experimental features.
    if app.config.experimental && !app.host_ports.is_empty() {
        actions = actions.push(
            button(text(tr("action_export_ports")).size(13)).on_press(Message::ExportLobby).style(ghost_button_style),
        );
    }
    actions = actions.push(Space::new().width(Fill));
    if let Some(addons) = lobby_addons_button(app) {
        actions = actions.push(addons);
    }
    let footer = actions.push(create);

    let mut form = column![top].spacing(12);
    if lan_with_ports {
        form = form.push(help_note("create_vlan_ports_note", name_accent()));
    } else if lan_alone {
        let more = button(container(text("?").size(13).style(colored(primary()))).center_x(Length::Fixed(18.0)).center_y(Length::Fixed(18.0)))
            .style(chip_button_style)
            .padding(3)
            .id(super::focus_nav::ASIDE)
            .on_press(Message::OpenHelpTab(Some(super::VLAN_ADDON.to_owned())));
        form = form.push(row![help_note("create_vlan_no_ports_note", primary()), more].spacing(8).align_y(Center));
    }
    let mut form = form.push(column![
        settings_item(app, app_name_row.into(), "create_app_name_hint"),
        row![
            text(tr("create_password")).size(13).width(Length::Fixed(form_label_w())),
            text_input(tr("create_password_optional"), &app.host_password_input).style(round_input_style)
                .on_input(|v| Message::HostPasswordChanged(super::Secret(v)))
                .secure(!app.reveal_host_pw)
                .width(Fill),
            button(glyph(if app.reveal_host_pw { ICON_EYE_OFF } else { ICON_EYE }, 15.0))
                .on_press(Message::ToggleReveal(Reveal::HostPassword))
                .style(chip_button_style)
                .padding(6),
        ]
        .spacing(8)
        .align_y(Center),
        lobby_access_block(app, app.config.visibility, Message::VisibilityChanged),
        max_peers_block,
    ]
    .spacing(12));
    form = form.push(presets_row(app));

    card_footer(tr("card_create"), form, footer)
}

// Live lobby settings the host changes without re-creating the lobby (which would drop everyone).
/// Above this many, the host is warned it relays everyone's traffic.
const HIGH_PEER_WARN: u32 = 16;

fn max_players_row(value: &str, on_input: fn(String) -> Message) -> Element<'static, Message> {
    let mut block = column![row![
        text(tr("settings_max_peers")).size(13).width(Length::Fixed(form_label_w())),
        text_input("8", value).style(round_input_style).on_input(on_input).width(Length::Fixed(90.0)),
    ]
    .spacing(8)
    .align_y(Center)]
    .spacing(4);
    if value.parse::<u32>().is_ok_and(|n| n > HIGH_PEER_WARN) {
        block = block.push(text(tr("create_max_peers_warn")).size(11).style(colored(warning())));
    }
    block.into()
}

fn lobby_config_card(app: &App) -> Element<'_, Message> {
    let save = button(text(tr("action_save"))).on_press(Message::SaveLobbyConfig).style(primary_round).id(super::focus_nav::PRIMARY);
    let footer = action_row(lobby_addons_button(app), save.into());
    let mut form = column![
        settings_item(
            app,
            row![
                text(tr("create_app_name")).size(13).width(Length::Fixed(form_label_w())),
                text_input(tr("create_password_optional"), &app.lobby_cfg_game).style(round_input_style)
                    .on_input(Message::LobbyCfgGameChanged)
                    .width(Fill),
            ]
            .spacing(8)
            .align_y(Center)
            .into(),
            "lobby_config_hint",
        ),
        row![
            text(tr("create_password")).size(13).width(Length::Fixed(form_label_w())),
            text_input(tr("create_password_optional"), &app.lobby_cfg_password).style(round_input_style)
                .on_input(|v| Message::LobbyCfgPasswordChanged(super::Secret(v)))
                .secure(!app.reveal_host_pw)
                .width(Fill),
            button(glyph(if app.reveal_host_pw { ICON_EYE_OFF } else { ICON_EYE }, 15.0))
                .on_press(Message::ToggleReveal(Reveal::HostPassword))
                .style(chip_button_style)
                .padding(6),
        ]
        .spacing(8)
        .align_y(Center),
        max_players_row(&app.lobby_cfg_max_players, Message::LobbyCfgMaxPlayersChanged),
        // Browser listing/description apply live (the fields above commit on Save); uses the staged visibility so the block appears the moment you pick Public.
        lobby_access_block(app, app.lobby_cfg_visibility, Message::LobbyCfgVisibilityChanged),
    ]
    .spacing(12);
    let switches = app.addons.lobby_settings();
    if !switches.is_empty() {
        let last = switches.len() - 1;
        let chips = switches.iter().enumerate().fold(row![].spacing(8), |chips, (i, s)| chips.push(lobby_addon_chip(app, s, i == 0, i == last)));
        form = form.push(chips);
    }
    // A public lobby lets everyone in, and without Steam there is no friends-only lobby.
    if app.lobby_cfg_visibility == Visibility::Private || (!app.anonymous && app.lobby_cfg_visibility == Visibility::Friends) {
        form = form.push(whitelist_block(app));
    }
    card_footer(tr("card_lobby_config"), form, footer)
}

fn whitelist_block(app: &App) -> Element<'_, Message> {
    let mut col = column![
        text(tr("whitelist_title")).size(13),
        settings_item(
            app,
            row![
                text_input("SteamID64", &app.allow_id_input)
                    .style(round_input_style)
                    .on_input(Message::AllowIdChanged)
                    .on_submit(Message::AllowIdSubmit)
                    .width(Fill),
                button(text(tr("whitelist_allow")).size(13)).on_press(Message::AllowIdSubmit).style(chip_button_style),
            ]
            .spacing(8)
            .align_y(Center)
            .into(),
            "whitelist_hint",
        ),
    ]
    .spacing(6);
    let mut extra: Vec<(u64, super::Invited)> = app
        .invited_friends
        .iter()
        .map(|(id, inv)| (*id, *inv))
        .filter(|(id, inv)| inv.by != 0 || !app.friends.iter().any(|f| f.steam_id == *id))
        .collect();
    extra.sort_by_key(|(id, _)| *id);
    let name_of = |id: u64| {
        app.members
            .get(&id)
            .map(|m| app.shown_name(id, &m.name))
            .or_else(|| app.friends.iter().find(|f| f.steam_id == id).map(|f| f.name.clone()))
            .unwrap_or_else(|| id.to_string())
    };
    for (id, inv) in extra {
        let label = if inv.by == 0 { name_of(id) } else { super::i18n::fill(tr("whitelist_invited_by"), &[("name", &name_of(id)), ("by", &name_of(inv.by))]) };
        col = col.push(
            row![
                text(label).size(12).width(Fill),
                button(text(tr("action_remove")).size(12)).on_press(Message::UninviteFriend(id)).style(ghost_button_style),
            ]
            .spacing(8)
            .align_y(Center),
        );
    }
    col.into()
}

/// The way to every addon's own settings: the Addons window. Shown once any addon is installed.
fn lobby_addons_button(app: &App) -> Option<Element<'static, Message>> {
    if app.addons.catalog().is_empty() {
        return None;
    }
    Some(
        button(row![glyph(ICON_PACKAGE, 14.0), text(tr("card_lobby_addons")).size(14)].spacing(6).align_y(Center))
            .on_press(Message::OpenLobbyAddons)
            .style(chip_button_style)
            .into(),
    )
}

/// Whether players can do without this addon while the lobby uses it: the host's tick, locked
/// on for an addon whose manifest says everyone needs it. A theme pack has nothing to require.
#[cfg(feature = "addons")]
fn addon_must_tick<'a>(app: &'a App, a: &'a super::addons::AddonEntry) -> Option<Element<'a, Message>> {
    if !a.themes.is_empty() {
        return None;
    }
    let always = a.lobby_role.as_deref() == Some("required");
    let name = a.name.clone();
    let tick = checkbox(app.addon_mandatory(a))
        .label(tr("lobby_addon_must"))
        .on_toggle_maybe((!always).then_some(move |on| Message::AddonMandatory { name: name.clone(), on }))
        .size(16)
        .text_size(13);
    let hint = tr(if always { "lobby_addon_must_always" } else { "lobby_addon_must_hint" });
    Some(hint_item(app, tick.into(), &format!("addon_must_{}", a.name), hint, muted()))
}

/// An addon's lobby switch: filled with the accent while on, plain while off, its description on
/// hover. The Virtual LAN wears a network icon. `first`/`last`: the ends of a joined control
/// that get round corners (Create a lobby joins it to Select ports on its left).
fn lobby_addon_chip(app: &App, s: &super::addons::LobbySettingView, first: bool, last: bool) -> Element<'static, Message> {
    let (addon, id, on) = (s.addon, s.id, s.on);
    let cooling = app.lobby_switch_cooling(addon, id);
    let fg = if on { Color::WHITE } else { muted() };
    let selected_accent = (on && neon::enabled()).then(primary);
    let icon = if s.addon_name == super::VLAN_ADDON { ICON_LAN } else { ICON_PACKAGE };
    let state = container(text(tr(if on { "lobby_addon_on" } else { "lobby_addon_off" })).size(11).color(if selected_accent.is_some() { Color::BLACK } else { fg }))
        .padding([1, 7])
        .style(move |_: &iced::Theme| container::Style {
            background: Some(selected_accent.unwrap_or_else(|| if on { alpha(Color::WHITE, 0.18) } else { overlay(0.06) }).into()),
            border: iced::Border { radius: radius_small().into(), ..Default::default() },
            ..Default::default()
        });
    let label = text(s.label.clone()).size(14).color(if on { fg } else { text_color() }).width(Fill);
    let chip = button(
        row![tinted_glyph(icon, 14.0, selected_accent.unwrap_or(fg)), label, state]
            .spacing(6)
            .align_y(Center),
    )
    .on_press_maybe((!cooling).then_some(Message::AddonLobbySetting { addon, id, on: !on }))
    .padding(8)
    .width(Length::FillPortion(1))
    .style(move |t: &iced::Theme, status: button::Status| {
        let radius = segment_radius(first, last);
        if on {
            let filled = primary_round(t, status);
            button::Style { border: iced::Border { radius, ..filled.border }, ..filled }
        } else {
            let base = chip_button_style(t, status);
            button::Style { border: iced::Border { radius, ..base.border }, ..base }
        }
    });
    let tip = if cooling { tr("lobby_addon_wait").to_owned() } else { s.description.clone() };
    if tip.is_empty() {
        return chip.into();
    }
    tooltip(chip, container(text(tip).size(11)).padding(8).max_width(300).style(tip_style), tooltip::Position::Bottom)
        .gap(4)
        .into()
}

/// Corners for one piece of a joined control: round only on its outer ends.
fn segment_radius(first: bool, last: bool) -> iced::border::Radius {
    let r = radius_control();
    iced::border::Radius {
        top_left: if first { r } else { 0.0 },
        bottom_left: if first { r } else { 0.0 },
        top_right: if last { r } else { 0.0 },
        bottom_right: if last { r } else { 0.0 },
    }
}

/// A card's bottom row: the primary action at the right, an optional secondary one beside it.
fn action_row<'a>(secondary: Option<Element<'a, Message>>, primary: Element<'a, Message>) -> Element<'a, Message> {
    let mut actions = row![Space::new().width(Fill)].spacing(8).align_y(Center);
    if let Some(secondary) = secondary {
        actions = actions.push(secondary);
    }
    actions.push(primary).into()
}

/// Who may get in: visibility, browser listing and member invites. An anonymous host has none of
/// these, only the code and the password.
fn lobby_access_block(app: &App, visibility: Visibility, on_change: fn(Visibility) -> Message) -> Element<'_, Message> {
    if app.anonymous {
        let shown = super::controller::anonymous_visibility(visibility);
        let pick = pick_list([Visibility::Public, Visibility::Private], Some(shown), on_change).style(round_pick_style).padding([6, 10]);
        return settings_item(
            app,
            row![text(tr("create_visible_to")).size(13).width(Length::Fixed(form_label_w())), pick].spacing(8).align_y(Center).into(),
            "create_anonymous_hint",
        );
    }
    column![
        settings_item(
            app,
            row![text(tr("create_visible_to")).size(13).width(Length::Fixed(form_label_w())), visibility_pick(visibility, on_change)]
                .spacing(8)
                .align_y(Center)
                .into(),
            "create_visible_hint",
        ),
        create_browser_block(app, visibility),
        member_invites_block(app, visibility),
    ]
    .spacing(8)
    .into()
}

/// One setting under two names: in an invite-only lobby members invite, in a friends-only one their
/// friends simply join. A public lobby takes everyone, so it has nothing to ask.
fn member_invites_block(app: &App, visibility: Visibility) -> Element<'_, Message> {
    let label = match visibility {
        Visibility::Public => return column![].into(),
        Visibility::Friends => tr("lobby_member_friends_join"),
        Visibility::Private => tr("lobby_member_invites"),
    };
    column![settings_item(
        app,
        checkbox(app.config.members_may_invite)
            .label(label)
            .on_toggle(Message::MembersMayInviteToggled)
            .into(),
        "lobby_member_invites_hint",
    )]
    .spacing(4)
    .into()
}

fn detect_card(app: &App) -> Element<'_, Message> {
    let q = app.detect_search.trim().to_lowercase();
    let hide = app.config.hide_known_apps;

    let searched = app.detected.iter().filter(|p| {
        q.is_empty()
            || p.name.to_lowercase().contains(&q)
            || p.ports.iter().any(|port| {
                port.port.to_string().contains(&q) || port.ip.to_string().contains(&q)
            })
    });

    let is_local = |host: &str| {
        host == "127.0.0.1" || host == "0.0.0.0" || app.lan_ips.iter().any(|l| l == host)
    };
    // Already-shared address for this (proto, port): a specific bind must match exactly, but a 0.0.0.0 bind matches at ANY local address, so a port moved to the LAN IP by Broadcast still reads as selected.
    let added_host = |proto: PortProto, port: u16, ip: std::net::IpAddr, host: &str| -> Option<String> {
        app.host_ports
            .iter()
            .find(|hp| {
                hp.proto == proto
                    && hp.port == port
                    && if ip.is_unspecified() { is_local(&hp.host) } else { hp.host == host }
            })
            .map(|hp| hp.host.clone())
    };

    let card_of = |p: &crate::procscan::ProcInfo, ports: &[&crate::procscan::PortInfo]| {
        let meta: Element<'_, Message> = if p.rss_kb > 0 {
            text(format!("{} MB", p.rss_kb / 1024)).size(12).wrapping(text::Wrapping::None).style(colored(muted())).into()
        } else {
            Space::new().into()
        };
        let shareable: Vec<&crate::procscan::PortInfo> =
            ports.iter().copied().filter(|&port| crate::procscan::is_shareable(port)).collect();
        let all_shared = !shareable.is_empty()
            && shareable.iter().all(|port| {
                added_host(port.proto, port.port, port.ip, &reachable_host(port.ip, &app.new_host, &app.lan_ips)).is_some()
            });
        let name_press = if all_shared {
            Message::RemoveProcessPorts { name: p.name.clone() }
        } else {
            Message::AddProcessPorts { name: p.name.clone() }
        };
        let name_style: fn(&iced::Theme, button::Status) -> button::Style =
            if all_shared { process_button_selected_style } else { process_button_style };
        // A long name wraps in the room left over; Track and the memory figure keep their width.
        let name = button(text(p.name.clone()).size(14).wrapping(text::Wrapping::WordOrGlyph))
            .padding([4, 10])
            .style(name_style)
            .on_press(name_press);
        let mut head = row![container(name).width(Fill)].spacing(10).align_y(Center);
        let tracking = app.tracked_processes.iter().any(|k| p.tracked_by(k));
        head = head.push(with_tip(
            row![
                tinted_glyph(ICON_TRACK, 13.0, if tracking { primary() } else { icon_tint() }),
                checkbox(tracking)
                    .label(tr("detect_track"))
                    .on_toggle({
                        let key = p.track_key.clone();
                        move |_| Message::ToggleTrackProcess(key.clone())
                    })
                    .size(15)
                    .text_size(12)
                    .text_wrapping(text::Wrapping::None),
            ]
            .spacing(5)
            .align_y(Center)
            .into(),
            "detect_track_hint",
        ));
        let head = head.push(meta);

        // Cap the chips so a busy game's transient sockets do not bury the real port (the sort puts game-likely binds first); staged ports are always shown so they stay removable.
        const MAX_PROC_PORTS: usize = 12;
        let visible: Vec<&crate::procscan::PortInfo> = ports
            .iter()
            .copied()
            .enumerate()
            .filter(|(i, port)| {
                *i < MAX_PROC_PORTS
                    // The hint under a capped list points at search, so a searched port always shows.
                    || (!q.is_empty() && (port.port.to_string().contains(&q) || port.ip.to_string().contains(&q)))
                    || added_host(
                        port.proto,
                        port.port,
                        port.ip,
                        &reachable_host(port.ip, &app.new_host, &app.lan_ips),
                    )
                    .is_some()
            })
            .map(|(_, port)| port)
            .collect();
        let hidden = ports.len() - visible.len();
        let mut chips: Vec<(f32, Element<'_, Message>)> = visible
            .iter()
            .copied()
            .map(|port| {
                let bold = iced::Font { weight: iced::font::Weight::Bold, ..iced::Font::with_name("DejaVu Sans") };
                let proto = port.proto;
                // Show the address the chip will actually forward through: the existing one if shared, else the auto-broadcast LAN address for a 0.0.0.0 game, so clicking does not silently swap the shown 127.0.0.1 for a LAN IP.
                let lan = app.broadcast_addr();
                let wildcard = port.ip.is_unspecified();
                let existing = added_host(proto, port.port, port.ip, &reachable_host(port.ip, &app.new_host, &app.lan_ips));
                let added = existing.is_some();
                let host = existing.unwrap_or_else(|| {
                    if wildcard && app.should_auto_broadcast() {
                        lan.clone()
                    } else {
                        reachable_host(port.ip, &app.new_host, &app.lan_ips)
                    }
                });
                let on_lan_bcast = wildcard && host != "127.0.0.1" && host == lan;
                let risky = crate::procscan::is_risky(port);
                // Known game ports are accented green, but risky (rcon/admin) wins, so a sensitive port never looks like a safe game port to click.
                // Not on a selected chip: green on its blue fill cannot be read.
                let game = !risky && !added && crate::procscan::is_known_game_port(port.port, proto);
                let proto_up = proto_str(proto).to_uppercase();
                let num = text(format!(" {}", port.port)).size(12);
                let num = if game { num.style(colored(success())) } else { num };
                let proto_txt = text(proto_up.clone()).size(12).font(bold);
                let proto_txt = if game { proto_txt.style(colored(success())) } else { proto_txt };
                let tracked = app.host_ports.iter().any(|h| h.tracked && h.proto == proto && h.port == port.port);
                let mut line1 = row![].align_y(Center);
                if tracked {
                    line1 = line1.push(tracked_mark(Color::WHITE)).push(Space::new().width(6));
                }
                let mut line1 = line1.push(proto_txt).push(num);
                let mut extra = String::new();
                if let Some(hint) = crate::procscan::port_hint(port.port, proto) {
                    extra.push_str("  · ");
                    extra.push_str(hint);
                }
                if risky {
                    extra.push_str("  ");
                    extra.push_str(tr("detect_admin"));
                }
                if !extra.is_empty() {
                    line1 = line1.push(text(extra.clone()).size(11));
                }
                let w = chip_width(&format!("{proto_up} {}{extra}", port.port)).max(sub_width(&host))
                    + 14.0
                    + if tracked { 18.0 } else { 0.0 };
                let host_line = text(host.clone()).size(10);
                let host_line = if on_lan_bcast { host_line.style(colored(success())) } else { host_line };
                let content = column![line1, host_line].spacing(1);
                let press = if added {
                    Message::RemoveDetected { proto, port: port.port }
                } else {
                    Message::AddDetected {
                        proto,
                        port: port.port,
                        host,
                        name: p.name.clone(),
                        wildcard: port.ip.is_unspecified(),
                    }
                };
                let mut b = button(content).on_press(press);
                b = if added {
                    b.style(primary_round)
                } else if risky {
                    b.style(danger_round)
                } else {
                    b.style(chip_button_style)
                };
                (w, b.into())
            })
            .collect();
        if hidden > 0 {
            let more = tr("detect_more_ports").replace("{n}", &hidden.to_string());
            let w = chip_width(&more);
            chips.push((w, text(more).size(11).style(colored(muted())).into()));
        }

        column![head, wrap_row(chips, DETECT_CHIP_ROW_W)].spacing(4)
    };

    let mut foreground = column![].spacing(10);
    let mut background = column![].spacing(10);
    let mut background_count = 0usize;
    for p in searched {
        // Collapse duplicates that share a reachable host (e.g. a service
        // listening on both 0.0.0.0 and ::, which both map to loopback); keep
        // genuinely different binds (a distinct LAN/multicast IP) apart.
        let mut seen = std::collections::HashSet::new();
        let mut ports: Vec<&crate::procscan::PortInfo> = p
            .ports
            .iter()
            .filter(|port| {
                // Hide the throwaway high UDP sockets a game spews (opt-in), but never a known game
                // port or one already staged (so it stays removable).
                if app.config.hide_ephemeral_ports
                    && crate::procscan::is_ephemeral_udp(port)
                    && !crate::procscan::is_known_game_port(port.port, port.proto)
                    && !app.host_ports.iter().any(|hp| hp.proto == port.proto && hp.port == port.port)
                {
                    return false;
                }
                seen.insert((port.proto == PortProto::Udp, port.port, reachable_host(port.ip, &app.new_host, &app.lan_ips)))
            })
            .collect();
        // Game-likely ports sort first so the per-card cap sheds background/transient ones.
        ports.sort_by_key(|port| {
            (
                // false sorts first, so negate to float known game ports to the top.
                !crate::procscan::is_known_game_port(port.port, port.proto),
                crate::procscan::is_background_port(port),
                !(port.ip.is_unspecified() || port.ip.is_loopback()),
                port.proto == PortProto::Udp,
                port.port,
            )
        });
        if ports.is_empty() {
            continue;
        }
        // Whole known apps go behind the "show" toggle, but a game process shows all its ports: splitting per-port buried real game ports that looked ephemeral, so the chips carry a hint instead.
        if crate::procscan::is_known_app(&p.name) {
            background_count += ports.len();
            background = background.push(card_of(p, &ports));
        } else {
            foreground = foreground.push(card_of(p, &ports));
        }
    }

    let mut fixed_top = column![
        text(tr("detect_intro")).size(12).style(colored(muted())),
        manual_port_row(app),
    ]
    .spacing(10);
    if app.addons.lobby_switch_on(super::VLAN_ADDON) == Some(true) {
        fixed_top = column![help_note("create_vlan_ports_note", name_accent()), fixed_top].spacing(10);
    }
    if has_unlisted_ports(app) {
        fixed_top = fixed_top
            .push(text(tr("create_ports_to_share")).size(13).style(colored(muted())))
            .push(shared_ports_list(app));
    }
    let show_bcast_hint = app.should_auto_broadcast() && !app.host_broadcast.is_empty();
    if show_bcast_hint {
        fixed_top = fixed_top.push(
            row![
                text("?").size(12).style(colored(success())),
                text(tr("detect_broadcast_auto")).size(12).style(colored(muted())).width(Fill),
            ]
            .spacing(6)
            .align_y(Center),
        );
    }
    if app.host_ports.len() > MANY_PORTS_HINT {
        fixed_top = fixed_top.push(text(tr("ports_many_warn")).size(12).style(colored(warning())));
    }
    if has_udp_loopback_backend(app) {
        fixed_top =
            fixed_top.push(text(tr("source_loopback_warn")).size(12).style(colored(warning())));
    }
    if crate::hostside::sealed() {
        fixed_top = fixed_top.push(flatpak_fix_row(tr("flatpak_ports_hint")));
    }
    let mut list = column![].spacing(10);
    if app.detected.is_empty() {
        fixed_top = fixed_top.push(text(tr("detect_none")).size(13).style(colored(muted())));
    } else {
        fixed_top = fixed_top
            .push(
                text_input(tr("detect_search"), &app.detect_search).style(round_input_style)
                    .on_input(Message::DetectSearch)
                    .width(Fill),
            )
            .push(text(tr("detect_help")).size(12).style(colored(muted())))
            .push(
                checkbox(app.config.hide_ephemeral_ports)
                    .label(tr("detect_hide_ephemeral"))
                    .text_size(13)
                    .on_toggle(Message::DetectHideEphemeralToggled),
            );
        list = list.push(foreground);
        if background_count > 0 {
            let label = format!("{} ({background_count})", tr("detect_background"));
            fixed_top = fixed_top.push(
                checkbox(!hide).label(label).text_size(13).on_toggle(|show| Message::DetectHideKnownToggled(!show)),
            );
            if !hide {
                list = list.push(background);
            }
        }
    }
    // Done (ConfirmPorts) commits the staged edits; Cancel, the X, or a click-away discards them, so nothing is applied until confirmed.
    let footer = row![
        Space::new().width(Fill),
        button(text(tr("action_cancel"))).on_press(Message::ClosePopup).style(chip_button_style),
        button(text(tr("action_done"))).on_press(Message::ConfirmPorts).style(primary_round).id(super::focus_nav::PRIMARY),
    ]
    .spacing(8);

    // Head and the Done footer stay pinned, the body scrolls between, so the modal fits any window/scale and Done is never pushed off the bottom.
    card_footer(tr("card_select_ports"), column![fixed_top, list].spacing(10), footer)
}

// Wrapping rows; widths are estimates, so it over-wraps a little rather than clipping.
fn wrap_row<'a>(items: Vec<(f32, Element<'a, Message>)>, max_w: f32) -> Element<'a, Message> {
    let spacing = 6.0;
    let mut rows = column![].spacing(spacing);
    let mut line = row![].spacing(spacing);
    let mut used = 0.0f32;
    for (w, el) in items {
        if used > 0.0 && used + w > max_w {
            rows = rows.push(line);
            line = row![].spacing(spacing);
            used = 0.0;
        }
        line = line.push(el);
        used += w + spacing;
    }
    rows.push(line).into()
}

/// One label column for the lobby forms, wide enough for this language's longest label, so no
/// label runs into its field and the fields line up.
fn form_label_w() -> f32 {
    ["create_app_name", "settings_max_peers", "create_password", "create_visible_to", "preset_label"]
        .iter()
        .map(|k| text_cols(tr(k)) * 7.6 + 4.0)
        .fold(78.0, f32::max)
        .min(170.0)
}

fn chip_width(label: &str) -> f32 {
    24.0 + text_cols(label) * 8.0
}

// Text width in columns, counting CJK/full-width glyphs as two so port cards do not clip in any language.
fn text_cols(s: &str) -> f32 {
    s.chars()
        .map(|c| match c as u32 {
            _ if is_wide_char(c) => 2.0,
            // Greek and Cyrillic letters run wider than the Latin ones these estimates were tuned on.
            0x0370..=0x052F => 1.15,
            _ => 1.0,
        })
        .sum()
}

fn is_wide_char(c: char) -> bool {
    matches!(c as u32,
        0x1100..=0x115F | 0x2E80..=0x303E | 0x3041..=0x33FF | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF | 0xA000..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF
        | 0xFE30..=0xFE4F | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6)
}

fn label_px(s: &str) -> f32 {
    text_cols(s) * 7.0
}

// Sub-line (size-10) width; chip_width sizes the larger head line, so using it here made cards too wide.
fn sub_width(s: &str) -> f32 {
    text_cols(s) * 6.0
}

fn button_px(label: &str) -> f32 {
    text_cols(label) * 7.5 + 26.0
}

fn presets_row(app: &App) -> Element<'_, Message> {
    let saved = app.config.presets.iter().any(|p| p.name == app.preset_name_input);
    let selection = (!app.preset_name_input.is_empty()).then_some(&app.preset_name_input);
    let combo = combo_box(&app.preset_combo, tr("preset_name"), selection, Message::LoadPreset).input_style(round_input_style).padding([6, 10])
        .on_input(Message::PresetNameChanged)
        .width(Fill);

    let mut r = row![
        text(tr("preset_label")).size(13).style(colored(muted())).width(Length::Fixed(form_label_w())),
        combo,
    ]
    .spacing(8)
    .align_y(Center);
    if app.preset_dirty() {
        r = r.push(text("*").size(18).style(colored(warning())));
    }
    r = r.push(
        button(text(tr("action_save")).size(13)).on_press(Message::SavePreset).style(chip_button_style),
    );
    if saved {
        r = r.push(
            button(text(tr("action_delete")).size(12))
                .on_press(Message::DeletePreset(app.preset_name_input.clone()))
                .style(ghost_button_style),
        );
    }
    r.into()
}

fn create_browser_block(app: &App, visibility: Visibility) -> Element<'_, Message> {
    if visibility != Visibility::Public {
        return Space::new().width(0.0).height(0.0).into();
    }
    let mut col = column![
        checkbox(app.config.show_in_browser)
            .label(tr("create_show_in_browser"))
            .on_toggle(Message::ShowInBrowserToggled),
    ]
    .spacing(6);
    if app.config.show_in_browser {
        col = col.push(
            text_input(tr("create_description_ph"), &app.config.lobby_description)
                .style(round_input_style)
                .on_input(Message::LobbyDescriptionChanged)
                .width(Fill),
        );
    }
    col.into()
}

fn join_card(app: &App) -> Element<'_, Message> {
    let mut top = column![settings_item(
        app,
        row![
            text_input(tr("join_code"), &app.join_input)
                .style(round_input_style)
                .on_input(Message::JoinChanged)
                .on_submit(Message::StartJoin)
                .width(Fill),
            button(text(tr("action_join"))).on_press(Message::StartJoin).style(primary_round).id(super::focus_nav::PRIMARY),
        ]
        .spacing(8)
        .align_y(Center)
        .into(),
        "join_hint",
    )]
    .spacing(8);
    if let Some(e) = &app.join_error {
        top = top.push(text(e.clone()).size(13).style(colored(danger())));
    }

    let tab = |view: JoinView, key: &'static str| {
        let active = app.join_view == view;
        let style: fn(&iced::Theme, button::Status) -> button::Style =
            if active { primary_round } else { chip_button_style };
        button(text(tr(key)).size(13)).on_press(Message::JoinViewChanged(view)).style(style)
    };
    let mut tabs = row![tab(JoinView::Friends, "join_tab_friends")].spacing(8);
    if !app.anonymous {
        tabs = tabs.push(tab(JoinView::Browser, "join_tab_browser"));
    }
    let (view, footer): (Element<'_, Message>, Option<Element<'_, Message>>) = match app.join_view {
        JoinView::Friends => (
            column![
                text(tr("card_friends")).size(13).style(colored(muted())),
                friends_body(app, false),
            ]
            .spacing(8)
            .into(),
            None,
        ),
        JoinView::Browser => {
            let (content, foot) = browser_parts(app);
            (content, Some(foot))
        }
    };
    // The body scrolls as one region capped to the window, so a long list scrolls inside the card (not the whole-window backdrop); the Connect footer stays pinned so it is always reachable.
    let scrolling = column![top, tabs, view].spacing(14);
    let mut card = column![card_head(tr("card_join")), card_scroll_body(scrolling)].spacing(14);
    if let Some(foot) = footer {
        card = card.push(foot);
    }
    let width = if app.join_view == JoinView::Browser { 860.0 } else { 520.0 };
    modal_panel(card, width)
}

// Browser table columns: the header and every row must use these same widths/portions/padding, so the fixed header lines up with the scrolling rows.
const COL_STAR: f32 = 26.0;
const COL_LOCK: f32 = 20.0;
const COL_ADDONS: f32 = 22.0;
const COL_OWNER: u16 = 5;
const COL_GAME: u16 = 4;
const COL_PLAYERS: u16 = 2;
const COL_DESC: u16 = 6;
const COL_VER: u16 = 3;
// Matched padding for header and rows (right side is the scrollbar gutter), so the fixed header aligns with the scrolling rows.
const ROW_PAD: iced::Padding =
    iced::Padding { top: 0.0, right: 12.0, bottom: 0.0, left: 6.0 };

// Join by the owner's SteamID, not a lobby id: Steam lobbies are recreated behind the scenes, so a direct connection is immune to a stale lobby id.
struct BrowseRow {
    owner_id: u64,
    owner: String,
    game: String,
    description: String,
    has_password: bool,
    version: String,
    is_friend: bool,
    /// The lobby's addons, a line each: name, version and what it asks of players.
    addons: Vec<String>,
    favourite: bool,
    players: Option<porthole_steam::transport::Players>,
}

fn browser_parts(app: &App) -> (Element<'_, Message>, Element<'_, Message>) {
    let rows = browse_rows(app);
    // Filter panel: three SEPARATE per-column search inputs, then the checkbox filters.
    let field = |ph: &'static str, val: &str, msg: fn(String) -> Message| {
        text_input(tr(ph), val).style(round_input_style).on_input(msg).size(13).width(Fill)
    };
    let filters = column![
        row![
            field("browser_f_owner", &app.browser_owner_q, Message::BrowserOwnerChanged),
            field("browser_f_game", &app.browser_game_q, Message::BrowserGameChanged),
            field("browser_f_desc", &app.browser_desc_q, Message::BrowserDescChanged),
        ]
        .spacing(8),
        row![
            checkbox(app.browser_hide_locked)
                .label(tr("browser_hide_locked"))
                .on_toggle(Message::BrowserHideLockedToggled)
                .size(15)
                .text_size(12),
            checkbox(app.browser_compat_only)
                .label(tr("browser_compat_only"))
                .on_toggle(Message::BrowserCompatToggled)
                .size(15)
                .text_size(12),
            checkbox(app.browser_favourites_only)
                .label(tr("browser_favourites_only"))
                .on_toggle(Message::BrowserFavouritesToggled)
                .size(15)
                .text_size(12),
        ]
        .spacing(16)
        .align_y(Center),
    ]
    .spacing(8);

    // Sortable headers (Owner/Game/Version); Description is freeform, so not sortable. The leading
    // lock column is a fixed-width spacer that matches each row's lock cell.
    let sortable = |key: &'static str, col: super::BrowserSort, portion: u16| {
        let arrow = if app.browser_sort == col {
            if app.browser_sort_asc { " \u{25b2}" } else { " \u{25bc}" }
        } else {
            ""
        };
        button(text(format!("{}{arrow}", tr(key))).size(11).style(colored(muted())).width(Fill))
            .on_press(Message::BrowserSortBy(col))
            .style(ghost_button_style)
            .padding(0)
            .width(Length::FillPortion(portion))
    };
    let header = row![
        Space::new().width(Length::Fixed(COL_STAR)),
        Space::new().width(Length::Fixed(COL_ADDONS)),
        container(
            row![
                Space::new().width(Length::Fixed(COL_LOCK)),
                sortable("browser_col_owner", super::BrowserSort::Owner, COL_OWNER),
                sortable("browser_col_game", super::BrowserSort::Game, COL_GAME),
                sortable("browser_col_players", super::BrowserSort::Players, COL_PLAYERS),
                text(tr("browser_col_desc")).size(11).style(colored(muted())).width(Length::FillPortion(COL_DESC)),
                sortable("browser_col_version", super::BrowserSort::Version, COL_VER),
            ]
            .spacing(8)
            .align_y(Center),
        )
        .padding(ROW_PAD)
        .width(Fill),
    ]
    .align_y(Center);

    let list: Element<'_, Message> = if rows.is_empty() {
        let key = if app.lobbies.is_empty() && app.friends.iter().all(|f| f.joinable_lobby.is_none())
        {
            "browser_empty"
        } else {
            "browser_no_match"
        };
        container(text(tr(key)).size(13).style(colored(muted()))).padding([16, 6]).into()
    } else {
        // Plain column: the join card provides the single scroll region, so the rows do not add a
        // nested scrollbar that would fight it.
        rows.iter()
            .fold(column![].spacing(2), |c, r| {
                c.push(browser_row(r, app.browser_selected == Some(r.owner_id)))
            })
            .into()
    };

    // Inspect line for the selected lobby (full, untruncated), then Refresh + Connect (Connect is
    // disabled until a lobby is picked).
    let selected = app.browser_selected.and_then(|id| rows.iter().find(|r| r.owner_id == id));
    let inspect: Element<'_, Message> = match selected {
        Some(r) => {
            let mut parts = vec![owner_label(&r.owner, r.owner_id)];
            if !r.game.trim().is_empty() {
                parts.push(r.game.clone());
            }
            if !r.version.trim().is_empty() {
                parts.push(r.version.clone());
            }
            let head = parts.join("  \u{2022}  ");
            let mut col = column![text(head).size(12)].spacing(2);
            if !r.description.trim().is_empty() {
                col = col.push(text(r.description.clone()).size(11).style(colored(muted())));
            }
            if !r.addons.is_empty() {
                let addons = format!("{}: {}", tr("browser_addons"), r.addons.join(", "));
                col = col.push(text(addons).size(11).style(colored(warning())));
            }
            col.width(Fill).into()
        }
        None => text(tr("browser_pick")).size(12).style(colored(muted())).width(Fill).into(),
    };
    let refresh_icon = if app.lobby_querying {
        spinner(app.pulse_phase, 14.0)
    } else {
        tinted_glyph(ICON_ROTATE_CW, 14.0, icon_tint())
    };
    let refresh_body = row![refresh_icon, text(tr("browser_refresh")).size(13)].spacing(6).align_y(Center);
    let mut refresh = button(refresh_body).style(chip_button_style);
    if !app.lobby_querying {
        refresh = refresh.on_press(Message::RefreshLobbyList);
    }
    let mut connect = button(text(tr("browser_connect")).size(13)).style(primary_round).id(super::focus_nav::PRIMARY);
    if selected.is_some() {
        connect = connect.on_press(Message::BrowserConnect);
    }
    let count =
        text(tr("browser_count").replace("{n}", &rows.len().to_string())).size(11).style(colored(muted()));
    let footer = row![inspect, count, refresh, connect].spacing(8).align_y(Center);

    let content = column![filters, header, hairline(), list].spacing(8);
    (content.into(), footer.into())
}

// Friends hosting a lobby are always injected as friend rows (joined by SteamID, so they work even for a friends-only lobby); a friend's public lobby is shown once, as the friend row.
fn browse_rows(app: &App) -> Vec<BrowseRow> {
    let fav = &app.config.favourite_friends;
    let mut rows: Vec<BrowseRow> = Vec::new();
    let friend_owners: std::collections::HashSet<u64> =
        app.friends.iter().filter(|f| f.joinable_lobby.is_some()).map(|f| f.steam_id).collect();
    for f in app.friends.iter().filter(|f| f.joinable_lobby.is_some()) {
        #[cfg(feature = "addons")]
        let addons = app.friend_addons.get(&f.steam_id).map(String::as_str).unwrap_or_default();
        #[cfg(not(feature = "addons"))]
        let addons = "";
        rows.push(BrowseRow {
            owner_id: f.steam_id,
            owner: f.name.clone(),
            game: f.game.clone().unwrap_or_default(),
            description: String::new(),
            has_password: f.has_password == Some(true),
            version: String::new(),
            is_friend: true,
            addons: lobby_addon_lines(app, addons),
            favourite: fav.contains(&f.steam_id),
            players: f.players,
        });
    }
    // Starred hosts Steam still finds by their last lobby, though the public list lacks them.
    let live = app.favourite_live.values().filter(|e| !app.lobbies.iter().any(|l| l.owner_id == e.owner_id));
    for e in app.lobbies.iter().chain(live) {
        if friend_owners.contains(&e.owner_id) {
            continue;
        }
        rows.push(BrowseRow {
            owner_id: e.owner_id,
            owner: owner_label(&e.owner_name, e.owner_id),
            game: e.game.clone(),
            description: e.description.clone(),
            has_password: e.has_password,
            version: e.version.clone(),
            is_friend: false,
            addons: lobby_addon_lines(app, &e.addons),
            favourite: fav.contains(&e.owner_id),
            players: e.players,
        });
    }
    if app.browser_favourites_only {
        rows.retain(|r| r.favourite);
    }
    if app.browser_hide_locked {
        rows.retain(|r| !r.has_password);
    }
    if app.browser_compat_only {
        rows.retain(|r| r.version.trim().is_empty() || r.version == app.own_version);
    }
    let owner_q = app.browser_owner_q.trim();
    let game_q = app.browser_game_q.trim();
    let desc_q = app.browser_desc_q.trim();
    rows.retain(|r| {
        (owner_q.is_empty() || fuzzy_match(owner_q, &r.owner))
            && (game_q.is_empty() || fuzzy_match(game_q, &r.game))
            && (desc_q.is_empty() || fuzzy_match(desc_q, &r.description))
    });
    let key = |r: &BrowseRow| match app.browser_sort {
        super::BrowserSort::Owner => r.owner.to_lowercase(),
        super::BrowserSort::Game => r.game.to_lowercase(),
        // Zero-padded so the text order is the number order; an unknown count sorts as none.
        super::BrowserSort::Players => r.players.map_or(String::new(), |p| format!("{:03}", p.count)),
        super::BrowserSort::Version => r.version.to_lowercase(),
    };
    rows.sort_by(|a, b| {
        let ord = key(a).cmp(&key(b));
        let ord = if app.browser_sort_asc { ord } else { ord.reverse() };
        b.favourite.cmp(&a.favourite).then(b.is_friend.cmp(&a.is_friend)).then(ord)
    });
    rows
}

fn lobby_addon_lines(app: &App, list: &str) -> Vec<String> {
    super::parse_lobby_addons(list)
        .iter()
        .map(|a| format!("{} {} ({})", app.addon_title(&a.name), a.version, addon_role_label(&a.role)))
        .collect()
}

/// A lobby's addons as one bubble whose tip lists them. Its own focus stop beside its row (Left and
/// Right reach it), so the list opens for keyboard and controller focus as for the mouse; the
/// vendored tooltip opens on a focused child.
fn addon_bubble(lines: &[String], press: Message) -> Element<'static, Message> {
    let bubble = container(tinted_glyph(ICON_PACKAGE, 11.0, warning())).padding(3).style(|_| container::Style {
        background: Some(alpha(warning(), 0.16).into()),
        border: iced::Border { radius: 9.0.into(), ..Default::default() },
        ..Default::default()
    });
    with_tip_text(
        button(bubble).on_press(press).style(icon_button_style).padding(0).id(super::focus_nav::ASIDE).into(),
        format!("{}\n{}", tr("browser_addons"), lines.join("\n")),
    )
}

fn addon_role_label(role: &str) -> &'static str {
    match role {
        "required" => tr("req_role_required"),
        "optional" => tr("req_role_optional"),
        _ => tr("req_role_unnecessary"),
    }
}

fn browser_row(r: &BrowseRow, selected: bool) -> Element<'static, Message> {
    let lock: Element<'static, Message> = if r.has_password {
        tinted_glyph(ICON_LOCK, 11.0, muted())
    } else {
        Space::new().width(0.0).height(0.0).into()
    };
    let mut owner = row![text(truncate_name(&r.owner, 22)).size(13).wrapping(text::Wrapping::None)]
        .spacing(5)
        .align_y(Center);
    if r.is_friend {
        owner = owner.push(badge(&tr("browser_friend")));
    }
    let addons: Element<'static, Message> = if r.addons.is_empty() {
        Space::new().width(0.0).height(0.0).into()
    } else {
        addon_bubble(&r.addons, Message::BrowserSelect(r.owner_id))
    };
    let cell = |s: &str, max: usize, portion: u16| {
        container(text(truncate_name(s, max)).size(12).style(colored(muted())).wrapping(text::Wrapping::None))
            .width(Length::FillPortion(portion))
            .clip(true)
    };
    let players = container(
        text(r.players.map(|p| p.to_string()).unwrap_or_default())
            .size(12)
            .style(colored(if r.players.is_some_and(|p| p.full()) { warning() } else { muted() }))
            .wrapping(text::Wrapping::None),
    )
    .width(Length::FillPortion(COL_PLAYERS))
    .clip(true);
    let content = row![
        container(lock).center_x(Length::Fixed(COL_LOCK)),
        container(owner).width(Length::FillPortion(COL_OWNER)).clip(true),
        cell(&r.game, 18, COL_GAME),
        players,
        cell(&r.description, 48, COL_DESC),
        cell(&r.version, 16, COL_VER),
    ]
    .spacing(8)
    .align_y(Center);
    let star = with_tip(
        button(
            text(if r.favourite { "\u{2605}" } else { "\u{2606}" })
                .size(14)
                .style(colored(if r.favourite { primary() } else { muted() })),
        )
        .on_press(Message::ToggleFavourite(r.owner_id))
        .style(icon_button_style)
        .padding(2)
        .into(),
        if r.favourite { "tip_unfavourite" } else { "tip_favourite" },
    );
    let select = button(content)
        .on_press(Message::BrowserSelect(r.owner_id))
        .style(move |_t, status| browser_row_style(selected, status))
        .width(Fill)
        .padding(iced::Padding { top: 5.0, bottom: 5.0, ..ROW_PAD });
    row![
        container(star).center_x(Length::Fixed(COL_STAR)),
        container(addons).center_x(Length::Fixed(COL_ADDONS)),
        select,
    ]
    .align_y(Center)
    .into()
}

fn browser_row_style(selected: bool, status: iced::widget::button::Status) -> iced::widget::button::Style {
    if let Some(style) = neon::button_style(status, if selected { Control::Primary } else { Control::Neutral }) {
        return style;
    }
    use iced::widget::button::Status;
    let bg = if selected {
        alpha(primary(), 0.25)
    } else if matches!(status, Status::Hovered | Status::Pressed) {
        overlay(0.06)
    } else {
        Color::TRANSPARENT
    };
    iced::widget::button::Style {
        background: Some(bg.into()),
        text_color: text_color(),
        border: iced::Border { radius: radius_chip().into(), ..Default::default() },
        ..Default::default()
    }
}

fn owner_label(name: &str, id: u64) -> String {
    if name.trim().is_empty() {
        format!("Player {}", id % 100000)
    } else {
        name.to_string()
    }
}

fn join_password_card(app: &App) -> Element<'_, Message> {
    let hint = if app.joined_with_code {
        text(tr("join_code_expired")).size(12).style(colored(warning()))
    } else if app.join_password_wrong {
        text(tr("join_password_wrong")).size(12).style(text::danger)
    } else {
        text(tr("join_password_required")).size(12).style(colored(muted()))
    };
    card(
        tr("card_join"),
        column![
            hint,
            row![
                text_input(tr("create_password"), &app.join_password_input).style(round_input_style)
                    .on_input(|v| Message::JoinPasswordChanged(super::Secret(v)))
                    .on_submit(Message::SubmitJoinPassword)
                    .secure(!app.reveal_join_pw)
                    .width(Fill),
                button(glyph(if app.reveal_join_pw { ICON_EYE_OFF } else { ICON_EYE }, 15.0))
                    .on_press(Message::ToggleReveal(Reveal::JoinPassword))
                    .style(chip_button_style)
                    .padding(6),
            ]
            .spacing(8)
            .align_y(Center),
            row![
                Space::new().width(Fill),
                button(text(tr("action_join"))).on_press(Message::SubmitJoinPassword).style(primary_round).id(super::focus_nav::PRIMARY)
            ],
        ]
        .spacing(12),
    )
}

fn connection_label(method: ConnectionMethod) -> &'static str {
    tr(match method {
        ConnectionMethod::SteamAutomatic => "connection_steam_auto",
        ConnectionMethod::SteamRelay => "connection_steam_relay",
        ConnectionMethod::CustomStun => "connection_custom_stun",
        ConnectionMethod::CustomTurn => "connection_custom_turn",
    })
}

fn connection_method_setting(app: &App) -> Element<'_, Message> {
    let method = ConnectionMethod::from_config(&app.config);
    let edit = button(row![glyph(ICON_PENCIL, 13.0), text(tr("action_configure")).size(13)].spacing(6).align_y(Center))
        .on_press(Message::OpenConnectionMethod)
        .style(outline_button_style)
        .padding([5, 10]);
    let control = row![text(connection_label(method)).size(14).width(Fill), edit].spacing(8).align_y(Center);
    field_stacked(tr("connection_method"), control.into())
}

fn connection_method_card(draft: &ConnectionDraft) -> Element<'_, Message> {
    use ConnectionMethod::{CustomStun, CustomTurn, SteamAutomatic, SteamRelay};
    let choice = |method| {
        let selected = draft.method == method;
        let mut label = row![text(connection_label(method)).size(14).width(Fill)].spacing(6).align_y(Center);
        if selected { label = label.push(glyph(ICON_CHECK, 14.0)); }
        button(label).width(Fill).padding([8, 10]).style(advanced_button_style(selected))
            .on_press(Message::ConnectionMethodSelected(method))
    };
    let hint = match draft.method {
        SteamAutomatic => "connection_steam_auto_hint",
        SteamRelay => "connection_steam_relay_hint",
        CustomStun => "connection_custom_stun_hint",
        CustomTurn => "connection_custom_turn_hint",
    };
    let mut body = column![
        row![choice(SteamAutomatic), choice(SteamRelay)].spacing(6),
        row![choice(CustomStun), choice(CustomTurn)].spacing(6),
        text(tr(hint)).size(13),
    ].spacing(8);
    if draft.method == CustomStun {
        body = body.push(text(tr("connection_stun_servers")).size(13));
        for (index, server) in draft.stun_servers.iter().enumerate() {
            let address = text_input("stun.example.org:3478", server)
                .on_input(move |s| Message::StunServerChanged(index, s)).style(round_input_style);
            let remove = button(text(tr("action_remove")).size(12)).on_press(Message::RemoveStunServer(index))
                .style(ghost_button_style).padding([4, 8]);
            body = body.push(row![address, remove].spacing(8).align_y(Center));
        }
        let add = button(row![glyph(ICON_PLUS, 13.0), text(tr("action_add")).size(13)].spacing(5).align_y(Center))
            .on_press(Message::AddStunServer).style(outline_button_style).padding([5, 10]);
        body = body.push(add);
    }
    if draft.method == CustomTurn {
        for (index, server) in draft.servers.iter().enumerate() {
            let address = text_input("turn:relay.example.org:3478", &server.address)
                .on_input(move |s| Message::TurnRowChanged(index, TurnField::Address, super::Secret(s))).style(round_input_style);
            let username = text_input("", &server.username)
                .on_input(move |s| Message::TurnRowChanged(index, TurnField::Username, super::Secret(s))).style(round_input_style);
            let password = text_input("", &server.password).secure(true)
                .on_input(move |s| Message::TurnRowChanged(index, TurnField::Password, super::Secret(s))).style(round_input_style);
            let remove = button(text(tr("action_remove")).size(12)).on_press(Message::RemoveTurnRow(index))
                .style(ghost_button_style).padding([4, 8]);
            body = body.push(hairline())
                .push(row![text(tr("connection_server_address")).size(13).width(Fill), remove].align_y(Center))
                .push(address)
                .push(row![
                    field_stacked(tr("ice_username"), username.into()),
                    field_stacked(tr("create_password"), password.into()),
                ].spacing(8));
        }
        let add = button(row![glyph(ICON_PLUS, 13.0), text(tr("action_add")).size(13)].spacing(5).align_y(Center))
            .on_press(Message::AddTurnRow).style(outline_button_style).padding([5, 10]);
        body = body.push(add);
    }
    if let Some(error) = &draft.error { body = body.push(warning_label(error)); }
    body = body.push(text(tr("connection_apply_hint")).size(12).style(colored(muted())));
    let footer = row![
        Space::new().width(Fill),
        button(text(tr("action_cancel"))).on_press(Message::PopupBack).style(ghost_button_style),
        button(text(tr("action_save"))).on_press(Message::SaveConnectionMethod).style(chip_button_style),
    ].spacing(8).align_y(Center);
    card_footer(tr("connection_method"), body, footer)
}

fn relay_location_picker(app: &App) -> Element<'_, Message> {
    column![
        settings_item(app, text(tr("settings_relay_location")).size(13).into(), "settings_relay_location_hint"),
        relay_location_list(app, 160.0),
    ]
    .spacing(6)
    .into()
}

fn relay_location_list(app: &App, height: f32) -> Element<'_, Message> {
    let selected = app.config.relay_cluster.trim();
    let mut list = column![relay_row(
        tr("relay_mode_default").to_string(),
        String::new(),
        String::new(),
        selected.is_empty(),
        None,
    )]
    .spacing(2);
    for r in &app.relay_pings {
        let detail = if r.ping_ms < 0 {
            tr("relay_unavailable").to_string()
        } else {
            format!("{} ms", r.ping_ms)
        };
        list = list.push(relay_row(
            r.name.clone(),
            detail,
            r.code.clone(),
            selected == r.code,
            Some(r.ping_ms),
        ));
    }
    // No retest button: Steam's per-cluster ping is a cached estimate a re-query won't move.
    container(scrollable(list).height(Length::Fixed(height))).style(relay_panel_style).padding(6).width(Fill).into()
}

fn relay_row(
    name: String,
    detail: String,
    code: String,
    selected: bool,
    ping: Option<i32>,
) -> Element<'static, Message> {
    button(
        row![
            ping_dot(ping),
            text(name).size(13).width(Fill),
            text(detail).size(12).style(colored(muted())),
        ]
        .spacing(8)
        .align_y(Center),
    )
    .width(Fill)
    .padding([5, 8])
    .on_press(Message::RelayClusterChanged(code))
    .style(relay_row_style(selected))
    .into()
}

fn ping_dot(ping: Option<i32>) -> Element<'static, Message> {
    let color = match ping {
        None => alpha(name_accent(), 0.9),
        Some(ms) if ms < 0 => alpha(muted(), 0.5),
        Some(ms) if ms <= 60 => success(),
        Some(ms) if ms <= 140 => warning(),
        Some(_) => danger(),
    };
    container(Space::new().width(Length::Fixed(9.0)).height(Length::Fixed(9.0)))
        .style(move |_: &iced::Theme| container::Style {
            background: Some(color.into()),
            border: iced::Border { radius: radius_control().into(), ..Default::default() },
            ..Default::default()
        })
        .into()
}

fn relay_panel_style(_theme: &iced::Theme) -> container::Style {
    if let Some(style) = neon::panel(radius_button() + 2.0, Panel::Inset) {
        return style;
    }
    container::Style {
        background: Some(overlay(0.03).into()),
        border: iced::Border {
            radius: (radius_button() + 2.0).into(),
            width: 1.0,
            color: overlay(0.10),
        },
        ..Default::default()
    }
}

fn relay_row_style(selected: bool) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |theme, status| {
        if let Some(style) = neon::button_style(status, if selected { Control::Primary } else { Control::Neutral }) {
            return style;
        }
        let base = match status {
            button::Status::Disabled => button::text(theme, status),
            _ => button::text(theme, button::Status::Active),
        };
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        let background = if selected {
            Some(alpha(primary(), 0.25).into())
        } else if hovered {
            Some(overlay(0.08).into())
        } else {
            None
        };
        button::Style {
            background,
            border: iced::Border { radius: radius_button().into(), ..Default::default() },
            ..base
        }
    }
}

fn hairline() -> Element<'static, Message> {
    if neon::enabled() { neon::section() } else { subtle_hairline() }
}

fn subtle_hairline() -> Element<'static, Message> {
    container(Space::new().width(Fill).height(Length::Fixed(1.0)))
        .style(|_: &iced::Theme| container::Style {
            background: Some(overlay(0.10).into()),
            ..Default::default()
        })
        .width(Fill)
        .into()
}

fn advanced_button_style(active: bool) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |theme, status| {
        if let Some(style) = neon::button_style(status, if active { Control::Primary } else { Control::Neutral }) {
            return style;
        }
        if !active {
            return outline_button_style(theme, status);
        }
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: Some(alpha(primary(), if hovered { 0.85 } else { 0.70 }).into()),
            border: iced::Border {
                radius: radius_control().into(),
                width: 1.0,
                color: alpha(name_accent(), 0.9),
            },
            text_color: Color::WHITE,
            ..ghost_button_style(theme, status)
        }
    }
}

fn settings_card(app: &App) -> Element<'_, Message> {
    let c = &app.config;
    let mut col = column![].spacing(14);

    // --- Common: what most players actually change, top-weighted ---
    col = col.push(setting_row(
        tr("settings_language"),
        pick_list(
            LangChoice::all(),
            Some(LangChoice::from_config(c.language)),
            Message::LanguageChanged,
        ).style(round_pick_style).padding([6, 10])
        .into(),
    ));
    col = col.push(settings_item(
        app,
        setting_row(tr("settings_ui_scale"), ui_scale_control(c.ui_scale)),
        "settings_ui_scale_hint",
    ));
    if app.anonymous {
        // Back to Steam without a restart; in a lobby it waits until the lobby is left.
        let idle = app.role == super::Role::Idle;
        let use_steam = button(
            row![tinted_glyph(ICON_LOGIN, 15.0, primary()), text(tr("action_use_steam")).size(14).font(ui_font()).style(colored(icon_tint()))]
                .spacing(8)
                .align_y(Center),
        )
        .on_press_maybe(idle.then_some(Message::UseSteam))
        .style(chip_button_style)
        .padding([9, 13])
        .width(Fill);
        col = col.push(if idle { use_steam.into() } else { with_tip(use_steam.into(), "use_steam_in_lobby") });
    }
    col = col.push(tool_row(tinted_glyph(ICON_PALETTE, 15.0, primary()), "settings_appearance", Message::OpenAppearance));
    #[cfg(feature = "addons")]
    {
        col = col.push(tool_row(tinted_glyph(ICON_PACKAGE, 15.0, primary()), "header_addons", Message::ShowAddons));
    }
    col = col.push(header_shortcuts());
    col = col.push(settings_item(app, setting_row(tr("settings_renderer"), render_picker(c)), "settings_renderer_hint"));
    // Without a tray, closing always quits, so there is nothing to configure.
    if app.tray_usable() {
        col = col.push(setting_row(
            tr("settings_on_close"),
            pick_list(
                [CloseAction::Ask, CloseAction::Tray, CloseAction::Quit],
                Some(c.close_action),
                Message::CloseActionChanged,
            ).style(round_pick_style).padding([6, 10])
            .into(),
        ));
        col = col.push(
            checkbox(c.start_in_tray)
                .label(tr("settings_start_in_tray"))
                .on_toggle(Message::StartInTrayToggled),
        );
    }
    // Steam sees which X11 window has focus, so only a native Wayland window needs the pin. Its mouse
    // moves no visible pointer on any Wayland desktop. Gamescope handles both.
    if super::steam_focus::wayland_desktop() {
        col = col.push(settings_item(
            app,
            checkbox(c.pad_layout_pin == Some(true)).label(tr("settings_pad_layout")).on_toggle(Message::PadLayoutToggled).into(),
            "settings_pad_layout_hint",
        ));
    }
    if super::steam_focus::wayland_session() {
        col = col.push(settings_item(
            app,
            checkbox(c.pad_pointer).label(tr("settings_pad_pointer")).on_toggle(Message::PadPointerToggled).into(),
            "settings_pad_pointer_hint",
        ));
    }
    col = col.push(
        checkbox(c.show_game_in_presence)
            .label(tr("settings_show_game"))
            .on_toggle(Message::ShowGameToggled),
    );
    // Greyed, not hidden, while the build carries no Discord application id.
    let discord_ready = !crate::discord::CLIENT_ID.is_empty();
    col = col.push(settings_item(
        app,
        checkbox(c.discord_presence && discord_ready)
            .label(tr("settings_discord"))
            .on_toggle_maybe(discord_ready.then_some(Message::DiscordPresenceToggled))
            .into(),
        if discord_ready { "settings_discord_hint" } else { "settings_discord_unavailable" },
    ));

    col = col.push(settings_item(
        app,
        setting_row(
            tr("settings_relay_through_me"),
            pick_list(super::config::RelayRule::ALL, Some(c.relay_through_me), Message::RelayRuleChanged)
                .style(round_pick_style)
                .padding([6, 10])
                .into(),
        ),
        "settings_relay_through_me_hint",
    ));
    col = col.push(settings_item(
        app,
        checkbox(c.suggest_routes).label(tr("settings_suggest_routes")).on_toggle(Message::SuggestRoutesToggled).into(),
        "settings_suggest_routes_hint",
    ));

    // Windows' own firewall asks about a program that listens on all addresses: nothing to manage.
    if !cfg!(windows) {
        col = col.push(tool_row(glyph(ICON_SHIELD, 15.0), "settings_firewall", Message::OpenFirewall));
    }

    col = col.push(connection_method_setting(app));
    col = col.push(relay_location_picker(app));

    {
        let bold = iced::Font { weight: iced::font::Weight::Bold, ..iced::Font::with_name("DejaVu Sans") };
        col = col.push(text(tr("settings_group_bandwidth")).size(13).font(bold).style(colored(name_accent())));
        let upload_presets = [
            BandwidthPreset::Low,
            BandwidthPreset::Medium,
            BandwidthPreset::High,
            BandwidthPreset::Unlimited,
            BandwidthPreset::Custom,
        ]
        .map(BandwidthPresetPick)
        .to_vec();
        let upload_selected = if app.upload_custom {
            BandwidthPreset::Custom
        } else {
            BandwidthPreset::from_kbps(c.upload_limit_kbps)
        };
        let upload_pick =
            pick_list(upload_presets, Some(BandwidthPresetPick(upload_selected)), |p| {
                Message::UploadPresetChanged(p.0)
            })
            .style(round_pick_style)
            .padding([6, 10])
            .width(Length::Fixed(220.0));
        let mut upload_control = column![upload_pick].spacing(8);
        if app.upload_custom {
            let typed =
                if c.upload_limit_kbps == 0 { String::new() } else { c.upload_limit_kbps.to_string() };
            upload_control = upload_control.push(
                text_input(tr("settings_upload_custom_ph"), &typed)
                    .style(round_input_style)
                    .on_input(Message::UploadLimitChanged)
                    .width(Length::Fixed(160.0)),
            );
        }
        col = col.push(settings_item(
            app,
            field_stacked(tr("settings_upload_limit"), upload_control.into()),
            "settings_upload_limit_hint",
        ));
        let download_presets = [
            BandwidthPreset::Low,
            BandwidthPreset::Medium,
            BandwidthPreset::High,
            BandwidthPreset::Unlimited,
            BandwidthPreset::Custom,
        ]
        .map(BandwidthPresetPick)
        .to_vec();
        let download_selected = if app.download_custom {
            BandwidthPreset::Custom
        } else {
            BandwidthPreset::from_kbps(c.download_limit_kbps)
        };
        let download_pick =
            pick_list(download_presets, Some(BandwidthPresetPick(download_selected)), |p| {
                Message::DownloadPresetChanged(p.0)
            })
            .style(round_pick_style)
            .padding([6, 10])
            .width(Length::Fixed(220.0));
        let mut download_control = column![download_pick].spacing(8);
        if app.download_custom {
            let typed = if c.download_limit_kbps == 0 {
                String::new()
            } else {
                c.download_limit_kbps.to_string()
            };
            download_control = download_control.push(
                text_input(tr("settings_upload_custom_ph"), &typed)
                    .style(round_input_style)
                    .on_input(Message::DownloadLimitChanged)
                    .width(Length::Fixed(160.0)),
            );
        }
        col = col.push(settings_item(
            app,
            field_stacked(tr("settings_download_limit"), download_control.into()),
            "settings_download_limit_hint",
        ));
        col = col.push(text(tr("settings_group_host")).size(13).font(bold).style(colored(name_accent())));
        col = col.push(settings_item(
            app,
            checkbox(c.remember_lobby)
                .label(tr("settings_remember_lobby"))
                .on_toggle(Message::RememberLobbyToggled)
                .into(),
            "settings_remember_lobby_hint",
        ));
        col = col.push(settings_item(app, ignore_ports_editor(app), "settings_ignore_ports_hint"));
        // The Last-used ports dropdown needs experimental AND remember-lobby on; ports are never saved by default.
        if c.experimental {
            if c.remember_lobby {
                col = col.push(settings_item(
                    app,
                    field_stacked(
                        tr("create_save_last"),
                        pick_list(SavePorts::ALL.to_vec(), Some(c.save_ports), Message::SaveModeChanged)
                            .style(round_pick_style)
                            .padding([6, 10])
                            .width(Length::Fixed(300.0))
                            .into(),
                    ),
                    "create_save_last_hint",
                ));
            }
            col = col.push(settings_item(
                app,
                checkbox(c.relay_test).label(tr("settings_relay_test")).on_toggle(Message::RelayTestToggled).into(),
                "settings_relay_test_hint",
            ));
        }
    }

    // --- Advanced (networking/host) behind a toggle ---
    col = col.push(subtle_hairline());
    col = col.push(
        button(text(tr("settings_advanced")).size(13))
            .on_press(Message::AdvancedToggled(!c.show_advanced))
            .style(advanced_button_style(c.show_advanced)),
    );
    if c.show_advanced {
        col = col.push(advanced_settings(app));
    }

    col = col.push(
        button(text(tr("credits_title")).size(13))
            .on_press(Message::OpenCredits)
            .style(ghost_button_style),
    );
    col = col.push(settings_item(
        app,
        button(text(tr("settings_reset")).size(13)).on_press(Message::ResetSettings).style(ghost_button_style).into(),
        "settings_reset_hint",
    ));
    col = col.push(
        text(format!("Porthole {}", app.own_version)).size(11).style(colored(muted())),
    );
    let body = container(scrollable(scroll_padded(col))).max_height(modal_body_max());
    let mut card_col = column![card_head(tr("card_settings")), body].spacing(14);
    if let Some(bar) = redial_bar(app, 13) {
        card_col = card_col.push(container(bar).style(panel_style).padding([8, 10]).width(Fill));
    }
    modal_panel(card_col, 520.0)
}

fn redial_bar(app: &App, button_size: u32) -> Option<Element<'_, Message>> {
    use porthole_steam::transport::SwapStage;
    let reconnect = || button(text(tr("action_reconnect")).size(button_size)).on_press(Message::Redial).style(primary_round).id(super::focus_nav::PRIMARY);
    let Some(progress) = &app.redial else {
        return app.redial_pending.then(|| {
            row![text(tr("settings_redial_pending")).size(12).width(Fill), reconnect()]
                .spacing(8)
                .align_y(Center)
                .into()
        });
    };
    let stage = progress.stage();
    let (key, color) = match stage {
        SwapStage::Asking => ("redial_asking", muted()),
        SwapStage::Dialing => ("redial_dialing", muted()),
        SwapStage::Switching => ("redial_switching", primary()),
        SwapStage::Done => ("redial_done", success()),
        SwapStage::Failed => ("redial_failed", warning()),
    };
    let mut line = tr(key).to_string();
    let total = progress.links.len();
    if total > 1 && stage < SwapStage::Done {
        let done = progress.links.values().filter(|s| **s >= SwapStage::Done).count();
        line = format!("{line} ({done}/{total})");
    }
    let mut bar = row![text(line).size(12).style(colored(color)).width(Fill)].spacing(8).align_y(Center);
    if stage == SwapStage::Failed {
        bar = bar.push(reconnect());
    }
    Some(bar.into())
}

fn ignore_ports_editor(app: &App) -> Element<'_, Message> {
    let add = row![
        pick_list(IgnoreProto::ALL.to_vec(), Some(app.ignore_proto_input), Message::IgnoreProtoChanged)
            .style(round_pick_style)
            .padding([6, 10])
            .width(Length::Fixed(120.0)),
        text_input(tr("settings_ignore_ports_ph"), &app.ignore_ports_input)
            .style(round_input_style)
            .on_input(Message::IgnorePortInput)
            .on_submit(Message::IgnorePortAdd)
            .width(Length::Fixed(120.0)),
        action_btn(ICON_PLUS, "action_add", Message::IgnorePortAdd, icon_tint(), Act::Primary),
    ]
    .spacing(6)
    .align_y(Center);
    let mut col = column![add].spacing(6);
    if !app.config.ignore_ports.is_empty() {
        let chips: Vec<(f32, Element<'_, Message>)> = app
            .config
            .ignore_ports
            .iter()
            .map(|&entry| {
                let label = entry.label();
                let w = chip_width(&label) + 26.0;
                let chip = row![
                    text(label).size(12),
                    button(tinted_glyph(ICON_CLOSE, 11.0, muted()))
                        .on_press(Message::IgnorePortRemove(entry))
                        .style(icon_button_style)
                        .padding(2),
                ]
                .spacing(4)
                .align_y(Center);
                (w, container(chip).padding([2, 8]).style(port_card_style).into())
            })
            .collect();
        col = col.push(wrap_row(chips, 260.0));
    }
    field_stacked(tr("settings_ignore_ports"), col.into())
}

fn advanced_settings(app: &App) -> Element<'_, Message> {
    let c = &app.config;
    let mut col = column![
        settings_item(
            app,
            checkbox(c.experimental)
                .label(tr("settings_experimental"))
                .on_toggle(Message::ExperimentalToggled)
                .into(),
            "settings_experimental_hint",
        ),
    ]
    .spacing(14);
    if app.anonymous || app.launched_outside_steam {
        col = col.push(settings_item(app, field_stacked(tr("settings_outside_steam"), outside_steam_pick(app)), "settings_outside_steam_hint"));
    }
    // "Group packets" is Nagle: the safe default; unchecking sends each reliable message at once for lowest ping.
    col = col.push(settings_item(
        app,
        checkbox(c.group_packets)
            .label(tr("settings_group_packets"))
            .on_toggle(Message::GroupPacketsToggled)
            .into(),
        "settings_group_packets_hint",
    ));

    col = col.push(settings_item(
        app,
        setting_row(
            tr("settings_reconnect_hold"),
            reconnect_hold_control(c.reconnect_hold_secs_clamped()),
        ),
        "settings_reconnect_hold_hint",
    ));

    // --- Host: applies when YOU share your own game ---
    if app.anonymous {
        col = col.push(settings_group(tr("settings_group_anonymous"), tr("settings_group_anonymous_hint")));
        col = col.push(settings_item(
            app,
            field_stacked(
                tr("settings_anonymous_name"),
                text_input("Anonymous", &c.anonymous_name)
                    .on_input(Message::AnonymousNameChanged)
                    .style(round_input_style)
                    .padding([6, 10])
                    .into(),
            ),
            "settings_anonymous_name_hint",
        ));
    }
    col = col.push(settings_group(tr("settings_group_host"), tr("settings_group_host_hint")));
    col = col.push(settings_item(
        app,
        checkbox(c.allow_anonymous).label(tr("settings_allow_anonymous")).on_toggle(Message::AllowAnonymousToggled).into(),
        "settings_allow_anonymous_hint",
    ));
    // Automatic (None = best LAN address) is a checkbox, not a combo_box: a combo_box won't show its placeholder for an empty selection, so clearing back to automatic would be clunky. Unchecking reveals the address dropdown.
    let mut bcast_addr_col = column![checkbox(c.broadcast_addr.is_none())
        .label(tr("settings_broadcast_addr_auto"))
        .on_toggle(Message::BroadcastAddrAuto)]
    .spacing(6);
    if let Some(addr) = &c.broadcast_addr {
        // Manual mode: a real editable dropdown. Empty shows the placeholder (the address automatic
        // would use) and clears cleanly; re-check "Automatic" to return - no text to delete.
        let sel = (!addr.is_empty()).then_some(addr);
        let placeholder = app.broadcast_addr();
        bcast_addr_col = bcast_addr_col.push(
            combo_box(&app.host_combo, &placeholder, sel, Message::BroadcastAddrChanged)
                .input_style(round_input_style)
                .padding([6, 10])
                .on_input(Message::BroadcastAddrInput)
                .width(Length::Fixed(220.0)),
        );
    }
    col = col.push(settings_item(
        app,
        field_stacked(tr("settings_broadcast_addr"), bcast_addr_col.into()),
        "settings_broadcast_addr_hint",
    ));
    // "Skip ephemeral ports" is per-port (Linux only): the macOS firewall is per-app. Windows has no firewall settings.
    if !cfg!(any(target_os = "macos", windows)) {
        col = col.push(settings_item(
            app,
            checkbox(c.firewall_skip_ephemeral)
                .label(tr("settings_fw_skip_ephemeral"))
                .on_toggle(Message::FwSkipEphemeralToggled)
                .into(),
            "settings_fw_skip_ephemeral_hint",
        ));
    }
    if !cfg!(windows) {
        col = col.push(settings_item(
            app,
            checkbox(c.firewall_always_manage)
                .label(tr("settings_fw_always_manage"))
                .on_toggle(Message::FwAlwaysManageToggled)
                .into(),
            "settings_fw_always_manage_hint",
        ));
    }

    // --- Peer: applies when YOU join a friend's game and forward it to this PC ---
    col = col.push(settings_group(tr("settings_group_rate_limits"), tr("settings_group_rate_limits_hint")));
    let r = c.rate_limits;
    use super::RateKey::*;
    col = col.push(settings_item(
        app,
        rate_limit_row(tr("settings_rate_steam"), (r.steam_after, r.steam_first_secs, r.steam_longest_secs), [SteamAfter, SteamFirst, SteamLongest], 10),
        "settings_rate_steam_hint",
    ));
    col = col.push(settings_item(
        app,
        rate_limit_row(
            tr("settings_rate_accountless"),
            (r.accountless_after, r.accountless_first_secs, r.accountless_longest_secs),
            [AccountlessAfter, AccountlessFirst, AccountlessLongest],
            10,
        ),
        "settings_rate_accountless_hint",
    ));
    col = col.push(settings_item(
        app,
        rate_limit_row(tr("settings_rate_everyone"), (r.everyone_after, r.everyone_first_secs, r.everyone_longest_secs), [EveryoneAfter, EveryoneFirst, EveryoneLongest], 100),
        "settings_rate_everyone_hint",
    ));

    col = col.push(settings_group(tr("settings_group_peer"), tr("settings_group_peer_hint")));
    // Pick one of this machine's addresses or type one; picking a listed address avoids the "not available on this machine" bind error (10049).
    let bind_selection = (!c.bind_address.is_empty()).then_some(&c.bind_address);
    col = col.push(settings_item(
        app,
        field_stacked(
            tr("settings_bind_address"),
            combo_box(&app.bind_combo, "127.0.0.1", bind_selection, Message::BindAddressChanged).input_style(round_input_style).padding([6, 10])
                .on_input(Message::BindAddressChanged)
                .width(Length::Fixed(200.0))
                .into(),
        ),
        "settings_bind_hint",
    ));
    let bind_warn = match c.bind_address.parse::<std::net::IpAddr>() {
        Ok(a) if a.is_loopback() => Some("settings_bind_loopback"),
        Ok(_) => Some("settings_bind_exposed"),
        Err(_) if !c.bind_address.trim().is_empty() => Some("settings_bind_invalid"),
        _ => None,
    };
    if let Some(key) = bind_warn {
        col = col.push(text(tr(key)).size(11).style(colored(warning())));
    }

    let mut danger_auto = column![
        row![
            checkbox(c.auto_approve)
                .label(tr("settings_auto_approve"))
                .on_toggle(Message::AutoApproveToggled),
            tinted_glyph(ICON_CHECK, 15.0, success()),
        ]
        .spacing(8)
        .align_y(Center),
        text(tr("settings_auto_approve_warn")).size(12).style(text::danger),
    ]
    .spacing(3);
    if c.auto_approve {
        danger_auto = danger_auto.push(active_block(allow_list_editor(app)));
    }
    col = col.push(danger_auto);
    // The same moment as auto-approve: what happens when a port is offered.
    col = col.push(settings_item(
        app,
        checkbox(c.remember_session_approvals)
            .label(tr("settings_session_approvals"))
            .on_toggle(Message::SessionApprovalsToggled)
            .into(),
        "settings_session_approvals_hint",
    ));

    col = col.push(settings_item(
        app,
        field_stacked(
            tr("settings_auto_broadcast"),
            row![
                pick_list(
                    BroadcastMode::ALL.to_vec(),
                    Some(c.broadcast_mode),
                    Message::BroadcastModeChanged,
                )
                .style(round_pick_style)
                .padding([6, 10])
                .width(Length::Fixed(220.0)),
                tinted_glyph(ICON_WIFI, 15.0, success()),
            ]
            .spacing(8)
            .align_y(Center)
            .into(),
        ),
        "settings_auto_broadcast_hint",
    ));
    let bcast_selection = (!c.broadcast_bind.is_empty()).then_some(&c.broadcast_bind);
    col = col.push(settings_item(
        app,
        field_stacked(
            tr("settings_broadcast_bind"),
            combo_box(&app.broadcast_combo, "0.0.0.0", bcast_selection, Message::BroadcastBindChanged).input_style(round_input_style).padding([6, 10])
                .on_input(Message::BroadcastBindChanged)
                .width(Length::Fixed(200.0))
                .into(),
        ),
        "settings_broadcast_bind_hint",
    ));
    col.into()
}

fn settings_group<'a>(title: &'a str, hint: &'a str) -> Element<'a, Message> {
    let bold = iced::Font { weight: iced::font::Weight::Bold, ..iced::Font::with_name("DejaVu Sans") };
    column![
        container(Space::new().width(Fill).height(Length::Fixed(1.0))).style(|_: &iced::Theme| {
            container::Style {
                background: Some(overlay(0.14).into()),
                ..Default::default()
            }
        }),
        text(title).size(17).font(bold).style(colored(name_accent())),
        text(hint).size(11).style(colored(muted())),
    ]
    .spacing(6)
    .into()
}

fn field_stacked<'a>(label: &'a str, control: Element<'a, Message>) -> Element<'a, Message> {
    let bold = iced::Font { weight: iced::font::Weight::Bold, ..iced::Font::with_name("DejaVu Sans") };
    column![text(label).size(13).font(bold), control].spacing(4).into()
}

fn issue_report_card(app: &App) -> Element<'_, Message> {
    let shown = if app.log_show_prev { app.log_view_prev.as_str() } else { app.log_view.as_str() };
    let log_box = super::focus_nav::reader(
        container(scrollable(text(shown).size(11)).width(Fill)).height(Length::Fixed(200.0)).width(Fill).padding(8).style(panel_style),
    );
    let copied = app.copied_flash.as_deref() == Some("log");
    let mut log_controls = row![].spacing(8).align_y(Center);
    if !app.log_view_prev.is_empty() {
        log_controls = log_controls.push(
            checkbox(app.log_show_prev)
                .label(tr("logs_previous"))
                .on_toggle(Message::LogsShowPrevToggled)
                .size(15)
                .text_size(12),
        );
    }
    log_controls = log_controls.push(Space::new().width(Fill)).push(
        button(text(if copied { tr("action_copied") } else { tr("issue_copy_logs") }).size(13))
            .on_press(Message::CopyLog)
            .style(chip_button_style),
    );

    let editor = text_editor(&app.issue_note)
        .style(note_editor_style)
        .id(super::focus_nav::TEXT_AREA)
        .placeholder(tr("issue_note_ph"))
        .on_action(Message::IssueNoteAction)
        .padding(10)
        .size(13)
        .height(Length::Fixed(120.0));
    let mut attachments = column![
        checkbox(app.issue_include_logs)
            .label(tr("issue_include_logs"))
            .on_toggle(Message::IssueIncludeLogsToggled)
            .size(15)
            .text_size(12),
    ]
    .spacing(8);
    if app.issue_steam_offer {
        attachments = attachments
            .push(text(tr("issue_steam_reason")).size(12))
            .push(
                checkbox(app.issue_include_steam_logs)
                    .label(tr("issue_steam_logs"))
                    .on_toggle(Message::IssueIncludeSteamLogsToggled)
                    .size(15)
                    .text_size(12)
                    .style(danger_checkbox_style),
            )
            .push(text(tr("issue_steam_logs_hint")).size(11).style(colored(muted())));
    }
    let mut send = button(text(tr("issue_send"))).style(primary_round).id(super::focus_nav::PRIMARY);
    if !app.issue_sending {
        send = send.on_press(Message::SendIssueReport);
    }
    card(
        tr("card_issue"),
        column![
            log_box,
            log_controls,
            text(tr("issue_intro")).size(13),
            editor,
            attachments,
            row![
                send,
                button(text(tr("issue_github")))
                    .on_press(Message::OpenIssueOnGithub)
                    .style(chip_button_style),
            ]
            .spacing(8)
            .wrap(),
        ]
        .spacing(12),
    )
}

fn notifications_card(app: &App) -> Element<'_, Message> {
    let body: Element<'_, Message> = if app.notif_log.is_empty() {
        text(tr("notif_empty")).size(13).style(colored(muted())).into()
    } else {
        let mut col = column![].spacing(6);
        for (i, n) in app.notif_log.iter().rev().enumerate() {
            if i > 0 {
                col = col.push(hairline());
            }
            col = col.push(
                row![
                    text(super::local_clock(n.at)).size(11).style(colored(muted())).font(iced::Font::MONOSPACE),
                    notice_line(app, n, 12.0),
                ]
                .spacing(10),
            );
        }
        col.width(Fill).into()
    };
    let all: String = app.notif_log.iter().rev().map(|n| format!("{}  {}", super::local_clock(n.at), notice_text(app, n))).collect::<Vec<_>>().join("\n");
    let copied = app.copied_flash.as_deref() == Some(all.as_str());
    let copy_all = button(row![tinted_glyph(if copied { ICON_CHECK } else { ICON_COPY }, 13.0, icon_tint()), text(tr("notif_copy_all")).size(13)].spacing(6).align_y(Center))
        .on_press_maybe((!app.notif_log.is_empty()).then(|| Message::CopyLocal(all.clone())))
        .style(chip_button_style);
    let clear = button(text(tr("notif_clear")).size(13))
        .on_press(Message::ClearNotifications)
        .style(chip_button_style);
    // The card's own scroll holds the list; the buttons stay in view below it.
    card_footer(tr("notif_title"), body, row![Space::new().width(Fill), copy_all, clear].spacing(8).align_y(Center))
}

fn reconnecting_card(app: &App) -> Element<'_, Message> {
    let attempt = tr("reconnect_attempt").replace("{n}", &app.reconnect_attempt.to_string());
    let next = match app.reconnect_at {
        Some(at) => {
            let secs = at.saturating_duration_since(std::time::Instant::now()).as_secs() + 1;
            tr("reconnect_next").replace("{s}", &secs.to_string())
        }
        None => tr("reconnect_trying").to_string(),
    };
    // Retry debounces (disabled + countdown after a press) so a spammed retry cannot trip Steam's lobby-join rate limit.
    let retry = match app.retry_cooldown_until {
        Some(t) if std::time::Instant::now() < t => {
            let secs = t.saturating_duration_since(std::time::Instant::now()).as_secs() + 1;
            button(text(tr("reconnect_retry_wait").replace("{s}", &secs.to_string())))
                .style(primary_round).id(super::focus_nav::PRIMARY)
        }
        _ => button(text(tr("reconnect_retry"))).on_press(Message::ReconnectNow).style(primary_round).id(super::focus_nav::PRIMARY),
    };
    // Shown via blocking_modal: the only exits are Leave or Retry, so the user cannot dismiss it into a half-state where a background retry fights whatever they open next.
    modal_panel(
        column![
            section_title(tr("reconnect_title")),
            text(tr("reconnect_body")).size(13).style(colored(muted())),
            text(attempt).size(12).style(colored(muted())),
            text(next).size(12).style(colored(muted())),
            row![
                Space::new().width(Fill),
                button(text(tr("reconnect_leave")))
                    .on_press(Message::ReconnectCancel)
                    .style(chip_button_style),
                retry,
            ]
            .spacing(8)
            .align_y(Center),
        ]
        .spacing(12),
        520.0,
    )
}

/// Only ever offered; the route never switches on its own.
fn route_suggest_card(app: &App, via: u64, now_ms: u32, via_ms: u32) -> Element<'_, Message> {
    // Before the host has let us in there is no member list yet; the friend list knows the name.
    let known = app.members.get(&via).map(|m| m.name.as_str()).or_else(|| app.friends.iter().find(|f| f.steam_id == via).map(|f| f.name.as_str()));
    let name = known.map(|n| app.shown_name(via, n)).filter(|n| !n.is_empty()).unwrap_or_else(|| owner_label("", via));
    let unreachable = now_ms == 0;
    let body = match (unreachable, via_ms) {
        (true, 0) => tr("route_unreachable_body").replace("{name}", &name),
        (true, ms) => tr("route_unreachable_body_ms").replace("{name}", &name).replace("{via}", &ms.to_string()),
        (false, ms) => super::i18n::fill(tr("route_suggest_body"), &[("name", &name), ("now", &now_ms.to_string()), ("via", &ms.to_string())]),
    };
    let mut col = column![text(body).size(13).style(colored(muted())), text(tr("route_suggest_note")).size(12).style(colored(muted()))].spacing(10);
    if porthole_steam::transport::is_game_server(via) {
        col = col.push(
            row![tinted_glyph(ICON_SHIELD, 14.0, warning()), text(tr("route_confirm_anonymous").replace("{name}", &name)).size(13).style(colored(warning()))]
                .spacing(8)
                .align_y(Center),
        );
    }
    if !unreachable {
        col = col.push(checkbox(app.route_never).label(tr("route_never_ask")).on_toggle(Message::RouteSuggestNeverToggled).size(15).text_size(13));
    }
    let title = tr(if unreachable { "route_unreachable_title" } else { "route_suggest_title" }).to_string();
    card(
        &title,
        column![
            col,
            row![
                Space::new().width(Fill),
                button(text(tr("route_not_now"))).on_press(Message::DeclineRouteSuggest).style(chip_button_style),
                button(text(tr("diag_route_through"))).on_press(Message::AcceptRouteSuggest).style(primary_round).id(super::focus_nav::PRIMARY),
            ]
            .spacing(8)
            .align_y(Center),
        ]
        .spacing(14),
    )
}

/// The setting's own words, so the offer and Settings never tell it differently.
fn pad_layout_offer_card<'a>() -> Element<'a, Message> {
    card(
        tr("settings_pad_layout"),
        column![
            text(tr("settings_pad_layout_hint")).size(13).style(colored(muted())),
            row![
                Space::new().width(Fill),
                button(text(tr("pad_layout_keep_off"))).on_press(Message::PadLayoutToggled(false)).style(chip_button_style),
                button(text(tr("addons_turn_on"))).on_press(Message::PadLayoutToggled(true)).style(primary_round).id(super::focus_nav::PRIMARY),
            ]
            .spacing(8)
            .align_y(Center),
        ]
        .spacing(14),
    )
}

fn route_confirm_card(app: &App, member: u64) -> Element<'_, Message> {
    let name = app.members.get(&member).map(|m| app.shown_name(member, &m.name)).unwrap_or_else(|| member.to_string());
    let mut body = column![text(tr("route_confirm_body").replace("{name}", &name)).size(13).style(colored(muted()))].spacing(10);
    if porthole_steam::transport::is_game_server(member) {
        body = body.push(
            row![tinted_glyph(ICON_SHIELD, 14.0, warning()), text(tr("route_confirm_anonymous").replace("{name}", &name)).size(13).style(colored(warning()))]
                .spacing(8)
                .align_y(Center),
        );
    }
    let title = tr("route_confirm_title").replace("{name}", &name);
    card(
        &title,
        column![
            body,
            row![
                Space::new().width(Fill),
                button(text(tr("action_cancel"))).on_press(Message::PopupBack).style(chip_button_style),
                button(text(tr("diag_route_through"))).on_press(Message::RouteThrough(Some(member))).style(primary_round).id(super::focus_nav::PRIMARY),
            ]
            .spacing(8)
            .align_y(Center),
        ]
        .spacing(14),
    )
}

fn member_card(app: &App, id: u64) -> Element<'_, Message> {
    let Some(member) = app.member_for_actions(id) else {
        return card(tr("member_details"), text(tr("member_no_longer_here")));
    };
    let anon = app.anon_slot(id);
    let face = if member.supporter_frame {
        framed_face(member, anon, member.frame_style, None)
    } else if let Some(slot) = anon {
        avatar_swatch(38.0, slot, None)
    } else {
        avatar_face(&member.avatar, 38.0, None)
    };
    let mut actions = row![].spacing(8);
    let link = (!member.is_you).then(|| link_info(app, id)).flatten();
    if !member.is_you {
        actions = actions.push(member_connection_action(member, link.as_ref()));
    }
    if id != 0 && anon.is_none() && !porthole_steam::transport::is_game_server(id) {
        actions = actions.push(action_btn(ICON_USER, "tip_open_profile", Message::OpenProfile(id), icon_tint(), Act::Neutral));
    }
    if let Some((message @ Message::RevealPlayer(_), label)) = app.avatar_press(id) {
        actions = actions.push(action_btn(if anon.is_some() { ICON_EYE } else { ICON_EYE_OFF }, label, message, icon_tint(), Act::Neutral));
    }
    let actions = row![face, actions.wrap().vertical_spacing(6)].spacing(10).align_y(Center);
    let mut body = column![actions].spacing(12);
    #[cfg(feature = "addons")]
    if !member.is_you && id != 0 {
        for (addon, slider) in app.addons.member_sliders() {
            let value = slider.value(&app.config, &addon, id);
            body = body.push(member_slider(id, addon, slider, value));
        }
    }
    let mut warnings = app.member_warnings(member, true);
    if let Some(link) = &link {
        if member.connecting {
            warnings.push(tr("status_connecting").to_string());
        } else if link.silent > 0 {
            warnings.push(tr("link_silent").replace("{secs}", &link.silent.to_string()));
        } else if member.has_link {
            let down = (1.0 - member.quality).clamp(0.0, 1.0) * 100.0;
            let up = (1.0 - member.quality_remote).clamp(0.0, 1.0) * 100.0;
            if down.max(up) >= LOSS_SHOW_PCT {
                warnings.push(format!(
                    "{} ({} {up:.0}%, {} {down:.0}%)",
                    tr("diag_graph_loss"),
                    tr("diag_graph_up"),
                    tr("diag_graph_down"),
                ));
            }
        }
    }
    if !warnings.is_empty() {
        let rows = warnings.into_iter().fold(column![].spacing(6), |rows, label| {
            rows.push(row![
                text("•").size(12).style(colored(warning())),
                text(label).size(12).style(colored(warning())),
            ].spacing(7))
        });
        body = body.push(warning_box(rows.into()));
    }
    let active_route = app.joined_host.filter(|host| app.member_via.get(host) == Some(&id));
    let hop = active_route.and_then(|host| app.first_hop_line(host)).or_else(|| link.and_then(|link| link.hop));
    if let Some(hop) = hop {
        body = body.push(text(hop).size(12).style(colored(muted())));
    }

    let is_host = if member.is_you { app.role == Role::Hosting } else { member.is_owner };
    let show_id = id != 0 && anon.is_none();
    if is_host || show_id || member.version.is_some() {
        let mut metadata = row![].spacing(8).align_y(Center);
        if is_host {
            metadata = metadata.push(row![
                tinted_glyph(ICON_CROWN, 12.0, warning()),
                text(tr("badge_host")).size(12).style(colored(muted())),
            ].spacing(5).align_y(Center));
        }
        if let Some(version) = &member.version {
            metadata = metadata.push(text(format!("Porthole {version}")).size(12).style(colored(muted())));
        }
        if show_id {
            let value = id.to_string();
            let label = tr("chat_sender_id").replace("{id}", &value);
            let copied = app.copied_flash.as_deref() == Some(value.as_str());
            let copy = button(row![
                text(label).size(12).style(colored(muted())),
                tinted_glyph(if copied { ICON_CHECK } else { ICON_COPY }, 12.0, if copied { success() } else { icon_tint() }),
            ].spacing(7).align_y(Center))
                .on_press(Message::CopyLocal(value))
                .style(ghost_button_style)
                .padding([3, 5]);
            metadata = metadata.push(with_tip(copy.into(), "action_copy"));
        }
        body = body.push(metadata.wrap().vertical_spacing(4));
    }
    let mut moderation = row![].spacing(8).align_y(Center);
    if app.can_moderate_member(id) {
        moderation = moderation
            .push(action_btn(ICON_LOGOUT, "action_kick", Message::AskMemberModeration(id, MemberModeration::Kick), warning(), Act::Neutral))
            .push(action_btn(ICON_BAN, "action_ban", Message::AskMemberModeration(id, MemberModeration::Ban), danger(), Act::Danger));
    }
    let controls = row![
        container(moderation.wrap().vertical_spacing(6)).width(Fill),
        button(text(tr("action_done"))).on_press(Message::PopupBack).style(chip_button_style),
    ].spacing(8).align_y(Center);
    let footer = column![iced::widget::rule::horizontal(1), controls].spacing(10);
    card_footer(&app.shown_name(id, &member.name), body, footer)
}

fn member_connection_action<'a>(member: &super::Member, link: Option<&LinkInfo>) -> Element<'a, Message> {
    let id = member.steam_id;
    let mut label = row![
        tinted_glyph(ICON_NETWORK, 14.0, icon_tint()),
        text(tr("card_diagnostics")).size(13),
    ].spacing(7).align_y(Center);
    if !member.connecting && let Some(link) = link && link.silent == 0
        && let Some(ms) = link.ping.or(member.has_link.then_some(member.ping_ms)).filter(|ms| *ms >= 0)
    {
        label = label.push(text(format!("{ms} ms")).size(12).style(colored(ping_tier(Some(ms)))));
    }
    button(label).on_press(Message::OpenDiagnostics(id)).style(chip_button_style).padding([5, 8]).into()
}

#[cfg(feature = "addons")]
fn member_slider(id: u64, addon: String, slider: super::addons::MemberSlider, value: u16) -> Element<'static, Message> {
    let change = move |value, save| Message::ChangeMemberSlider {
        member: id, addon: addon.clone(), key: slider.key.clone(), value, save,
    };
    let decrease = button(text("−")).style(chip_button_style).padding([4, 10])
        .on_press_maybe((value > slider.min).then(|| change(value.saturating_sub(slider.step).max(slider.min), true)));
    let increase = button(text("+")).style(chip_button_style).padding([4, 10])
        .on_press_maybe((value < slider.max).then(|| change(value.saturating_add(slider.step).min(slider.max), true)));
    let numeric = format!("{value}{}", slider.unit);
    let gauge = iced::widget::slider(slider.min..=slider.max, value, move |v| change(v, false))
        .step(slider.step)
        .default(slider.default)
        .on_release(Message::SaveMemberSettings);
    column![
        row![text(slider.label).size(13), Space::new().width(Fill), text(numeric).size(13)].spacing(8).align_y(Center),
        row![decrease, gauge, increase].spacing(10).align_y(Center),
    ].spacing(5).into()
}

fn member_moderation_card(app: &App, id: u64, action: MemberModeration) -> Element<'_, Message> {
    let Some(member) = app.member_for_actions(id).filter(|_| app.can_moderate_member(id)) else {
        return card(tr("member_details"), text(tr("member_no_longer_here")));
    };
    let (label, hint) = match action {
        MemberModeration::Kick => ("action_kick", "tip_kick"),
        MemberModeration::Ban => ("action_ban", "tip_ban"),
    };
    card_footer(
        tr(label),
        column![
            text(app.shown_name(id, &member.name)).size(16),
            text(tr(hint)).size(13).style(colored(muted())),
        ].spacing(5),
        row![
            Space::new().width(Fill),
            button(text(tr("action_cancel"))).on_press(Message::PopupBack).style(chip_button_style).id(super::focus_nav::PRIMARY),
            button(text(tr(label))).on_press(Message::ConfirmMemberModeration(id, action)).style(danger_round),
        ].spacing(8).align_y(Center),
    )
}

fn close_confirm_card(app: &App) -> Element<'_, Message> {
    let quit = button(text(tr("close_action_quit"))).on_press(Message::CloseChoice(CloseAction::Quit)).style(danger_round);
    if !app.tray_usable() {
        let cancel = button(text(tr("action_cancel"))).on_press(Message::PopupBack).style(chip_button_style);
        return card(tr("close_title"), row![Space::new().width(Fill), cancel, quit].spacing(8).align_y(Center));
    }
    let remember = checkbox(app.remember_close)
        .label(tr("close_remember"))
        .on_toggle(Message::RememberCloseToggled);
    card(
        tr("close_title"),
        column![
            text(tr("close_subtitle")).size(13).style(colored(muted())),
            remember,
            row![
                Space::new().width(Fill),
                button(text(tr("close_action_tray")))
                    .on_press(Message::CloseChoice(CloseAction::Tray))
                    .style(chip_button_style),
                quit,
            ]
            .spacing(8)
            .align_y(Center),
        ]
        .spacing(12),
    )
}

// ---- helpers ----

fn modal_backdrop<'a>(content: Element<'a, Message>, scroll_card: bool) -> Element<'a, Message> {
    // Cap the card to the window height and scroll it if taller (large UI scale or small window); a card with its own scrolling body rarely reaches this, so double scrollbars do not appear.
    let frame = neon::ModalFrame::new();
    let max_height = modal_max_h();
    let centered = container(opaque(frame.card(content, max_height))).center_x(Fill);
    let card: Element<_> = if scroll_card { scrollable(centered).into() } else { centered.into() };
    let capped = container(card).max_height(max_height).width(Fill);
    let backdrop = center(capped).padding(24).style(|_| container::Style {
        background: Some(scrim().into()),
        ..Default::default()
    });
    frame.backdrop(backdrop.into())
}

/// These bars sit outside the modal layer, so they dim themselves.
fn dimmed_under_modal<'a>(app: &App, bar: Element<'a, Message>) -> Element<'a, Message> {
    if app.popup == super::Popup::None {
        return bar;
    }
    let scrim_layer = container(Space::new().width(Fill).height(Fill)).style(|_| container::Style { background: Some(scrim().into()), ..Default::default() });
    stack![bar, scrim_layer].into()
}

fn modal(content: Element<'_, Message>) -> Element<'_, Message> {
    opaque(mouse_area(modal_backdrop(content, true)).on_press(Message::ClosePopup))
}

fn blocking_modal(content: Element<'_, Message>) -> Element<'_, Message> {
    opaque(modal_backdrop(content, true))
}

thread_local! {
    // Set once per view build (compose_body), read by card_head for the back arrow. Safe as a thread-local: the view is built synchronously on the UI thread.
    static CAN_GO_BACK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn card_head(title: &str) -> Element<'static, Message> {
    let mut head = row![].align_y(Center).spacing(6);
    // Chrome: keyboard and controller focus starts on the card's content, not on these.
    let chrome = |label: Element<'static, Message>, msg: Message| {
        button(label).on_press(msg).style(icon_button_style).padding([6, 12]).id(super::focus_nav::CHROME)
    };
    if CAN_GO_BACK.with(std::cell::Cell::get) {
        head = head.push(chrome(text("\u{2190}").size(18).into(), Message::PopupBack));
    }
    let head = head.push(section_title(title))
        .push(Space::new().width(Fill))
        .push(chrome(text("\u{2715}").size(14).into(), Message::ClosePopup));
    if neon::enabled() {
        let line = container(Space::new().height(1)).width(Fill)
            .style(|_| container::Style::default().background(alpha(muted(), 0.24)));
        stack![head, container(line).align_bottom(Fill)].into()
    } else {
        head.into()
    }
}

/// Room on both sides for a focus ring (3 px gap plus a 2 px line), and on the right for the
/// scrollbar too, so a full-width row's ring is never cut off or covered.
fn scroll_padded<'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    container(content.into())
        .padding(iced::Padding { top: 5.0, right: 17.0, bottom: 5.0, left: 5.0 })
        .into()
}

// Capped in height so a tall card scrolls rather than spilling its footer off-screen: a Shrink-height scrollable does not self-clamp, so the cap is what keeps Done on screen.
fn card_scroll_body<'a>(body: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    container(scrollable(scroll_padded(body)))
        .max_height(modal_body_max())
        .into()
}

const CARD_PADDING: f32 = 18.0;

fn modal_panel<'a>(body: impl Into<Element<'a, Message>>, width: f32) -> Element<'a, Message> {
    let face = container(body).style(card_style).padding(CARD_PADDING).width(Fill);
    let mut glass = Element::from(face);
    if neon::enabled() && let Some(image) = super::theme::background_frost().or_else(background_image) {
        glass = stack![glass].push_under(super::frost::frost(image, radius_panel())).into();
    }
    let card = container(glass).max_width(width);
    if neon::enabled() { card.width(width).into() } else { card.into() }
}

fn card<'a>(title: &str, body: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    modal_panel(column![card_head(title), card_scroll_body(body)].spacing(14), 520.0)
}

// Like card, but with a footer pinned below the scrolling body, so a tall form scrolls its body while the footer stays put.
fn card_footer<'a>(
    title: &str,
    body: impl Into<Element<'a, Message>>,
    footer: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    modal_panel(column![card_head(title), card_scroll_body(body), footer.into()].spacing(14), 520.0)
}

fn placeholder(s: &str) -> Element<'_, Message> {
    container(text(s.to_string()).size(13).style(colored(muted())))
        .center_x(Fill)
        .center_y(Fill)
        .into()
}

fn panel_fill<'a>(app: &App, content: impl Into<Element<'a, Message>>) -> container::Container<'a, Message> {
    container(content).style(pane_style(app)).padding(14).width(Fill).height(Fill)
}

/// The theme's group for this panel (or the fallback's, when that panel is folded away), laid
/// under the glass at the place and size it had in the design frame.
fn under_glass<'a>(app: &App, glass: Element<'a, Message>, anchor: Anchor, fallback: Option<Anchor>) -> Element<'a, Message> {
    // Bottom to top: the frosted picture, then the art pinned to this panel, then the glass. The
    // frost is the picture without the pinned art, so above it the art would vanish.
    let joined = app.gapless();
    let frosted = |el: Element<'a, Message>| {
        if joined && neon::enabled() { return el; }
        let el = frosted(app, el, radius_panel());
        if joined { el } else { neon::framed(el, Some(anchor)) }
    };
    let Some(layer) = background_layer(anchor).or_else(|| fallback.and_then(background_layer)) else { return frosted(glass) };
    let inset = radius_panel();
    let art = responsive(move |size| {
        let (w, h) = (size.width - 2.0 * inset, size.height - 2.0 * inset);
        if w < 1.0 || h < 1.0 {
            return Space::new().into();
        }
        let mut lh = layer.h * h;
        let mut lw = lh * layer.aspect;
        if lw > w {
            lw = w;
            lh = lw / layer.aspect;
        }
        let x = (inset + layer.x * w).clamp(0.0, (size.width - lw).max(0.0));
        let y = (inset + layer.y * h).clamp(0.0, (size.height - lh).max(0.0));
        container(
            iced::widget::image(layer.image.clone())
                .width(Length::Fixed(lw))
                .height(Length::Fixed(lh))
                .content_fit(iced::ContentFit::Contain),
        )
        .padding(iced::Padding { top: y, right: 0.0, bottom: 0.0, left: x })
        .into()
    });
    frosted(stack![glass].push_under(art).into())
}

fn bare_style(_theme: &iced::Theme) -> container::Style {
    container::Style::default()
}

fn pane_style(app: &App) -> fn(&iced::Theme) -> container::Style {
    if app.gapless() && neon::enabled() {
        return bare_style;
    }
    panel_style
}

fn panel_style(_theme: &iced::Theme) -> container::Style {
    if let Some(style) = neon::panel(radius_panel(), Panel::Main) {
        return style;
    }
    container::Style {
        background: Some(panel().into()),
        border: iced::Border { radius: radius_panel().into(), width: 0.0, color: Color::TRANSPARENT },
        ..Default::default()
    }
}

fn checkbox<'a>(checked: bool) -> iced_checkbox::Checkbox<'a, Message> {
    iced_checkbox(checked).style(checkbox_style)
}

fn checkbox_style(theme: &iced::Theme, status: iced_checkbox::Status) -> iced_checkbox::Style {
    use iced_checkbox::Status;
    let base = iced_checkbox::primary(theme, status);
    let (state, checked) = match status {
        Status::Active { is_checked } => (button::Status::Active, is_checked),
        Status::Hovered { is_checked } => (button::Status::Hovered, is_checked),
        Status::Disabled { is_checked } => (button::Status::Disabled, is_checked),
    };
    let Some(control) = neon::button_style(state, Control::Neutral) else { return base };
    iced_checkbox::Style {
        background: if checked { base.background } else { Color::BLACK.into() },
        border: iced::Border { radius: base.border.radius, ..control.border },
        ..base
    }
}

/// A consent box for sensitive data: red, so it is read before it is ticked.
fn danger_checkbox_style(theme: &iced::Theme, status: iced_checkbox::Status) -> iced_checkbox::Style {
    let base = checkbox_style(theme, status);
    let checked = matches!(status, iced_checkbox::Status::Active { is_checked: true } | iced_checkbox::Status::Hovered { is_checked: true });
    iced_checkbox::Style {
        background: if checked { danger().into() } else { base.background },
        border: iced::Border { color: danger(), ..base.border },
        text_color: Some(danger()),
        ..base
    }
}

/// Modal cards: a translucent theme panel would let the page under the card show through.
fn card_style(theme: &iced::Theme) -> container::Style {
    let surface = if neon::enabled() { alpha(panel(), panel().a.max(0.88)) } else { panel_opaque() };
    container::Style { background: Some(surface.into()), ..panel_style(theme) }
}

fn round_pick_style(theme: &iced::Theme, status: pick_list::Status) -> pick_list::Style {
    let base = pick_list::default(theme, status);
    let state = match status {
        pick_list::Status::Active => button::Status::Active,
        pick_list::Status::Hovered => button::Status::Hovered,
        pick_list::Status::Opened { .. } => button::Status::Pressed,
    };
    if let Some(neon) = neon::button_style(state, Control::Neutral) {
        return pick_list::Style { background: Color::TRANSPARENT.into(), border: neon.border, ..base };
    }
    pick_list::Style { border: iced::Border { radius: radius_button().into(), ..base.border }, ..base }
}

fn pick_like_button_style(theme: &iced::Theme, status: button::Status) -> button::Style {
    let pick = round_pick_style(
        theme,
        match status {
            button::Status::Hovered | button::Status::Pressed => pick_list::Status::Hovered,
            _ => pick_list::Status::Active,
        },
    );
    button::Style { background: Some(pick.background), text_color: pick.text_color, border: pick.border, ..Default::default() }
}

fn round_input_style(theme: &iced::Theme, status: text_input::Status) -> text_input::Style {
    let base = text_input::default(theme, status);
    let state = match status {
        text_input::Status::Active => button::Status::Active,
        text_input::Status::Hovered => button::Status::Hovered,
        text_input::Status::Focused { .. } => button::Status::Pressed,
        text_input::Status::Disabled => button::Status::Disabled,
    };
    if let Some(neon) = neon::button_style(state, Control::Neutral) {
        return text_input::Style { background: Color::BLACK.into(), border: neon.border, ..base };
    }
    text_input::Style { border: iced::Border { radius: radius_button().into(), ..base.border }, ..base }
}

fn note_editor_style(theme: &iced::Theme, status: text_editor::Status) -> text_editor::Style {
    let base = text_editor::default(theme, status);
    let state = match status {
        text_editor::Status::Active => button::Status::Active,
        text_editor::Status::Hovered => button::Status::Hovered,
        text_editor::Status::Focused { .. } => button::Status::Pressed,
        text_editor::Status::Disabled => button::Status::Disabled,
    };
    if let Some(control) = neon::button_style(state, Control::Neutral) {
        return text_editor::Style { background: Color::BLACK.into(), border: control.border, ..base };
    }
    base
}

fn section_title(s: &str) -> Element<'static, Message> {
    // Never wrap a panel heading: when the members panel is dragged narrow, a wrapped title would push the button below onto a second line.
    shadowed(s.to_string(), 15.0, super::theme::text(), None)
}

/// Text that stays legible over a see-through panel: a dark copy one pixel down and right under
/// it, since iced text has no shadow of its own.
fn decorated_name(s: String, size: f32, color: Color, style: Option<u8>, phase: f32) -> Element<'static, Message> {
    let Some(style @ (0 | 2..=7)) = style else { return shadowed(s, size, color, None) };
    let face = text(s).size(size).wrapping(text::Wrapping::None);
    super::shadowed::Shadowed::new(Space::new(), face).with_effect(style, phase).into()
}

fn shadowed(s: String, size: f32, color: Color, font: Option<iced::Font>) -> Element<'static, Message> {
    let make = |c: Color| {
        let t = text(s.clone()).size(size).style(colored(c)).wrapping(iced::widget::text::Wrapping::None);
        match font {
            Some(f) => t.font(f),
            None => t,
        }
    };
    super::shadowed::Shadowed::new(make(Color { a: 0.7, ..Color::BLACK }), make(color)).into()
}

/// The themes as a library: the built-in look, each pack's themes (shown to everyone, locked
/// for a player without the pack), and the theme files of the player and of theme addons.
fn theme_groups(app: &App) -> Vec<(&'static str, Vec<Element<'_, Message>>)> {
    let (worn, worn_colors) = app.worn_theme();
    let current = if worn.is_empty() { super::theme::BUILT_IN } else { worn };
    let tile = |name: &str, locked: Option<super::theme::Source>| {
        let fresh = app.fresh(&format!("theme:{name}"));
        let msg = Message::ThemeChanged(name.to_string());
        item_tile(app, theme_preview(name, worn_colors), theme_label(name).to_string(), current == name, locked, fresh, msg)
    };
    let mut groups = vec![("themes_included", vec![tile(super::theme::BUILT_IN, None)])];
    for source in super::theme::Source::ALL {
        let tiles: Vec<_> = super::theme::BUNDLED
            .iter()
            .filter(|b| b.source == source)
            .map(|b| tile(b.name, (!app.owns(source)).then_some(source)))
            .collect();
        if !tiles.is_empty() {
            groups.push((source.key(), tiles));
        }
    }
    groups
}

/// A theme's name without its pack prefix: the heading above it already names the pack.
fn theme_label(name: &str) -> &str {
    if name == super::theme::BUILT_IN {
        return "Porthole";
    }
    match super::theme::bundled(name) {
        Some(b) => tr(b.label),
        None => name.split_once(": ").map_or(name, |(_, short)| short),
    }
}

/// Banner colour picks, each as one dot of its colour ("Original" as the banners' own gold).
fn banner_color_chips(app: &App) -> Vec<Element<'_, Message>> {
    use super::theme::{BANNER_COLORS, banner_color};
    BANNER_COLORS
        .iter()
        .map(|(key, label, _)| {
            let dot = match *key {
                "original" => Color::from_rgb8(0xD9, 0xB2, 0x5A),
                k => banner_color(k).map_or(muted(), |c| Color { a: 1.0, ..c }),
            };
            color_chip([dot; 1], tr(label).to_string(), app.config.banner_color == *key, Message::BannerColorChosen(key.to_string()))
        })
        .collect()
}

/// The banner tints a player can pick, each a dot of its colour. "Adaptive" leaves the banner to
/// each viewer's scheme, as before tints existed; its dot is the scheme's banner colour.
fn banner_tint_chips(app: &App) -> Vec<Element<'_, Message>> {
    let chosen = app.config.supporter_banner_tint;
    let scheme = super::theme::banner_color("").map_or(Color::from_rgb8(0xD9, 0xB2, 0x5A), |c| Color { a: 1.0, ..c });
    let adaptive = color_chip([scheme], tr("banner_tint_adaptive").to_string(), chosen == 0, Message::BannerTintChosen(0));
    std::iter::once(adaptive)
        .chain(super::theme::BANNER_TINTS.iter().enumerate().map(|(i, (label, _))| {
            let pick = i as u8 + 1;
            let dot = super::theme::banner_tint_color(pick).unwrap_or(muted());
            color_chip([dot], tr(label).to_string(), chosen == pick, Message::BannerTintChosen(pick))
        }))
        .collect()
}

/// The colour schemes, each as its own colours.
fn scheme_chips(app: &App) -> Vec<Element<'_, Message>> {
    let (theme, colors) = app.worn_theme();
    let worn = super::theme::effective_colors(theme, colors);
    super::theme::SCHEMES.iter().map(|scheme| color_chip(
        super::theme::scheme_swatch(scheme.key),
        tr(scheme.label).to_string(),
        worn == Some(scheme.key),
        Message::ColorsChosen(scheme.key.to_string()),
    )).collect()
}

/// A star beside a stepper whose value the player changed from the background's own; hovering
/// it names that value.
fn changed_mark(own: Option<String>) -> Element<'static, Message> {
    let Some(own) = own else { return Space::new().width(Length::Fixed(10.0)).into() };
    tooltip(
        text("*").size(15).style(colored(name_accent())).width(Length::Fixed(10.0)),
        container(text(tr("appearance_theme_value").replace("{value}", &own)).size(11)).padding(8).max_width(260).style(tip_style),
        tooltip::Position::Top,
    )
    .gap(4)
    .into()
}

fn blur_control<'a>(own: Option<String>, follows_theme: bool) -> Element<'a, Message> {
    use super::theme::PANEL_BLUR_MAX;
    const STEP: f32 = 2.0;
    let blur = super::theme::panel_blur();
    let value = blur.unwrap_or(0.0).round();
    let dec = blur.filter(|b| *b > 0.0).map(|_| Message::PanelBlurChanged(Some((value - STEP).max(0.0))));
    let inc = blur.filter(|b| *b < PANEL_BLUR_MAX).map(|_| Message::PanelBlurChanged(Some((value + STEP).min(PANEL_BLUR_MAX))));
    let shown = match blur {
        Some(_) => format!("{value} px"),
        None => "-".to_string(),
    };
    let default = checkbox(follows_theme).label(tr("colors_default")).on_toggle(move |checked| {
        Message::PanelBlurChanged(if checked { None } else { blur })
    });
    let steps = row![changed_mark(own), square_button("\u{2212}", dec), text(shown).size(14).width(48), square_button("+", inc)]
        .spacing(6)
        .align_y(Center);
    row![steps, default].spacing(10).align_y(Center).into()
}

fn opacity_control<'a>(own: Option<String>, follows_theme: bool) -> Element<'a, Message> {
    use super::theme::PANEL_OPACITY_MIN;
    const STEP: f32 = 0.05;
    let opacity = super::theme::panel_opacity();
    let percent = opacity.map(|o| (o * 100.0).round());
    let value = percent.unwrap_or(100.0) / 100.0;
    let dec = percent.filter(|p| *p > PANEL_OPACITY_MIN * 100.0).map(|_| Message::PanelOpacityChanged(Some((value - STEP).max(PANEL_OPACITY_MIN))));
    let inc = percent.filter(|p| *p < 100.0).map(|_| Message::PanelOpacityChanged(Some((value + STEP).min(1.0))));
    let shown = percent.map_or("-".to_string(), |p| format!("{p} %"));
    let default = checkbox(follows_theme).label(tr("colors_default")).on_toggle(move |checked| {
        Message::PanelOpacityChanged(if checked { None } else { opacity })
    });
    let steps = row![changed_mark(own), square_button("\u{2212}", dec), text(shown).size(14).width(48), square_button("+", inc)]
        .spacing(6)
        .align_y(Center);
    row![steps, default].spacing(10).align_y(Center).into()
}

fn theme_preview<'a>(name: &str, colors: &str) -> Element<'a, Message> {
    match super::theme::theme_thumbnail(name, colors) {
        Some(thumb) => iced::widget::image(thumb)
            .width(Length::Fixed(72.0))
            .height(Length::Fixed(40.0))
            .content_fit(iced::ContentFit::Fill)
            .border_radius(radius_chip())
            .into(),
        None => empty_preview(),
    }
}

/// A preferred-renderer option. The tuple is the value stored in config ("" = automatic); the
/// label is localised for the plain words and literal for the graphics-API names.
#[derive(Clone, Copy, PartialEq, Eq)]
struct RenderPick(&'static str);

impl std::fmt::Display for RenderPick {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self.0 {
            "" => tr("renderer_automatic"),
            "dx12" => "Direct3D 12",
            "vulkan" => "Vulkan",
            "gl" => "OpenGL",
            "metal" => "Metal",
            "software" => tr("renderer_software"),
            other => other,
        })
    }
}

pub(super) fn renderer_name(value: &'static str) -> String {
    RenderPick(value).to_string()
}

fn render_backend_options() -> Vec<RenderPick> {
    let mut v = vec![RenderPick("")];
    #[cfg(target_os = "windows")]
    v.extend([RenderPick("dx12"), RenderPick("vulkan"), RenderPick("gl")]);
    #[cfg(target_os = "macos")]
    v.push(RenderPick("metal"));
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    v.extend([RenderPick("vulkan"), RenderPick("gl")]);
    v.push(RenderPick("software"));
    v
}

fn render_backend_value(c: &Config) -> &'static str {
    match c.render_backend.as_deref() {
        Some("dx12") => "dx12",
        Some("vulkan") => "vulkan",
        Some("gl") => "gl",
        Some("metal") => "metal",
        Some("software") => "software",
        _ => "",
    }
}

fn render_picker<'a>(c: &Config) -> Element<'a, Message> {
    pick_list(render_backend_options(), Some(RenderPick(render_backend_value(c))), |p| {
        Message::RenderBackendChanged(p.0.to_string())
    })
    .style(round_pick_style)
    .padding([6, 10])
    .into()
}

fn ui_scale_control<'a>(scale: f32) -> Element<'a, Message> {
    let dec = if scale > UI_SCALE_MIN {
        Some(Message::UiScaleChanged(Config::clamp_scale(scale - UI_SCALE_STEP)))
    } else {
        None
    };
    let inc = if scale < UI_SCALE_MAX {
        Some(Message::UiScaleChanged(Config::clamp_scale(scale + UI_SCALE_STEP)))
    } else {
        None
    };
    row![
        square_button("\u{2212}", dec),
        text(format!("{}%", (scale * 100.0).round() as i32)).size(14).width(Length::Fixed(48.0)),
        square_button("+", inc),
    ]
    .spacing(6)
    .align_y(Center)
    .into()
}

fn gap_control<'a>(app: &App) -> Element<'a, Message> {
    use super::config::{PANEL_GAP_MAX, PANEL_GAP_STEP};
    let choices = [tr("renderer_automatic"), tr("lobby_addon_on"), tr("appearance_off")];
    let selected = match app.config.gapless_panels { None => 0, Some(false) => 1, Some(true) => 2 };
    let mode = pick_list(choices, Some(choices[selected]), move |label| {
        Message::PanelLayoutChanged(if label == choices[0] { None } else { Some(label == choices[2]) })
    }).style(round_pick_style);
    let enabled = !app.gapless();
    let gap = app.config.panel_gap;
    let dec = (enabled && gap > 0).then(|| Message::PanelGapChanged(gap.saturating_sub(PANEL_GAP_STEP)));
    let inc = (enabled && gap < PANEL_GAP_MAX).then(|| Message::PanelGapChanged((gap + PANEL_GAP_STEP).min(PANEL_GAP_MAX)));
    row![Space::new().width(10),
        square_button("\u{2212}", dec),
        text(format!("{} px", if enabled { gap } else { 0 })).size(14).width(Length::Fixed(48.0)),
        square_button("+", inc), mode,
    ]
    .spacing(6)
    .align_y(Center)
    .into()
}

const RATE_FIRST_WAITS: [u64; 8] = [5, 10, 15, 30, 60, 120, 300, 600];
const RATE_LONGEST_WAITS: [u64; 7] = [60, 120, 300, 600, 900, 1800, 3600];

/// One group of the limits on wrong passwords: tries before a wait (0 = no limit), the first wait
/// and the longest.
fn rate_limit_row<'a>(label: &'a str, (after, first, longest): (u32, u64, u64), keys: [super::RateKey; 3], most_tries: u32) -> Element<'a, Message> {
    let time = |secs: u64| if secs < 120 { format!("{secs} s") } else { format!("{} min", secs / 60) };
    let stepper = |caption: &'a str, value: String, dec: Option<Message>, inc: Option<Message>| {
        column![
            text(caption).size(11).style(colored(muted())),
            row![square_button("\u{2212}", dec), text(value).size(14).width(Length::Fixed(52.0)), square_button("+", inc)].spacing(6).align_y(Center),
        ]
        .spacing(4)
    };
    // The next value down and up a ladder from wherever a hand-edited file left the number.
    let ladder = |steps: &[u64], now: u64, key: super::RateKey| {
        let dec = steps.iter().rev().find(|s| **s < now).map(|s| Message::RateLimitChanged(key, *s));
        let inc = steps.iter().find(|s| **s > now).map(|s| Message::RateLimitChanged(key, *s));
        (dec, inc)
    };
    let tries = (
        (after > 0).then(|| Message::RateLimitChanged(keys[0], u64::from(after) - 1)),
        (after < most_tries).then(|| Message::RateLimitChanged(keys[0], u64::from(after) + 1)),
    );
    let (first_dec, first_inc) = ladder(&RATE_FIRST_WAITS, first, keys[1]);
    let (longest_dec, longest_inc) = ladder(&RATE_LONGEST_WAITS, longest, keys[2]);
    column![
        text(label),
        row![
            stepper(tr("settings_rate_tries"), if after == 0 { "\u{221E}".to_owned() } else { after.to_string() }, tries.0, tries.1),
            stepper(tr("settings_rate_first"), time(first), first_dec, first_inc),
            stepper(tr("settings_rate_longest"), time(longest), longest_dec, longest_inc),
        ]
        .spacing(18),
    ]
    .spacing(8)
    .into()
}

fn reconnect_hold_control<'a>(secs: u32) -> Element<'a, Message> {
    use super::config::{RECONNECT_HOLD_MAX, RECONNECT_HOLD_MIN, RECONNECT_HOLD_STEP};
    let dec = (secs > RECONNECT_HOLD_MIN)
        .then(|| Message::ReconnectHoldChanged(secs.saturating_sub(RECONNECT_HOLD_STEP)));
    let inc = (secs < RECONNECT_HOLD_MAX)
        .then(|| Message::ReconnectHoldChanged(secs + RECONNECT_HOLD_STEP));
    row![
        square_button("\u{2212}", dec),
        text(format!("{secs}s")).size(14).width(Length::Fixed(48.0)),
        square_button("+", inc),
    ]
    .spacing(6)
    .align_y(Center)
    .into()
}

/// A fixed square with the glyph centred, so minus and plus come out the same size although their
/// glyphs differ in width.
fn square_button<'a>(glyph: &'static str, on: Option<Message>) -> Element<'a, Message> {
    let content = container(text(glyph).size(16))
        .center_x(Length::Fixed(20.0))
        .center_y(Length::Fixed(20.0));
    let mut b = button(content).style(chip_button_style).padding(4);
    if let Some(m) = on {
        b = b.on_press(m);
    }
    b.into()
}

fn setting_row<'a>(label: &'a str, control: Element<'a, Message>) -> Element<'a, Message> {
    row![
        text(label).width(Length::FillPortion(2)),
        container(control).align_x(Right).width(Length::FillPortion(2)),
    ]
    .align_y(Center)
    .into()
}

fn hint_button(title: &'static str, body: &'static str) -> Element<'static, Message> {
    button(container(text("?").size(13).style(colored(muted()))).center_x(Length::Fixed(18.0)).center_y(Length::Fixed(18.0)))
        .style(chip_button_style)
        .padding(3)
        .id(super::focus_nav::ASIDE)
        .on_press(Message::OpenHint(title, body))
        .into()
}

fn setting_row_hint<'a>(label: &'a str, control: Element<'a, Message>, title: &'static str, body: &'static str) -> Element<'a, Message> {
    row![container(setting_row(label, control)).width(Fill), hint_button(title, body)].spacing(8).align_y(Center).into()
}

fn hint_toggle(hint_key: String, open: bool) -> Element<'static, Message> {
    let color = if open { name_accent() } else { muted() };
    button(
        container(text("?").size(13).style(colored(color)))
            .center_x(Length::Fixed(18.0))
            .center_y(Length::Fixed(18.0)),
    )
    .style(chip_button_style)
    .padding(3)
    .id(super::focus_nav::ASIDE)
    .on_press(Message::ToggleSettingHint(hint_key))
    .into()
}

fn settings_item<'a>(
    app: &App,
    control: Element<'a, Message>,
    hint_key: &'static str,
) -> Element<'a, Message> {
    settings_item_colored(app, control, hint_key, muted())
}

fn settings_item_colored<'a>(
    app: &App,
    control: Element<'a, Message>,
    hint_key: &'static str,
    hint_color: Color,
) -> Element<'a, Message> {
    hint_item(app, control, hint_key, tr(hint_key), hint_color)
}

/// A control with a `?` that folds its help text out underneath; `key` only has to be unique.
fn hint_item<'a>(app: &App, control: Element<'a, Message>, key: &str, hint: &str, color: Color) -> Element<'a, Message> {
    let open = app.settings_hint.as_deref() == Some(key);
    let head = row![container(control).width(Fill), hint_toggle(key.to_string(), open)]
        .spacing(8)
        .align_y(Center);
    let mut col = column![head].spacing(6);
    if open {
        col = col.push(text(hint.to_string()).size(11).style(colored(color)));
    }
    col.into()
}

/// Badges sit on banners of any colour, so each has a near-solid dark fill of its own.
fn badge_fill() -> Color {
    alpha(panel_opaque(), 0.92)
}

fn badge(s: &str) -> Element<'static, Message> {
    container(text(s.to_string()).size(10).style(colored(super::theme::text())))
        .padding([1, 5])
        .style(|_| container::Style {
            background: Some(badge_fill().into()),
            border: iced::Border { radius: radius_chip().into(), ..Default::default() },
            ..Default::default()
        })
        .into()
}

/// A member's badge by design: the Supporter badge (with its date when shown) or a pack's own. A
/// design this build does not know shows as the Supporter badge.
fn member_badge_label(style: u8, since: Option<u64>) -> String {
    match super::theme::BADGE_STYLES.get(style as usize).filter(|_| style > 0) {
        Some(design) => tr(design.key).to_lowercase(),
        None => match since {
            Some(ts) => tr("badge_supporter_since").replace("{date}", &ymd(ts)),
            None => tr("badge_supporter").to_string(),
        },
    }
}

fn badge_art(style: u8) -> (&'static [u8], Color) {
    let key = super::theme::BADGE_STYLES.get(style as usize).map(|d| d.key).unwrap_or("badge_plain");
    match key {
        "badge_boo" => (include_bytes!("../../assets/badges/boo.svg"), Color::from_rgb8(198, 229, 219)),
        "badge_happy_halloween" => (include_bytes!("../../assets/badges/jack.svg"), Color::from_rgb8(248, 164, 84)),
        "badge_trick_or_treat" => (include_bytes!("../../assets/badges/candy.svg"), Color::from_rgb8(231, 159, 214)),
        "badge_snow_day" => (include_bytes!("../../assets/badges/snow-crystal.svg"), Color::from_rgb8(163, 230, 251)),
        "badge_merry_christmas" => (include_bytes!("../../assets/badges/christmas-tree.svg"), Color::from_rgb8(126, 230, 158)),
        "badge_thin_ice" => (include_bytes!("../../assets/badges/thin-ice.svg"), Color::from_rgb8(151, 218, 255)),
        "badge_high_voltage" => (include_bytes!("../../assets/badges/high-voltage.svg"), Color::from_rgb8(255, 198, 106)),
        "badge_debt" => (include_bytes!("../../assets/badges/debt.svg"), warning()),
        "badge_night_shift" => (include_bytes!("../../assets/badges/night-shift.svg"), Color::from_rgb8(230, 163, 255)),
        "badge_neon" => (include_bytes!("../../assets/badges/open-late.svg"), Color::from_rgb8(129, 238, 234)),
        _ => (include_bytes!("../../assets/badges/supporter-heart.svg"), warning()),
    }
}

fn member_badge(packed: u32, since: Option<u64>) -> Element<'static, Message> {
    member_badge_with_label(packed, member_badge_label(packed as u8, since))
}

fn member_badge_with_label(packed: u32, label: String) -> Element<'static, Message> {
    let [style, icon, color, _] = packed.to_le_bytes();
    let part = |id: u8| id.checked_sub(1).filter(|&i| (i as usize) < super::theme::BADGE_STYLES.len()).unwrap_or(style);
    let glyph = badge_art(part(icon)).0;
    let ink = badge_art(part(color)).1;
    let mut body = row![].spacing(3).align_y(Center);
    if icon != super::theme::NO_BADGE_ICON {
        body = body.push(tinted_glyph(glyph, 12.0, ink));
    }
    let label = text(label).size(10).color(ink).wrapping(text::Wrapping::None);
    let body = body.push(label);
    container(body).padding([1, 4]).style(move |_| container::Style {
        background: Some(Color::from_rgb8(13, 14, 22).into()),
        border: iced::Border { radius: radius_chip().into(), width: 1.0, color: alpha(ink, 0.65) },
        ..Default::default()
    }).into()
}

/// The box every member face sits in: the 26 px avatar plus room for a frame around it.
const FACE_BOX: f32 = 40.0;

/// `dy` drops the avatar below the box centre, where the design wants headroom.
fn supporter_frame(inner: Element<'_, Message>, style: u8, dy: f32) -> Element<'_, Message> {
    match avatar_frame(style, 160) {
        Some(frame) => stack![
            container(inner)
                .center_x(Length::Fixed(FACE_BOX))
                .center_y(Length::Fixed(FACE_BOX))
                .padding(iced::Padding { top: dy * 2.0, ..Default::default() }),
            iced::widget::image(frame)
                .width(Length::Fixed(FACE_BOX))
                .height(Length::Fixed(FACE_BOX))
                .content_fit(iced::ContentFit::Contain),
        ]
        .width(Length::Fixed(FACE_BOX))
        .height(Length::Fixed(FACE_BOX))
        .into(),
        None => container(inner)
            .padding(2)
            .style(move |_| container::Style {
                border: iced::Border { radius: (frame_face(style).0 * super::theme::ROUNDED_AVATAR_RADIUS + 2.0).into(), width: 2.0, color: warning() },
                ..Default::default()
            })
            .into(),
    }
}

/// A face inside a frame: the avatar cut to the frame's window, or a stand-in cut the same way
/// when there is no avatar or the member is anonymized.
fn framed_face(m: &super::Member, anon: Option<usize>, style: u8, press: Option<Message>) -> Element<'static, Message> {
    let (px, dy) = frame_face(style);
    let shown = match anon {
        Some(slot) => Some(placeholder_avatar(style, super::palette::color(slot), ICON_USER, alpha(Color::BLACK, 0.55))),
        None => m
            .avatar_rgba
            .as_ref()
            .and_then(|raw| masked_avatar(style, m.steam_id, raw))
            .or_else(|| m.avatar.clone())
            .or_else(|| Some(placeholder_avatar(style, placeholder_tint(m.steam_id), ICON_USER, icon_tint()))),
    };
    supporter_frame(avatar_face(&shown, px, press), style, dy)
}

/// Muted blues (never a red/warning shade), six-way for per-user distinctness.
/// The accent muted toward a dark grey by a per-user share, so every theme's placeholders sit in
/// its own colour family.
fn placeholder_tint(steam_id: u64) -> Color {
    const SHARES: [f32; 6] = [0.42, 0.50, 0.56, 0.46, 0.60, 0.38];
    const GREY: (f32, f32, f32) = (0.10, 0.11, 0.12);
    let k = SHARES[(steam_id % SHARES.len() as u64) as usize];
    let p = primary();
    rgba(p.r * k + GREY.0 * (1.0 - k), p.g * k + GREY.1 * (1.0 - k), p.b * k + GREY.2 * (1.0 - k))
}

/// Formats a Unix timestamp (seconds) as YYYY-MM-DD in UTC, so the "Supporter
/// since" line needs no date-library dependency. Hinnant's civil_from_days.
fn ymd(unix: u64) -> String {
    let z = (unix / 86_400) as i64 + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}")
}

fn visibility_pick(v: Visibility, on_change: fn(Visibility) -> Message) -> Element<'static, Message> {
    pick_list(
        [Visibility::Public, Visibility::Friends, Visibility::Private],
        Some(v),
        on_change,
    ).style(round_pick_style).padding([6, 10])
    .into()
}

fn settings_button() -> Element<'static, Message> {
    header_icon(text("\u{2699}").size(16).into(), Message::ToggleSettings)
}

#[cfg(feature = "addons")]
fn addons_button() -> Element<'static, Message> {
    header_icon(glyph(ICON_PACKAGE, 17.0), Message::ShowAddons)
}

fn help_button() -> Element<'static, Message> {
    header_icon(text("?").size(16).into(), Message::OpenHelp)
}

fn appearance_button() -> Element<'static, Message> {
    header_icon(glyph(ICON_PALETTE, 17.0), Message::OpenAppearance)
}

fn friends_card(app: &App) -> Element<'_, Message> {
    // The host can always invite. A member can invite into a public lobby (anyone may join it
    // anyway) or, into a friends-only or private one, when the host lets members invite: the
    // invite also asks the host to whitelist the friend.
    let can_invite = app.role == Role::Hosting
        || (app.role == Role::Joined
            && (app.lobby_visibility == Some(Visibility::Public) || app.members_may_invite));
    card(tr("card_friends"), friends_body(app, can_invite))
}

/// Below this many friends a search box is just clutter.
const FRIEND_SEARCH_MIN: usize = 6;

fn friends_body(app: &App, can_invite: bool) -> Element<'_, Message> {
    // Anonymous mode has no Steam friends list; the hosts joined before stand in.
    if app.anonymous {
        let mut col = column![warning_label(tr("friends_anonymous"))].spacing(10);
        if app.config.recent_hosts.is_empty() {
            col = col.push(text(tr("home_recent_empty")).size(13).style(colored(muted())));
        }
        for host in &app.config.recent_hosts {
            col = col.push(recent_host_row(app, host));
        }
        return col.into();
    }
    if app.friends.is_empty() {
        return text(tr("friends_none")).size(13).style(colored(muted())).into();
    }
    let mut col = column![].spacing(10);
    if app.friends.len() > FRIEND_SEARCH_MIN {
        col = col.push(
            text_input(tr("friends_search"), &app.friend_search).style(round_input_style)
                .on_input(Message::FriendSearchChanged)
                .size(14)
                .width(Fill),
        );
    }
    let q = app.friend_search.trim();
    let manage = app.managing_invites();
    let fav = &app.config.favourite_friends;
    // Groups: favourites, then friends in Porthole now, then hosts joined before, then the rest;
    // each group puts the ones that also fit a later group first. Inside a group: in a game, then
    // online, away, offline; then the most recent join; then by name.
    let recent = |id: u64| app.config.recent_hosts.iter().position(|h| h.steam_id == id);
    let presence = |s: FriendStatus| match s {
        FriendStatus::Hosting | FriendStatus::InLobby | FriendStatus::InGame => 0,
        FriendStatus::Online => 1,
        FriendStatus::Away => 2,
        FriendStatus::Offline => 3,
    };
    let mut list: Vec<&Friend> = app.friends.iter().filter(|f| fuzzy_match(q, &f.name)).collect();
    list.sort_by_cached_key(|f| {
        let rank = recent(f.steam_id);
        (!fav.contains(&f.steam_id), !f.in_porthole, rank.is_none(), presence(f.status), rank, f.name.to_lowercase())
    });
    let mut rows = column![].spacing(10);
    let shown = list.len();
    for f in list {
        // Managed (invite-only) lists every invite; otherwise only a just-sent one or a member's shows.
        let invited = app.invited_friends.get(&f.steam_id).is_some_and(|inv| manage || inv.by != 0 || inv.fresh());
        #[cfg(feature = "addons")]
        let addons = app.friend_addons.get(&f.steam_id).map(|list| lobby_addon_lines(app, list)).unwrap_or_default();
        #[cfg(not(feature = "addons"))]
        let addons = Vec::new();
        rows = rows.push(friend_row(f, can_invite, invited, manage, fav.contains(&f.steam_id), addons));
    }
    if shown == 0 {
        col = col.push(text(tr("friends_no_match")).size(13).style(colored(muted())));
    } else {
        // A plain column: the enclosing card body (card_scroll_body) is the single scroll region, so a
        // long list scrolls inside the card without a nested scrollbar or stretching the modal.
        col = col.push(rows);
    }
    col.into()
}

/// Case-insensitive subsequence match: every character of `needle` appears in
/// `haystack` in order. Whitespace in the query is ignored. Names are already
/// sanitized, so this only sees printable characters. An empty query matches all.
fn fuzzy_match(needle: &str, haystack: &str) -> bool {
    let hay: Vec<char> = haystack.chars().flat_map(char::to_lowercase).collect();
    let mut hi = 0usize;
    for nc in needle.chars().filter(|c| !c.is_whitespace()).flat_map(char::to_lowercase) {
        loop {
            let Some(&hc) = hay.get(hi) else { return false };
            hi += 1;
            if hc == nc {
                break;
            }
        }
    }
    true
}

fn friend_row(
    f: &Friend,
    can_invite: bool,
    invited: bool,
    manage: bool,
    favourite: bool,
    addons: Vec<String>,
) -> Element<'_, Message> {
    // A star toggles this friend as a favourite (filled brand-blue when on); favourites sort to top.
    let star = with_tip(
        button(
            text(if favourite { "\u{2605}" } else { "\u{2606}" })
                .size(16)
                .style(colored(if favourite { primary() } else { muted() })),
        )
        .on_press(Message::ToggleFavourite(f.steam_id))
        .style(icon_button_style)
        .padding(4)
        .into(),
        if favourite { "tip_unfavourite" } else { "tip_favourite" },
    );
    let face = avatar_face(&f.avatar, 28.0, Some(Message::OpenProfile(f.steam_id)));
    // width(Fill) so the name yields to the buttons: a long localized label (Russian "Отменить
    // приглашение") would otherwise push them past the card edge.
    let mut name_line = row![text(&f.name).size(14)].spacing(5).align_y(Center);
    if f.has_password == Some(true) {
        name_line = name_line.push(tinted_glyph(ICON_LOCK, 11.0, muted()));
    }
    if !addons.is_empty() {
        name_line = name_line.push(addon_bubble(&addons, Message::Noop));
    }
    let mut status = row![text(status_label(f)).size(11).style(colored(status_color(f)))].spacing(6).align_y(Center);
    if let Some(players) = f.players {
        status = status.push(text(players.to_string()).size(11).style(colored(if players.full() { warning() } else { muted() })));
    }
    let name = column![name_line, status].spacing(1).width(Fill);

    let mut right = row![].spacing(6).align_y(Center);
    // Join is ALWAYS offered: primary when the friend hosts or sits in a lobby, grey otherwise, since
    // a press still falls back to a direct connect by SteamID. A known password prompts first.
    let join = if f.has_password == Some(true) {
        action_btn(ICON_LOGIN, "action_join", Message::JoinLockedDirect(f.steam_id), icon_tint(), Act::Primary)
    } else {
        // By the friend's id, never the lobby's: the lobby can be gone or in other hands.
        let hosting = f.joinable_lobby.is_some() || f.status == FriendStatus::InLobby;
        action_btn(ICON_LOGIN, "action_join", Message::JoinFriendDirect(f.steam_id), icon_tint(), if hosting { Act::Primary } else { Act::Neutral })
    };
    right = right.push(join);
    if can_invite {
        if manage && invited {
            // Invite-only lobby: an invited friend can be revoked. The invite persists in the
            // list here (no revert) so the host can always find and remove it.
            right = right.push(action_btn(
                ICON_USER_MINUS,
                "action_uninvite",
                Message::UninviteFriend(f.steam_id),
                icon_tint(),
                Act::Danger,
            ));
        } else if invited {
            // After inviting, the control shows a muted check for a few seconds (still clickable
            // to re-send), then reverts to the invite button so it never sticks. See InviteTick.
            right = right.push(action_btn(
                ICON_CHECK,
                "action_invited",
                Message::InviteFriend(f.steam_id),
                muted(),
                Act::Neutral,
            ));
        } else {
            right = right.push(action_btn(
                ICON_USER_PLUS,
                "action_invite",
                Message::InviteFriend(f.steam_id),
                icon_tint(),
                Act::Primary,
            ));
        }
    }
    row![star, face, name, right].spacing(10).align_y(Center).into()
}

fn status_color(f: &Friend) -> Color {
    match f.status {
        FriendStatus::Hosting | FriendStatus::InLobby | FriendStatus::Online => success(),
        FriendStatus::InGame => name_accent(),
        FriendStatus::Away => muted(),
        // Dimmer than Away, so an offline/invisible friend reads as reachable-but-not-here.
        FriendStatus::Offline => alpha(muted(), 0.6),
    }
}

fn status_label(f: &Friend) -> String {
    let base = match f.status {
        FriendStatus::Hosting => tr("friend_hosting"),
        FriendStatus::InLobby => tr("friend_in_lobby"),
        FriendStatus::InGame => tr("friend_in_game"),
        FriendStatus::Online => tr("friend_online"),
        FriendStatus::Away => tr("friend_away"),
        FriendStatus::Offline => tr("friend_offline"),
    };
    // The game a friend hosts or plays in a lobby, as their Steam status shows it: "Hosting
    // Minecraft". Steam names no other game than our own, so a game outside Porthole stays "In a game".
    match &f.game {
        Some(game) if f.status == FriendStatus::Hosting => format!("{base} {game}"),
        Some(game) if f.status == FriendStatus::InLobby => format!("{base}: {game}"),
        _ => base.to_string(),
    }
}

fn session_approvals_card(app: &App) -> Element<'_, Message> {
    let mut ports: Vec<_> = app.session_approved.iter().collect();
    ports.sort_by_key(|(k, _)| **k);
    let mut body = column![text(tr("session_approvals_intro")).size(13).style(colored(muted()))].spacing(12);
    if ports.is_empty() {
        body = body.push(text(tr("session_approvals_none")).size(13).style(colored(muted())));
    } else {
        let line = |&(proto, port): &(PortProto, u16), bound: &std::net::SocketAddr| {
            let state = if app.offered.contains_key(&(proto, port)) { "session_approval_offered" } else { "session_approval_withdrawn" };
            let (head_w, head) = port_head(&proto_str(proto).to_uppercase(), &port.to_string());
            let sub = format!("{bound}  {}", tr(state));
            (head_w.max(sub_width(&sub)), head, sub)
        };
        // One width for every row's port column, so the game names line up.
        let w = ports.iter().map(|(k, (bound, _))| line(k, bound).0).fold(0.0, f32::max);
        let rows = ports.into_iter().fold(column![].spacing(8), |col, (&(proto, port), (bound, label))| {
            let (_, head, sub) = line(&(proto, port), bound);
            col.push(
                row![
                    column![head, text(sub).size(10).style(colored(muted()))].spacing(1).width(Length::Fixed(w)),
                    text(label.clone()).size(13).width(Fill),
                    action_btn(ICON_CLOSE, "action_revoke", Message::ForgetApproval(proto, port), danger(), Act::Neutral),
                ]
                .spacing(10)
                .align_y(Center),
            )
        });
        body = body.push(rows);
        body = body.push(row![
            Space::new().width(Fill),
            action_btn(ICON_CLOSE, "action_revoke_all", Message::ForgetAllApprovals, danger(), Act::Neutral),
        ]);
    }
    card(tr("card_session_approvals"), body)
}

fn banned_card(app: &App) -> Element<'_, Message> {
    let body: Element<'_, Message> = if app.banned.is_empty() {
        text(tr("banned_none")).size(13).style(colored(muted())).into()
    } else {
        let rows = app.banned.iter().fold(column![].spacing(8), |col, (id, name)| {
            col.push(
                row![
                    text(app.shown_name(*id, name)).size(14),
                    Space::new().width(Fill),
                    action_btn(ICON_CHECK, "action_unban", Message::Unban(*id), success(), Act::Neutral),
                ]
                .align_y(Center),
            )
        });
        rows.into()
    };
    card(tr("card_banned"), body)
}

fn store_url(app_id: u32) -> String {
    format!("https://store.steampowered.com/app/{app_id}/")
}

/// One page per pack: a tab each (dotted while unopened or not owned), what the pack holds, and
/// the way to the store or a note that it is owned.
fn supporter_card(app: &App) -> Element<'_, Message> {
    let page = app.dlc_page;
    let pack = super::theme::dlc_pack(page);
    let mut tabs = row![].spacing(6);
    for p in &super::theme::DLC_PACKS {
        let tab = button(text(tr(p.source.key())).size(13))
            .on_press(Message::OpenDlc(p.source))
            .style(if p.source == page { selected_chip_style } else { chip_button_style })
            .padding([6, 12]);
        let dot = (app.dlc_unseen(p.source) || !app.owns(p.source)).then_some(app.attention_phase);
        tabs = tabs.push(with_dot(tab.into(), dot));
    }
    let mut body = column![tabs.wrap()].spacing(14);
    if app.owns(page) {
        body = body.push(text(tr("dlc_owned")).size(14).style(colored(success())));
    } else {
        body = body.push(text(tr("dlc_you_get")).size(14));
    }
    for (category, tiles) in pack_previews(app, page) {
        body = body.push(
            column![text(tr(category)).size(12).style(colored(muted())), iced::widget::Row::with_children(tiles).spacing(6).wrap().vertical_spacing(6)]
                .spacing(6),
        );
    }
    if let Some(app_id) = pack.app_id {
        let url = store_url(app_id);
        let copied = app.copied_flash.as_deref() == Some(url.as_str());
        body = body.push(row![text(url.clone()).size(13).width(Fill), copy_button(Message::CopyLocal(url.clone()), copied)].spacing(6).align_y(Center));
        body = body.push(
            row![
                button(text(tr("action_open_browser")).size(14)).on_press(Message::OpenSupporterBrowser).style(primary_round).id(super::focus_nav::PRIMARY),
                button(text(tr("action_open_steam")).size(14)).on_press(Message::OpenSupporterSteam).style(chip_button_style),
            ]
            .spacing(8)
            .align_y(Center),
        );
    } else {
        body = body.push(with_tip(button(text(tr("action_open_steam")).size(14)).style(chip_button_style).into(), "dlc_coming_soon"));
    }
    card(tr("action_support"), body)
}

fn pack_previews(app: &App, source: super::theme::Source) -> Vec<(&'static str, Vec<Element<'_, Message>>)> {
    use super::theme::{BADGE_STYLES, BANNER_STYLES, BUNDLED, FRAME_STYLES, NAME_STYLES};
    let tile = |el: Element<'static, Message>, label: String| -> Element<'static, Message> {
        let floor = Space::new().width(Length::Fixed(TILE_W)).height(Length::Fixed(0.0));
        container(
            column![floor, container(el).center_y(Length::Fixed(40.0)).padding([0, 4]), text(label).size(11).style(colored(muted()))]
                .spacing(4)
                .align_x(Center),
        )
        .padding(6)
        .style(|_| container::Style { background: Some(overlay(0.04).into()), border: iced::Border { radius: radius_chip().into(), ..Default::default() }, ..Default::default() })
        .into()
    };
    let mut out: Vec<(&'static str, Vec<Element<'_, Message>>)> = Vec::new();
    let backgrounds: Vec<_> = BUNDLED.iter().filter(|b| b.source == source).map(|b| tile(theme_preview(b.name, ""), theme_label(b.name).to_string())).collect();
    out.push(("appearance_background", backgrounds));
    let banners: Vec<_> = BANNER_STYLES
        .iter()
        .enumerate()
        .filter(|(_, d)| d.source == source)
        .filter_map(|(i, d)| {
            let img = banner_art(i as u8, 0, TILE_W, TILE_H, (0.0, 1.0), app.glow_phase)?;
            Some(tile(img, tr(d.key).to_string()))
        })
        .collect();
    out.push(("appearance_banner", banners));
    if let Some(me) = &app.preview_member {
        let frames: Vec<_> = FRAME_STYLES
            .iter()
            .enumerate()
            .filter(|(_, d)| d.source == source)
            .map(|(i, d)| tile(framed_face(me, None, i as u8, None), tr(d.key).to_string()))
            .collect();
        out.push(("appearance_frame", frames));
    }
    let mut badges = Vec::new();
    for (i, design) in BADGE_STYLES.iter().enumerate().filter(|(_, d)| d.source == source) {
        badges.push(tile(member_badge(i as u32, None), tr(design.key).to_string()));
        if i == 0 {
            let since = app.supporter_since.unwrap_or(SAMPLE_SINCE);
            badges.push(tile(member_badge(0, Some(since)), tr("badge_dated").to_string()));
        }
    }
    out.push(("appearance_badge", badges));
    let names: Vec<_> = NAME_STYLES
        .iter()
        .enumerate()
        .filter(|(_, d)| d.source == source)
        .map(|(i, d)| tile(decorated_name(tr("appearance_you").to_string(), 14.0, name_style_color(i as u8, app.glow_phase), Some(i as u8), app.glow_phase), tr(d.key).to_string()))
        .collect();
    out.push(("appearance_name", names));
    out.retain(|(_, tiles)| !tiles.is_empty());
    out
}

/// Everything about how Porthole looks: the window, and the items other players see on your row,
/// each picked from a visual library so a future inventory of granted items slots in unchanged.
fn appearance_card(app: &App) -> Element<'_, Message> {
    let c = &app.config;
    let owns = app.owns_any_dlc();
    let mut col = column![].spacing(14);
    col = col.push(section_title(tr("appearance_window")));
    col = col.push(item_picker(tr("appearance_background"), theme_groups(app)));
    col = col.push(settings_item(
        app,
        checkbox(!c.theme_colors.is_empty()).label(tr("appearance_own_colors")).on_toggle(Message::OwnColorsToggled).into(),
        "appearance_own_colors_hint",
    ));
    if !c.theme_colors.is_empty() {
        col = col.push(item_picker(tr("appearance_colors"), vec![("", scheme_chips(app))]));
        col = col.push(item_picker(tr("appearance_banner_color"), vec![("appearance_banner_color_hint", banner_color_chips(app))]));
    }
    if !owns {
        col = col.push(settings_item(
            app,
            column![
                text(tr("appearance_locked")).size(12).style(colored(muted())),
                button(
                    container(row![tinted_glyph(ICON_HEART, 15.0, Color::WHITE), text(tr("action_support")).size(14).color(Color::WHITE)].spacing(8).align_y(Center))
                        .center_x(Fill),
                )
                .on_press(Message::OpenSupporterStore)
                .padding([9, 14])
                .width(Fill)
                .style(support_button_style),
            ]
            .spacing(8)
            .into(),
            "appearance_supporter_hint",
        ));
    }

    let Some(me) = &app.preview_member else {
        return card(tr("card_appearance"), col.push(appearance_misc(app)));
    };
    col = col.push(section_title(tr("appearance_your_row")));
    let banner = c.show_supporter_banner
        && super::theme::BANNER_STYLES.get(c.supporter_banner_style as usize).is_some_and(|d| app.owns(d.source));
    let anon = app.anon_slot(me.steam_id);
    let preview =
        member_row(me, anon, false, None, false, None, Vec::new(), None, Vec::new(), 0.0, Vec::new(), banner, app.members_panel_w(), app.glow_phase);
    // Pinned below the scrolling body, so every pick shows on the row wherever the list is scrolled.
    let pinned = container(preview).width(Fill);
    // What is worn, not what is saved: a pick from a pack not owned shows None selected.
    let worn = app.supporter_flags();
    use porthole_steam::transport::{SUP_BADGE, SUP_BANNER, SUP_FRAME, SUP_NAME};
    let banner_preview = |style: u8| -> Element<'_, Message> {
        banner_art(style, c.supporter_banner_tint, TILE_W, TILE_H, (0.0, 1.0), app.glow_phase)
            .unwrap_or_else(empty_preview)
    };
    let banners = design_groups(
        app,
        &super::theme::BANNER_STYLES,
        (worn & SUP_BANNER != 0).then_some(c.supporter_banner_style),
        empty_preview(),
        banner_preview,
        Message::BannerStyleChosen,
    );
    col = col.push(item_picker(tr("appearance_banner"), banners));
    // Only with a banner worn: the tint is the banner's, and everyone sees it.
    if worn & SUP_BANNER != 0 {
        col = col.push(item_picker(tr("appearance_banner_tint"), vec![("appearance_banner_tint_hint", banner_tint_chips(app))]));
    }

    let frame_preview = |style: u8| framed_face(me, anon, style, None);
    let bare_face = match anon {
        Some(slot) => avatar_swatch(26.0, slot, None),
        None if me.avatar.is_none() => avatar_placeholder(26.0, me.steam_id),
        None => avatar_face(&me.avatar, 26.0, None),
    };
    let frames = design_groups(
        app,
        &super::theme::FRAME_STYLES,
        (worn & SUP_FRAME != 0).then_some(c.supporter_frame_style),
        bare_face,
        frame_preview,
        Message::FrameStyleChosen,
    );
    col = col.push(item_picker(tr("appearance_frame"), frames));

    let since = app.supporter_since.unwrap_or(SAMPLE_SINCE);
    let lock = (!app.owns(super::theme::Source::Supporter)).then_some(super::theme::Source::Supporter);
    let no_badge = vec![item_tile(app, none_text(), tr("appearance_none").to_string(), worn & SUP_BADGE == 0, None, false, Message::BadgeChosen(None))];
    let mut supporter_badges = vec![
        item_tile(
            app,
            member_badge(0, None),
            tr("badge_plain").to_string(),
            worn & SUP_BADGE != 0 && c.supporter_badge_style == 0 && !c.show_supporter_since,
            lock,
            app.fresh("badge_plain"),
            Message::BadgeChosen(Some(0)),
        ),
        item_tile(
            app,
            member_badge(0, Some(since)),
            tr("badge_dated").to_string(),
            worn & SUP_BADGE != 0 && c.supporter_badge_style == 0 && c.show_supporter_since,
            lock,
            app.fresh("badge_dated"),
            Message::BadgeChosen(Some(1)),
        ),
    ];
    let shown_badge = |style: u8| worn & SUP_BADGE != 0 && c.supporter_badge_style == style;
    let mut badge_groups = vec![("", no_badge)];
    for source in super::theme::Source::ALL {
        let mut tiles = if source == super::theme::Source::Supporter { std::mem::take(&mut supporter_badges) } else { Vec::new() };
        tiles.extend(super::theme::BADGE_STYLES.iter().enumerate().skip(1)
            .filter(|(_, d)| d.source == source)
            .map(|(style, d)| item_tile(
                app, member_badge(style as u32, None), tr(d.key).to_string(), shown_badge(style as u8),
                (!app.owns(source)).then_some(source), app.fresh(d.key), Message::BadgeChosen(Some(style as u8 + 1)),
            )));
        if !tiles.is_empty() {
            badge_groups.push((source.key(), tiles));
        }
    }
    col = col.push(item_picker(tr("appearance_badge"), badge_groups));
    for (icon, selected, label) in [(true, c.badge_icon, "badge_icon"), (false, c.badge_color, "badge_color")] {
        let mut choices = row![button(text(tr("colors_default")).size(11)).style(tab_button_style(selected.is_none())).on_press(Message::BadgePartChosen { icon, design: None })].spacing(4);
        if icon {
            let none = Some(super::theme::NO_BADGE_ICON);
            choices = choices.push(button(text(tr("appearance_none")).size(11))
                .style(tab_button_style(selected == none)).on_press(Message::BadgePartChosen { icon, design: none }));
        }
        for (i, design) in super::theme::BADGE_STYLES.iter().enumerate().filter(|(_, d)| !icon || app.owns(d.source)) {
            let id = i as u8;
            let (glyph, color) = badge_art(id);
            let face: Element<'_, Message> = if icon { tinted_glyph(glyph, 15.0, text_color()) } else {
                container(Space::new().width(14).height(14)).style(move |_| container::Style::default().background(color)).into()
            };
            choices = choices.push(with_tip(button(face).padding(5).style(tab_button_style(selected == Some(id))).on_press(Message::BadgePartChosen { icon, design: Some(id) }).into(), design.key));
        }
        col = col.push(text(tr(label)).size(13)).push(choices.wrap());
    }

    let shown = match anon {
        Some(slot) => super::i18n::tr_key(&super::palette::name_key(slot)),
        None => truncate_name(&me.name, 14),
    };
    let name_preview = |style: u8| -> Element<'_, Message> {
        decorated_name(shown.clone(), 14.0, name_style_color(style, app.glow_phase), Some(style), app.glow_phase)
    };
    let names = design_groups(
        app,
        &super::theme::NAME_STYLES,
        (worn & SUP_NAME != 0).then_some(c.supporter_name_style),
        text(shown.clone()).size(14).style(colored(name_accent())).into(),
        name_preview,
        Message::NameStyleChosen,
    );
    col = col.push(item_picker(tr("appearance_name"), names));
    col = col.push(appearance_misc(app));
    let body = scrollable(scroll_padded(col));
    let body = container(body
        .id(super::APPEARANCE_SCROLL)
        .on_scroll(|v| Message::AppearanceScrolled(v.absolute_offset().y)))
        .height(Fill);
    modal_panel(column![card_head(tr("card_appearance")), body, pinned].spacing(14).height(modal_max_h() - 2.0 * CARD_PADDING), 520.0)
}

fn misc_row<'a>(label: &'a str, control: Element<'a, Message>) -> Element<'a, Message> {
    row![text(label).size(14).width(150), control]
        .spacing(8).align_y(Center).into()
}

fn appearance_misc(app: &App) -> Element<'_, Message> {
    let c = &app.config;
    let mut col = column![section_title(tr("appearance_misc"))].spacing(14);
    if super::theme::panel_blur().is_some() {
        let (theme, colors) = app.worn_theme();
        let own = super::theme::panel_defaults(theme, colors);
        let opacity_mark = own
            .filter(|(_, o)| app.config.panel_opacity.is_some_and(|v| (v - o).abs() > 0.004))
            .map(|(_, o)| format!("{} %", (o * 100.0).round()));
        let blur_mark = own
            .filter(|(b, _)| app.config.panel_blur.is_some_and(|v| (v - b).abs() > 0.4))
            .map(|(b, _)| format!("{} px", b.round()));
        col = col.push(settings_item(app, misc_row(tr("appearance_panel_opacity"), opacity_control(opacity_mark, c.panel_opacity.is_none())), "appearance_panel_opacity_hint"));
        col = col.push(settings_item(app, misc_row(tr("appearance_panel_blur"), blur_control(blur_mark, c.panel_blur.is_none())), "appearance_panel_blur_hint"));
    }
    col = col.push(settings_item(app, misc_row(tr("appearance_gaps"), gap_control(app)), "appearance_gaps_hint"));
    col = col.push(iced::widget::rule::horizontal(1));
    col = col.push(checkbox(c.custom_titlebar).label(tr("settings_custom_titlebar")).on_toggle(Message::CustomTitlebarToggled));
    col = col.push(settings_item(
        app,
        checkbox(c.anonymize_players).label(tr("settings_anonymize")).on_toggle(Message::AnonymizeToggled).into(),
        "settings_anonymize_hint",
    ));
    col = col.push(header_buttons_row(app));
    col = col.push(iced::widget::rule::horizontal(1));
    use super::EffectSetting;
    for (label, option, enabled) in [
        ("effects_static", EffectSetting::Static, c.static_effects),
        ("blur_static", EffectSetting::StaticBlur, c.static_blur),
        ("effects_unfocused", EffectSetting::Unfocused, c.effects_unfocused),
        ("effects_software", EffectSetting::Software, c.effects_on_software),
    ] {
        col = col.push(checkbox(enabled).label(tr(label)).on_toggle(move |v| Message::EffectSetting(option, v)));
    }
    col = col.push(iced::widget::rule::horizontal(1));
    col = col.push(settings_item(
        app,
        button(text(tr("appearance_reset")).size(13)).on_press(Message::ResetAppearance).style(ghost_button_style).into(),
        "appearance_reset_hint",
    ));
    col.into()
}

const TILE_W: f32 = 88.0;
const TILE_H: f32 = 30.0;
/// 2025-01-01: the join date a non-supporter's sample badge shows.
const SAMPLE_SINCE: u64 = 1_735_689_600;

/// One item in the library: its look above its name, lit when chosen. One from a pack the player
/// lacks keeps its preview, greys its name, wears a cart and opens that pack's page; a new one
/// carries the dot.
fn item_tile<'a>(
    app: &App,
    preview: Element<'a, Message>,
    label: String,
    selected: bool,
    locked: Option<super::theme::Source>,
    fresh: bool,
    msg: Message,
) -> Element<'a, Message> {
    // At least TILE_W wide, wider when the preview or the label needs it: nothing is clipped.
    let floor = Space::new().width(Length::Fixed(TILE_W)).height(Length::Fixed(0.0));
    let preview = container(preview).center_y(Length::Fixed(40.0)).padding([0, 4]);
    let name_color = if locked.is_some() { alpha(muted(), 0.5) } else if selected && neon::enabled() { primary() } else { muted() };
    let press = match locked {
        Some(source) => Message::OpenDlc(source),
        None => msg,
    };
    let tile: Element<'a, Message> = button(column![floor, preview, text(label).size(11).style(colored(name_color))].spacing(4).align_x(Center))
        .on_press(press)
        .style(if selected { selected_chip_style } else { chip_button_style })
        .padding(6)
        .into();
    with_tile_marks(app, tile, locked, fresh)
}

/// A colour scheme as a compact chip: its colours as dots beside its name.
fn color_chip<'a, const N: usize>(
    colors: [Color; N],
    label: String,
    selected: bool,
    msg: Message,
) -> Element<'a, Message> {
    let name_color = if selected && neon::enabled() { primary() } else { muted() };
    let dots = iced::widget::Row::with_children(colors.into_iter().map(|c| {
        container(Space::new().width(Length::Fixed(14.0)).height(Length::Fixed(14.0)))
            .style(move |_| container::Style {
                background: Some(c.into()),
                border: iced::Border { radius: 7.0.into(), width: 1.0, color: overlay(0.25) },
                ..Default::default()
            })
            .into()
    }))
    .spacing(3);
    button(row![dots, text(label).size(12).style(colored(name_color))].spacing(8).align_y(Center))
        .on_press(msg)
        .style(if selected { selected_chip_style } else { chip_button_style })
        .padding([8, 12])
        .into()
}

/// The cart on a tile from a pack the player lacks, and the dot on one they have not seen yet.
fn with_tile_marks<'a>(app: &App, tile: Element<'a, Message>, locked: Option<super::theme::Source>, fresh: bool) -> Element<'a, Message> {
    let mut layers = stack![tile];
    if locked.is_some() {
        let cart = container(tinted_glyph(ICON_CART, 11.0, Color::WHITE)).padding(3).style(|_| container::Style {
            background: Some(support().into()),
            border: iced::Border { radius: radius_chip().into(), ..Default::default() },
            ..Default::default()
        });
        layers = layers.push(container(cart).width(Fill).align_x(Right).padding(4));
    }
    if fresh {
        layers = layers.push(container(news_dot(app.attention_phase)).padding(iced::Padding { left: 4.0, ..Default::default() }));
    }
    layers.into()
}

/// A category of the library: its tiles grouped under the pack that grants them.
fn item_picker<'a>(label: &'a str, groups: Vec<(&'static str, Vec<Element<'a, Message>>)>) -> Element<'a, Message> {
    let mut col = column![text(label).size(13)].spacing(6);
    for (pack_key, tiles) in groups {
        // "" is the group of things no pack grants (None): no heading.
        if !pack_key.is_empty() {
            col = col.push(text(tr(pack_key)).size(11).style(colored(muted())));
        }
        col = col.push(iced::widget::Row::with_children(tiles).spacing(6).wrap());
    }
    col.into()
}

/// The designs of one category split by the pack that grants them, the None tile leading the first
/// group. A pack the player does not hold still shows its designs, greyed.
fn design_groups<'a>(
    app: &'a App,
    designs: &'static [super::theme::Design],
    current: Option<u8>,
    none: Element<'a, Message>,
    preview: impl Fn(u8) -> Element<'a, Message>,
    choose: fn(Option<u8>) -> Message,
) -> Vec<(&'static str, Vec<Element<'a, Message>>)> {
    let mut groups = vec![("", vec![item_tile(app, none, tr("appearance_none").to_string(), current.is_none(), None, false, choose(None))])];
    for source in super::theme::Source::ALL {
        let mut tiles = Vec::new();
        for (i, design) in designs.iter().enumerate().filter(|(_, d)| d.source == source) {
            let style = i as u8;
            let locked = (!app.owns(source)).then_some(source);
            tiles.push(item_tile(app, preview(style), tr(design.key).to_string(), current == Some(style), locked, app.fresh(design.key), choose(Some(style))));
        }
        if !tiles.is_empty() {
            groups.push((source.key(), tiles));
        }
    }
    groups
}

fn empty_preview<'a>() -> Element<'a, Message> {
    container(Space::new())
        .width(Length::Fixed(TILE_W))
        .height(Length::Fixed(TILE_H))
        .style(|_| container::Style {
            background: Some(overlay(0.05).into()),
            border: iced::Border { radius: radius_chip().into(), ..Default::default() },
            ..Default::default()
        })
        .into()
}

fn none_text<'a>() -> Element<'a, Message> {
    text(tr("appearance_none")).size(12).style(colored(muted())).into()
}

/// Which header buttons show; the gear itself is not on offer, it is the way back to Settings.
fn header_buttons_row(app: &App) -> Element<'_, Message> {
    let c = &app.config;
    let heading = settings_item(app, text(tr("settings_header")).size(14).into(), "settings_header_hint");
    let mut buttons = column![heading].spacing(6);
    let keys = [
        ("discord", "header_discord"),
        ("notifications", "header_notifications"),
        ("help", "header_help"),
        ("appearance", "header_appearance"),
        ("addons", "header_addons"),
    ];
    for (key, label) in keys {
        if key == "addons" && !cfg!(feature = "addons") {
            continue;
        }
        let on = !c.hidden_header.iter().any(|k| k == key);
        buttons = buttons.push(
            checkbox(on).label(tr(label)).size(16).text_size(13).on_toggle(move |v| Message::HeaderButtonToggled { key, on: v }),
        );
    }
    buttons.into()
}

/// A header button the user hid still has to be reachable: it moves here, under the Appearance button.
/// The header's smaller buttons again, always: whatever the corner hides is still one click away
/// here. Appearance and Addons have full-width buttons above instead.
fn header_shortcuts() -> Element<'static, Message> {
    let items: [(Element<'static, Message>, &'static str, Message); 4] = [
        (glyph(ICON_DISCORD, 15.0), "header_discord", Message::OpenDiscord),
        (glyph(ICON_BELL, 15.0), "header_notifications", Message::OpenNotifications),
        (text("?").size(14).into(), "header_help", Message::OpenHelp),
        (glyph(ICON_LIST, 15.0), "settings_report_issue", Message::OpenIssueReport),
    ];
    let mut chips = row![].spacing(6);
    for (icon, key, msg) in items {
        chips = chips.push(
            button(row![icon, text(tr(key)).size(12).wrapping(text::Wrapping::None)].spacing(5).align_y(Center))
                .on_press(msg)
                .style(chip_button_style)
                .padding([6, 9]),
        );
    }
    chips.wrap().vertical_spacing(6).into()
}

fn selected_chip_style(_theme: &iced::Theme, status: button::Status) -> button::Style {
    if let Some(style) = neon::button_style(status, Control::Primary) {
        return style;
    }
    button::Style {
        background: Some(alpha(primary(), 0.22).into()),
        text_color: text_color(),
        border: iced::Border { radius: radius_button().into(), width: 1.0, color: alpha(primary(), 0.7) },
        ..Default::default()
    }
}

fn discord_card(app: &App) -> Element<'_, Message> {
    let url = super::DISCORD_INVITE_URL.to_string();
    let copied = app.copied_flash.as_deref() == Some(url.as_str());
    card(
        tr("discord_open_title"),
        column![
            text(tr("discord_open_body")).size(13).style(colored(muted())),
            row![
                text(url.clone()).size(13).width(Fill),
                copy_button(Message::CopyLocal(url.clone()), copied),
            ]
            .spacing(6)
            .align_y(Center),
            row![
                button(text(tr("action_open_browser")).size(14))
                    .on_press(Message::OpenDiscordBrowser)
                    .style(primary_round).id(super::focus_nav::PRIMARY),
                Space::new().width(Fill),
                button(text(tr("action_dismiss")).size(14))
                    .on_press(Message::ClosePopup)
                    .style(outline_button_style),
            ]
            .spacing(8)
            .align_y(Center),
        ]
        .spacing(14),
    )
}

fn firewall_discovery_card(app: &App) -> Element<'_, Message> {
    // macOS/Windows: per-app firewalls - one "allow the app" action (same as the Firewall modal's
    // card), not a per-port "open these ports" prompt. Reuses the FwAllowApp handler.
    if cfg!(any(target_os = "macos", windows)) {
        let allow = button(
            text(tr("fw_alf_allow")).size(13).wrapping(text::Wrapping::None).style(colored(Color::WHITE)),
        )
        .on_press(Message::FwAllowApp)
        .style(primary_round).id(super::focus_nav::PRIMARY);
        let skip = button(text(tr("fw_discovery_skip")).size(13).wrapping(text::Wrapping::None))
            .on_press(Message::FwDiscoverySkip)
            .style(chip_button_style);
        let col = column![
            settings_item(app, text(tr("fw_alf_intro")).size(13).into(), "fw_alf_hint"),
            row![allow, skip].spacing(8),
        ]
        .spacing(12);
        return card(tr("card_firewall"), col);
    }
    let ports = summarize_ports(&app.fw_discovery_ports);
    // The Windows UAC shield hints the Open button raises an admin prompt.
    let mut open_row = row![].spacing(6).align_y(Center);
    if cfg!(windows) {
        open_row = open_row.push(tinted_glyph(ICON_SHIELD, 14.0, Color::WHITE));
    }
    open_row = open_row.push(
        text(tr("fw_discovery_open"))
            .size(13)
            .wrapping(text::Wrapping::None)
            .style(colored(Color::WHITE)),
    );
    let open = button(open_row).on_press(Message::FwDiscoveryConfirm).style(primary_round).id(super::focus_nav::PRIMARY);
    let skip = button(text(tr("fw_discovery_skip")).size(13).wrapping(text::Wrapping::None))
        .on_press(Message::FwDiscoverySkip)
        .style(chip_button_style);
    let col = column![
        text(tr("fw_discovery_body").replace("{ports}", &ports)).size(13),
        text(tr("fw_discovery_self")).size(12).style(colored(muted())),
        text(tr("fw_discovery_note")).size(11).style(colored(muted())),
        row![open, skip].spacing(8),
    ]
    .spacing(12);
    card(tr("fw_discovery_title"), col)
}

fn summarize_ports(ports: &[(PortProto, u16)]) -> String {
    let mut out: Vec<String> = Vec::new();
    for proto in [PortProto::Tcp, PortProto::Udp] {
        let mut ns: Vec<u16> =
            ports.iter().filter(|(p, _)| *p == proto).map(|(_, n)| *n).collect();
        ns.sort_unstable();
        ns.dedup();
        if ns.is_empty() {
            continue;
        }
        let mut parts: Vec<String> = Vec::new();
        let (mut start, mut prev) = (ns[0], ns[0]);
        for &n in &ns[1..] {
            if n == prev + 1 {
                prev = n;
                continue;
            }
            parts.push(if start == prev { start.to_string() } else { format!("{start}-{prev}") });
            start = n;
            prev = n;
        }
        parts.push(if start == prev { start.to_string() } else { format!("{start}-{prev}") });
        out.push(format!("{} {}", proto_str(proto).to_uppercase(), parts.join(", ")));
    }
    out.join("  \u{00b7}  ")
}

fn firewall_card(app: &App) -> Element<'_, Message> {
    // macOS (ALF) and Windows (Windows Firewall) are per-APP, not per-port: managing them is a single
    // "allow the app" action, not a list of port rules. Show that card instead. Only Linux keeps the
    // per-port rule UI below.
    if cfg!(any(target_os = "macos", windows)) {
        return firewall_card_alf(app);
    }
    let bold = iced::Font { weight: iced::font::Weight::Bold, ..iced::Font::with_name("DejaVu Sans") };
    let mut col = column![
        text(tr("fw_intro")).size(13),
        text(tr("fw_danger")).size(12).style(colored(warning())),
    ]
    .spacing(10);

    // Which firewall. On Linux the shipped porthole-firewall.sh drives it; leave it on Automatic
    // and it detects firewalld/nftables/iptables, or pick the one you actually use. Windows has
    // only the Windows Firewall, so no choice there.
    match app.fw_detected {
        Some(crate::firewall::Backend::Script) => {
            let picks = crate::firewall::ScriptBackend::all().map(ScriptBackendPick).to_vec();
            col = col.push(field_stacked(
                tr("fw_backend"),
                pick_list(picks, Some(ScriptBackendPick(app.firewall.script_backend)), |p| {
                    Message::FwScriptBackendChanged(p.0)
                }).style(round_pick_style).padding([6, 10])
                .width(Length::Fixed(200.0))
                .into(),
            ));
            col = col.push(text(tr("fw_backend_note")).size(11).style(colored(muted())));
        }
        Some(b) => {
            col = col.push(field_stacked(tr("fw_backend"), text(b.label()).size(14).into()));
        }
        None => {
            col = col.push(text(tr("fw_none_detected")).size(12).style(colored(muted())));
        }
    }
    if !app.fw_elevation {
        // A gaming-mode session (Deck / Steam Machine / gamescope) has no polkit agent; point at
        // Desktop Mode instead of a generic "no agent" line the user cannot act on.
        let key = if crate::firewall::is_gaming_mode() { "fw_deck_desktop" } else { "fw_no_elevation" };
        col = col.push(text(tr(key)).size(12).style(colored(warning())));
    }

    // Add a rule: proto + port (or the whole range), scoped to the source by default.
    let proto = pick_list(
        [ProtoPick(ProtoChoice::Tcp), ProtoPick(ProtoChoice::Udp), ProtoPick(ProtoChoice::Both)],
        Some(ProtoPick(app.fw_proto)),
        |p| Message::FwProtoChanged(p.0),
    ).style(round_pick_style).padding([6, 10])
    .width(Length::Fixed(110.0));
    let add_btn = action_btn(ICON_PLUS, "action_add", Message::FwAddRule, icon_tint(), Act::Primary);
    let add_row: Element<'_, Message> = if app.fw_all_ports {
        row![proto, text(tr("fw_all_ports_note")).size(13).style(colored(warning())).width(Fill), add_btn]
            .spacing(6)
            .align_y(Center)
            .into()
    } else {
        let port = text_input(tr("placeholder_port"), &app.fw_port_input).style(round_input_style)
            .on_input(Message::FwPortChanged)
            .on_submit(Message::FwAddRule)
            .width(Fill);
        row![proto, port, add_btn].spacing(6).align_y(Center).into()
    };
    col = col.push(add_row);
    // Open the whole range instead of one port - fewer prompts, but insecure, so it is amber-lit.
    col = col.push(checkbox(app.fw_all_ports).label(tr("fw_all_ports")).on_toggle(Message::FwAllPortsToggled));
    col = col.push(text(tr("fw_all_ports_hint")).size(11).style(colored(warning())));
    // Restrict the rule to a source. The field is pre-filled with this machine's own IP (the
    // tightest scope) but is editable, so another interface's IP or a subnet works too.
    col = col.push(checkbox(app.fw_lan_only).label(tr("fw_restrict")).on_toggle(Message::FwLanOnlyToggled));
    if app.fw_lan_only {
        col = col.push(active_block(
            settings_item(
                app,
                text_input(tr("fw_subnet_ph"), &app.fw_subnet_input)
                    .style(round_input_style)
                    .on_input(Message::FwSubnetChanged)
                    .on_submit(Message::FwAddRule)
                    .width(Length::Fixed(220.0))
                    .into(),
                "fw_subnet_hint",
            ),
        ));
    }
    if let Some(err) = &app.fw_error {
        col = col.push(text(err).size(12).style(text::danger));
    }

    // Current Porthole-managed rules.
    col = col.push(text(tr("fw_managed")).size(13).font(bold));
    if app.firewall.rules.is_empty() {
        col = col.push(text(tr("fw_no_rules")).size(12).style(colored(muted())));
    } else {
        // We can't read the live firewall without root; if the machine rebooted since we applied,
        // a non-persistent backend (nftables/iptables) likely dropped these - warn and offer a
        // one-click re-apply so the shown rules stay honest rather than silently stale.
        if app.fw_stale {
            col = col.push(text(tr("fw_stale")).size(12).style(colored(warning())));
        }
        for (i, rule) in app.firewall.rules.iter().enumerate() {
            let scope = rule.subnet.clone().unwrap_or_else(|| tr("fw_any_source").to_string());
            let port = if rule.all_ports { tr("fw_all_ports_note").to_string() } else { rule.port.to_string() };
            // Show which firewall this rule lives in, so a user who has more than one (or switched
            // backends) knows exactly where it is and can remove it - even by hand if needed.
            let via = rule.via.label();
            let label =
                format!("{} {port}  ·  {}  ·  {via}", rule.proto.label().to_uppercase(), scope);
            col = col.push(
                row![
                    text(label).size(12).width(Fill),
                    action_btn(ICON_TRASH, "action_remove", Message::FwRemoveRule(i), danger(), Act::Neutral),
                ]
                .spacing(8)
                .align_y(Center),
            );
        }
        let mut actions = row![].spacing(8);
        if app.fw_stale {
            actions = actions.push(action_btn(
                ICON_ROTATE_CW,
                "action_reapply",
                Message::FwReapply,
                Color::WHITE,
                Act::Primary,
            ));
        }
        actions = actions.push(action_btn(
            ICON_TRASH,
            "fw_remove_all",
            Message::FwRemoveAll,
            danger(),
            Act::Neutral,
        ));
        col = col.push(actions);
    }

    let footer = row![
        Space::new().width(Fill),
        button(text(tr("action_done"))).on_press(Message::ClosePopup).style(outline_button_style),
    ];
    card_footer(tr("card_firewall"), col, footer)
}

/// The Application Firewall blocks a whole app, so the fix is one action (allow Porthole), not port rules.
fn firewall_card_alf(app: &App) -> Element<'_, Message> {
    // Already in the allow-list? Then offer the OPPOSITE action - remove it - and show the remove
    // command. Otherwise offer allow. Membership is resolved when the modal opens (fw_app_allowed).
    let allowed = app.fw_app_allowed == Some(true);
    let mut col = column![text(tr("fw_alf_intro")).size(13)].spacing(12);
    if allowed {
        col = col.push(text(tr("fw_alf_allowed")).size(12).style(colored(success())));
    } else {
        match app.fw_filtering {
            Some(true) => col = col.push(text(tr("fw_alf_blocked")).size(12).style(colored(warning()))),
            Some(false) => col = col.push(text(tr("fw_alf_ok")).size(12).style(colored(success()))),
            None => {}
        }
    }
    col = col.push(text(tr(if allowed { "fw_alf_remove_hint" } else { "fw_alf_hint" })).size(11).style(colored(muted())));
    // Show the EXACT command the button runs, with a Copy button - so the elevation is transparent
    // (the user sees precisely what will run as admin) and anyone who prefers their own terminal can
    // run it there instead (where sudo may offer Touch ID). Flips to the remove command when allowed.
    if let Some(cmd) = crate::firewall::allow_app_command(allowed) {
        let copied = app.copied_flash.as_deref() == Some(cmd.as_str());
        col = col.push(active_block(
            column![
                text(tr("fw_alf_cmd_label")).size(11).style(colored(muted())),
                row![
                    text(cmd.clone()).size(11).width(Fill),
                    copy_button(Message::CopyLocal(cmd), copied),
                ]
                .spacing(6)
                .align_y(Center),
            ]
            .spacing(4)
            .into(),
        ));
    }
    if let Some(err) = &app.fw_error {
        col = col.push(text(err).size(12).style(text::danger));
    }
    // The action button flips: allow when not listed, remove when already allowed.
    let (action_label, action_msg) = if allowed {
        ("fw_alf_remove", Message::FwDisallowApp)
    } else {
        ("fw_alf_allow", Message::FwAllowApp)
    };
    let footer = row![
        Space::new().width(Fill),
        button(text(tr("action_done"))).on_press(Message::ClosePopup).style(outline_button_style),
        button(text(tr(action_label))).on_press(action_msg).style(primary_round).id(super::focus_nav::PRIMARY),
    ]
    .spacing(8);
    card_footer(tr("card_firewall"), col, footer)
}

fn help_head(icon: &'static [u8], title: &'static str) -> Element<'static, Message> {
    row![
        tinted_glyph(icon, 15.0, name_accent()),
        text(tr(title)).size(15).font(ui_font()).style(colored(name_accent())),
    ]
    .spacing(8)
    .align_y(Center)
    .into()
}

fn help_steps(body: &str) -> Element<'static, Message> {
    let mut col = column![].spacing(6);
    for raw in body.split('\n') {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        match line.find(". ").and_then(|dot| {
            line[..dot].parse::<u32>().ok().map(|n| (n, line[dot + 2..].trim_start()))
        }) {
            Some((n, rest)) => {
                col = col.push(
                    row![
                        text(format!("{n}"))
                            .size(13)
                            .font(ui_font())
                            .style(colored(name_accent()))
                            .width(Length::Fixed(15.0)),
                        text(rest.to_string()).size(13).width(Fill),
                    ]
                    .spacing(8)
                    .align_y(iced::Top),
                );
            }
            None => col = col.push(help_line(line)),
        }
    }
    col.into()
}

/// A "Name: what it does" line leads with the name in the accent colour, so a list of settings
/// or systems scans; any other line is plain text.
fn help_line(line: &str) -> Element<'static, Message> {
    match line.split_once(": ").filter(|(name, _)| name.chars().count() <= 40 && !name.contains(". ")) {
        Some((name, rest)) => iced::widget::rich_text::<(), Message, iced::Theme, iced::Renderer>([
            iced::widget::span(format!("{name}: ")).font(ui_font()).color(name_accent()),
            iced::widget::span(rest.to_string()),
        ])
        .size(13)
        .into(),
        None => text(line.to_string()).size(13).into(),
    }
}

fn help_note(msg: &'static str, color: Color) -> Element<'static, Message> {
    container(text(tr(msg)).size(12).style(colored(color)))
        .padding([8, 12])
        .width(Fill)
        .style(move |_: &iced::Theme| container::Style {
            background: Some(rgba_a(color.r, color.g, color.b, 0.08).into()),
            border: iced::Border {
                radius: radius_button().into(),
                width: 1.0,
                color: rgba_a(color.r, color.g, color.b, 0.22),
            },
            ..Default::default()
        })
        .into()
}

fn help_card(app: &App) -> Element<'_, Message> {
    let pages: Vec<_> = app.addons.catalog().iter().filter(|a| a.enabled && !a.help.is_empty()).collect();
    let shown = app.help_tab.as_deref().and_then(|name| pages.iter().find(|a| a.name == name));
    let mut body = column![].spacing(12);
    if !pages.is_empty() {
        let mut tabs = row![button(text(tr("help_tab_porthole")).size(13))
            .on_press(Message::HelpTab(None))
            .style(tab_button_style(shown.is_none()))]
        .spacing(6);
        for a in &pages {
            let active = shown.is_some_and(|s| s.name == a.name);
            let label = text(a.help_tab.clone()).size(13);
            tabs = tabs.push(
                button(label)
                    .on_press(Message::HelpTab(Some(a.name.clone())))
                    .style(tab_button_style(active)),
            );
        }
        body = body.push(tabs);
    }
    let page: Element<'_, Message> = match shown {
        Some(addon) => addon_help_page(addon),
        None => porthole_help_page(app),
    };
    card(tr("card_help"), body.push(page))
}

/// An addon's tutorial: each section a heading and its text, numbered lines as steps.
fn addon_help_page(addon: &super::addons::AddonEntry) -> Element<'static, Message> {
    let mut col = column![].spacing(12);
    for (i, (title, body)) in addon.help.iter().enumerate() {
        if i > 0 {
            col = col.push(hairline());
        }
        col = col.push(text(title.clone()).size(15).font(ui_font()).style(colored(name_accent())));
        col = col.push(help_steps(body));
    }
    col.into()
}

fn porthole_help_page(app: &App) -> Element<'static, Message> {
    let mut col = column![
        text(tr("help_intro")).size(13),
        hairline(),
        help_head(ICON_PLUS, "help_host_title"),
        help_steps(tr("help_host_body")),
        help_head(ICON_LOGIN, "help_join_title"),
        help_steps(tr("help_join_body")),
        help_note("help_peer_target", name_accent()),
        hairline(),
        help_head(ICON_CHECK, "help_supports_title"),
        text(tr("help_supports_body")).size(13),
        help_head(ICON_WIFI, "help_broadcast_title"),
        text(tr("help_broadcast_body")).size(13),
    ]
    .spacing(12);
    // The full virtual LAN is an addon; offered here whenever it is installed.
    if app.addons.catalog().iter().any(|a| a.name == super::VLAN_ADDON) {
        col = col.push(hairline());
        col = col.push(help_head(ICON_PACKAGE, "help_vlan_title"));
        col = col.push(text(tr("help_vlan_body")).size(13));
        col = col.push(
            button(text(tr("help_vlan_open")).size(13).font(ui_font()).style(colored(icon_tint())))
                .on_press(Message::OpenVlanOffer)
                .style(chip_button_style)
                .padding([7, 13]),
        );
    }
    col.into()
}

/// What the full virtual LAN trades against port sharing, then the steps to it.
fn vlan_offer_card(app: &App) -> Element<'_, Message> {
    let on = app.vlan_addon_on();
    let compare = |icon: &'static [u8], title: &'static str, body: &'static str, color: Color| -> Element<'static, Message> {
        container(
            column![
                row![tinted_glyph(icon, 14.0, color), text(tr(title)).size(13).font(ui_font()).style(colored(color))]
                    .spacing(6)
                    .align_y(Center),
                text(tr(body)).size(12).style(colored(muted())),
            ]
            .spacing(4),
        )
        .padding([8, 10])
        .width(Fill)
        .style(move |_: &iced::Theme| container::Style {
            background: Some(alpha(color, 0.08).into()),
            border: iced::Border { radius: radius_control().into(), width: 1.0, color: alpha(color, 0.3) },
            ..Default::default()
        })
        .into()
    };
    let step = |n: u32, key: &'static str, done: bool| -> Element<'static, Message> {
        let mark: Element<'static, Message> = if done {
            tinted_glyph(ICON_CHECK, 14.0, name_accent())
        } else {
            text(n.to_string()).size(13).font(ui_font()).style(colored(name_accent())).into()
        };
        row![container(mark).center_x(Length::Fixed(22.0)), text(tr(key)).size(13).width(Fill)]
            .spacing(8)
            .align_y(Center)
            .into()
    };
    let body = column![
        text(tr("vlan_offer_intro")).size(13),
        row![
            compare(ICON_CHECK, "vlan_offer_ports_title", "vlan_offer_ports_body", name_accent()),
            compare(ICON_PACKAGE, "vlan_offer_lan_title", "vlan_offer_lan_body", warning()),
        ]
        .spacing(8),
        step(1, "vlan_offer_step1", on),
        step(2, "vlan_offer_step2", false),
        step(3, "vlan_offer_step3", false),
        step(4, "vlan_offer_step4", false),
    ]
    .spacing(12);
    let mut actions = row![
        Space::new().width(Fill),
        button(text(tr("action_done")).size(13)).on_press(Message::ClosePopup).style(ghost_button_style),
    ]
    .spacing(8)
    .align_y(Center);
    if !on {
        actions = actions.push(button(text(tr("vlan_offer_open"))).on_press(Message::OpenLobbyAddons).style(primary_round).id(super::focus_nav::PRIMARY));
    }
    card_footer(tr("vlan_offer_title"), body, actions)
}

const LICENSES_FILE: &str = "third-party-licenses.txt";

fn credits_card() -> Element<'static, Message> {
    card(tr("credits_title"), text(licenses()).size(11))
}

/// A file shipped beside the binary (in Resources on macOS), not text inside it. Read once: the
/// view runs every frame.
fn licenses() -> &'static str {
    static TEXT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TEXT.get_or_init(|| {
        let dir = crate::exe::own_exe().ok().and_then(|exe| exe.parent().map(std::path::Path::to_path_buf)).unwrap_or_default();
        [crate::exe::shared_dir(&dir).join(LICENSES_FILE), dir.join("../Resources").join(LICENSES_FILE)]
            .iter()
            .find_map(|path| std::fs::read_to_string(path).ok())
            .unwrap_or_else(|| dir.join(LICENSES_FILE).display().to_string())
    })
}

#[cfg(feature = "addons")]
fn addons_card(app: &App) -> Element<'_, Message> {
    let mut list = column![].spacing(10);
    let joined = app.role == super::Role::Joined;
    list = list.push(text(tr("addons_intro")).size(12).style(colored(muted())));
    list = list.push(text(tr("addons_installed")).size(13).style(colored(muted())));
    if app.addons.catalog().is_empty() {
        list = list.push(text(tr("addons_none")).size(12).style(colored(muted())));
    }
    for a in app.addons.catalog() {
        let source = match a.tier.as_str() {
            "bundled" => tr("addons_tier_bundled"),
            "workshop" => tr("addons_tier_workshop"),
            "dev" => tr("addons_tier_dev"),
            _ => tr("addons_tier_user"),
        };
        let mut meta = if a.version.is_empty() { source.to_string() } else { format!("v{}  \u{b7}  {source}", a.version) };
        if !a.author.is_empty() {
            meta = format!("{meta}  \u{b7}  {}", tr("addons_by").replace("{author}", &a.author));
        }
        let mut title = row![text(a.title.as_str()).size(14)].spacing(8).align_y(Center);
        if app.fresh_addons.contains(&a.name) {
            title = title.push(news_dot(app.attention_phase));
        }
        // Name, then its details and summary at the full width under it, so neither is squeezed
        // into a column beside the name.
        let mut about = column![title, text(meta).size(11).style(colored(muted()))].spacing(3).width(Fill);
        if !a.summary.is_empty() {
            about = about.push(text(a.summary.as_str()).size(12).style(colored(muted())));
        }
        let failed = a.enabled && a.error.is_some();
        if let Some(why) = a.error.clone().or_else(|| app.addons.fault_message(&a.name)) {
            let line = if failed { format!("{}: {why}", tr("addons_failed")) } else { why };
            about = about.push(text(line).size(12).style(text::danger));
        }
        let name = a.name.clone();
        // In a lobby an addon that cannot take changes mid-session stays as it is: its switch and
        // its removal are greyed, and say why on hover.
        let locked = app.addon_locked(&a.name);
        // A player's switch is taken and waits for a rejoin; a host's stays as it is.
        let fixed = locked && !joined;
        let enable = checkbox(app.addon_switches_waiting.get(&a.name).copied().unwrap_or(a.enabled))
            .label(tr("addons_enabled"))
            .size(16)
            .text_size(12)
            .on_toggle_maybe((!fixed).then(|| move |_| Message::ToggleAddonEnabled(name.clone())));
        let enable = if failed { enable.style(danger_checkbox_style) } else { enable };
        let enable: Element<'_, Message> = if fixed { with_tip(enable.into(), "addons_locked_in_lobby") } else { enable.into() };
        let mut controls = row![enable].spacing(6).align_y(Center);
        if a.settings.iter().any(|s| !s.hidden) || !app.addons.setting_actions(&a.name).is_empty()
            || !app.addons.settings_status(&a.name).is_empty()
        {
            let settings = button(tinted_glyph(ICON_SLIDERS, 15.0, icon_tint()))
                .on_press(Message::OpenAddonSettings(a.name.clone()))
                .style(ghost_button_style)
                .padding([4, 6]);
            controls = controls.push(settings);
        }
        // Only an installed copy can be removed: bundled ones ship with the app, dev ones live
        // in the source tree.
        if a.tier != "bundled" && a.tier != "dev" {
            controls = controls.push(
                button(tinted_glyph(ICON_TRASH, 15.0, icon_tint()))
                    .on_press_maybe((!locked).then(|| Message::RemoveAddon(a.name.clone())))
                    .style(ghost_button_style)
                    .padding([4, 6]),
            );
        }
        list = list.push(row![about, controls].spacing(10).align_y(iced::alignment::Vertical::Top));
    }
    let idle = app.role == super::Role::Idle;
    if joined && !app.addon_switches_waiting.is_empty() {
        list = list.push(
            row![
                text(tr("addons_rejoin_note")).size(12).style(colored(warning())).width(Fill),
                button(text(tr("addons_rejoin")).size(13)).on_press(Message::RejoinForAddons).style(primary_round).padding([6, 14]),
            ]
            .spacing(12)
            .align_y(Center),
        );
    } else if !idle {
        list = list.push(text(tr(if joined { "addons_in_lobby_note" } else { "addons_locked_in_lobby" })).size(12).style(colored(warning())));
    }
    // The hint over the buttons at the full width, not wrapped into a column beside them.
    list = list.push(text(tr("addons_drop_hint")).size(11).style(colored(muted())));
    let footer = row![
        Space::new().width(Fill),
        button(text(tr("addons_reload")).size(13)).on_press_maybe(idle.then_some(Message::ReloadAddons)).style(ghost_button_style),
        button(text(tr("addons_install_file")).size(13)).on_press_maybe(idle.then_some(Message::InstallAddon)).style(chip_button_style),
    ]
    .spacing(8)
    .align_y(Center);
    card_footer(tr("settings_addons"), list, footer)
}

fn firewall_elevate_card(app: &App) -> Element<'_, Message> {
    let command = app.fw_pending.as_ref().map(|(c, _)| c.as_str()).unwrap_or("");
    let is_copied = app.copied_flash.as_deref() == Some(command);
    let answer = |a: super::ElevationAnswer| Message::FwElevationAnswer(a);
    let actions = row![
        button(text(tr("elevate_manual")).size(14)).on_press(answer(super::ElevationAnswer::Manual)).style(chip_button_style),
        button(text(tr("elevate_run")).size(14)).on_press(answer(super::ElevationAnswer::Run)).style(primary_round).id(super::focus_nav::PRIMARY),
    ]
    .spacing(8)
    .wrap()
    .vertical_spacing(8)
    .align_x(iced::Alignment::End);
    let buttons = row![
        button(text(tr("action_cancel")).size(14)).on_press(answer(super::ElevationAnswer::Cancel)).style(ghost_button_style),
        container(actions).width(Fill).align_x(iced::Alignment::End),
    ]
    .spacing(8)
    .align_y(Center);
    card(
        tr("elevate_title"),
        column![
            text(tr("elevate_firewall_intro")).size(13).style(colored(muted())),
            row![
                text(command.to_owned()).size(12).width(Fill),
                copy_button(Message::CopyLocal(command.to_owned()), is_copied),
            ]
            .spacing(6)
            .align_y(Center),
            text(tr("elevate_hint"))
                .size(12)
                .style(colored(muted())),
            buttons,
        ]
        .spacing(12),
    )
}

#[cfg(feature = "addons")]
fn addon_requirement_card(app: &App) -> Element<'_, Message> {
    let unmet = app.unmet_addons();
    let any_enforced = unmet.iter().any(|u| u.enforced);
    let offers = unmet.iter().any(|u| u.can_enable);
    let rejoin = unmet.iter().any(|u| u.can_enable && app.addon_picks.contains(&u.name));
    // Staying without one the host needs only ends in being removed: the other way out is to leave.
    let go_on = if any_enforced {
        button(text(tr("action_leave"))).on_press(Message::Stop)
    } else {
        button(text(tr("action_continue"))).on_press(Message::DismissAddonRequirement)
    };
    let (rejoin_button, go_on): (Option<Element<'_, Message>>, Element<'_, Message>) = if rejoin {
        let primary = button(text(tr("req_rejoin"))).on_press(Message::RejoinWithAddons).style(primary_round).id(super::focus_nav::PRIMARY);
        (Some(primary.into()), go_on.style(chip_button_style).padding([6, 12]).into())
    } else {
        (None, go_on.style(primary_round).id(super::focus_nav::PRIMARY).into())
    };
    card(
        tr("req_title"),
        column![
            text(tr(if any_enforced { "req_intro_needed" } else { "req_intro" })).size(12).style(colored(muted())),
            addon_pick_rows(app, &[], &unmet),
            column![].extend(any_enforced.then(|| text(tr("req_required_warn")).size(12).style(colored(warning())).into())),
            text(tr(if offers { "req_rejoin_intro" } else { "req_get_hint" })).size(12).style(colored(muted())),
            row![
                button(text(tr("req_open_addons"))).on_press(Message::ShowAddons).style(chip_button_style).padding([6, 12]),
                Space::new().width(Fill),
                go_on,
                column![].extend(rejoin_button),
            ]
            .spacing(8)
            .align_y(Center),
        ]
        .spacing(12),
    )
}

/// A line per addon: a box for each that can go on for this lobby, else why it cannot; `on` are
/// the lobby's addons already running here, each with a box too, since it would act in the lobby.
#[cfg(feature = "addons")]
fn addon_pick_rows<'a>(app: &'a App, on: &[&super::LobbyAddon], unmet: &[super::UnmetAddon]) -> Element<'a, Message> {
    let role_of = addon_role_label;
    let mut list = column![].spacing(8);
    for want in on {
        let name = want.name.clone();
        let label = format!("{} ({})", app.addon_title(&want.name), role_of(&want.role));
        let item = column![
            checkbox(app.addon_picks.contains(&want.name)).label(label).on_toggle(move |_| Message::PickAddon(name.clone())).size(16).text_size(13),
            text(tr("req_state_on")).size(12).style(colored(muted())),
        ]
        .spacing(2);
        list = list.push(addon_details(app, &want.name, item));
    }
    for u in unmet {
        let label = format!("{} ({})", u.title, role_of(&u.role));
        let mut item = column![].spacing(2);
        if u.can_enable {
            let name = u.name.clone();
            item = item.push(checkbox(app.addon_picks.contains(&u.name)).label(label).on_toggle(move |_| Message::PickAddon(name.clone())).size(16).text_size(13));
        } else {
            item = item.push(text(label).size(13)).push(text(u.state.clone()).size(12).style(colored(muted())));
        }
        list = list.push(addon_details(app, &u.name, item));
    }
    list.into()
}

/// What an addon is for and what it may do on this computer, under its line.
#[cfg(feature = "addons")]
fn addon_details<'a>(app: &'a App, name: &str, mut item: iced::widget::Column<'a, Message>) -> iced::widget::Column<'a, Message> {
    if let Some(entry) = app.addons.catalog().iter().find(|a| a.name == name) {
        if !entry.summary.is_empty() {
            item = item.push(text(entry.summary.as_str()).size(11).style(colored(muted())));
        }
        if !entry.powers.is_empty() {
            let powers: Vec<String> = entry.powers.iter().map(|(key, arg)| super::i18n::tr_key(key).replace("{x}", arg)).collect();
            let risky = entry.powers.iter().any(|(key, _)| key.ends_with("_admin") || key.contains("native"));
            item = item.push(text(tr("addons_may").replace("{list}", &powers.join(", "))).size(11).style(colored(if risky { warning() } else { muted() })));
        }
    }
    item
}

/// Addons the joined lobby uses that are on here: nothing of theirs reaches the lobby until the
/// player ticks them (see addon_gate). Unticked ones stay silent in it.
#[cfg(feature = "addons")]
fn addon_consent_card(app: &App) -> Element<'_, Message> {
    let lobby = app.lobby_addons();
    let mut list = column![].spacing(8);
    for name in &app.consent_asking {
        let role = lobby.iter().find(|a| &a.name == name).map_or("", |a| addon_role_label(&a.role));
        let label = format!("{} ({role})", app.addon_title(name));
        let toggled = name.clone();
        let item = column![checkbox(app.consent_picks.contains(name)).label(label).on_toggle(move |_| Message::ConsentPick(toggled.clone())).size(16).text_size(13)].spacing(2);
        list = list.push(addon_details(app, name, item));
    }
    card(
        tr("req_title"),
        column![
            text(tr("consent_intro")).size(12).style(colored(muted())),
            list,
            row![
                Space::new().width(Fill),
                button(text(tr("action_continue"))).on_press(Message::ConsentDone).style(primary_round).id(super::focus_nav::PRIMARY),
            ]
            .align_y(Center),
        ]
        .spacing(12),
    )
}

#[cfg(feature = "addons")]
fn addons_before_join_card(app: &App) -> Element<'_, Message> {
    let wanted = app.join_after_addons.as_ref().map_or(&[][..], |(_, _, w)| w.as_slice());
    let unmet = app.unmet_in(wanted);
    let on: Vec<&super::LobbyAddon> = wanted.iter().filter(|w| !unmet.iter().any(|u| u.name == w.name)).collect();
    let needs_any = wanted.iter().any(|w| w.enforced);
    // No attempt is made without an addon the host needs: the player ticks it or stays out.
    let blocked = app
        .join_blocked_by(&unmet)
        .map(|(addon, state)| match state {
            Some(state) => tr("req_blocked_unavailable").replace("{addon}", &addon).replace("{state}", &state),
            None => tr("req_blocked").replace("{addon}", &addon),
        })
        .or_else(|| app.needed_left_off(wanted).map(|addon| tr("req_blocked").replace("{addon}", &addon)));
    let join = button(text(tr("action_join"))).on_press_maybe(blocked.is_none().then_some(Message::JoinAfterAddons)).style(primary_round).id(super::focus_nav::PRIMARY);
    card(
        tr("req_title"),
        column![
            text(tr(if needs_any { "req_intro_needed" } else { "req_intro" })).size(12).style(colored(muted())),
            addon_pick_rows(app, &on, &unmet),
            column![].extend(blocked.map(|why| text(why).size(12).style(colored(warning())).into())),
            text(tr("req_pick_intro")).size(12).style(colored(muted())),
            column![].extend((!on.is_empty()).then(|| text(tr("req_on_note")).size(12).style(colored(muted())).into())),
            row![
                button(text(tr("action_cancel"))).on_press(Message::PopupBack).style(chip_button_style).padding([6, 12]),
                Space::new().width(Fill),
                join,
            ]
            .spacing(8)
            .align_y(Center),
        ]
        .spacing(12),
    )
}

#[cfg(feature = "addons")]
fn addon_prompt_card(app: &App) -> Element<'_, Message> {
    use super::addons::{PromptAnswer, PromptKind};
    let Some(p) = app.addon_prompts.front() else { return card(tr("settings_addons"), text(tr("prompt_none")).size(13)) };
    let answer = |a: PromptAnswer| Message::AddonPromptAnswer(p.id, a);
    match &p.kind {
        PromptKind::Confirm { title, message, ok, cancel } => {
            let buttons = row![
                Space::new().width(Fill),
                button(text(cancel.clone().unwrap_or_else(|| tr("action_cancel").to_string())).size(14)).on_press(answer(PromptAnswer::No)).style(ghost_button_style),
                button(text(ok.as_str()).size(14)).on_press(answer(PromptAnswer::Yes)).style(primary_round).id(super::focus_nav::PRIMARY),
            ]
            .spacing(8)
            .align_y(Center);
            card(
                title,
                column![
                    text(format!("{}: {message}", app.addon_title(&p.addon))).size(13).style(colored(muted())),
                    buttons
                ]
                .spacing(12),
            )
        }
        PromptKind::Elevate { command, tip, alternative, password } => {
            let is_copied = app.copied_flash.as_deref() == Some(command.as_str());
            let intro = tr("elevate_addon_intro").replace("{addon}", &app.addon_title(&p.addon));
            let asks = *password != super::addons::Password::No;
            let wrong = app.elevate_wrong || matches!(password, super::addons::Password::Polkit { wrong: true });
            let sealed = crate::hostside::sealed();
            let run = if sealed {
                button(text(tr("elevate_run")).size(14))
            } else if asks {
                let ready = !app.elevate_checking;
                button(text(tr("elevate_run")).size(14)).on_press_maybe(ready.then_some(Message::ElevatePasswordSubmit(p.id)))
            } else {
                button(text(tr("elevate_run")).size(14)).on_press(answer(PromptAnswer::Yes))
            };
            // The two actions move under each other rather than squeeze a long label into three lines.
            let actions = row![
                button(text(tr("elevate_manual")).size(14)).on_press(answer(PromptAnswer::Manual)).style(chip_button_style),
                run.style(primary_round).id(super::focus_nav::PRIMARY),
            ]
            .spacing(8)
            .wrap()
            .vertical_spacing(8)
            .align_x(iced::Alignment::End);
            let buttons = row![
                button(text(tr("action_cancel")).size(14)).on_press(answer(PromptAnswer::No)).style(ghost_button_style),
                container(actions).width(Fill).align_x(iced::Alignment::End),
            ]
            .spacing(8)
            .align_y(Center);
            card(
                tr("elevate_title"),
                {
                    let mut body = column![
                        text(intro).size(13).style(colored(muted())),
                        row![
                            text(command.as_str()).size(12).width(Fill),
                            copy_button(Message::CopyLocal(command.clone()), is_copied),
                        ]
                        .spacing(6)
                        .align_y(Center),
                        text(tr("elevate_hint"))
                            .size(12)
                            .style(colored(muted())),
                    ]
                    .spacing(12);
                    if sealed {
                        body = body.push(flatpak_fix_row(tr("flatpak_elevate_hint")));
                    }
                    if asks {
                        let field = text_input(tr("elevate_password"), &app.elevate_password)
                            .secure(true)
                            .style(round_input_style)
                            .on_input(|v| Message::ElevatePasswordInput(super::Secret(v)))
                            .on_submit(Message::ElevatePasswordSubmit(p.id))
                            .size(14)
                            .width(Fill);
                        let note = if wrong { tr("elevate_password_wrong") } else { tr("elevate_password_hint") };
                        let note = text(note).size(12).style(colored(if wrong { warning() } else { muted() }));
                        body = body.push(column![field, note].spacing(6));
                    }
                    // The addon's own line, and its button for another way (it decides what that is).
                    if tip.is_some() || alternative.is_some() {
                        let mut line = row![text(tip.clone().unwrap_or_default()).size(12).style(colored(muted())).width(Fill)]
                            .spacing(10)
                            .align_y(Center);
                        if let Some(label) = alternative {
                            line = line.push(
                                button(text(label.clone()).size(13).font(ui_font()))
                                    .on_press(answer(PromptAnswer::Alternative))
                                    .style(chip_button_style)
                                    .padding([4, 12]),
                            );
                        }
                        body = body.push(line);
                    }
                    body.push(buttons)
                },
            )
        }
    }
}

#[cfg(feature = "addons")]
fn addon_settings_card(app: &App) -> Element<'_, Message> {
    use super::addons::SettingKind;
    let name = app.addon_settings_target.as_str();
    let Some(entry) = app.addons.catalog().iter().find(|a| a.name == name) else {
        return card(tr("addons_settings"), text(tr("addon_gone")).size(13));
    };
    let mut rows = column![].spacing(14);
    {
        let mut about = column![].spacing(4);
        if !entry.summary.is_empty() {
            about = about.push(text(entry.summary.as_str()).size(12).style(colored(muted())));
        }
        if !entry.powers.is_empty() {
            let powers: Vec<String> = entry.powers.iter().map(|(key, arg)| super::i18n::tr_key(key).replace("{x}", arg)).collect();
            about = about.push(text(tr("addons_may").replace("{list}", &powers.join(", "))).size(11).style(colored(muted())));
        }
        if !entry.themes.is_empty() {
            about = about.push(text(tr("addons_themes").replace("{list}", &entry.themes.join(", "))).size(11).style(colored(muted())));
        }
        rows = rows.push(about);
    }
    if app.stage_addon_settings(name) {
        let when = if app.addons.applies_lobby_settings(name) { "addon_settings_on_close" } else { "addon_settings_after_lobby_note" };
        rows = rows.push(text(tr(when)).size(12).style(colored(muted())));
    }
    // The same group first under every addon: what a lobby this player hosts asks of its players.
    if let Some(tick) = addon_must_tick(app, entry) {
        rows = rows.push(column![text(tr("addon_lobby_options")).size(13), tick].spacing(8));
    }
    let current = |key: &str| -> Option<String> {
        app.config
            .addon_settings
            .get(name)
            .and_then(|m| m.get(key))
            .cloned()
            .or_else(|| app.addons.setting(name, key))
            .or_else(|| entry.settings.iter().find(|s| s.key == key).map(|s| s.default.clone()))
    };
    // Its own part gets a heading only below the lobby group, which it would else read as part of.
    if addon_must_tick(app, entry).is_some() && (!entry.settings.is_empty() || !app.addons.setting_actions(name).is_empty()) {
        rows = rows.push(text(tr("card_lobby_addons")).size(13));
    }
    // What an addon has to set up comes before what can be tuned.
    for action in app.addons.setting_actions(name) {
        let (addon, id) = (action.addon, action.id);
        let button = button(text(action.label).size(13))
            .on_press_maybe(action.enabled.then_some(Message::AddonSettingAction { addon, id }))
            .style(chip_button_style)
            .padding([5, 12]);
        let control: Element<'_, Message> = if action.status.is_empty() {
            button.into()
        } else {
            row![button, text(action.status).size(12).style(colored(muted()))].spacing(10).align_y(Center).into()
        };
        rows = rows.push(if action.description.is_empty() {
            control
        } else {
            hint_item(app, control, &format!("addon_{name}_action_{id}"), &action.description, muted())
        });
    }
    for spec in entry.settings.iter().filter(|s| !s.hidden) {
        if !spec.shown_when.is_empty() && current(&spec.shown_when).as_deref() != Some(spec.shown_value.as_str()) {
            continue;
        }
        let value = current(&spec.key).unwrap_or_default();
        let (addon, key) = (name.to_owned(), spec.key.clone());
        let edit = move |v: String| Message::AddonSettingEdited { addon: addon.clone(), key: key.clone(), value: v };
        let mut hint = spec.hint.clone();
        let block: Element<'_, Message> = match spec.kind {
            SettingKind::Toggle => {
                checkbox(value == "on").label(spec.label.clone()).on_toggle(move |on| edit(if on { "on" } else { "off" }.to_owned())).into()
            }
            SettingKind::Choice => {
                let labels: Vec<String> = spec.choices.iter().map(|(_, l)| l.clone()).collect();
                let selected = spec.choices.iter().find(|(v, _)| *v == value).map(|(_, l)| l.clone()).or_else(|| labels.first().cloned());
                let choices = spec.choices.clone();
                let pick = pick_list(labels, selected, move |label: String| {
                    let value = choices.iter().find(|(_, l)| *l == label).map(|(v, _)| v.clone()).unwrap_or(label);
                    edit(value)
                })
                .style(round_pick_style)
                .padding([6, 10]);
                setting_row(&spec.label, pick.into())
            }
            SettingKind::ChoiceButtons => {
                let choices = row(spec.choices.iter().map(|(choice, label)| {
                    button(text(label.clone()).size(12))
                        .on_press(edit(choice.clone()))
                        .style(tab_button_style(value == *choice))
                        .padding([5, 10])
                        .into()
                }))
                .spacing(4)
                .wrap();
                column![text(spec.label.clone()).size(13), choices].spacing(6).into()
            }
            SettingKind::Number => {
                if spec.min > f64::MIN && spec.max < f64::MAX {
                    let range = tr("addons_range").replace("{min}", &spec.min.to_string()).replace("{max}", &spec.max.to_string());
                    hint = if hint.is_empty() { range } else { format!("{hint} {range}") };
                }
                let input = text_input(&spec.default, &value)
                    .on_input(move |v| edit(v.chars().filter(|c| c.is_ascii_digit() || *c == '.' || *c == '-').take(12).collect()))
                    .style(round_input_style)
                    .width(Length::Fixed(120.0));
                setting_row(&spec.label, input.into())
            }
            SettingKind::Shortcut => {
                let capturing = app.addon_shortcut_capture.as_deref() == Some(spec.key.as_str());
                let label = if capturing {
                    tr("addon_shortcut_press")
                } else if value.is_empty() {
                    tr("addon_shortcut_unset")
                } else {
                    &value
                };
                let record = button(text(label.to_owned()).size(13))
                    .on_press_maybe((!capturing).then(|| Message::AddonShortcutCapture(spec.key.clone())))
                    .style(chip_button_style)
                    .padding([6, 12]);
                let control = setting_row(&spec.label, record.into());
                if capturing {
                    let tip = if app.addon_shortcut_conflict {
                        text(tr("addon_shortcut_conflict")).size(11).style(text::danger)
                    } else {
                        text(tr("addon_shortcut_hint")).size(11).style(colored(muted()))
                    };
                    column![control, tip].spacing(4).into()
                } else {
                    control
                }
            }
            SettingKind::Path => {
                let (addon, key) = (name.to_owned(), spec.key.clone());
                let input = text_input(&spec.default, &value).on_input(edit).style(round_input_style).width(Fill);
                let browse = button(text(tr("addons_browse")).size(12))
                    .on_press(Message::AddonSettingBrowse { addon, key })
                    .style(chip_button_style)
                    .padding([5, 10]);
                column![text(spec.label.clone()).size(13), row![input, browse].spacing(6).align_y(Center)].spacing(4).into()
            }
            SettingKind::Text => {
                let input = text_input(&spec.default, &value).on_input(edit).style(round_input_style).width(Length::Fixed(200.0));
                setting_row(&spec.label, input.into())
            }
            SettingKind::Rules => {
                let mut programs: Vec<String> = app.detected.iter().map(|p| p.name.clone()).collect();
                programs.sort();
                programs.dedup();
                rules_editor(spec, &value, edit, programs)
            }
        };
        // The addon gets the default while the value is invalid.
        let block: Element<'_, Message> = if spec.accepts(&value) {
            block
        } else {
            let why = if spec.invalid.is_empty() { tr("addons_invalid_value").to_string() } else { spec.invalid.clone() };
            column![block, text(why).size(11).style(text::danger)].spacing(4).into()
        };
        rows = rows.push(if hint.is_empty() {
            block
        } else {
            hint_item(app, block, &format!("addon_{name}_{}", spec.key), &hint, muted())
        });
    }
    for status in app.addons.settings_status(name) {
        rows = rows.push(text(status).size(12));
    }
    let reset = row![
        Space::new().width(Fill),
        button(text(tr("addons_reset_defaults")).size(13)).on_press(Message::AddonSettingsReset(name.to_owned())).style(ghost_button_style),
    ]
    .align_y(Center);
    let mut footer = column![].spacing(10);
    // Fixed under the list, so it shows wherever the list is scrolled to.
    let waiting = |bar: &super::addons::ApplyBarView| {
        app.staged_addon_settings.get(name).is_some_and(|staged| {
            staged.iter().any(|(key, value)| bar.keys.contains(key) && app.addons.setting(name, key).as_ref() != Some(value))
        })
    };
    if let Some(bar) = app.addons.settings_apply(name).filter(waiting) {
        footer = footer.push(
            row![
                text(bar.warning).size(12).style(colored(super::theme::warning())).width(Fill),
                button(text(bar.label).size(13)).on_press(Message::AddonSettingsApply).style(primary_round).padding([6, 14]),
            ]
            .spacing(12)
            .align_y(Center),
        );
    }
    card_footer(&entry.title, rows, footer.push(reset))
}

#[cfg(feature = "addons")]
fn rules_editor<'a>(
    spec: &'a super::addons::SettingSpec,
    value: &str,
    edit: impl Fn(String) -> Message + Clone + 'a,
    programs: Vec<String>,
) -> Element<'a, Message> {
    use super::addons::{Rule, RuleSet};
    let set = RuleSet::decode(value);
    let actions = vec![tr("rules_block").to_string(), tr("rules_allow").to_string()];
    let protos = vec![tr("rules_any").to_string(), "TCP".to_string(), "UDP".to_string()];
    let mut list = column![].spacing(10);
    for preset in &spec.presets {
        let (set_c, edit_c, key) = (set.clone(), edit.clone(), preset.key.clone());
        let on = set.preset_on(&preset.key);
        let switch = checkbox(on).label(preset.label.clone()).size(16).text_size(13).on_toggle(move |v| {
            let mut set = set_c.clone();
            set.set_preset(&key, v);
            edit_c(set.encode())
        });
        let covers: Vec<String> = preset
            .rules
            .iter()
            .map(|r| {
                let proto = match r.proto.as_str() {
                    "tcp" => " tcp",
                    "udp" => " udp",
                    _ => "",
                };
                format!("{} {}{proto}", r.label, r.ports)
            })
            .collect();
        let shade = if on { muted() } else { alpha(muted(), 0.55) };
        list = list.push(
            column![switch, row![Space::new().width(Length::Fixed(22.0)), text(covers.join(", ")).size(11).style(colored(shade))]]
                .spacing(2),
        );
    }
    let mut own = column![text(tr("rules_custom")).size(13)].spacing(4);
    for (i, rule) in set.custom.iter().enumerate() {
        let with = move |set: &RuleSet, f: &dyn Fn(&mut Rule)| {
            let mut set = set.clone();
            f(&mut set.custom[i]);
            set.encode()
        };
        let (s1, e1) = (set.clone(), edit.clone());
        let on = checkbox(rule.enabled).size(16).on_toggle(move |v| e1(with(&s1, &|r| r.enabled = v)));
        let (s2, e2) = (set.clone(), edit.clone());
        let action = pick_list(actions.clone(), Some(actions[usize::from(rule.allow)].clone()), move |label: String| {
            let allow = label == tr("rules_allow");
            e2(with(&s2, &|r| r.allow = allow))
        })
        .style(round_pick_style)
        .padding([4, 8])
        .text_size(12);
        let (s6, e6) = (set.clone(), edit.clone());
        let remove = button(text("\u{2715}").size(11))
            .on_press_with(move || {
                let mut set = s6.clone();
                set.custom.remove(i);
                e6(set.encode())
            })
            .style(ghost_button_style)
            .padding([3, 6]);
        if rule.by_program() {
            // A program instead of ports: whatever it listens on, as the app sees it now.
            let mut options = programs.clone();
            if !options.contains(&rule.program) {
                options.push(rule.program.clone());
            }
            let (s8, e8) = (set.clone(), edit.clone());
            let program = pick_list(options, Some(rule.program.clone()), move |name: String| e8(with(&s8, &|r| r.program = name.clone())))
                .placeholder(tr("rules_program_hint"))
                .style(round_pick_style)
                .padding([4, 8])
                .text_size(12)
                .width(Fill);
            let line = row![Space::new().width(Length::Fixed(22.0)), on, action, program, remove].spacing(6).align_y(Center);
            own = own.push(line);
            continue;
        }
        let proto_i = match rule.proto.as_str() {
            "tcp" => 1,
            "udp" => 2,
            _ => 0,
        };
        let (s3, e3) = (set.clone(), edit.clone());
        let proto = pick_list(protos.clone(), Some(protos[proto_i].clone()), move |label: String| {
            let proto = match label.as_str() {
                "TCP" => "tcp",
                "UDP" => "udp",
                _ => "any",
            };
            e3(with(&s3, &|r| r.proto = proto.to_owned()))
        })
        .style(round_pick_style)
        .padding([4, 8])
        .text_size(12);
        let (s4, e4) = (set.clone(), edit.clone());
        let ports = text_input(&tr("rules_ports_hint"), &rule.ports)
            .on_input(move |v| e4(with(&s4, &|r| r.ports = v.chars().filter(|c| c.is_ascii_digit() || *c == '-').take(11).collect())))
            .style(round_input_style)
            .size(12)
            .width(Length::Fixed(92.0));
        let (s5, e5) = (set.clone(), edit.clone());
        let label = text_input(&tr("rules_label_hint"), &rule.label)
            .on_input(move |v| e5(with(&s5, &|r| r.label = v.chars().take(40).collect())))
            .style(round_input_style)
            .size(12)
            .width(Fill);
        let line = row![Space::new().width(Length::Fixed(22.0)), on, action, proto, ports, label, remove].spacing(6).align_y(Center);
        let mut item = column![line].spacing(2);
        if !rule.ports.trim().is_empty() && rule.range().is_none() {
            item = item.push(row![Space::new().width(Length::Fixed(22.0)), text(tr("rules_bad_ports")).size(11).style(text::danger)]);
        }
        own = own.push(item);
    }
    let (s7, e7) = (set.clone(), edit.clone());
    let add = button(text(tr("rules_add")).size(12))
        .on_press_with(move || {
            let mut set = s7.clone();
            set.custom.push(Rule { enabled: true, allow: false, proto: "any".into(), ports: String::new(), label: String::new(), program: String::new() });
            e7(set.encode())
        })
        .style(chip_button_style)
        .padding([4, 10]);
    let (s9, e9) = (set.clone(), edit.clone());
    let first = programs.first().cloned().unwrap_or_default();
    let add_program = button(text(tr("rules_add_program")).size(12))
        .on_press_with(move || {
            let mut set = s9.clone();
            set.custom.push(Rule { enabled: true, allow: true, proto: "any".into(), ports: String::new(), label: String::new(), program: first.clone() });
            e9(set.encode())
        })
        .style(chip_button_style)
        .padding([4, 10]);
    own = own.push(row![Space::new().width(Length::Fixed(22.0)), add, add_program].spacing(8).align_y(Center));
    own = own.push(row![Space::new().width(Length::Fixed(22.0)), text(tr("rules_order_hint")).size(11).style(colored(muted()))]);
    list = list.push(own);
    column![text(spec.label.clone()).size(13), list].spacing(8).into()
}

fn colored(c: Color) -> impl Fn(&iced::Theme) -> text::Style {
    move |_| text::Style { color: Some(c) }
}

fn rgba(r: f32, g: f32, b: f32) -> Color {
    Color { r, g, b, a: 1.0 }
}

fn rgba_a(r: f32, g: f32, b: f32, a: f32) -> Color {
    Color { r, g, b, a }
}

#[derive(Clone, Copy, PartialEq)]
struct ProtoPick(ProtoChoice);

impl std::fmt::Display for ProtoPick {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0.label())
    }
}

#[cfg(test)]
mod tests {
    use super::{collapse_host_ports, HostPort};
    use porthole_core::protocol::PortProto;

    fn hp(proto: PortProto, port: u16, host: &str) -> HostPort {
        HostPort { proto, host: host.to_string(), port, offer: port, label: String::new(), tracked: false, source: String::new() }
    }

    fn labels(ports: &[HostPort]) -> Vec<String> {
        collapse_host_ports(ports.iter()).iter().map(|g| g.label()).collect()
    }

    #[test]
    fn folds_a_contiguous_tcp_udp_range_into_one_chip() {
        // A "tcp+udp 27015-27017" range (the common expand-both case) -> one group.
        let mut ports = Vec::new();
        for port in 27015..=27017 {
            ports.push(hp(PortProto::Tcp, port, "127.0.0.1"));
            ports.push(hp(PortProto::Udp, port, "127.0.0.1"));
        }
        assert_eq!(labels(&ports), vec!["tcp+udp 127.0.0.1:27015-27017"]);
    }

    #[test]
    fn a_gap_splits_the_range() {
        // Toggling off 27016 breaks the run into two ranges.
        let ports = [27015u16, 27017, 27018].map(|p| hp(PortProto::Tcp, p, "127.0.0.1"));
        assert_eq!(labels(&ports), vec!["tcp 127.0.0.1:27015", "tcp 127.0.0.1:27017-27018"]);
    }

    #[test]
    fn different_protos_and_hosts_do_not_merge() {
        let ports = [
            hp(PortProto::Tcp, 100, "127.0.0.1"),
            hp(PortProto::Udp, 101, "127.0.0.1"), // different proto set -> own group
            hp(PortProto::Tcp, 100, "10.0.0.5"),  // different host -> own group, keeps host
        ];
        let got = labels(&ports);
        assert!(got.contains(&"tcp 127.0.0.1:100".to_string()));
        assert!(got.contains(&"udp 127.0.0.1:101".to_string()));
        assert!(got.contains(&"tcp 10.0.0.5:100".to_string()));
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct OutsideSteamPick(crate::config::OutsideSteamStart);

impl std::fmt::Display for OutsideSteamPick {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use crate::config::OutsideSteamStart as S;
        f.write_str(tr(match self.0 {
            S::Ask => "outside_steam_ask",
            S::RestartAppIfNecessary => "action_open_with_steam",
            S::Anonymous => "outside_steam_anonymous",
        }))
    }
}

fn outside_steam_pick(app: &App) -> Element<'_, Message> {
    use crate::config::OutsideSteamStart as S;
    let picks = [S::Ask, S::RestartAppIfNecessary, S::Anonymous].map(OutsideSteamPick).to_vec();
    pick_list(picks, Some(OutsideSteamPick(app.config.outside_steam_start)), |p| Message::OutsideSteamStartChanged(p.0))
        .style(round_pick_style)
        .padding([6, 10])
        .width(Fill)
        .into()
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ScriptBackendPick(crate::firewall::ScriptBackend);

impl std::fmt::Display for ScriptBackendPick {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0.label())
    }
}

#[derive(Clone, Copy, PartialEq)]
struct BandwidthPresetPick(BandwidthPreset);

impl std::fmt::Display for BandwidthPresetPick {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(tr(match self.0 {
            BandwidthPreset::Low => "upload_preset_low",
            BandwidthPreset::Medium => "upload_preset_medium",
            BandwidthPreset::High => "upload_preset_high",
            BandwidthPreset::Unlimited => "upload_preset_unlimited",
            BandwidthPreset::Custom => "upload_preset_custom",
        }))
    }
}
