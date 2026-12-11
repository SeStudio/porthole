//! The look as data. Every colour, rounding and font comes from the active [`Tokens`]; a theme is
//! a TOML file in `<config>/themes/` that overrides any of them (see `assets/themes/porthole.toml`
//! for the full list with the built-in values). The view reads tokens through the accessors below.

use std::path::{Path, PathBuf};
use std::sync::{LazyLock, RwLock};

use iced::theme::Palette;
use iced::{Color, Font, Theme};
use serde::Deserialize;

pub(crate) mod neon;
pub(crate) mod weather;

pub const NEON: &str = "Neon (built in)";
pub const BUILT_IN: &str = "Porthole (built in)";

#[derive(Debug, Clone, PartialEq)]
pub struct Tokens {
    pub background: Color,
    pub text: Color,
    pub primary: Color,
    pub success: Color,
    pub warning: Color,
    pub danger: Color,
    pub panel: Color,
    pub muted: Color,
    /// Member and player names.
    pub name: Color,
    /// The "support us" pink, matched to the website.
    pub support: Color,
    pub support_strong: Color,
    pub icon: Color,
    /// Layered over surfaces at low alpha (hover fills, dividers, badges): white on a dark theme, black on a light one.
    pub overlay: Color,
    pub scrim: Color,
    /// Solid fills behind error/warning bars, toasts and badges, distinct from the accent colours.
    pub danger_surface: Color,
    pub warning_surface: Color,
    pub radius_small: f32,
    pub radius_chip: f32,
    pub radius_control: f32,
    /// One rounding for every button, input and dropdown, so nothing reads as an outlier.
    pub radius_button: f32,
    /// Modal cards and panels: a large surface needs more radius to look equally round.
    pub radius_panel: f32,
    pub font: Option<FontSpec>,
    /// Full-window picture behind the UI; None keeps the flat colour. A theme that sets one usually
    /// gives its panels a translucent colour so the picture shows through.
    pub background_image: Option<BackgroundSpec>,
    /// The header (status bar) gets the panel fill; off leaves its controls on the picture.
    pub header_panel: bool,
    gapless: bool,
    neon: bool,
    tube_opacity: f32,
    /// The hue banners take on, its alpha how far; None shows them in their own colours.
    pub banner: Option<Color>,
    manual_banner_color: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FontSpec {
    pub family: String,
    pub file: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BackgroundSpec {
    motion: Option<(PathBuf, u64)>,
    pub file: PathBuf,
    /// Gaussian blur in pixels, applied once at load; 0 leaves it sharp. A soft background reads as
    /// frosted glass behind translucent panels, with no per-panel effect.
    pub blur: f32,
    /// A colour over the image, under the UI, to hold text contrast on a busy picture; transparent by default.
    pub dim: Color,
    /// Blur of the picture seen through the panels only, in pixels; 0 shows it sharp there too.
    pub panel_blur: f32,
}

/// Leave, kick and errors must not read as the accent: a red near its hue turns away.
fn red_apart_from(primary: Color, red: Color) -> Color {
    let (hp, sp, _) = to_hsl(primary.r, primary.g, primary.b);
    let (h, s, l) = to_hsl(red.r, red.g, red.b);
    let apart = { let d = (h - hp).abs() % 360.0; d.min(360.0 - d) };
    if sp < 0.25 || apart >= 30.0 {
        return red;
    }
    let hue = if hp >= 300.0 { (hp + 35.0) % 360.0 } else { (hp - 35.0).rem_euclid(360.0) };
    let (r, g, b) = from_hsl(hue, s.max(0.6), l);
    Color { r, g, b, a: red.a }
}

fn rgb(hex: u32) -> Color {
    Color::from_rgb8((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

impl Default for Tokens {
    fn default() -> Tokens {
        Tokens {
            background: rgb(0x14171C),
            text: rgb(0xE7E9EC),
            primary: rgb(0x4C86F0),
            success: rgb(0x40BC63),
            warning: rgb(0xE0A54B),
            danger: rgb(0xE2585C),
            panel: Color { r: 0.11, g: 0.12, b: 0.14, a: 1.0 },
            muted: Color { r: 0.70, g: 0.73, b: 0.77, a: 1.0 },
            name: Color { r: 0.55, g: 0.72, b: 1.0, a: 1.0 },
            support: Color { r: 0.906, g: 0.388, b: 0.533, a: 1.0 },
            support_strong: Color { r: 0.933, g: 0.486, b: 0.631, a: 1.0 },
            icon: Color { r: 0.86, g: 0.88, b: 0.91, a: 1.0 },
            overlay: Color::WHITE,
            scrim: Color::BLACK,
            danger_surface: Color { r: 0.55, g: 0.22, b: 0.24, a: 1.0 },
            warning_surface: Color { r: 0.35, g: 0.28, b: 0.10, a: 1.0 },
            radius_small: 2.0,
            radius_chip: 4.0,
            radius_control: 6.0,
            radius_button: 9.0,
            radius_panel: 16.0,
            font: None,
            background_image: None,
            header_panel: false,
            gapless: false,
            neon: false,
            tube_opacity: 1.0,
            banner: None,
            manual_banner_color: false,
        }
    }
}

// ---- the active theme ----

struct Active {
    logo: iced::widget::image::Handle,
    generation: u64,
    tokens: Tokens,
    // Built once per switch: iced asks for the theme every redraw and Theme::custom regenerates the whole palette each time.
    iced: Theme,
    /// iced's Font wants a `&'static str`; leaked once per switch.
    family: &'static str,
    font_bytes: Option<&'static [u8]>,
    background: Option<Backdrop>,
    /// A render of this generation's picture was asked for and has not landed yet.
    backdrop_owed: bool,
}

/// Width an SVG background is rasterized at, and the most a picture is kept at; the GPU scales the
/// bitmap from there. 1920 fits one 2048-pixel atlas layer where 2560 took two, and renders in half
/// the time; side by side on a 1440p screen the only difference was a slightly softer edge.
const RASTER_WIDTH: u32 = 1920;
/// Blur radii are in pixels of the picture, and the themes' were set against 2560-wide ones.
const BLUR_SCALE: f32 = RASTER_WIDTH as f32 / 2560.0;
/// Room kept around an anchored group, as a fraction of its larger side, for a blurred edge.
const LAYER_MARGIN: f32 = 0.08;

/// A panel a background group can follow when the window is resized or the chat folds away.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Anchor {
    Members,
    Chat,
    Sharing,
}

impl Anchor {
    const ALL: [Anchor; 3] = [Anchor::Members, Anchor::Chat, Anchor::Sharing];

    fn id(self) -> &'static str {
        match self {
            Anchor::Members => "porthole-members",
            Anchor::Chat => "porthole-chat",
            Anchor::Sharing => "porthole-sharing",
        }
    }

    /// Where the panel sits in the 1920x1080 design frame: x, y, width, height.
    fn reference(self) -> (f32, f32, f32, f32) {
        match self {
            Anchor::Members => (30.0, 150.0, 790.0, 740.0),
            Anchor::Chat => (850.0, 150.0, 1040.0, 740.0),
            Anchor::Sharing => (30.0, 910.0, 1860.0, 150.0),
        }
    }
}

/// One anchored group, with where it sat inside its panel in the design frame: `x`, `y` and
/// `h` are fractions of the panel's width/height, `aspect` is the group's width over height.
#[derive(Clone, Debug)]
pub struct Layer {
    pub image: iced::widget::image::Handle,
    pub x: f32,
    pub y: f32,
    pub h: f32,
    pub aspect: f32,
}

#[derive(Clone, Debug)]
pub struct Backdrop {
    weather: Option<weather::Weather>,
    frost_weather: Option<weather::Weather>,
    frost_sheet: Option<iced::widget::image::Handle>,
    motion: Option<(iced::widget::image::Handle, u64)>,
    base: iced::widget::image::Handle,
    layers: Vec<(Anchor, Layer)>,
    /// The picture blurred for the panels' glass, at a quarter of the size: the GPU scales a
    /// blurred image up without a visible loss, and blurring the small copy is cheap.
    frost: Option<iced::widget::image::Handle>,
}

/// Downscale before the panel blur: the blur radius shrinks with it, and so does the work.
const FROST_SHRINK: u32 = 4;

const FROST_DARKEN: f32 = 0.8;

fn frost_of(img: &image::RgbaImage, blur: f32) -> Option<iced::widget::image::Handle> {
    if blur <= 0.0 {
        return None;
    }
    let (w, h) = ((img.width() / FROST_SHRINK).max(1), (img.height() / FROST_SHRINK).max(1));
    let small = image::imageops::resize(img, w, h, image::imageops::FilterType::Triangle);
    let mut frost = image::imageops::blur(&small, blur / FROST_SHRINK as f32);
    // Text sits on this: a darker picture behind the glass keeps it legible at low panel opacity.
    for px in frost.pixels_mut() {
        for c in &mut px.0[..3] {
            *c = (*c as f32 * FROST_DARKEN) as u8;
        }
    }
    Some(to_handle(frost))
}

/// Always bitmaps: iced's svg widget re-rasterizes at every size it is drawn at, which made
/// resizing stutter, so an SVG is rendered once here.
fn load_background(spec: &BackgroundSpec) -> Option<Backdrop> {
    let mut backdrop = load_poster(spec)?;
    if let Some((file, frame_ms)) = &spec.motion {
        // One immutable texture for the whole loop. Cropping it never uploads a new frame.
        let sheet = std::fs::File::open(file).ok().and_then(|file| {
            use std::io::Read;
            let mut bytes = Vec::new();
            file.take(8 * 1024 * 1024 + 1).read_to_end(&mut bytes).ok()?;
            if bytes.len() > 8 * 1024 * 1024 { return None; }
            let reader = image::ImageReader::with_format(std::io::Cursor::new(&bytes), image::ImageFormat::WebP);
            if reader.into_dimensions().ok()? != (1920, 1800) { return None; }
            let mut image = image::load_from_memory_with_format(&bytes, image::ImageFormat::WebP).ok()?.into_rgba8();
            if spec.blur > 0.0 {
                for n in 0..60 {
                    let (x, y) = ((n % 6) * 320, (n / 6) * 180);
                    let frame = image::imageops::crop_imm(&image, x, y, 320, 180).to_image();
                    let blurred = image::imageops::blur(&frame, spec.blur * 320.0 / 2560.0);
                    image::imageops::replace(&mut image, &blurred, x.into(), y.into());
                }
            }
            if spec.panel_blur > 0.0 {
                let mut atlas = image::RgbaImage::new(480, 450);
                for n in 0..60 {
                    let (col, row) = (n % 6, n / 6);
                    let tile = image::imageops::crop_imm(&image, col * 320, row * 180, 320, 180).to_image();
                    let small = image::imageops::resize(&tile, 80, 45, image::imageops::FilterType::Triangle);
                    let blurred = image::imageops::blur(&small, spec.panel_blur * 80.0 / 2560.0);
                    image::imageops::replace(&mut atlas, &blurred, (col * 80).into(), (row * 45).into());
                }
                backdrop.frost_sheet = Some(to_handle(atlas));
            }
            Some(to_handle(image))
        });
        backdrop.motion = sheet.map(|handle| (handle, *frame_ms));
    }
    Some(backdrop)
}

fn load_poster(spec: &BackgroundSpec) -> Option<Backdrop> {
    let is_svg = spec.file.extension().is_some_and(|e| e.eq_ignore_ascii_case("svg"));
    if !is_svg {
        let mut img = image::ImageReader::open(&spec.file).ok()?.with_guessed_format().ok()?.decode().ok()?.into_rgba8();
        // A wallpaper-sized photo is kept no larger than an SVG background, its blurs scaled with it.
        let mut shrink = 1.0;
        if img.width() > RASTER_WIDTH {
            shrink = RASTER_WIDTH as f32 / img.width() as f32;
            let height = ((img.height() as f32 * shrink).round() as u32).max(1);
            img = image::imageops::resize(&img, RASTER_WIDTH, height, image::imageops::FilterType::Triangle);
        }
        let frost = frost_of(&img, spec.panel_blur * shrink);
        let base = if spec.blur > 0.0 { image::imageops::blur(&img, spec.blur * shrink) } else { img };
        return Some(Backdrop { frost_sheet: None, frost_weather: None, weather: None, motion: None, base: to_handle(base), layers: Vec::new(), frost });
    }
    let loaded = std::fs::read(&spec.file).map_err(|e| e.to_string()).and_then(|data| load_svg_background(&data, spec.blur, spec.panel_blur));
    match loaded {
        Ok(bg) => Some(bg),
        Err(e) => {
            crate::logbook::line(&format!("theme background {} failed to render: {e}", spec.file.display()));
            None
        }
    }
}

/// The anchored groups are rendered on their own and hidden from the base picture.
fn load_svg_background(data: &[u8], blur: f32, panel_blur: f32) -> Result<Backdrop, String> {
    let text = std::str::from_utf8(data).map_err(|e| e.to_string())?;
    let anchored: Vec<Anchor> = Anchor::ALL.into_iter().filter(|a| text.contains(&format!("id=\"{}\"", a.id()))).collect();
    let mut layers = Vec::new();
    if !anchored.is_empty() {
        let tree = resvg::usvg::Tree::from_data(data, &resvg::usvg::Options::default()).map_err(|e| e.to_string())?;
        let scale = RASTER_WIDTH as f32 / tree.size().width();
        for anchor in &anchored {
            let node = tree.node_by_id(anchor.id()).ok_or_else(|| format!("{} has no drawable content", anchor.id()))?;
            // The group's own geometry, not its layer box: a mask or filter region often spans the
            // whole frame and would shrink the art to fit. A margin keeps a blurred edge.
            let tight = node.abs_bounding_box();
            if tight.width() <= 0.0 || tight.height() <= 0.0 {
                return Err(format!("{} is empty", anchor.id()));
            }
            let margin = LAYER_MARGIN * tight.width().max(tight.height());
            let x0 = (tight.x() - margin).max(0.0);
            let y0 = (tight.y() - margin).max(0.0);
            let x1 = (tight.right() + margin).min(tree.size().width());
            let y1 = (tight.bottom() + margin).min(tree.size().height());
            let (bw, bh) = (x1 - x0, y1 - y0);
            let (w, h) = (((bw * scale).ceil().max(1.0) as u32).min(RASTER_MAX), ((bh * scale).ceil().max(1.0) as u32).min(RASTER_MAX));
            let mut pixmap = resvg::tiny_skia::Pixmap::new(w, h).ok_or_else(|| format!("{w}x{h} is not a valid size"))?;
            // render_node moves the layer box's origin to (0, 0) by itself; only the offset from
            // that box to ours is left to add.
            let layer_box = node.abs_layer_bounding_box().ok_or_else(|| format!("{} is empty", anchor.id()))?;
            let shift = resvg::tiny_skia::Transform::from_translate(layer_box.x() - x0, layer_box.y() - y0)
                .post_scale(scale, scale);
            resvg::render_node(node, shift, &mut pixmap.as_mut());
            let (rx, ry, rw, rh) = anchor.reference();
            let layer = Layer {
                image: handle_from_premultiplied(w, h, pixmap.take()),
                x: (x0 - rx) / rw,
                y: (y0 - ry) / rh,
                h: bh / rh,
                aspect: bw / bh,
            };
            layers.push((*anchor, layer));
        }
    }
    let mut base = text.to_string();
    for anchor in &anchored {
        base = base.replace(&format!("id=\"{}\"", anchor.id()), &format!("id=\"{}\" display=\"none\"", anchor.id()));
    }
    if let Some((weather, handle)) = weather::separate(&base, blur, RASTER_WIDTH)? {
        let (frost_weather, frost) = if panel_blur > 0.0 {
            weather::separate(&base, blur + panel_blur, RASTER_WIDTH / FROST_SHRINK)?
                .map_or((None, None), |(planes, base)| (Some(planes), Some(base)))
        } else { (None, None) };
        return Ok(Backdrop { frost_sheet: None, weather: Some(weather), frost_weather, motion: None, base: handle, layers, frost });
    }
    let mut img = rasterize_svg(base.as_bytes(), RASTER_WIDTH)?;
    let frost = frost_of(&img, panel_blur * BLUR_SCALE);
    if blur > 0.0 {
        img = image::DynamicImage::ImageRgba8(img).blur(blur * BLUR_SCALE).into_rgba8();
    }
    Ok(Backdrop { frost_sheet: None, frost_weather: None, weather: None, motion: None, base: to_handle(img), layers, frost })
}

const RASTER_MAX: u32 = 10240;

fn rasterize_svg(data: &[u8], width: u32) -> Result<image::RgbaImage, String> {
    let tree = resvg::usvg::Tree::from_data(data, &resvg::usvg::Options::default()).map_err(|e| e.to_string())?;
    let size = tree.size();
    let scale = width as f32 / size.width();
    // A sliver of a picture would otherwise ask for a pixmap of terabytes; it is cut off instead.
    let h = ((size.height() * scale).round().max(1.0) as u32).min(width * 4);
    let mut pixmap = resvg::tiny_skia::Pixmap::new(width, h).ok_or_else(|| format!("{width}x{h} is not a valid size"))?;
    resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    image::RgbaImage::from_raw(width, h, straight_alpha(pixmap.take())).ok_or_else(|| "pixel buffer size mismatch".into())
}

// tiny-skia is premultiplied; iced wants straight alpha
fn straight_alpha(mut rgba: Vec<u8>) -> Vec<u8> {
    for px in rgba.chunks_exact_mut(4) {
        let a = px[3] as u32;
        if a != 0 && a != 255 {
            for c in &mut px[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    rgba
}

/// The accent glow behind a window without a background picture. A soft gradient needs no detail,
/// so it is drawn at a quarter of the size and stretched; sizes step by 16 so a resize drag makes a
/// few small pictures instead of a window-sized one per frame, which stayed in graphics memory.
pub fn corner_glow(width: f32, height: f32) -> iced::widget::image::Handle {
    const STEP: f32 = 16.0;
    const SHRINK: f32 = 4.0;
    static GLOWS: std::sync::Mutex<Vec<((u32, u32, [u8; 4]), iced::widget::image::Handle)>> = std::sync::Mutex::new(Vec::new());
    let w = (width / STEP).round().max(1.0) * STEP;
    let h = (height / STEP).round().max(1.0) * STEP;
    let rgb = primary().into_rgba8();
    let key = (w as u32, h as u32, rgb);
    let mut glows = GLOWS.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((_, handle)) = glows.iter().find(|(k, _)| *k == key) {
        return handle.clone();
    }
    let [r, g, b, _] = rgb;
    let radius = (w * 0.45).clamp(320.0, 900.0);
    let doc = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\">\
<defs><radialGradient id=\"g\" cx=\"0\" cy=\"0\" r=\"{radius}\" gradientUnits=\"userSpaceOnUse\" gradientTransform=\"scale(1.6 1)\">\
<stop offset=\"0\" stop-color=\"rgb({r},{g},{b})\" stop-opacity=\"0.50\"/>\
<stop offset=\"0.5\" stop-color=\"rgb({r},{g},{b})\" stop-opacity=\"0.14\"/>\
<stop offset=\"1\" stop-color=\"rgb({r},{g},{b})\" stop-opacity=\"0\"/>\
</radialGradient></defs><rect width=\"{w}\" height=\"{h}\" fill=\"url(#g)\"/></svg>"
    );
    let handle = match rasterize_svg(doc.as_bytes(), (w / SHRINK) as u32) {
        Ok(img) => to_handle(img),
        Err(_) => iced::widget::image::Handle::from_rgba(1, 1, vec![0; 4]),
    };
    if glows.len() >= 2 {
        glows.remove(0);
    }
    glows.push((key, handle.clone()));
    handle
}

fn handle_from_premultiplied(w: u32, h: u32, rgba: Vec<u8>) -> iced::widget::image::Handle {
    iced::widget::image::Handle::from_rgba(w, h, straight_alpha(rgba))
}

fn to_handle(img: image::RgbaImage) -> iced::widget::image::Handle {
    let (w, h) = img.dimensions();
    iced::widget::image::Handle::from_rgba(w, h, img.into_raw())
}

/// Locale keys of the banner designs, in style order; `supporter_banner` takes the index.
/// Where a design came from; the library groups by it and ownership is checked per pack.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Supporter,
    Halloween,
    Neon,
    Winter,
}

impl Source {
    pub const ALL: [Source; 4] = [Source::Supporter, Source::Halloween, Source::Neon, Source::Winter];

    pub fn key(self) -> &'static str {
        match self {
            Source::Supporter => "pack_supporter",
            Source::Halloween => "pack_halloween",
            Source::Neon => "pack_neon",
            Source::Winter => "pack_winter",
        }
    }
}

/// A pack sold as DLC, and its page in the support window.
pub struct DlcPack {
    pub source: Source,
    /// The Steam app id; None until the store page is out.
    pub app_id: Option<u32>,
}

pub const DLC_PACKS: [DlcPack; 4] = [
    DlcPack { source: Source::Supporter, app_id: Some(porthole_steam::transport::SUPPORTER_DLC) },
    DlcPack { source: Source::Halloween, app_id: Some(porthole_steam::transport::HALLOWEEN_DLC) },
    DlcPack { source: Source::Neon, app_id: Some(porthole_steam::transport::NEON_DLC) },
    DlcPack { source: Source::Winter, app_id: Some(porthole_steam::transport::WINTER_DLC) },
];

pub fn dlc_pack(source: Source) -> &'static DlcPack {
    DLC_PACKS.iter().find(|p| p.source == source).unwrap_or(&DLC_PACKS[0])
}

/// One design in the library: its locale key and the pack that grants it. The index is the style
/// id other players receive.
pub struct Design {
    pub key: &'static str,
    pub source: Source,
}

pub const SYNTHWAVE_BANNER: u8 = 6;
pub const GLOBAL_WARMING: u8 = 7;
pub const EQUALIZER: u8 = 12;
pub const UNDERGROUND: u8 = 13;

pub fn banner_style_animated(style: u8) -> bool {
    matches!(style, GLOBAL_WARMING | FAIRY_LIGHTS | PING_PONG | EQUALIZER | UNDERGROUND)
}

pub fn sleet_texture() -> Option<iced::widget::image::Handle> {
    static SLEET: LazyLock<Option<iced::widget::image::Handle>> = LazyLock::new(||
        rasterize_svg(include_bytes!("../../assets/banners/sleet.svg"), 1000).ok().map(to_handle));
    SLEET.clone()
}

pub const FAIRY_LIGHTS: u8 = 10;
pub const PING_PONG: u8 = 11;

// Peers exchange banner and frame indices. Append new styles to keep existing IDs stable.
pub const BANNER_STYLES: [Design; 16] = [
    Design { key: "banner_gold", source: Source::Supporter },
    Design { key: "banner_weave", source: Source::Supporter },
    Design { key: "banner_haunt", source: Source::Halloween },
    Design { key: "banner_ghosts", source: Source::Halloween },
    Design { key: "banner_pumpkins", source: Source::Halloween },
    Design { key: "banner_splash", source: Source::Halloween },
    Design { key: "banner_neon", source: Source::Neon },
    Design { key: "banner_global_warming", source: Source::Winter },
    Design { key: "banner_gingerbread", source: Source::Winter },
    Design { key: "banner_holly", source: Source::Winter },
    Design { key: "banner_fairy_lights", source: Source::Winter },
    Design { key: "banner_pinball", source: Source::Neon },
    Design { key: "banner_equalizer", source: Source::Neon },
    Design { key: "banner_underground", source: Source::Neon },
    Design { key: "banner_herringbone", source: Source::Supporter },
    Design { key: "banner_moire", source: Source::Supporter },
];
/// Locale keys of the avatar-frame designs, in style order; 0 is the plain gold ring drawn in code.
pub const FRAME_STYLES: [Design; 12] = [
    Design { key: "frame_ring", source: Source::Supporter },
    Design { key: "frame_hex", source: Source::Supporter },
    Design { key: "frame_crown", source: Source::Supporter },
    Design { key: "frame_tombstone", source: Source::Halloween },
    Design { key: "frame_eye", source: Source::Halloween },
    Design { key: "frame_flask", source: Source::Halloween },
    Design { key: "frame_neon", source: Source::Neon },
    Design { key: "frame_juniper", source: Source::Winter },
    Design { key: "frame_peppermint", source: Source::Winter },
    Design { key: "frame_snowflake", source: Source::Winter },
    Design { key: "frame_marquee", source: Source::Neon },
    Design { key: "frame_prism", source: Source::Neon },
];
/// The avatar inside each frame: its size and how far below the box centre it sits (the crown and
/// the stone's arch need headroom). The hex, tombstone and eye also cut the avatar to their window.
const FRAME_FACE: [(f32, f32); FRAME_STYLES.len()] = [(30.0, 0.0), (30.0, 0.0), (29.375, 4.375), (22.0, 4.0), (20.0, 0.0), (24.0, 5.0), (30.0, 0.0), (29.0, 0.0), (32.0, 0.0), (26.0, 0.0), (31.0, 0.0), (32.5, 0.0)];

pub fn frame_face(style: u8) -> (f32, f32) {
    FRAME_FACE.get(style as usize).copied().unwrap_or((26.0, 0.0))
}

/// Badge designs in the order their ids travel; 0 is the Supporter badge (its dated form is a
/// setting of its own, not a design).
pub const BADGE_STYLES: [Design; 11] = [
    Design { key: "badge_plain", source: Source::Supporter },
    Design { key: "badge_boo", source: Source::Halloween },
    Design { key: "badge_happy_halloween", source: Source::Halloween },
    Design { key: "badge_trick_or_treat", source: Source::Halloween },
    Design { key: "badge_neon", source: Source::Neon },
    Design { key: "badge_high_voltage", source: Source::Neon },
    Design { key: "badge_night_shift", source: Source::Neon },
    Design { key: "badge_snow_day", source: Source::Winter },
    Design { key: "badge_thin_ice", source: Source::Winter },
    Design { key: "badge_merry_christmas", source: Source::Winter },
    Design { key: "badge_debt", source: Source::Supporter },
];

pub const NO_BADGE_ICON: u8 = u8::MAX;

pub const NAME_STYLES: [Design; 8] = [
    Design { key: "name_gold", source: Source::Supporter },
    Design { key: "name_haunt", source: Source::Halloween },
    Design { key: "name_ember", source: Source::Halloween },
    Design { key: "name_northern_lights", source: Source::Winter },
    Design { key: "name_candlewick", source: Source::Winter },
    Design { key: "name_blacklight", source: Source::Neon },
    Design { key: "name_filament", source: Source::Neon },
    Design { key: "name_gold_rush", source: Source::Supporter },
];

pub fn name_style_animated(style: u8) -> bool {
    matches!(style, 0..=7)
}

pub fn aurora_light(phase: f32) -> f32 {
    let a = phase * std::f32::consts::TAU;
    0.5 + 0.36 * a.sin() + 0.14 * (2.0 * a - 0.7).sin()
}

/// The colour a name design shows at `phase` (0..1, wrapping); the still designs ignore it.
pub fn name_style_color(style: u8, phase: f32) -> Color {
    let wave = (phase * std::f32::consts::TAU).sin() * 0.5 + 0.5;
    let mix = |a: Color, b: Color, t: f32| Color { r: a.r + (b.r - a.r) * t, g: a.g + (b.g - a.g) * t, b: a.b + (b.b - a.b) * t, a: 1.0 };
    match style {
        // Haunt: cold cyan that breathes towards white.
        1 => mix(Color { r: 0.45, g: 0.78, b: 0.82, a: 1.0 }, Color { r: 0.97, g: 1.0, b: 1.0, a: 1.0 }, wave),
        // Ember: orange smouldering down to red.
        2 => mix(Color { r: 1.0, g: 0.62, b: 0.24, a: 1.0 }, Color { r: 0.86, g: 0.26, b: 0.24, a: 1.0 }, wave),
        3 => mix(Color::from_rgb8(73, 177, 205), Color::from_rgb8(238, 255, 249), aurora_light(phase)),
        4 => mix(Color::from_rgb8(250, 174, 104), Color::from_rgb8(255, 246, 197), wave.powi(3)),
        5 => Color::from_rgb8(229, 212, 255),
        6 => {
            let dip = |at: f32, width: f32| (1.0 - ((phase.rem_euclid(1.0) - at) / width).abs()).max(0.0);
            let intensity = 1.0 - 0.75 * dip(0.34, 0.055) - 0.34 * dip(0.46, 0.039);
            mix(Color::from_rgb8(226, 142, 60), Color::from_rgb8(255, 226, 154), intensity)
        }
        7 => mix(Color::from_rgb8(223, 166, 67), Color::from_rgb8(255, 248, 201), wave.powi(6)),
        _ => active().tokens.warning,
    }
}

/// An avatar cut to a shaped frame's window, kept per member and design; None for a frame whose
/// window is the plain square.
pub fn masked_avatar(style: u8, steam_id: u64, rgba: &[u8]) -> Option<iced::widget::image::Handle> {
    let shape = Window::of(style)?;
    let side = ((rgba.len() / 4) as f64).sqrt() as u32;
    if side == 0 || side as usize * side as usize * 4 != rgba.len() {
        return None;
    }
    let mut cache = MASKED.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(handle) = cache.get(&(steam_id, style)) {
        return Some(handle.clone());
    }
    let mut out = rgba.to_vec();
    shape.cut(&mut out, side);
    let handle = iced::widget::image::Handle::from_rgba(side, side, out);
    // Re-cut on demand, so a long public lobby's past visitors are not kept.
    if cache.len() >= MASKED_MAX {
        cache.clear();
    }
    cache.insert((steam_id, style), handle.clone());
    Some(handle)
}

/// The face of a member with no avatar: a tinted square with the user glyph, cut to the frame's
/// window exactly like a real avatar, so it fills the frame the same way.
pub fn placeholder_avatar(style: u8, tint: iced::Color, glyph: &[u8], glyph_tint: iced::Color) -> iced::widget::image::Handle {
    const SIDE: u32 = 96;
    let key = (style, tint.into_rgba8(), glyph_tint.into_rgba8());
    let mut cache = PLACEHOLDERS.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(handle) = cache.get(&key) {
        return handle.clone();
    }
    let [r, g, b, _] = key.1;
    let mut out = [r, g, b, 255].repeat((SIDE * SIDE) as usize);
    let [gr, gg, gb, ga] = key.2;
    let svg = String::from_utf8_lossy(glyph).replace("currentColor", &format!("#{gr:02x}{gg:02x}{gb:02x}"));
    if let Ok(icon) = rasterize_svg(svg.as_bytes(), SIDE * 3 / 5) {
        let (x0, y0) = (SIDE.saturating_sub(icon.width()) / 2, SIDE.saturating_sub(icon.height()) / 2);
        for (x, y, px) in icon.enumerate_pixels() {
            if x0 + x >= SIDE || y0 + y >= SIDE {
                continue;
            }
            let a = u32::from(px[3]) * u32::from(ga) / 255;
            let i = (((y0 + y) * SIDE + x0 + x) * 4) as usize;
            for c in 0..3 {
                out[i + c] = ((u32::from(px[c]) * a + u32::from(out[i + c]) * (255 - a)) / 255) as u8;
            }
        }
    }
    if let Some(shape) = Window::of(style) {
        shape.cut(&mut out, SIDE);
    }
    let handle = iced::widget::image::Handle::from_rgba(SIDE, SIDE, out);
    // Each member and each theme has its own tint; drawn again on demand, like the masked ones.
    if cache.len() >= MASKED_MAX {
        cache.clear();
    }
    cache.insert(key, handle.clone());
    handle
}

/// A member got a new avatar: its cut versions are stale.
pub fn forget_masked(steam_id: u64) {
    MASKED.lock().unwrap_or_else(|p| p.into_inner()).retain(|(id, _), _| *id != steam_id);
}

const MASKED_MAX: usize = 256;
static MASKED: LazyLock<std::sync::Mutex<std::collections::HashMap<(u64, u8), iced::widget::image::Handle>>> =
    LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));
