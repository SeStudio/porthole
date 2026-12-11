//! The physical screen size, so a handheld's small panel gets a UI that fits it instead of one sized
//! for a desk monitor at the same pixel count.

/// Below this diagonal a screen is held in the hands, close to the eyes.
const HANDHELD_INCHES: f32 = 10.0;
/// The logical area the layout is comfortable in on a handheld; a smaller screen scales it down.
const HANDHELD_LAYOUT: (f32, f32) = (2000.0, 1250.0);
pub const FIT_MIN: f32 = 0.6;

/// 1.0 unless the screen is a handheld's; then the layout shrinks to fit its logical size.
pub fn small_screen_fit(monitor: Option<iced::Size>, diagonal: Option<f32>) -> f32 {
    match (monitor, diagonal) {
        (Some(m), Some(d)) if d < HANDHELD_INCHES && m.width > 0.0 && m.height > 0.0 => {
            (m.width / HANDHELD_LAYOUT.0).min(m.height / HANDHELD_LAYOUT.1).clamp(FIT_MIN, 1.0)
        }
        _ => 1.0,
    }
}

/// The diagonal an EDID block gives in its bytes 21 and 22 (the image size in centimetres); None
/// when it is cut short or says 0, as projectors and some TVs do.
#[cfg_attr(not(any(target_os = "linux", windows)), allow(dead_code))]
fn edid_diagonal(edid: &[u8]) -> Option<f32> {
    let (w, h) = (f32::from(*edid.get(21)?), f32::from(*edid.get(22)?));
    (w > 0.0 && h > 0.0).then(|| (w * w + h * h).sqrt() / 2.54)
}

/// None when unknown, or with several screens attached and no way to tell which one we are on.
#[cfg(target_os = "linux")]
pub fn diagonal_inches() -> Option<f32> {
    let mut sizes = std::fs::read_dir("/sys/class/drm").ok()?.flatten().filter_map(|entry| {
        let dir = entry.path();
        let status = std::fs::read_to_string(dir.join("status")).ok()?;
        if status.trim() != "connected" {
            return None;
        }
        edid_diagonal(&std::fs::read(dir.join("edid")).ok()?)
    });
    let first = sizes.next()?;
    sizes.next().is_none().then_some(first)
}

/// From each active monitor's EDID in the registry: GetDeviceCaps' HORZSIZE is worked out from the
/// resolution and DPI on current Windows, so it never shows a handheld's small panel. The monitors
/// come from EnumDisplayDevicesW, not SetupAPI: device enumeration is among what Smart App Control
/// holds against an unsigned program it has not seen before.
#[cfg(windows)]
pub fn diagonal_inches() -> Option<f32> {
    use windows_sys::Win32::Graphics::Gdi::{DISPLAY_DEVICE_ACTIVE, DISPLAY_DEVICEW, EnumDisplayDevicesW};
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_BINARY, RegGetValueW};
    const EDD_GET_DEVICE_INTERFACE_NAME: u32 = 1;

    let device = || {
        // SAFETY: DISPLAY_DEVICEW is plain data; zeroed with its size set is how the call wants it.
        let mut d: DISPLAY_DEVICEW = unsafe { std::mem::zeroed() };
        d.cb = std::mem::size_of::<DISPLAY_DEVICEW>() as u32;
        d
    };
    let text = |wide: &[u16]| String::from_utf16_lossy(&wide[..wide.iter().position(|&c| c == 0).unwrap_or(wide.len())]);
    let mut sizes = Vec::new();
    let mut monitors = 0;
    for adapter_index in 0.. {
        let mut adapter = device();
        // SAFETY: a NULL device name lists the adapters into a struct of the size given.
        if unsafe { EnumDisplayDevicesW(std::ptr::null(), adapter_index, &mut adapter, 0) } == 0 {
            break;
        }
        for monitor_index in 0.. {
            let mut monitor = device();
            // SAFETY: the adapter's own NUL-terminated name lists its monitors, as above.
            if unsafe { EnumDisplayDevicesW(adapter.DeviceName.as_ptr(), monitor_index, &mut monitor, EDD_GET_DEVICE_INTERFACE_NAME) } == 0 {
                break;
            }
            if monitor.StateFlags & DISPLAY_DEVICE_ACTIVE == 0 {
                continue;
            }
            monitors += 1;
            // \\?\DISPLAY#GSM5B7F#5&1a2b&0&UID4353#{guid}: the middle parts name the monitor's key.
            let id = text(&monitor.DeviceID);
            let mut parts = id.trim_start_matches(r"\\?\").split('#');
            let (Some(class), Some(model), Some(instance)) = (parts.next(), parts.next(), parts.next()) else { continue };
            let key: Vec<u16> = format!(r"SYSTEM\CurrentControlSet\Enum\{class}\{model}\{instance}\Device Parameters")
                .encode_utf16()
                .chain(Some(0))
                .collect();
            let name: Vec<u16> = "EDID".encode_utf16().chain(Some(0)).collect();
            // Room for extension blocks: a TV's EDID runs to 512 bytes and more.
            let mut edid = [0u8; 4096];
            let mut len = edid.len() as u32;
            // SAFETY: a binary value read into a buffer of the byte length passed.
            let read = unsafe {
                RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), name.as_ptr(), RRF_RT_REG_BINARY, std::ptr::null_mut(), edid.as_mut_ptr().cast(), &mut len)
            };
            if read == 0 && let Some(d) = edid_diagonal(&edid[..(len as usize).min(edid.len())]) {
                sizes.push(d);
            }
        }
    }
    // With several monitors there is no telling which one the window is on, even if only one said its size.
    (monitors == 1 && sizes.len() == 1).then(|| sizes[0])
}

