//! The pointer Porthole draws for a controller's touchpad on a Wayland desktop: the desktop's own
//! cursor, read from its Xcursor theme the way X11 programs find it (XCURSOR_THEME and
//! XCURSOR_SIZE, the theme's Inherits, XCURSOR_PATH or the usual icon folders). None when no
//! theme has one; the view then shows a plain dot.

use std::path::PathBuf;
use std::sync::OnceLock;

pub struct Cursor {
    pub handle: iced::widget::image::Handle,
    pub width: f32,
    pub height: f32,
    /// The point of the image that is the pointer's position.
    pub hot: (f32, f32),
}

pub fn cursor() -> Option<&'static Cursor> {
    static CURSOR: OnceLock<Option<Cursor>> = OnceLock::new();
    CURSOR.get_or_init(load).as_ref()
}

const NAMES: [&str; 3] = ["default", "left_ptr", "arrow"];
const IMAGE: u32 = 0xfffd_0002;

fn load() -> Option<Cursor> {
    let want = std::env::var("XCURSOR_SIZE").ok().and_then(|s| s.trim().parse().ok()).filter(|s| (8..=256).contains(s)).unwrap_or(24);
    let dirs = icon_dirs();
    let mut themes: Vec<String> = std::env::var("XCURSOR_THEME").ok().filter(|t| !t.is_empty()).into_iter().collect();
    themes.push("default".to_owned());
    let mut tried = Vec::new();
    while let Some(theme) = (!themes.is_empty()).then(|| themes.remove(0)) {
        if tried.contains(&theme) || tried.len() > 8 {
            continue;
        }
        for dir in &dirs {
            for name in NAMES {
                if let Some(cursor) = std::fs::read(dir.join(&theme).join("cursors").join(name)).ok().and_then(|bytes| parse(&bytes, want)) {
                    crate::logbook::line(&format!("controller pointer: cursor \"{name}\" of theme \"{theme}\""));
                    return Some(cursor);
                }
            }
            if let Ok(index) = std::fs::read_to_string(dir.join(&theme).join("index.theme")) {
                let inherits = index.lines().find_map(|l| l.trim().strip_prefix("Inherits=")).unwrap_or("");
                themes.extend(inherits.split([',', ';']).map(str::trim).filter(|t| !t.is_empty()).map(str::to_owned));
            }
        }
        tried.push(theme);
    }
    crate::logbook::line("controller pointer: no cursor theme found, drawing a dot");
    None
}

fn icon_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let expand = |p: &str| match (p.strip_prefix("~/"), &home) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(p),
    };
    if let Some(path) = std::env::var("XCURSOR_PATH").ok().filter(|p| !p.is_empty()) {
        return path.split(':').filter(|p| !p.is_empty()).map(expand).collect();
    }
    let data_home = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).or_else(|| home.as_ref().map(|h| h.join(".local/share")));
    let data_dirs = std::env::var("XDG_DATA_DIRS").ok().filter(|d| !d.is_empty()).unwrap_or_else(|| "/usr/local/share:/usr/share".to_owned());
    let mut dirs: Vec<PathBuf> = data_home.into_iter().map(|d| d.join("icons")).collect();
    dirs.extend(home.iter().map(|h| h.join(".icons")));
    dirs.extend(data_dirs.split(':').filter(|d| !d.is_empty()).map(|d| PathBuf::from(d).join("icons")));
    dirs.push(PathBuf::from("/usr/share/pixmaps"));
    dirs
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    bytes.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// The image nearest `want` pixels in an Xcursor file: magic "Xcur", a table of contents, and
/// image chunks of premultiplied ARGB.
fn parse(bytes: &[u8], want: u32) -> Option<Cursor> {
    if bytes.get(..4)? != b"Xcur" {
        return None;
    }
    let header = u32_at(bytes, 4)? as usize;
    let entries = u32_at(bytes, 12)?.min(1024) as usize;
    let pos = (0..entries)
        .filter_map(|i| {
            let at = header + i * 12;
            (u32_at(bytes, at)? == IMAGE).then_some((u32_at(bytes, at + 4)?, u32_at(bytes, at + 8)? as usize))
        })
        .min_by_key(|(size, _)| size.abs_diff(want))?
        .1;
    let (width, height) = (u32_at(bytes, pos + 16)?, u32_at(bytes, pos + 20)?);
    let (xhot, yhot) = (u32_at(bytes, pos + 24)?, u32_at(bytes, pos + 28)?);
    if width == 0 || height == 0 || width > 512 || height > 512 {
        return None;
    }
    let start = pos + u32_at(bytes, pos)? as usize;
    let pixels = bytes.get(start..start + (width * height * 4) as usize)?;
    let mut rgba = Vec::with_capacity(pixels.len());
    for p in pixels.chunks_exact(4) {
        let (b, g, r, a) = (p[0] as u32, p[1] as u32, p[2] as u32, p[3] as u32);
        let straight = |c: u32| if a == 0 { 0 } else { (c * 255 / a).min(255) as u8 };
        rgba.extend([straight(r), straight(g), straight(b), a as u8]);
    }
    Some(Cursor {
        handle: iced::widget::image::Handle::from_rgba(width, height, rgba),
        width: width as f32,
        height: height as f32,
        hot: (xhot as f32, yhot as f32),
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_an_xcursor_file() {
        // One 2x1 image of nominal size 24, hot spot (1, 0): an opaque red and a half-transparent white.
        let mut file = b"Xcur".to_vec();
        for word in [16u32, 0x1_0000, 1, super::IMAGE, 24, 28, 36, super::IMAGE, 24, 1, 2, 1, 1, 0, 0] {
            file.extend(word.to_le_bytes());
        }
        file.extend([0, 0, 255, 255, 128, 128, 128, 128]);
        let cursor = super::parse(&file, 32).expect("parses");
        assert_eq!((cursor.width, cursor.height, cursor.hot), (2.0, 1.0, (1.0, 0.0)));
        assert!(super::parse(b"nope", 24).is_none());
    }
}