static PLACEHOLDERS: LazyLock<std::sync::Mutex<std::collections::HashMap<(u8, [u8; 4], [u8; 4]), iced::widget::image::Handle>>> =
    LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

pub(super) const ROUNDED_AVATAR_RADIUS: f32 = 9.0 / 47.0;

#[derive(Clone, Copy)]
enum Window {
    Rounded,
    Prism,
    Hex,
    Arch,
    Circle,
}

impl Window {
    fn of(style: u8) -> Option<Self> {
        match style {
            11 => Some(Window::Prism),
            1 | 9 => Some(Window::Hex),
            0 | 2 => Some(Window::Rounded),
            3 => Some(Window::Arch),
            4 | 5 | 6 | 7 => Some(Window::Circle),
            _ => None,
        }
    }

    /// Clears the alpha outside the window; `rgba` is a `side` x `side` square.
    fn cut(self, rgba: &mut [u8], side: u32) {
        let scale = side as f32;
        for y in 0..side {
            for x in 0..side {
                // 4x4 samples per pixel, so the edge is smooth rather than stepped.
                let mut inside = 0u32;
                for sy in 0..4 {
                    for sx in 0..4 {
                        let u = (x as f32 + (sx as f32 + 0.5) / 4.0) / scale;
                        let v = (y as f32 + (sy as f32 + 0.5) / 4.0) / scale;
                        inside += u32::from(self.contains(u, v));
                    }
                }
                let i = ((y * side + x) * 4 + 3) as usize;
                rgba[i] = (u32::from(rgba[i]) * inside / 16) as u8;
            }
        }
    }