#[cfg(not(any(target_os = "linux", windows)))]
pub fn diagonal_inches() -> Option<f32> {
    None
}

#[cfg(windows)]
pub fn primary_work_area() -> Option<iced::Size> {
    use windows_sys::Win32::{Foundation::RECT, UI::{HiDpi::GetDpiForSystem, WindowsAndMessaging::{SPI_GETWORKAREA, SystemParametersInfoW}}};
    let mut rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    // SPI_GETWORKAREA excludes the taskbar and returns the primary screen's work area.
    let ok = unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut rect as *mut RECT).cast(), 0) };
    let dpi = unsafe { GetDpiForSystem() };
    (ok != 0 && dpi != 0).then(|| {
        let units = 96.0 / dpi as f32;
        iced::Size::new((rect.right - rect.left) as f32 * units, (rect.bottom - rect.top) as f32 * units)
    })
}

#[cfg(any(windows, test))]
pub fn startup_size(work: Option<iced::Size>, interface_scale: f32) -> iced::Size {
    let target = iced::Size::new(1000.0_f32, 640.0_f32);
    let work = work.unwrap_or(iced::Size::new(f32::INFINITY, f32::INFINITY));
    // Leave room for window decorations. iced multiplies this request by the interface scale.
    let width = target.width.min((work.width - 32.0).max(640.0));
    let height = target.height.min((work.height - 48.0).max(480.0));
    iced::Size::new(width / interface_scale, height / interface_scale)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_startup_size_is_independent_of_saved_zoom_and_fits_a_small_desktop() {
        for zoom in [0.6, 0.8, 1.0, 1.5, 2.0] {
            for (work, expected) in [((1280.0, 688.0), (1000.0, 640.0)), ((960.0, 516.0), (928.0, 480.0))] {
                let size = startup_size(Some(iced::Size::new(work.0, work.1)), zoom);
                assert!((size.width * zoom - expected.0).abs() < 0.01);
                assert!((size.height * zoom - expected.1).abs() < 0.01);
            }
        }
    }

    fn edid(len: usize, w_cm: u8, h_cm: u8) -> Vec<u8> {
        let mut e = vec![0u8; len];
        if len > 22 {
            (e[21], e[22]) = (w_cm, h_cm);
        }
        e
    }

    #[test]
    fn edid_gives_the_diagonal_or_nothing() {
        let deck = edid_diagonal(&edid(128, 10, 16)).unwrap();
        assert!((7.0..8.0).contains(&deck), "a Steam Deck panel is about 7.4 inches, got {deck}");
        let tv = edid_diagonal(&edid(512, 121, 68)).unwrap();
        assert!(tv > 50.0, "{tv}");
        assert_eq!(edid_diagonal(&edid(20, 0, 0)), None, "cut short");
        assert_eq!(edid_diagonal(&edid(128, 0, 0)), None, "no size given");
    }

    #[test]
    fn only_a_handheld_shrinks() {
        let deck = Some(iced::Size::new(1280.0, 800.0));
        assert!((small_screen_fit(deck, Some(7.4)) - 0.64).abs() < 1e-3);
        assert_eq!(small_screen_fit(deck, Some(15.6)), 1.0, "a laptop of the same resolution keeps its size");
        assert_eq!(small_screen_fit(deck, None), 1.0);
        assert_eq!(small_screen_fit(Some(iced::Size::new(800.0, 480.0)), Some(5.0)), FIT_MIN);
    }
}