    /// `u`, `v` run 0..1 across the avatar.
    fn contains(self, u: f32, v: f32) -> bool {
        let (dx, dy) = (u - 0.5, v - 0.5);
        match self {
            Window::Rounded => {
                let radius = ROUNDED_AVATAR_RADIUS;
                let x = (dx.abs() - (0.5 - radius)).max(0.0);
                let y = (dy.abs() - (0.5 - radius)).max(0.0);
                x * x + y * y <= radius * radius
            }
            Window::Hex => dx.abs() <= 0.433 && dy.abs() <= 0.5 - dx.abs() / 1.732,
            // A rounded top over a square bottom: the tombstone's window.
            Window::Arch => dy >= 0.0 || dx * dx + dy * dy <= 0.25,
            Window::Circle => dx * dx + dy * dy <= 0.25,
            // The Prism rim spans 52 SVG units, with 10 cut from each corner.
            Window::Prism => dx.abs() + dy.abs() <= 1.0 - 10.0 / 52.0,
        }
    }
}

static BANNER_SVGS: [&[u8]; BANNER_STYLES.len()] = [
    include_bytes!("../../assets/banners/gold.svg"),
    include_bytes!("../../assets/banners/weave.svg"),
    include_bytes!("../../assets/banners/haunt.svg"),
    include_bytes!("../../assets/banners/ghosts.svg"),
    include_bytes!("../../assets/banners/pumpkins.svg"),
    include_bytes!("../../assets/banners/splash.svg"),
    include_bytes!("../../assets/banners/neon.svg"),
    include_bytes!("../../assets/banners/global-warming.svg"),
    include_bytes!("../../assets/banners/gingerbread.svg"),
    include_bytes!("../../assets/banners/holly.svg"),
    include_bytes!("../../assets/banners/fairy-lights.svg"),
    include_bytes!("../../assets/banners/ping-pong.svg"),
    include_bytes!("../../assets/banners/equalizer.svg"),
    include_bytes!("../../assets/banners/underground.svg"),
    include_bytes!("../../assets/banners/herringbone.svg"),
    include_bytes!("../../assets/banners/moire.svg"),
];
static FRAME_SVGS: [&[u8]; FRAME_STYLES.len() - 1] = [
    include_bytes!("../../assets/frames/hex.svg"),
    include_bytes!("../../assets/frames/crown.svg"),
    include_bytes!("../../assets/frames/tombstone.svg"),
    include_bytes!("../../assets/frames/eye.svg"),
    include_bytes!("../../assets/frames/flask.svg"),
    include_bytes!("../../assets/frames/neon.svg"),
    include_bytes!("../../assets/frames/juniper.svg"),
    include_bytes!("../../assets/frames/peppermint.svg"),
    include_bytes!("../../assets/frames/snowflake.svg"),
    include_bytes!("../../assets/frames/marquee.svg"),
    include_bytes!("../../assets/frames/prism.svg"),
];
static BANNERS: LazyLock<Vec<Option<image::RgbaImage>>> =
    LazyLock::new(|| BANNER_SVGS.iter().map(|svg| rasterize_svg(svg, 1200).ok()).collect());
#[derive(Clone, Copy, PartialEq, Eq)]
struct BannerFrame {
    style: u8,
    alternate: bool,
}

impl BannerFrame {
    fn image(self) -> Option<&'static image::RgbaImage> {
        if !self.alternate {
            return BANNERS.get(self.style as usize)?.as_ref();
        }
        static LIGHTS: std::sync::OnceLock<Option<image::RgbaImage>> = std::sync::OnceLock::new();
        LIGHTS.get_or_init(|| {
            let svg = include_str!("../../assets/banners/fairy-lights.svg")
                .replacen("<svg ", "<svg class=\"alternate\" ", 1);
            rasterize_svg(svg.as_bytes(), 1200).ok()
        }).as_ref()
    }
}

/// Cut strips, most recently used last. A resize cuts a new one per width it passes through, so
/// the oldest go once there are more than BANNER_STRIPS_KEPT.
static BANNER_STRIPS: std::sync::Mutex<Vec<((BannerFrame, u32, u32, [u8; 4], bool, u8, u8), iced::widget::image::Handle)>> = std::sync::Mutex::new(Vec::new());
const BANNER_STRIPS_KEPT: usize = 48;
static FRAMES: std::sync::Mutex<Vec<((u8, u32), iced::widget::image::Handle)>> = std::sync::Mutex::new(Vec::new());

/// A frame design drawn over the avatar, rasterized at `px` once and kept. None for style 0 (the
/// ring is drawn in code) and for a design this build does not know.
pub fn avatar_frame(style: u8, px: u32) -> Option<iced::widget::image::Handle> {
    let svg = FRAME_SVGS.get(style.checked_sub(1)? as usize)?;
    let mut frames = FRAMES.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((_, handle)) = frames.iter().find(|(key, _)| *key == (style, px)) {
        return Some(handle.clone());
    }
    let handle = to_handle(rasterize_svg(svg, px).ok()?);
    frames.push(((style, px), handle.clone()));
    Some(handle)
}

/// Left edge and width of each banner's focal figure, in fractions of the full artwork.
const BANNER_FOCUS: [(f32, f32); BANNER_STYLES.len()] = [
    (0.0, 0.0), (0.0, 0.0), (0.385, 0.13), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0), (0.423, 0.087), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0),
];

/// The banner behind a Supporter's name line, cut to the strip's aspect: the renderers draw an
/// image at its fitted size whatever its bounds, so the bitmap must already have the shape it is
/// shown at. Aspects are bucketed to half steps and the cuts cached.
/// `room`: the row's free span, as fractions of its width, between the name and the controls.
/// `tint` is the owner's own pick (BANNER_TINTS), which everyone sees; without one, the
/// viewer's scheme colours the designs that follow it.
pub fn supporter_banner(style: u8, tint: u8, aspect: f32, display_width: f32, room: (f32, f32), alternate: bool) -> Option<iced::widget::image::Handle> {
    let (clear, spare_end) = room;
    // A design this build does not know (a newer client's pick) shows as the first one.
    let style = if (style as usize) < BANNER_SVGS.len() { style } else { 0 };
    let bucket = (aspect.clamp(1.0, 40.0) * 2.0).round() as u32;
    let own = banner_tint_color(tint);
    let (tint, manual) = {
        let theme = active();
        (own.or(theme.tokens.banner), own.is_some() || theme.tokens.manual_banner_color)
    };
    // In steps of an eightieth of the width, so a few strips cover every name length.
    let (focus, figure_width) = BANNER_FOCUS[style as usize];
    let clear_steps = if focus > 0.0 { ((clear.clamp(0.0, 1.0) * 80.0).ceil() as u8).min(80) } else { 0 };
    let clear = clear_steps as f32 / 80.0;
    let end_steps = if focus > 0.0 { ((spare_end.clamp(0.0, 1.0) * 80.0).floor() as u8).min(80) } else { 0 };
    let spare_end = end_steps as f32 / 80.0;
    // No gap wide enough: the figure slides out of view, not behind the stats.
    let crowded = focus > 0.0 && clear.max(focus) + figure_width > spare_end;
    let sign = style == SYNTHWAVE_BANNER;
    let shift_steps = if sign {
        // On a crowded row the sign stays visible between the name and the link stats.
        let middle = (clear + spare_end) * 0.5;
        ((middle - figure_width / 2.0 - focus) * 80.0).round() as i32
    } else if crowded {
        ((1.0 - focus) * 80.0).ceil() as i32
    } else if focus > 0.0 && clear > focus {
        (((clear - focus) * 80.0).ceil() as i32).min(36)
    } else {
        0
    };
    let texture_width = match BANNER_STYLES[style as usize].key {
        "banner_herringbone" | "banner_moire" => ((2.0 * display_width).ceil().clamp(64.0, 1200.0) as u32).next_power_of_two(),
        _ => 1200,
    };
    let frame = BannerFrame { style, alternate: style == FAIRY_LIGHTS && alternate };
    let key = (frame, bucket, texture_width, tint.map_or([0; 4], |c| c.into_rgba8()), manual, clear_steps, end_steps);
    let mut strips = BANNER_STRIPS.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(at) = strips.iter().rposition(|(k, _)| *k == key) {
        let hit = strips.remove(at);
        let handle = hit.1.clone();
        strips.push(hit);
        return Some(handle);
    }
    let drawn = frame.image()?;
    // Tinting a whole banner takes a tenth of a second (more in a debug build): it is done once
    // per design and colour on a worker, and the banner shows as drawn until then.
    let tinted = tint.map(|tint| {
        let turn = if manual { MANUAL_TINT_TURN } else { SCHEME_TINT_TURN };
        tinted_banner(frame, tint, turn)
    });
    let full: &image::RgbaImage = match &tinted {
        Some(Some(image)) => image,
        _ => drawn,
    };
    let (w, h) = full.dimensions();
    let aspect = bucket as f32 / 2.0;
    // A strip wider than the banner's own shape cuts a band out of the middle; a squarer one (a
    // picker tile) cuts a window from the left at its own shape, never squeezing the art.
    let band_cut = aspect * h as f32 >= w as f32;
    let mut window_slide = 0u32;
    let mut strip = if band_cut {
        let band = ((w as f32 / aspect).round() as u32).clamp(1, h);
        image::imageops::crop_imm(full, 0, (h - band) / 2, w, band).to_image()
    } else {
        let width = ((h as f32 * aspect).round() as u32).clamp(1, w);
        // The window cannot start before the art, so past that the art slides right instead.
        let (x0, slide) = if focus > 0.0 {
            let (win, fig) = (width as f32, figure_width * w as f32);
            let spare = (spare_end - clear).max(0.0) * win;
            let at = if spare < fig && !sign { win } else { clear * win + (spare - fig) / 2.0 };
            let from = focus * w as f32 - at;
            (from.clamp(0.0, (w - width) as f32) as u32, (-from).max(0.0) as u32)
        } else {
            (0, 0)
        };
        window_slide = slide;
        image::imageops::crop_imm(full, x0, 0, width, h).to_image()
    };
    let (sw, sh) = strip.dimensions();
    let slide = if band_cut { (sw as f32 * shift_steps as f32 / 80.0) as i32 } else { window_slide.min(sw) as i32 };
    if slide != 0 {
        let src = strip.clone();
        for (x, y, pixel) in strip.enumerate_pixels_mut() {
            let from = (x as i32 - slide).clamp(0, sw as i32 - 1) as u32;
            *pixel = *src.get_pixel(from, y);
        }
    }
    // Prefilter fine patterns before the renderer samples them into a small row or picker tile.
    if sw > texture_width {
        let height = (sh * texture_width / sw).max(1);
        strip = image::imageops::resize(&strip, texture_width, height, image::imageops::FilterType::CatmullRom);
    }
    let handle = to_handle(strip);
    // A stand-in while the tint is worked out is not kept.
    if !matches!(tinted, Some(None)) {
        strips.push((key, handle.clone()));
        if strips.len() > BANNER_STRIPS_KEPT {
            strips.remove(0);
        }
    }
    Some(handle)
}

type TintKey = (BannerFrame, [u8; 4], u32);
/// Whole banners already tinted, newest last; a dozen at most (a megabyte each).
static TINTED: std::sync::Mutex<Vec<(TintKey, std::sync::Arc<image::RgbaImage>)>> = std::sync::Mutex::new(Vec::new());
static TINTING: std::sync::Mutex<Vec<TintKey>> = std::sync::Mutex::new(Vec::new());
const TINTED_KEPT: usize = 12;
/// Woken when a tint is done, so the window draws it (see tint_updates).
static TINT_DONE: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// A design tinted with `tint`, or None while a worker makes it (started on the first ask). An
/// owner's pick turns the hues further than a scheme does (`turn`), so the choice reads.
fn tinted_banner(frame: BannerFrame, tint: Color, turn: f32) -> Option<std::sync::Arc<image::RgbaImage>> {
    // Keep baked gingerbread brown under warm palettes. Explicit player tints retain full strength.
    let tint = if turn == SCHEME_TINT_TURN && BANNER_STYLES[frame.style as usize].key == "banner_gingerbread" {
        Color { a: tint.a * 0.22, ..tint }
    } else { tint };
    let key: TintKey = (frame, tint.into_rgba8(), turn.to_bits());
    if let Some((_, image)) = TINTED.lock().unwrap_or_else(|p| p.into_inner()).iter().find(|(k, _)| *k == key) {
        return Some(image.clone());
    }
    let mut busy = TINTING.lock().unwrap_or_else(|p| p.into_inner());
    if !busy.contains(&key) {
        busy.push(key);
        std::thread::spawn(move || {
            if let Some(drawn) = frame.image() {
                let mut image = drawn.clone();
                lean_by(&mut image, Color { a: 1.0, ..tint }, tint.a, turn);
                let mut done = TINTED.lock().unwrap_or_else(|p| p.into_inner());
                if done.len() >= TINTED_KEPT {
                    done.remove(0);
                }
                done.push((key, std::sync::Arc::new(image)));
            }
            TINTING.lock().unwrap_or_else(|p| p.into_inner()).retain(|k| *k != key);
            TINT_DONE.notify_one();
        });
    }
    None
}

/// Fires each time a banner tint is ready, so the window redraws with it.
pub fn tint_updates() -> impl iced::futures::Stream<Item = ()> {
    iced::futures::stream::unfold((), |()| async {
        TINT_DONE.notified().await;
        Some(((), ()))
    })
}

/// Colours a player can tint their own banner with, which everyone in the lobby sees: the
/// colour's name key and the colour. The position is what travels between clients (1 = the first),
/// so new colours go at the end and none ever move. Greys are left out: a tint only turns hues.
pub const BANNER_TINTS: [(&str, u32); 12] = [
    ("color_crimson", 0xC8384A),
    ("color_rust", 0xB5562E),
    ("color_pumpkin", 0xEC6440),
    ("color_gold", 0xD9A64E),
    ("color_lime", 0x8CC63F),
    ("color_jade", 0x3FA57A),
    ("color_teal", 0x2A9D9A),
    ("color_sky_blue", 0x4AA3DF),
    ("color_cobalt", 0x3C79C2),
    ("color_indigo", 0x5B4BC4),
    ("color_violet", 0x8A5CC4),
    ("color_magenta", 0xC2449A),
];

const SCHEME_TINT_TURN: f32 = 0.45;
const MANUAL_TINT_TURN: f32 = 0.9;

/// A BANNER_TINTS pick as its colour; None for 0 (as drawn) and for one this build does not know.
pub fn banner_tint_color(tint: u8) -> Option<Color> {
    let (_, hex) = BANNER_TINTS.get((tint as usize).checked_sub(1)?)?;
    let [_, r, g, b] = hex.to_be_bytes();
    Some(Color::from_rgb8(r, g, b))
}

/// Leans a design toward the tint instead of repainting it in one colour: each hue turns part
/// of the way to the tint's, keeping most of its saturation, and lightness never changes. Black,
/// white and grey stay as they are. A scheme warms or cools a banner; its own colours still show.
#[cfg(test)]
fn lean(img: &mut image::RgbaImage, tint: Color, amount: f32) {
    lean_by(img, tint, amount, SCHEME_TINT_TURN);
}

/// `turn` is how far each hue goes toward the tint's (0..1).
fn lean_by(img: &mut image::RgbaImage, tint: Color, amount: f32, turn: f32) {
    let (th, ts, _) = to_hsl(tint.r, tint.g, tint.b);
    let rotation = if turn == SCHEME_TINT_TURN {
        let mut chroma = (0.0_f32, 0.0_f32);
        for pixel in img.pixels().step_by(17) {
            let [r, g, b, a] = pixel.0.map(|v| f32::from(v) / 255.0);
            let weight = (r.max(g).max(b) - r.min(g).min(b)) * a;
            let angle = to_hsl(r, g, b).0.to_radians();
            chroma.0 += weight * angle.cos();
            chroma.1 += weight * angle.sin();
        }
        let angle = chroma.1.atan2(chroma.0).to_degrees();
        // Three stable hues, 120 degrees apart. The bounded rotation keeps accents distinct.
        Some((3.0 * (th - angle).to_radians()).sin() * 20.0 * amount * ts)
    } else {
        None
    };
    let shift = |rgb: [u8; 3]| -> [u8; 3] {
        let [r, g, b] = rgb.map(|v| v as f32 / 255.0);
        let (h, sat, l) = to_hsl(r, g, b);
        if sat < 0.12 {
            return rgb;
        }
        if let Some(rotation) = rotation {
            let (r, g, b) = from_hsl((h + rotation).rem_euclid(360.0), sat, l);
            return [r, g, b].map(|v| (v * 255.0).round() as u8);
        }
        let hue = h + ((th - h + 540.0).rem_euclid(360.0) - 180.0) * turn;
        let saturation = if ts < 0.01 { 0.0 } else { (sat * 0.9).max(ts * 0.3) };
        let (nr, ng, nb) = from_hsl(hue.rem_euclid(360.0), saturation, l);
        [(r, nr), (g, ng), (b, nb)].map(|(old, new)| ((old + (new - old) * amount).clamp(0.0, 1.0) * 255.0).round() as u8)
    };
    // A banner is drawn from a few thousand colours at most, against a quarter million pixels:
    // each colour is worked out once.
    let mut done: std::collections::HashMap<[u8; 3], [u8; 3]> = std::collections::HashMap::new();
    for px in img.pixels_mut() {
        if px[3] == 0 {
            continue;
        }
        let rgb = [px[0], px[1], px[2]];
        let new = *done.entry(rgb).or_insert_with(|| shift(rgb));
        px[0] = new[0];
        px[1] = new[1];
        px[2] = new[2];
    }
}

fn to_hsl(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let l = (max + min) / 2.0;
    let d = max - min;
    if d == 0.0 {
        return (0.0, 0.0, l);
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs());
    let h = if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h * 60.0, s.min(1.0), l)
}

fn from_hsl(h: f32, s: f32, l: f32) -> (f32, f32, f32) {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
    let m = l - c / 2.0;
    let (r, g, b) = match (h / 60.0) as u32 % 6 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    (r + m, g + m, b + m)
}

static ACTIVE: LazyLock<RwLock<Active>> = LazyLock::new(|| RwLock::new(Active::new(BUILT_IN.into(), Tokens::default())));

/// An enabled theme pack; its themes are offered as "<addon>/<stem>" beside the user's own.
struct Pack {
    name: String,
    dir: PathBuf,
}

static PACKS: LazyLock<RwLock<Vec<Pack>>> = LazyLock::new(|| RwLock::new(Vec::new()));

pub fn set_packs(packs: Vec<(String, PathBuf)>) {
    let packs = packs.into_iter().map(|(name, dir)| Pack { name, dir }).collect();
    *PACKS.write().unwrap_or_else(|p| p.into_inner()) = packs;
}

pub fn theme_file(name: &str) -> Result<PathBuf, String> {
    // The name may come from another PC through Steam Cloud: one plain file name, never a path.
    let plain = |part: &str| !part.is_empty() && !part.contains(['/', '\\', ':']) && part != "." && part != "..";
    if let Some((pack, stem)) = name.split_once('/') {
        if !plain(pack) || !plain(stem) {
            return Err(format!("not a theme name: {name}"));
        }
        let packs = PACKS.read().unwrap_or_else(|p| p.into_inner());
        let dir = packs.iter().find(|p| p.name == pack).map(|p| p.dir.clone());
        return dir.map(|d| d.join("themes").join(format!("{stem}.toml"))).ok_or_else(|| format!("addon {pack} is not installed or is off"));
    }
    if !plain(name) {
        return Err(format!("not a theme name: {name}"));
    }
    themes_dir().map(|d| d.join(format!("{name}.toml"))).ok_or_else(|| "no config folder for themes".into())
}

impl Active {
    fn new(name: String, tokens: Tokens) -> Active {
        let iced = Theme::custom(
            name.clone(),
            Palette {
                background: tokens.background,
                text: tokens.text,
                primary: tokens.primary,
                success: tokens.success,
                warning: tokens.warning,
                danger: tokens.danger,
            },
        );
        let family: &'static str = match &tokens.font {
            Some(f) => leaked_family(&f.family),
            None => "DejaVu Sans",
        };
        let font_bytes = tokens
            .font
            .as_ref()
            .and_then(|f| f.file.as_ref())
            .and_then(|p| std::fs::read(p).ok().map(|b| leaked_font(p, b)));
        let logo = header_logo(tokens.primary);
        Active { generation: 0, logo, tokens, iced, family, font_bytes, background: None, backdrop_owed: false }
    }
}

// iced wants fonts as 'static. Every Appearance change applies the theme again, so each distinct
// family and file is leaked once instead of on every apply.
fn leaked_family(family: &str) -> &'static str {
    static FAMILIES: std::sync::Mutex<std::collections::BTreeMap<String, &'static str>> =
        std::sync::Mutex::new(std::collections::BTreeMap::new());
    let mut families = FAMILIES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(kept) = families.get(family) {
        return kept;
    }
    let kept: &'static str = Box::leak(family.to_owned().into_boxed_str());
    families.insert(family.to_owned(), kept);
    kept
}

fn leaked_font(path: &std::path::Path, bytes: Vec<u8>) -> &'static [u8] {
    static FILES: std::sync::Mutex<std::collections::BTreeMap<std::path::PathBuf, &'static [u8]>> =
        std::sync::Mutex::new(std::collections::BTreeMap::new());
    let mut files = FILES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(kept) = files.get(path).copied().filter(|kept| *kept == &bytes[..]) {
        return kept;
    }
    let kept: &'static [u8] = Box::leak(bytes.into_boxed_slice());
    files.insert(path.to_owned(), kept);
    kept
}

fn active() -> std::sync::RwLockReadGuard<'static, Active> {
    ACTIVE.read().unwrap_or_else(|p| p.into_inner())
}

fn header_logo(accent: Color) -> iced::widget::image::Handle {
    let source = include_str!("../../assets/logo/porthole-mark-white.svg");
    if accent != rgb(0x4C86F0) {
        let shade = |lift: f32| {
            let channel = |value: f32| ((value + (1.0 - value) * lift) * 255.0).round() as u8;
            format!("#{:02x}{:02x}{:02x}", channel(accent.r), channel(accent.g), channel(accent.b))
        };
        let svg = source.replace("#9CC0FF", &shade(0.47)).replace("#6E9CF6", &shade(0.19)).replace("#4C86F0", &shade(0.0));
        if let Ok(image) = rasterize_svg(svg.as_bytes(), 44) {
            return to_handle(image);
        }
    }
    let (pixels, width, height) = super::icon::mark_rgba();
    iced::widget::image::Handle::from_rgba(width, height, pixels)
}

pub fn logo() -> iced::widget::image::Handle {
    active().logo.clone()
}

pub fn theme() -> Theme {
    active().iced.clone()
}

/// Colours, fonts and the palette switch at once. A background picture is owed instead of
/// rendered here: a 2560-wide raster with blur takes seconds in a debug build and a hitch in
/// release, so the UI thread never waits on it (see `pending_backdrop`).
pub fn activate(name: &str, tokens: Tokens) {
    let spec = tokens.background_image.clone();
    let mut active = ACTIVE.write().unwrap_or_else(|p| p.into_inner());
    *PANEL_DEFAULTS.lock().unwrap_or_else(|p| p.into_inner()) = None;
    // The same picture with the same blur is already drawn, or on its way: a colour or opacity
    // change keeps it. At startup the theme is applied again once Steam reports what is owned,
    // which rendered the same picture a second time.
    if spec.is_some() && active.tokens.background_image == spec && (active.background.is_some() || active.backdrop_owed) {
        let (background, backdrop_owed) = (active.background.take(), active.backdrop_owed);
        let generation = active.generation;
        *active = Active { generation, background, backdrop_owed, ..Active::new(name.to_owned(), tokens) };
        drop(active);
        iced::widget::focus::set_ring_color(text());
        return;
    }
    let generation = active.generation + 1;
    *active = Active { generation, backdrop_owed: spec.is_some(), ..Active::new(name.to_owned(), tokens) };
    *PENDING.lock().unwrap_or_else(|p| p.into_inner()) = spec.map(|spec| (generation, spec));
    drop(active);
    iced::widget::focus::set_ring_color(text());
}

static PENDING: std::sync::Mutex<Option<(u64, BackgroundSpec)>> = std::sync::Mutex::new(None);

/// The background the last `activate` still owes; render it with `render_backdrop` on any thread
/// and hand it back through `install_backdrop`.
pub fn pending_backdrop() -> Option<(u64, BackgroundSpec)> {
    PENDING.lock().unwrap_or_else(|p| p.into_inner()).take()
}

pub fn render_backdrop(spec: &BackgroundSpec) -> Option<Backdrop> {
    load_background(spec)
}

/// Dropped when another theme was activated in the meantime. None, a render that failed, is no
/// longer owed, so choosing the theme again tries it again.
pub fn install_backdrop(generation: u64, backdrop: Option<Backdrop>) {
    let mut active = ACTIVE.write().unwrap_or_else(|p| p.into_inner());
    if active.generation == generation {
        if backdrop.is_some() {
            active.background = backdrop;
        }
        active.backdrop_owed = false;
    }
}

/// The banner art is a few filter-heavy SVGs; render them before the first row needs them.
pub fn prewarm() {
    std::thread::spawn(|| {
        LazyLock::force(&BANNERS);
    });
}

/// An empty name or a file that will not load leaves the built-in look on; the latter says why.
/// A theme that ships inside Porthole and comes with a pack: the name it is listed and saved under,
/// the pack, its file and its picture.
pub struct Bundled {
    pub name: &'static str,
    /// The locale key of the name it is shown under.
    pub label: &'static str,
    pub source: Source,
    /// The colour scheme it wears unless the player picks their own.
    pub colors: &'static str,
    layout: BundledLayout,
    picture: (&'static str, &'static [u8]),
}

enum BundledLayout {
    File(&'static str),
    Neon,
}

pub const BUNDLED: [Bundled; 15] = [
    Bundled {
        name: "Supporter: Weave", label: "banner_weave", source: Source::Supporter, colors: "supporter-weave",
        layout: BundledLayout::File(include_str!("../../assets/themes/supporter-weave.toml")),
        picture: ("supporter-weave.svg", include_bytes!("../../assets/themes/supporter-weave.svg")),
    },
    Bundled {
        name: "Supporter: Zigzag", label: "banner_herringbone", source: Source::Supporter, colors: "supporter-zigzag",
        layout: BundledLayout::File(include_str!("../../assets/themes/supporter-zigzag.toml")),
        picture: ("supporter-zigzag.svg", include_bytes!("../../assets/themes/supporter-zigzag.svg")),
    },
    Bundled {
        name: "Supporter: Waves", label: "banner_moire", source: Source::Supporter, colors: "supporter-waves",
        layout: BundledLayout::File(include_str!("../../assets/themes/supporter-waves.toml")),
        picture: ("supporter-waves.svg", include_bytes!("../../assets/themes/supporter-waves.svg")),
    },
    Bundled {
        name: "Winter: Blizzard",
        label: "theme_winter_blizzard",
        source: Source::Winter,
        colors: "pack-ice",
        layout: BundledLayout::File(include_str!("../../assets/themes/winter-blizzard.toml")),
        picture: ("winter-blizzard.svg", include_bytes!("../../assets/themes/winter-blizzard.svg")),
    },
    Bundled {
        name: "Winter: Whiteout Signal",
        label: "theme_winter_whiteout",
        source: Source::Winter,
        colors: "pack-ice",
        layout: BundledLayout::File(include_str!("../../assets/themes/winter-whiteout.toml")),
        picture: ("winter-whiteout.svg", include_bytes!("../../assets/themes/winter-whiteout.svg")),
    },
    Bundled {
        name: "Winter: Midnight Fjord",
        label: "theme_winter_polar_sound",
        source: Source::Winter,
        colors: "pack-ice",
        layout: BundledLayout::File(include_str!("../../assets/themes/winter-polar-sound.toml")),
        picture: ("winter-polar-sound.svg", include_bytes!("../../assets/themes/winter-polar-sound.svg")),
    },
    Bundled {
        name: NEON,
        label: "theme_neon",
        source: Source::Neon,
        colors: "neon",
        layout: BundledLayout::Neon,
        picture: ("neon.svg", include_bytes!("../../assets/themes/neon.svg")),
    },
    Bundled {
        name: "Neon: Argon",
        label: "theme_neon_argon",
        source: Source::Neon,
        colors: "argon",
        layout: BundledLayout::Neon,
        picture: ("neon-argon.svg", include_bytes!("../../assets/themes/neon-argon.svg")),
    },
    Bundled {
        name: "Neon: Xenon",
        label: "theme_neon_xenon",
        source: Source::Neon,
        colors: "phosphor",
        layout: BundledLayout::Neon,
        picture: ("neon-xenon.svg", include_bytes!("../../assets/themes/neon-xenon.svg")),
    },
    Bundled {
        name: "Neon: Synthwave",
        label: "theme_neon_afterimage",
        source: Source::Neon,
        colors: "after-hours",
        layout: BundledLayout::Neon,
        picture: ("neon-sunset.svg", include_bytes!("../../assets/themes/neon-sunset.svg")),
    },
    Bundled {
        name: "Halloween: Haunt",
        label: "theme_haunt",
        source: Source::Halloween,
        colors: "haunted-blue",
        layout: BundledLayout::File(include_str!("../../assets/themes/halloween-haunt.toml")),
        picture: ("halloween-haunt.svg", include_bytes!("../../assets/themes/halloween-haunt.svg")),
    },
    Bundled {
        name: "Halloween: Ghosts",
        label: "theme_ghosts",
        source: Source::Halloween,
        colors: "ghostly-grey",
        layout: BundledLayout::File(include_str!("../../assets/themes/halloween-ghosts.toml")),
        picture: ("halloween-ghosts.svg", include_bytes!("../../assets/themes/halloween-ghosts.svg")),
    },
    Bundled {
        name: "Halloween: Pumpkins and ghosts",
        label: "theme_pumpkins_ghosts",
        source: Source::Halloween,
        colors: "pumpkin-orange",
        layout: BundledLayout::File(include_str!("../../assets/themes/halloween-pumpkins-ghosts.toml")),
        picture: ("halloween-pumpkins-ghosts.svg", include_bytes!("../../assets/themes/halloween-pumpkins-ghosts.svg")),
    },
    Bundled {
        name: "Halloween: Pumpkins",
        label: "theme_pumpkins",
        source: Source::Halloween,
        colors: "pumpkin-orange",
        layout: BundledLayout::File(include_str!("../../assets/themes/halloween-pumpkins.toml")),
        picture: ("halloween-pumpkins.svg", include_bytes!("../../assets/themes/halloween-pumpkins.svg")),
    },
    Bundled {
        name: "Halloween: Witchcraft",
        label: "theme_witchcraft",
        source: Source::Halloween,
        colors: "potion-purple",
        layout: BundledLayout::File(include_str!("../../assets/themes/halloween-witchcraft.toml")),
        picture: ("halloween-witchcraft.svg", include_bytes!("../../assets/themes/halloween-witchcraft.svg")),
    },
];

pub fn bundled(name: &str) -> Option<&'static Bundled> {
    let name = match name {
        "Winter: Polar Sound" => "Winter: Midnight Fjord",
        "Neon: Terminal" | "Neon: Back Alley" | "Neon: Side B" => "Neon: Argon",
        "Neon: Night Drive" | "Neon: Afterimage" | "Neon: Sunset" => "Neon: Synthwave",
        name => name,
    };
    BUNDLED.iter().find(|b| b.name == name)
}

/// The picture goes next to the user's themes, where the loader reads every background from.
fn load_bundled(b: &Bundled) -> Result<(String, Tokens), String> {
    let BundledLayout::File(file) = b.layout else {
        let tokens = neon::base();
        return Ok((b.name.to_owned(), tokens));
    };
    let dir = themes_dir().ok_or("no config folder for themes")?.join("bundled");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let picture = dir.join(b.picture.0);
    if std::fs::read(&picture).ok().as_deref() != Some(b.picture.1) {
        std::fs::write(&picture, b.picture.1).map_err(|e| e.to_string())?;
    }
    let (_, tokens) = parse(file, &dir)?;
    Ok((b.name.to_owned(), tokens))
}

/// A colour scheme: only colours, laid over whichever background is chosen.
pub struct Scheme {
    pub key: &'static str,
    pub label: &'static str,
    file: Option<&'static str>,
}

pub const SCHEMES: [Scheme; 16] = [
    Scheme { key: "default", label: "colors_default", file: None },
    Scheme {
        key: "supporter-weave", label: "banner_weave",
        file: Some(include_str!("../../assets/themes/colors-supporter-weave.toml")),
    },
    Scheme {
        key: "supporter-zigzag", label: "banner_herringbone",
        file: Some(include_str!("../../assets/themes/colors-supporter-zigzag.toml")),
    },
    Scheme {
        key: "supporter-waves", label: "banner_moire",
        file: Some(include_str!("../../assets/themes/colors-supporter-waves.toml")),
    },
    Scheme {
        key: "pack-ice",
        label: "colors_pack_ice",
        file: Some(include_str!("../../assets/themes/colors-pack-ice.toml")),
    },
    Scheme {
        key: "lampwick",
        label: "colors_lampwick",
        file: Some(include_str!("../../assets/themes/colors-lampwick.toml")),
    },
    Scheme {
        key: "neon",
        label: "theme_neon",
        file: Some(include_str!("../../assets/themes/colors-neon.toml")),
    },
    Scheme {
        key: "argon",
        label: "theme_neon_argon",
        file: Some(include_str!("../../assets/themes/colors-argon.toml")),
    },
    Scheme {
        key: "ion-mint",
        label: "colors_ion_mint",
        file: Some(include_str!("../../assets/themes/colors-ion-mint.toml")),
    },
    Scheme {
        key: "after-hours",
        label: "colors_after_hours",
        file: Some(include_str!("../../assets/themes/colors-after-hours.toml")),
    },
    Scheme {
        key: "laser-lime",
        label: "colors_laser_lime",
        file: Some(include_str!("../../assets/themes/colors-laser-lime.toml")),
    },
    Scheme {
        key: "phosphor",
        label: "colors_phosphor",
        file: Some(include_str!("../../assets/themes/colors-phosphor.toml")),
    },
    Scheme {
        key: "ghostly-grey",
        label: "colors_ghostly_grey",
        file: Some(include_str!("../../assets/themes/colors-ghostly-grey.toml")),
    },
    Scheme {
        key: "haunted-blue",
        label: "colors_haunted_blue",
        file: Some(include_str!("../../assets/themes/colors-haunted-blue.toml")),
    },
    Scheme {
        key: "pumpkin-orange",
        label: "colors_pumpkin_orange",
        file: Some(include_str!("../../assets/themes/colors-pumpkin-orange.toml")),
    },
    Scheme {
        key: "potion-purple",
        label: "colors_potion_purple",
        file: Some(include_str!("../../assets/themes/colors-potion-purple.toml")),
    },
];

pub fn scheme(key: &str) -> Option<&'static Scheme> {
    SCHEMES.iter().find(|s| s.key == key)
}

fn scheme_tokens(key: &str) -> Tokens {
    match scheme(key).and_then(|s| s.file) {
        Some(file) => parse(file, Path::new("")).map(|(_, t)| t).unwrap_or_default(),
        None => Tokens::default(),
    }
}

/// A scheme's main colours for its swatch: background, panel, accent, names.
pub fn scheme_swatch(key: &str) -> [Color; 4] {
    let t = scheme_tokens(key);
    [t.background, Color { a: 1.0, ..t.panel }, t.primary, t.name]
}

/// The scheme a background wears when the player has not picked one: None for a theme file,
/// which brings its own colours.
pub fn auto_colors(name: &str) -> Option<&'static str> {
    if name.is_empty() || name == BUILT_IN {
        return Some("default");
    }
    bundled(name).map(|b| b.colors)
}

/// Filter saved selections against the packs this account may wear. Previews use the whole catalog.
pub fn permitted_selection<'a>(name: &'a str, colors: &'a str, owns: impl Fn(Source) -> bool) -> (&'a str, &'a str) {
    let name = bundled(name).map_or(name, |b| b.name);
    let name = if name == "Winter: Last Post" || bundled(name).is_some_and(|b| !owns(b.source)) { "" } else { name };
    (name, colors)
}

/// The scheme in effect for a background and the player's pick ("" = follow the background).
pub fn effective_colors<'a>(name: &str, picked: &'a str) -> Option<&'a str> {
    if picked.is_empty() { auto_colors(name) } else { Some(picked) }
}

/// The scheme's colours over the base; panels stay at least as see-through as the base made them,
/// so a background keeps showing through.
fn with_colors(base: Tokens, colors: &Tokens) -> Tokens {
    let panel = Color { a: colors.panel.a.min(base.panel.a), ..colors.panel };
    Tokens {
        background: colors.background,
        text: colors.text,
        primary: colors.primary,
        success: colors.success,
        warning: colors.warning,
        danger: colors.danger,
        panel,
        muted: colors.muted,
        name: colors.name,
        support: colors.support,
        support_strong: colors.support_strong,
        icon: colors.icon,
        overlay: colors.overlay,
        scrim: colors.scrim,
        danger_surface: colors.danger_surface,
        warning_surface: colors.warning_surface,
        banner: colors.banner,
        ..base
    }
}

/// What the player picked in Appearance: a background (or theme file), a colour scheme ("" =
/// the background's own), and the blur behind panels and their opacity (None = the background's own).
#[derive(Clone, Copy)]
pub struct Look<'a> {
    pub theme: &'a str,
    pub colors: &'a str,
    pub panel_blur: Option<f32>,
    pub panel_opacity: Option<f32>,
    /// A BANNER_COLORS key; "" keeps the scheme's banner colour.
    pub banner: &'a str,
}

/// Banner colours a player can pick over the scheme's: a palette name and the tint, its alpha
/// how far banners move toward it. "original" shows banners as drawn.
pub const BANNER_COLORS: [(&str, &str, Option<u32>); 9] = [
    ("", "banner_color_scheme", None),
    ("original", "banner_color_original", None),
    ("charcoal", "color_charcoal", Some(0x9A9A9AE6)),
    ("cobalt", "color_cobalt", Some(0x3C79C2E6)),
    ("pumpkin", "color_pumpkin", Some(0xEC6440E6)),
    ("violet", "color_violet", Some(0x8A5CC4E6)),
    ("jade", "color_jade", Some(0x3FA57AE6)),
    ("gold", "color_gold", Some(0xD9A64EE6)),
    ("crimson", "color_crimson", Some(0xC8384AE6)),
];

fn rgba(hex: u32) -> Color {
    let [r, g, b, a] = hex.to_be_bytes();
    Color::from_rgba8(r, g, b, a as f32 / 255.0)
}

/// What a banner colour pick shows as its swatch and applies: None for "original", and for ""
/// the scheme's own.
pub fn banner_color(key: &str) -> Option<Color> {
    match key {
        "" => active().tokens.banner,
        _ => BANNER_COLORS.iter().find(|(k, _, _)| *k == key).and_then(|(_, _, hex)| hex.map(rgba)),
    }
}

fn compose(look: Look) -> Result<(String, Tokens), String> {
    let (shown, base) = if look.theme.is_empty() {
        (BUILT_IN.to_owned(), Tokens::default())
    } else {
        match bundled(look.theme) {
            Some(b) => load_bundled(b)?,
            None => load(&theme_file(look.theme)?)?,
        }
    };
    let mut tokens = match effective_colors(look.theme, look.colors) {
        Some(key) => with_colors(base, &scheme_tokens(key)),
        None => base,
    };
    if look.theme == "Winter: Blizzard" && look.colors.is_empty() {
        tokens.background = Color::BLACK;
        tokens.panel = alpha(Color::BLACK, tokens.panel.a);
    }
    tokens.danger = red_apart_from(tokens.primary, tokens.danger);
    tokens.danger_surface = red_apart_from(tokens.primary, tokens.danger_surface);
    if look.theme.is_empty() && tokens.background_image.is_none() {
        tokens.background_image = builtin_backdrop(&tokens);
        if tokens.background_image.is_some() {
            tokens.panel.a = BUILTIN_PANEL_OPACITY;
        }
    }
    if tokens.neon {
        tokens.primary = neon::light(tokens.primary);
        tokens.background = Color::BLACK;
        let scene = bundled(look.theme);
        let panel_opacity = match scene.map(|scene| scene.name) {
            Some("Neon: Synthwave") => 0.20,
            Some("Neon: Argon" | "Neon: Xenon") => 0.54,
            _ => 0.78,
        };
        tokens.panel = alpha(rgb(0x030305), panel_opacity);
        tokens.background_image = scene.and_then(|scene| neon::backdrop(&tokens, scene));
    }
    if let (Some(bg), Some(blur)) = (tokens.background_image.as_mut(), look.panel_blur) {
        bg.panel_blur = blur.clamp(0.0, PANEL_BLUR_MAX);
    }
    if let (Some(_), Some(opacity)) = (&tokens.background_image, look.panel_opacity) {
        tokens.panel.a = opacity.clamp(PANEL_OPACITY_MIN, 1.0);
    }
    match look.banner {
        "" => { tokens.banner.get_or_insert(tokens.primary); }
        "original" => tokens.banner = None,
        key => {
            if let Some((_, _, Some(hex))) = BANNER_COLORS.iter().find(|(k, _, _)| *k == key) {
                tokens.banner = Some(rgba(*hex));
                tokens.manual_banner_color = true;
            }
        }
    }
    Ok((shown, tokens))
}

pub const PANEL_BLUR_MAX: f32 = 24.0;
/// Below this a panel's text stops reading over a busy picture.
pub const PANEL_OPACITY_MIN: f32 = 0.0;

pub fn apply(look: Look) -> Result<(), String> {
    match compose(look) {
        Ok((shown, tokens)) => {
            activate(&shown, tokens);
            Ok(())
        }
        Err(e) => {
            activate(BUILT_IN, Tokens::default());
            Err(format!("theme {}: {e}", look.theme))
        }
    }
}

const BUILTIN_PANEL_OPACITY: f32 = 0.6;
const BUILTIN_PANEL_BLUR: f32 = 4.0;

/// As a picture, so panel opacity and blur work on it as on any theme's.
fn builtin_backdrop(t: &Tokens) -> Option<BackgroundSpec> {
    let hex = |c: Color| format!("{:02x}{:02x}{:02x}", (c.r * 255.0) as u8, (c.g * 255.0) as u8, (c.b * 255.0) as u8);
    // Darker than the panels so the top band stands out.
    let shade = |c: Color, k: f32| Color { r: c.r * k, g: c.g * k, b: c.b * k, a: 1.0 };
    let (bg, accent, lift, vig) = (hex(shade(t.background, 0.7)), hex(t.primary), hex(t.panel), hex(shade(t.background, 0.3)));
    let (w, h) = (1920.0_f32, 1080.0_f32);
    let radius = (w * 0.45).clamp(320.0, 900.0);
    let (cx, cy) = (0.0_f32, 0.0_f32);
    // The grain is a seamless 256-unit tile repeated by a pattern: computed over the whole frame,
    // the fractal noise took 1.2 of the 1.3 seconds the picture took to render.
    let svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\">\
<defs><radialGradient id=\"g\" cx=\"{cx}\" cy=\"{cy}\" r=\"{radius}\" gradientUnits=\"userSpaceOnUse\" \
gradientTransform=\"translate({cx} {cy}) scale(1.6 1) translate({ncx} {ncy})\">\
<stop offset=\"0\" stop-color=\"#{accent}\" stop-opacity=\"0.50\"/>\
<stop offset=\"0.5\" stop-color=\"#{accent}\" stop-opacity=\"0.14\"/>\
<stop offset=\"1\" stop-color=\"#{accent}\" stop-opacity=\"0\"/>\
</radialGradient>\
<linearGradient id=\"lift\" x1=\"0\" y1=\"0\" x2=\"0\" y2=\"1\">\
<stop offset=\"0\" stop-color=\"#{lift}\"/>\
<stop offset=\"0.14\" stop-color=\"#{lift}\"/>\
<stop offset=\"0.55\" stop-color=\"#{lift}\" stop-opacity=\"0\"/>\
</linearGradient>\
<radialGradient id=\"vig\" cx=\"0.5\" cy=\"0.45\" r=\"0.8\">\
<stop offset=\"0.5\" stop-color=\"#{vig}\" stop-opacity=\"0\"/>\
<stop offset=\"1\" stop-color=\"#{vig}\" stop-opacity=\"0.8\"/>\
</radialGradient>\
<filter id=\"grain\" x=\"0\" y=\"0\" width=\"256\" height=\"256\" filterUnits=\"userSpaceOnUse\" color-interpolation-filters=\"sRGB\">\
<feTurbulence type=\"fractalNoise\" baseFrequency=\"0.9\" numOctaves=\"2\" seed=\"11\" stitchTiles=\"stitch\"/>\
<feColorMatrix type=\"matrix\" values=\"0 0 0 0 1  0 0 0 0 1  0 0 0 0 1  1.6 0 0 0 -0.55\"/>\
</filter><pattern id=\"grain-tile\" width=\"256\" height=\"256\" patternUnits=\"userSpaceOnUse\">\
<rect width=\"256\" height=\"256\" fill=\"#000\" filter=\"url(#grain)\"/></pattern></defs><rect width=\"{w}\" height=\"{h}\" fill=\"#{bg}\"/>\
<rect width=\"{w}\" height=\"{h}\" fill=\"url(#lift)\"/><rect width=\"{w}\" height=\"{h}\" fill=\"url(#g)\"/>\
<rect width=\"{w}\" height=\"{h}\" fill=\"url(#vig)\"/>\
<rect width=\"{w}\" height=\"{h}\" fill=\"url(#grain-tile)\" opacity=\"0.05\"/></svg>",
        ncx = -cx,
        ncy = -cy,
    );
    cached_backdrop(format!("porthole-{bg}-{lift}-{accent}-{vig}.svg"), &svg, BUILTIN_PANEL_BLUR)
}

fn cached_backdrop(name: String, svg: &str, panel_blur: f32) -> Option<BackgroundSpec> {
    let dir = themes_dir()?.join("bundled");
    std::fs::create_dir_all(&dir).ok()?;
    let file = dir.join(name);
    if std::fs::read(&file).ok().as_deref() != Some(svg.as_bytes()) {
        std::fs::write(&file, svg).ok()?;
    }
    Some(BackgroundSpec { file, motion: None, blur: 0.0, dim: Color::TRANSPARENT, panel_blur })
}

pub fn themes_dir() -> Option<PathBuf> {
    super::config::Config::path().and_then(|p| p.parent().map(|d| d.join("themes")))
}

/// A small picture of a background in a colour scheme: the picture, the header, the three panels
/// and the accent, at the design frame's proportions. Made once per pair and kept.
pub fn theme_thumbnail(name: &str, colors: &str) -> Option<iced::widget::image::Handle> {
    static THUMBS: LazyLock<std::sync::Mutex<std::collections::HashMap<String, iced::widget::image::Handle>>> =
        LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    let name = if name == BUILT_IN { "" } else { name };
    let key = format!("{name}|{colors}");
    if let Some(h) = THUMBS.lock().unwrap_or_else(|p| p.into_inner()).get(&key) {
        return Some(h.clone());
    }
    let (_, tokens) = compose(Look { theme: name, colors, panel_blur: None, panel_opacity: None, banner: "" }).ok()?;
    let handle = to_handle(thumbnail(&tokens));
    THUMBS.lock().unwrap_or_else(|p| p.into_inner()).insert(key, handle.clone());
    Some(handle)
}

const THUMB_W: u32 = 144;
const THUMB_H: u32 = 81;

fn thumbnail(t: &Tokens) -> image::RgbaImage {
    let px = |c: Color| image::Rgba([(c.r * 255.0) as u8, (c.g * 255.0) as u8, (c.b * 255.0) as u8, 255]);
    let mut img = image::RgbaImage::from_pixel(THUMB_W, THUMB_H, px(t.background));
    if let Some(spec) = &t.background_image {
        let picture = if spec.file.extension().is_some_and(|e| e.eq_ignore_ascii_case("svg")) {
            std::fs::read(&spec.file).ok().and_then(|d| rasterize_svg(&d, THUMB_W * 2).ok())
        } else {
            image::open(&spec.file).ok().map(|i| i.into_rgba8())
        };
        if let Some(p) = picture {
            let p = image::imageops::resize(&p, THUMB_W, THUMB_H, image::imageops::FilterType::Triangle);
            image::imageops::overlay(&mut img, &p, 0, 0);
        }
    }
    let k = THUMB_W as f32 / 1920.0;
    let mut fill = |x: f32, y: f32, w: f32, h: f32, c: Color| {
        let (x0, y0) = ((x * k) as u32, (y * k) as u32);
        let (x1, y1) = (((x + w) * k).ceil() as u32, ((y + h) * k).ceil() as u32);
        for yy in y0..y1.min(THUMB_H) {
            for xx in x0..x1.min(THUMB_W) {
                let d = img.get_pixel_mut(xx, yy);
                for (i, v) in [c.r, c.g, c.b].into_iter().enumerate() {
                    d[i] = ((v * 255.0) * c.a + d[i] as f32 * (1.0 - c.a)) as u8;
                }
            }
        }
    };
    if t.neon && t.gapless {
        fill(0.0, 0.0, 1920.0, 1080.0, t.panel);
        let palette = neon::TubePalette::new(t);
        for yy in 0..THUMB_H {
            for xx in 0..THUMB_W {
                let x = (xx as f32 + 0.5) / k;
                let y = (yy as f32 + 0.5) / k;
                let u = x.min(1920.0 - x);
                let v = y.min(1080.0 - y);
                let corner = neon::PANEL_RADIUS * 2.0;
                let edge = (corner - u).max(0.0).hypot((corner - v).max(0.0))
                    + (corner - u.min(v)).min(0.0) - corner;
                let edge = (-edge).max(0.0);
                let stem = neon::bend_distance((y - 143.0).min(900.0 - y), x - 835.0, 36.0);
                let d = edge.min(stem).min(neon::bend_distance(u, y - 143.0, 36.0))
                    .min(neon::bend_distance(u, y - 900.0, 36.0)) * k;
                if d > 4.0 { continue; }
                let tint = palette.at(neon::TubePalette::position(x / 1920.0, y / 1080.0));
                let filament = (-2.0 * d * d).exp();
                let glow = 0.48 * (-0.22 * d * d).exp();
                let color = iced::theme::palette::mix(tint, Color::WHITE, 0.55 * filament);
                fill(x - 0.25 / k, y - 0.25 / k, 0.5 / k, 0.5 / k, alpha(color, tint.a * (glow + filament).min(1.0)));
            }
        }
    } else {
        if t.header_panel {
            fill(14.0, 14.0, 1892.0, 122.0, t.panel);
        }
        for (x, y, w, h) in [(30.0, 150.0, 790.0, 740.0), (850.0, 150.0, 1040.0, 740.0), (30.0, 910.0, 1860.0, 150.0)] {
            fill(x, y, w, h, t.panel);
        }
        if t.gapless {
            fill(820.0, 150.0, 30.0, 740.0, t.panel);
            fill(30.0, 890.0, 1860.0, 20.0, t.panel);
            if t.header_panel {
                fill(30.0, 136.0, 1860.0, 14.0, t.panel);
            }
            let line = 1.0 / k;
            if t.header_panel { fill(30.0, 143.0, 1860.0, line, alpha(t.muted, 0.6)); }
            fill(30.0, 900.0, 1860.0, line, alpha(t.muted, 0.6));
            fill(835.0, 150.0, line, 740.0, alpha(t.muted, 0.6));
        }
    }
    let face = if t.neon { Color::BLACK } else { t.primary };
    fill(1700.0, 800.0, 170.0, 60.0, face);
    fill(1560.0, 40.0, 320.0, 50.0, face);
    for i in 0..4 {
        fill(70.0, 220.0 + 90.0 * i as f32, 300.0, 22.0, Color { a: 0.75, ..t.name });
        fill(890.0, 220.0 + 90.0 * i as f32, 420.0, 18.0, Color { a: 0.55, ..t.text });
    }
    img
}

#[cfg(any(feature = "addons", test))]
pub fn theme_stems(dir: &Path) -> Vec<String> {
    let mut stems: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "toml"))
        .filter_map(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
        .collect();
    stems.sort();
    stems
}

/// Fonts load once at start, so a theme switched at run time gets its font at the next start.
pub fn font_bytes() -> Option<&'static [u8]> {
    active().font_bytes
}

pub fn ui_font() -> Font {
    Font::with_name(active().family)
}

// ---- accessors the view draws with ----

pub fn window_background() -> Color {
    active().tokens.background
}

pub fn text() -> Color {
    active().tokens.text
}
pub fn primary() -> Color {
    active().tokens.primary
}
pub fn success() -> Color {
    active().tokens.success
}
pub fn warning() -> Color {
    active().tokens.warning
}
pub fn danger() -> Color {
    active().tokens.danger
}
pub fn panel() -> Color {
    active().tokens.panel
}
/// The panel colour with nothing showing through, for modal cards and other overlays: a theme's
/// translucent panel is laid over the window colour first, so what is under a card never bleeds in.
pub fn panel_opaque() -> Color {
    let t = &active().tokens;
    let (p, b, a) = (t.panel, t.background, t.panel.a);
    Color { r: p.r * a + b.r * (1.0 - a), g: p.g * a + b.g * (1.0 - a), b: p.b * a + b.b * (1.0 - a), a: 1.0 }
}
pub fn muted() -> Color {
    active().tokens.muted
}
pub fn name_accent() -> Color {
    active().tokens.name
}
pub fn support() -> Color {
    active().tokens.support
}
pub fn support_strong() -> Color {
    active().tokens.support_strong
}
pub fn icon_tint() -> Color {
    active().tokens.icon
}
pub fn danger_surface() -> Color {
    active().tokens.danger_surface
}
pub fn overlay(a: f32) -> Color {
    alpha(active().tokens.overlay, a)
}
pub fn scrim() -> Color {
    alpha(active().tokens.scrim, 0.6)
}
pub fn radius_small() -> f32 {
    active().tokens.radius_small
}
pub fn radius_chip() -> f32 {
    active().tokens.radius_chip
}
pub fn radius_control() -> f32 {
    active().tokens.radius_control
}
pub fn radius_button() -> f32 {
    active().tokens.radius_button
}
pub fn radius_panel() -> f32 {
    active().tokens.radius_panel
}
pub fn motion_frame_ms() -> Option<u64> {
    let guard = active();
    let bg = guard.background.as_ref()?;
    if bg.weather.is_some() { Some(33) } else { bg.motion.as_ref().map(|(_, ms)| *ms) }
}

pub fn weather() -> Option<weather::Weather> {
    active().background.as_ref()?.weather.clone()
}

pub fn motion_frame(frame: u8) -> Option<(iced::widget::image::Handle, iced::Rectangle<u32>)> {
    let guard = active();
    let (handle, _) = guard.background.as_ref()?.motion.as_ref()?;
    let n = u32::from(frame % 60);
    Some((handle.clone(), iced::Rectangle { x: (n % 6) * 320, y: (n / 6) * 180, width: 320, height: 180 }))
}

pub fn background_image() -> Option<iced::widget::image::Handle> {
    active().background.as_ref().map(|b| b.base.clone())
}

/// What a background brings on its own, before the player's blur and opacity: (blur, opacity).
pub fn panel_defaults(theme: &str, colors: &str) -> Option<(f32, f32)> {
    // Asked on every redraw of the Appearance window; composing reads the theme's files.
    let mut memo = PANEL_DEFAULTS.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((t, c, found)) = memo.as_ref()
        && t == theme
        && c == colors
    {
        return *found;
    }
    let found = compose(Look { theme, colors, panel_blur: None, panel_opacity: None, banner: "" })
        .ok()
        .and_then(|(_, t)| t.background_image.as_ref().map(|bg| (bg.panel_blur, t.panel.a)));
    *memo = Some((theme.to_owned(), colors.to_owned(), found));
    found
}

/// Forgotten on every theme switch, which is also when an edited theme file is read again.
static PANEL_DEFAULTS: std::sync::Mutex<Option<(String, String, Option<(f32, f32)>)>> = std::sync::Mutex::new(None);

/// The panels' opacity in effect; None when there is no picture behind them.
pub fn panel_opacity() -> Option<f32> {
    let t = &active().tokens;
    t.background_image.as_ref().map(|_| t.panel.a)
}

/// The blur behind panels in effect; None when there is no picture to blur.
pub fn panel_blur() -> Option<f32> {
    let t = &active().tokens;
    t.background_image.as_ref().map(|bg| bg.panel_blur)
}

pub fn frost_sheet() -> Option<iced::widget::image::Handle> {
    active().background.as_ref()?.frost_sheet.clone()
}

pub fn frost_weather() -> Option<weather::Weather> {
    active().background.as_ref()?.frost_weather.clone()
}

pub fn background_frost() -> Option<iced::widget::image::Handle> {
    active().background.as_ref().and_then(|b| b.frost.clone())
}

pub fn gapless() -> bool {
    active().tokens.gapless
}

pub fn header_panel() -> bool {
    active().tokens.header_panel
}

pub fn background_layer(anchor: Anchor) -> Option<Layer> {
    active().background.as_ref().and_then(|b| b.layers.iter().find(|(a, _)| *a == anchor).map(|(_, l)| l.clone()))
}
pub fn background_dim() -> Color {
    active().tokens.background_image.as_ref().map(|b| b.dim).unwrap_or(Color::TRANSPARENT)
}

pub fn alpha(c: Color, a: f32) -> Color {
    Color { a, ..c }
}

// ---- theme files ----

/// Everything a theme file may set; a key left out keeps the built-in value.
#[derive(Deserialize, Default)]
struct ThemeFile {
    name: Option<String>,
    #[serde(default)]
    colors: Colors,
    #[serde(default)]
    shape: Shape,
    font: Option<FontFile>,
    background: Option<Background>,
    #[serde(default)]
    panels: Panels,
}

#[derive(Deserialize)]
struct Panels {
    #[serde(default)]
    gapless: bool,
    #[serde(default)]
    header: bool,
    /// How solid panels are over the picture, 0 to 1, whatever colour scheme is worn.
    opacity: Option<f32>,
}

impl Default for Panels {
    fn default() -> Panels {
        Panels { header: false, gapless: false, opacity: None }
    }
}

#[derive(Deserialize)]
struct Background {
    motion: Option<String>,
    frame_ms: Option<u64>,
    image: String,
    /// Pixels of blur applied once at load (an SVG is rasterized first); 0 leaves it sharp.
    #[serde(default)]
    blur: f32,
    dim: Option<String>,
    #[serde(default)]
    panel_blur: f32,
}

#[derive(Deserialize, Default)]
struct Colors {
    background: Option<String>,
    text: Option<String>,
    primary: Option<String>,
    success: Option<String>,
    warning: Option<String>,
    danger: Option<String>,
    panel: Option<String>,
    muted: Option<String>,
    name: Option<String>,
    support: Option<String>,
    support_strong: Option<String>,
    icon: Option<String>,
    overlay: Option<String>,
    scrim: Option<String>,
    danger_surface: Option<String>,
    warning_surface: Option<String>,
    banner: Option<String>,
}

#[derive(Deserialize, Default)]
struct Shape {
    radius_small: Option<f32>,
    radius_chip: Option<f32>,
    radius_control: Option<f32>,
    radius_button: Option<f32>,
    radius_panel: Option<f32>,
}

#[derive(Deserialize)]
struct FontFile {
    family: String,
    file: Option<String>,
}

const THEME_FILE_MAX: u64 = 64 * 1024;

pub fn load(path: &Path) -> Result<(String, Tokens), String> {
    let len = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if len > THEME_FILE_MAX {
        return Err("file too large".into());
    }
    let src = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let (name, tokens) = parse(&src, &dir)?;
    Ok((name.unwrap_or(stem), tokens))
}

fn parse(src: &str, dir: &Path) -> Result<(Option<String>, Tokens), String> {
    let file: ThemeFile = toml::from_str(src).map_err(|e| e.to_string())?;
    let mut t = Tokens::default();
    let c = &file.colors;
    for (slot, value) in [
        (&mut t.background, &c.background),
        (&mut t.text, &c.text),
        (&mut t.primary, &c.primary),
        (&mut t.success, &c.success),
        (&mut t.warning, &c.warning),
        (&mut t.danger, &c.danger),
        (&mut t.panel, &c.panel),
        (&mut t.muted, &c.muted),
        (&mut t.name, &c.name),
        (&mut t.support, &c.support),
        (&mut t.support_strong, &c.support_strong),
        (&mut t.icon, &c.icon),
        (&mut t.overlay, &c.overlay),
        (&mut t.scrim, &c.scrim),
        (&mut t.danger_surface, &c.danger_surface),
        (&mut t.warning_surface, &c.warning_surface),
    ] {
        if let Some(text) = value {
            *slot = parse_color(text)?;
        }
    }
    let s = &file.shape;
    for (slot, value) in [
        (&mut t.radius_small, s.radius_small),
        (&mut t.radius_chip, s.radius_chip),
        (&mut t.radius_control, s.radius_control),
        (&mut t.radius_button, s.radius_button),
        (&mut t.radius_panel, s.radius_panel),
    ] {
        if let Some(r) = value {
            if !(0.0..=64.0).contains(&r) {
                return Err(format!("radius {r} is out of range (0 to 64)"));
            }
            *slot = r;
        }
    }
    if let Some(font) = file.font {
        if font.family.trim().is_empty() {
            return Err("font.family is empty".into());
        }
        let file = match font.file {
            Some(f) => {
                let path = dir.join(&f);
                if !path.is_file() {
                    return Err(format!("font file {f} is not next to the theme"));
                }
                Some(path)
            }
            None => None,
        };
        t.font = Some(FontSpec { family: font.family, file });
    }
    if let Some(bg) = file.background {
        let file = dir.join(&bg.image);
        if !file.is_file() {
            return Err(format!("background image {} is not next to the theme", bg.image));
        }
        for (key, value) in [("blur", bg.blur), ("panel_blur", bg.panel_blur)] {
            if !(0.0..=64.0).contains(&value) {
                return Err(format!("background {key} {value} is out of range (0 to 64)"));
            }
        }
        let dim = match &bg.dim {
            Some(s) => parse_color(s)?,
            None => Color::TRANSPARENT,
        };
        let motion = bg.motion.map(|name| {
            if std::path::Path::new(&name).file_name().and_then(|v| v.to_str()) != Some(name.as_str()) {
                return Err("motion sheet must be next to the theme".to_owned());
            }
            let ms = bg.frame_ms.unwrap_or(167);
            if !(50..=500).contains(&ms) { return Err("motion frame_ms must be between 50 and 500".to_owned()); }
            Ok((dir.join(name), ms))
        }).transpose()?;
        t.background_image = Some(BackgroundSpec { file, motion, blur: bg.blur, dim, panel_blur: bg.panel_blur });
    }
    if let Some(text) = &file.colors.banner {
        t.banner = Some(parse_color(text)?);
    }
    t.header_panel = file.panels.header;
    t.gapless = file.panels.gapless;
    if let Some(opacity) = file.panels.opacity {
        if !(0.0..=1.0).contains(&opacity) {
            return Err(format!("panels opacity {opacity} is out of range (0 to 1)"));
        }
        t.panel.a = t.panel.a.min(opacity);
    }
    Ok((file.name, t))
}

fn parse_color(s: &str) -> Result<Color, String> {
    let hex = s.trim().trim_start_matches('#');
    let bad = || format!("{s} is not a colour (#RRGGBB or #RRGGBBAA)");
    let digits: Vec<u8> = hex.chars().map(|c| c.to_digit(16).map(|d| d as u8).ok_or_else(bad)).collect::<Result<_, _>>()?;
    let bytes: Vec<u8> = match digits.len() {
        3 => digits.iter().map(|d| d * 17).collect(),
        6 | 8 => digits.chunks(2).map(|p| p[0] * 16 + p[1]).collect(),
        _ => return Err(bad()),
    };
    let a = bytes.get(3).map(|b| *b as f32 / 255.0).unwrap_or(1.0);
    Ok(Color { r: bytes[0] as f32 / 255.0, g: bytes[1] as f32 / 255.0, b: bytes[2] as f32 / 255.0, a })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_logo_follows_theme_accent() {
        let pixel = |accent, x, y| {
            let iced::widget::image::Handle::Rgba { pixels, width, height, .. } = header_logo(accent) else {
                panic!("expected rasterized logo");
            };
            assert_eq!((width, height), (44, 44));
            let offset = (y * 44 + x) * 4;
            <[u8; 4]>::try_from(&pixels[offset..offset + 4]).unwrap()
        };
        for (accent, channel) in [(0x4C86F0, 2), (0xEF2121, 0), (0x21EF21, 1)] {
            let accent = rgb(accent);
            let center = pixel(accent, 23usize, 15usize);
            assert!(center[3] > 170);
            assert!(center[channel] > center[(channel + 1) % 3] + 30);
            assert_eq!(pixel(accent, 11, 29), [255, 255, 255, 255]);
        }
    }

    #[test]
    fn ring_and_crown_clip_the_avatar_to_the_same_curve() {
        let side = 32;
        let mut ring = vec![255; 4 * side * side];
        let mut crown = ring.clone();
        Window::of(0).unwrap().cut(&mut ring, side as u32);
        Window::of(2).unwrap().cut(&mut crown, side as u32);
        assert_eq!(ring, crown);
        assert_eq!(ring[3], 0);
        assert_eq!(ring[(side / 2) * 4 + 3], 255);
        assert!(ring.chunks_exact(4).any(|p| (1..255).contains(&p[3])));
    }

    #[test]
    fn crown_avatar_fills_the_frame_without_bleeding_through_the_corners() {
        let mask = Window::of(2).unwrap();
        let (width, drop) = frame_face(2);
        let width = width * 64.0 / 40.0;
        let center_y = 32.0 + drop * 64.0 / 40.0;
        let covered = |x: f32, y: f32| mask.contains((x - 32.0) / width + 0.5, (y - center_y) / width + 0.5);
        for (x, y) in [(9.0, 39.0), (55.0, 39.0), (32.0, 16.0), (32.0, 62.0)] {
            assert!(covered(x, y));
        }
        assert!(!covered(9.0, 16.0));
        assert!(!covered(55.0, 62.0));
    }

    #[test]
    fn a_red_next_to_an_orange_accent_turns_crimson() {
        let hue = |c: Color| to_hsl(c.r, c.g, c.b).0;
        let apart = |a: f32, b: f32| { let d = (a - b).abs() % 360.0; d.min(360.0 - d) };
        let orange = rgb(0xEC6440);
        let fixed = red_apart_from(orange, rgb(0xEF5B4C));
        assert!(apart(hue(fixed), hue(orange)) >= 30.0, "{fixed:?}");
        assert_eq!(red_apart_from(rgb(0x4C86F0), rgb(0xE2585C)), rgb(0xE2585C));
    }

    #[test]
    fn cosmetic_packs_offer_equal_numbers_of_member_choices() {
        for pack in Source::ALL {
            let count = |styles: &[Design]| styles.iter().filter(|d| d.source == pack).count();
            assert_eq!(count(&BANNER_STYLES), 4);
            assert_eq!(count(&FRAME_STYLES), 3);
            assert_eq!(count(&NAME_STYLES), 2);
            // Supporter has a plain and a dated version of badge 0.
            assert_eq!(count(&BADGE_STYLES) + usize::from(pack == Source::Supporter), 3);
        }
        for (old, current) in [("Neon: Terminal", "Neon: Argon"), ("Neon: Night Drive", "Neon: Synthwave"), ("Neon: Afterimage", "Neon: Synthwave"), ("Neon: Sunset", "Neon: Synthwave")] {
            assert_eq!(permitted_selection(old, "", |s| s == Source::Neon).0, current);
            assert_eq!(permitted_selection(old, "", |_| false).0, "");
        }
    }

    #[test]
    fn supporter_backgrounds_follow_pack_ownership() {
        let themes: Vec<_> = BUNDLED.iter().filter(|b| b.source == Source::Supporter).collect();
        assert_eq!(themes.len(), 3);
        for b in themes {
            assert_eq!(effective_colors(b.name, ""), Some(b.colors));
            assert_eq!(effective_colors(b.name, "default"), Some("default"));
            assert_eq!(permitted_selection(b.name, "", |s| s == Source::Supporter).0, b.name);
            assert_eq!(permitted_selection(b.name, "", |_| false).0, "");
        }
    }

    #[test]
    fn winter_pack_unlocks_its_scenes_and_appends_cosmetic_ids() {
        assert_eq!(dlc_pack(Source::Winter).app_id, Some(5267860));
        let scenes: Vec<_> = BUNDLED.iter().filter(|scene| scene.source == Source::Winter).collect();
        assert_eq!(scenes.len(), 3);
        for id in [7, 8] {
            assert!(supporter_banner(id, 0, 6.0, 320.0, (0.2, 0.8), false).is_some());
            assert!(avatar_frame(id, 160).is_some());
        }
        for scene in scenes {
            assert_eq!(permitted_selection(scene.name, scene.colors, |_| false), ("", scene.colors));
            assert_eq!(permitted_selection(scene.name, scene.colors, |source| source == Source::Winter), (scene.name, scene.colors));
        }
        assert_eq!(BANNER_STYLES.iter().filter(|s| s.source == Source::Winter).count(), BANNER_STYLES.iter().filter(|s| s.source == Source::Halloween).count());
        assert!(avatar_frame(9, 40).is_some());
        for (styles, first, count) in [(&FRAME_STYLES[..], 7, 3), (&BADGE_STYLES[..], 7, 3), (&NAME_STYLES[..], 3, 2)] {
            assert!(styles[..first].iter().all(|design| design.source != Source::Winter));
            assert_eq!(styles.iter().filter(|d| d.source == Source::Winter).count(), count);
            assert!(styles[first..first + count].iter().all(|design| design.source == Source::Winter));
        }
    }

    #[test]
    fn neon_pack_preserves_peer_style_ids_and_all_schemes_are_free() {
        let neon = Source::Neon;
        assert_eq!(dlc_pack(neon).app_id, Some(5310700));
        assert_eq!(BUNDLED.iter().filter(|b| b.source == neon).count(), 4);
        for scheme in &SCHEMES {
            assert_eq!(permitted_selection(NEON, scheme.key, |_| false), ("", scheme.key));
            assert_eq!(permitted_selection(NEON, scheme.key, |s| s == neon), (NEON, scheme.key));
        }
        for (designs, id, count) in [(&BANNER_STYLES[..], 6, 4), (&FRAME_STYLES[..], 6, 3), (&NAME_STYLES[..], 5, 2)] {
            assert_eq!(designs.iter().position(|d| d.source == neon), Some(id));
            assert_eq!(designs.iter().filter(|d| d.source == neon).count(), count);
        }
        assert_eq!(BADGE_STYLES[4..7].iter().map(|d| d.key).collect::<Vec<_>>(), ["badge_neon", "badge_high_voltage", "badge_night_shift"]);
        assert!(BADGE_STYLES[..4].iter().all(|d| d.source != neon));
        assert!(BADGE_STYLES[4..7].iter().all(|d| d.source == neon));
        assert!(avatar_frame(10, 40).is_some());
        for style in [11, 12] { assert!(supporter_banner(style, 0, 9.0, 320.0, (0.3, 0.8), false).is_some()); }
        assert_eq!(permitted_selection(NEON, "default", |s| s == neon), (NEON, "default"));
        assert!(avatar_frame(6, 160).is_some());
        assert!(supporter_banner(6, 0, 6.0, 320.0, (0.2, 0.8), false).is_some());
    }

    #[test]
    fn every_bundled_theme_parses_with_its_picture() {
        for b in &BUNDLED {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join(b.picture.0), b.picture.1).unwrap();
            if let BundledLayout::File(file) = b.layout {
                let (_, t) = parse(file, dir.path()).unwrap_or_else(|e| panic!("{}: {e}", b.name));
                let bg = t.background_image.expect("a picture");
                assert!(bg.file.ends_with(b.picture.0), "{} names {:?}", b.name, bg.file);
            }
            let renders = if b.picture.0.ends_with(".svg") { rasterize_svg(b.picture.1, 320).is_ok() } else { image::load_from_memory(b.picture.1).is_ok() };
            assert!(renders, "{}: the picture renders", b.name);
        }
    }

    #[test]
    fn leaning_leaves_grey_alone_and_turns_a_colour_partway() {
        let orange = Color::from_rgb(0.91, 0.41, 0.18);
        let mut grey = image::RgbaImage::from_pixel(1, 1, image::Rgba([128, 128, 128, 255]));
        lean(&mut grey, orange, 1.0);
        assert_eq!(grey.get_pixel(0, 0).0, [128, 128, 128, 255], "a ghost's grey takes no tint");
        // Blue shifts toward the violet arm of the orange triad.
        let mut blue = image::RgbaImage::from_pixel(1, 1, image::Rgba([40, 80, 200, 255]));
        lean(&mut blue, orange, 1.0);
        let [r, g, b, _] = blue.get_pixel(0, 0).0;
        let (h, _, _) = to_hsl(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
        assert!(h > 225.0 && h < 259.0, "partway, not all the way to orange: {h}");
    }

    #[test]
    fn every_scheme_parses_and_every_background_names_one() {
        for s in &SCHEMES {
            if let Some(file) = s.file {
                parse(file, Path::new("")).unwrap_or_else(|e| panic!("{}: {e}", s.key));
            }
        }
        for b in &BUNDLED {
            assert!(scheme(b.colors).is_some(), "{} wears an unknown scheme {}", b.name, b.colors);
        }
        let worn = |colors: &str| with_colors(Tokens { panel: Color { a: 0.5, ..Tokens::default().panel }, ..Tokens::default() }, &scheme_tokens(colors));
        assert_eq!(worn("pumpkin-orange").primary, scheme_tokens("pumpkin-orange").primary);
        assert!(worn("pumpkin-orange").panel.a <= 0.5, "a scheme must not make see-through panels solid");
    }

    #[test]
    fn the_panels_table_and_panel_blur_are_read() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("bg.png"), b"x").unwrap();
        let (_, t) = parse("[background]\nimage = \"bg.png\"\npanel_blur = 6\n[panels]\nheader = false\ngapless = true\n", dir.path()).unwrap();
        assert!(!t.header_panel);
        assert!(t.gapless);
        assert_eq!(t.background_image.unwrap().panel_blur, 6.0);
        let (_, plain) = parse("", dir.path()).unwrap();
        assert!(!plain.gapless);
        assert!(!plain.header_panel, "the header sits on the background by default");
        assert!(parse("[background]\nimage = \"bg.png\"\npanel_blur = 99\n", dir.path()).is_err());
    }

    #[test]
    fn the_reference_theme_is_the_built_in_one() {
        let (name, tokens) = parse(include_str!("../../assets/themes/porthole.toml"), Path::new(".")).unwrap();
        assert_eq!(name.as_deref(), Some("Porthole"));
        let built_in = Tokens::default();
        let close = |a: Color, b: Color| (a.r - b.r).abs() < 0.003 && (a.g - b.g).abs() < 0.003 && (a.b - b.b).abs() < 0.003 && (a.a - b.a).abs() < 0.003;
        for (got, want) in [
            (tokens.background, built_in.background),
            (tokens.text, built_in.text),
            (tokens.primary, built_in.primary),
            (tokens.success, built_in.success),
            (tokens.warning, built_in.warning),
            (tokens.danger, built_in.danger),
            (tokens.panel, built_in.panel),
            (tokens.muted, built_in.muted),
            (tokens.name, built_in.name),
            (tokens.support, built_in.support),
            (tokens.support_strong, built_in.support_strong),
            (tokens.icon, built_in.icon),
            (tokens.overlay, built_in.overlay),
            (tokens.scrim, built_in.scrim),
            (tokens.danger_surface, built_in.danger_surface),
            (tokens.warning_surface, built_in.warning_surface),
        ] {
            assert!(close(got, want), "{got:?} vs {want:?}");
        }
        assert_eq!(tokens.radius_button, built_in.radius_button);
        assert_eq!(tokens.radius_panel, built_in.radius_panel);
        assert!(tokens.font.is_none());
    }

    #[test]
    fn partial_files_and_bad_values() {
        let (name, t) = parse("[colors]\nprimary = \"#f00\"\n[shape]\nradius_button = 0", Path::new(".")).unwrap();
        assert!(name.is_none());
        assert_eq!(t.primary, Color { r: 1.0, g: 0.0, b: 0.0, a: 1.0 });
        assert_eq!(t.radius_button, 0.0);
        assert_eq!(t.muted, Tokens::default().muted);
        assert!(parse("[colors]\ntext = \"red\"", Path::new(".")).is_err());
        assert!(parse("[shape]\nradius_panel = 900", Path::new(".")).is_err());
        assert!(parse("[font]\nfamily = \"X\"\nfile = \"missing.ttf\"", Path::new(".")).is_err());
        assert_eq!(parse_color("#80808080").unwrap().a, 128.0 / 255.0);
    }

    #[test]
    fn a_background_section_is_parsed_and_validated() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("bg.png"), b"a file (decoded only at load, not here)").unwrap();
        let (_, t) = parse("[background]\nimage = \"bg.png\"\nblur = 8\ndim = \"#00000080\"\n", dir.path()).unwrap();
        let bg = t.background_image.unwrap();
        assert_eq!(bg.file, dir.path().join("bg.png"));
        assert_eq!(bg.blur, 8.0);
        assert_eq!(bg.dim.a, 128.0 / 255.0);
        assert!(parse("[background]\nimage = \"nope.png\"", dir.path()).is_err());
        assert!(parse("[background]\nimage = \"bg.png\"\nblur = 900", dir.path()).is_err());
        assert!(parse("[background]\nimage = \"bg.png\"\ndim = \"teal\"", dir.path()).is_err());
        assert!(parse("[colors]\nprimary = \"#f00\"", dir.path()).unwrap().1.background_image.is_none());
        let plain = parse("[background]\nimage = \"bg.png\"", dir.path()).unwrap().1.background_image.unwrap();
        assert_eq!(plain.blur, 0.0);
        assert_eq!(plain.dim, Color::TRANSPARENT);
    }

    #[test]
    fn an_svg_background_is_rasterized_once_at_load() {
        let svg = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/logo/porthole-icon-dark.svg");
        let img = rasterize_svg(&std::fs::read(&svg).unwrap(), RASTER_WIDTH).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(img.width(), RASTER_WIDTH);
        assert!(img.height() > 0);
        assert!(img.pixels().any(|p| p[3] > 0));
    }

    #[test]
    fn anchored_groups_become_panel_layers() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1920 1080"><rect width="1920" height="1080" fill="#101010"/>
            <g id="porthole-chat"><rect x="1000" y="400" width="400" height="300" fill="#ffffff"/></g></svg>"##;
        let bg = load_svg_background(svg.as_bytes(), 0.0, 0.0).unwrap();
        assert_eq!(bg.layers.len(), 1);
        let (anchor, layer) = &bg.layers[0];
        assert_eq!(*anchor, Anchor::Chat);
        let m = LAYER_MARGIN * 400.0;
        assert!((layer.x - (1000.0 - m - 850.0) / 1040.0).abs() < 0.001);
        assert!((layer.y - (400.0 - m - 150.0) / 740.0).abs() < 0.001);
        assert!((layer.h - (300.0 + 2.0 * m) / 740.0).abs() < 0.001);
        assert!((layer.aspect - (400.0 + 2.0 * m) / (300.0 + 2.0 * m)).abs() < 0.001);
        // The bitmap must hold the drawn rectangle, white with a transparent margin around it.
        let iced::widget::image::Handle::Rgba { width, height, pixels, .. } = &layer.image else { panic!("not rgba") };
        let at = |fx: f32, fy: f32| {
            let i = ((fy * *height as f32) as usize * *width as usize + (fx * *width as f32) as usize) * 4;
            pixels[i + 3]
        };
        assert_eq!(at(0.5, 0.5), 255, "centre of the rectangle is opaque");
        assert_eq!(at(0.01, 0.01), 0, "the margin is transparent");
    }

    #[test]
    fn a_pack_theme_is_found_by_addon_and_stem() {
        let root = tempfile::tempdir().unwrap();
        let themes = root.path().join("themes");
        std::fs::create_dir_all(&themes).unwrap();
        std::fs::write(themes.join("dusk.toml"), "name = \"Dusk\"\n[colors]\nprimary = \"#123456\"\n").unwrap();
        set_packs(vec![("night".into(), root.path().to_path_buf())]);
        let (shown, tokens) = theme_file("night/dusk").and_then(|p| load(&p)).unwrap();
        assert_eq!(shown, "Dusk");
        assert_eq!(tokens.primary, parse_color("#123456").unwrap());
        assert!(theme_file("day/dusk").unwrap_err().contains("day"));
        assert!(theme_file("night/none").and_then(|p| load(&p)).is_err());
        assert_eq!(theme_stems(&themes), ["dusk"]);
        set_packs(Vec::new());
    }
}
