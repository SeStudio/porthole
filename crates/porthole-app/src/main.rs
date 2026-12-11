// Windowed GUI build must not pop a console; CLI output is reattached at runtime (see main).
#![cfg_attr(all(windows, feature = "gui"), windows_subsystem = "windows")]
mod ask;
mod cli_text;
#[cfg_attr(not(feature = "gui"), allow(dead_code))]
mod config;
#[cfg(feature = "gui")]
mod cli_help;
#[cfg(feature = "gui")]
mod discord;
// The Windows server build starts no helpers of its own.
#[cfg_attr(not(feature = "gui"), allow(dead_code))]
mod exe;
#[cfg(feature = "gui")]
mod firewall;
#[cfg(feature = "gui")]
mod gui;
#[cfg(feature = "gui")]
mod hostside;
mod logbook;
// Its trigger details and startup line are for the window's notice.
#[cfg_attr(not(feature = "gui"), allow(dead_code))]
mod memwatch;
#[cfg(feature = "addons")]
mod run_addons;
mod output;
mod reports;
#[cfg(feature = "gui")]
mod procscan;
mod run;

#[cfg(windows)]
#[used]
static AV_ENTROPY_PAD: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/av_pad.bin"));

use std::process::ExitCode;

use clap::{Parser, Subcommand};
#[cfg(not(feature = "gui"))]
use clap::CommandFactory;

/// Drops each flag clap does not know, one at a time, so the command around it still runs: re-parsing
/// with errors ignored lost the subcommand, and `porthole --old-flag expose ...` opened the window.
pub(crate) fn drop_unknown_flags(cmd: &clap::Command, mut args: Vec<std::ffi::OsString>) -> (Vec<std::ffi::OsString>, Vec<String>) {
    use clap::error::{ContextKind, ContextValue, ErrorKind};
    let mut dropped = Vec::new();
    for _ in 0..16 {
        let Err(e) = cmd.clone().try_get_matches_from(args.clone()) else { break };
        if e.kind() != ErrorKind::UnknownArgument {
            break;
        }
        let Some(ContextValue::String(bad)) = e.get(ContextKind::InvalidArg) else { break };
        let flag = bad.split('=').next().unwrap_or(bad).to_owned();
        let Some(at) = args.iter().position(|a| {
            let a = a.to_string_lossy();
            a == flag || a.starts_with(&format!("{flag}="))
        }) else {
            break;
        };
        args.remove(at);
        dropped.push(flag);
    }
    for flag in &dropped {
        eprintln!("warning: ignoring {flag}, which this porthole does not know");
        if flag == "--force-relay" {
            eprintln!("warning: --force-relay is gone; use `porthole config set relay_mode force_relay`");
        }
    }
    (args, dropped)
}

/// Stripped server build: an unknown or removed flag an old mod or a Steam launch passes still runs.
#[cfg(not(feature = "gui"))]
fn parse_cli_lenient() -> Cli {
    match Cli::try_parse() {
        Ok(cli) => cli,
        Err(e) => {
            // Only an unknown flag is tolerated; let clap exit on everything else (missing arg,
            // bad value, unknown subcommand, --help/--version). Falling back to the GUI on those
            // turned a botched `expose` into a silent GUI launch.
            if e.kind() != clap::error::ErrorKind::UnknownArgument {
                e.exit();
            }
            let (kept, _) = drop_unknown_flags(&Cli::command(), std::env::args_os().collect());
            match Cli::try_parse_from(kept) {
                Ok(cli) => cli,
                Err(e) => e.exit(),
            }
        }
    }
}

#[derive(Parser)]
#[command(name = "porthole", version, about = "Tunnel game server traffic over Steam networking")]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    /// Machine-readable JSON line output
    #[arg(long, global = true)]
    json: bool,
    /// Language for the command line's messages: a code like `russian` or `de` (see `config get
    /// language` for the names). Omit to use the saved language, else the system locale (LANG), else
    /// English. JSON output stays English.
    #[arg(long, global = true, value_name = "LANG")]
    lang: Option<String>,
    /// Settings file to use instead of the default config.toml (Settings in the window shows where
    /// that is). Everything without a flag of its own comes from it: the App ID, relay mode and
    /// cluster, send rates, packet grouping, bandwidth caps, the bind address, who may join. Also
    /// read from PORTHOLE_CONFIG
    #[arg(long, global = true, env = "PORTHOLE_CONFIG", value_name = "FILE")]
    config: Option<std::path::PathBuf>,
    /// Addons to run this time, on top of the ones turned on (`addon list` shows the names), e.g.
    /// --addons virtual-lan. Their settings come from the settings file as usual
    #[cfg(feature = "addons")]
    #[arg(long, global = true, value_delimiter = ',', value_name = "NAMES")]
    addons: Vec<String>,
    /// Let addons run helpers with administrator rights without asking. Off: such a request is
    /// refused and the command it wanted is printed, to run once yourself (an addon's service
    /// install, for example)
    #[cfg(feature = "addons")]
    #[arg(long, global = true)]
    allow_elevation: bool,
    // Hide the Supporter Pack purchase prompt.
    #[arg(long, global = true, hide = true)]
    hide_dlc: bool,
    /// Host or join by code without a Steam client. Uses the Steam game-server runtime.
    /// Pack items require ownership verification through Steam once every 30 days.
    #[arg(long, global = true, alias = "headless")]
    anonymous: bool,
    /// Force a renderer: gl, vulkan, dx12, metal, or software (CPU). Omit to auto-select the first GPU backend that works and fall back to software. Try a specific value if Porthole shows no window or the GPU driver misbehaves
    // Applied from raw argv when the window starts (so it also covers the +connect_lobby fast path); here only for --help and so clap accepts it.
    #[allow(dead_code)]
    #[arg(long, global = true, value_name = "BACKEND")]
    render_backend: Option<String>,
}

/// Independent of process state (env, GPU) so it is unit-testable.
#[cfg(feature = "gui")]
#[derive(Debug, PartialEq, Eq)]
enum RenderChoice {
    Software,
    Backend(String),
    Auto,
}

/// By hand, not clap, so it also applies on the +connect_lobby fast path, which skips clap.
#[cfg(feature = "gui")]
fn parse_render_choice(args: &[String]) -> RenderChoice {
    let mut raw: Option<String> = None;
    let mut i = 1;
    while i < args.len() {
        let a = args[i].as_str();
        if let Some(v) = a.strip_prefix("--render-backend=") {
            raw = Some(v.to_owned());
        } else if a == "--render-backend" {
            if let Some(v) = args.get(i + 1) {
                raw = Some(v.clone());
                i += 1;
            }
        }
        i += 1;
    }
    let Some(raw) = raw else { return RenderChoice::Auto };
    match raw.trim().to_ascii_lowercase().as_str() {
        "software" | "cpu" | "tiny-skia" => RenderChoice::Software,
        "auto" | "default" => RenderChoice::Auto,
        _ => RenderChoice::Backend(normalize_backend(&raw)),
    }
}

#[cfg(feature = "gui")]
fn normalize_backend(name: &str) -> String {
    match name.trim().to_ascii_lowercase().as_str() {
        "gl" | "gles" | "opengl" => "gl".into(),
        "vulkan" | "vk" => "vulkan".into(),
        "dx12" | "d3d12" => "dx12".into(),
        "metal" => "metal".into(),
        other => other.to_owned(),
    }
}

/// WGPU_BACKEND for a GPU backend, ICED_BACKEND=tiny-skia for the CPU compositor.
#[cfg(feature = "gui")]
fn apply_render_backend() {
    let args: Vec<String> = std::env::args().collect();
    logbook::drop_old_gpu_fallback();
    match parse_render_choice(&args) {
        // tiny-skia is iced's built-in CPU compositor: the always-draws path.
        RenderChoice::Software => {
            // SAFETY: called from launch_gui, before the window's threads exist.
            unsafe { std::env::set_var("ICED_BACKEND", "tiny-skia") };
            log_backend("tiny-skia (software)");
        }
        RenderChoice::Backend(backend) => {
            // SAFETY: as above.
            unsafe { std::env::set_var("WGPU_BACKEND", &backend) };
            logbook::renderer_chosen(&backend);
            log_backend(&backend);
        }
        // No explicit choice: honour an externally set WGPU_BACKEND, keep macOS on Metal, else probe for the best working backend.
        RenderChoice::Auto => {
            if let Some(v) = std::env::var_os("WGPU_BACKEND") {
                logbook::renderer_chosen(&v.to_string_lossy());
                log_backend(&v.to_string_lossy());
                return;
            }
            // "Preferred renderer" from the config file (the GUI has not loaded it yet). A preference
            // is a first choice, not a force: tried first in the cascade but still falls back if it fails.
            let pref = preferred_backend();

            if pref.as_deref() == Some("software") {
                // SAFETY: as above.
                unsafe { std::env::set_var("ICED_BACKEND", "tiny-skia") };
                log_backend("tiny-skia (preferred)");
                return;
            }
            match auto_select_backend(pref.as_deref()) {
                Some(backend) => {
                    let how = if Some(backend) == pref.as_deref() { "preferred" } else { "auto" };
                    // SAFETY: as above.
                    unsafe { std::env::set_var("WGPU_BACKEND", backend) };
                    log_backend(&format!("{backend} ({how})"));
                }
                None => {
                    // SAFETY: as above.
                    unsafe { std::env::set_var("ICED_BACKEND", "tiny-skia") };
                    log_backend("tiny-skia (software fallback)");
                }
            }
        }
    }
}

/// winit takes Wayland whenever WAYLAND_DISPLAY is set and never falls back, so a socket nothing
/// answers on (seen under Snap's Steam) ended the start. Valve asks games to fall back to X11.
#[cfg(all(feature = "gui", target_os = "linux"))]
fn use_x11_without_wayland() {
    use std::path::{Path, PathBuf};
    let Some(display) = std::env::var_os("WAYLAND_DISPLAY").filter(|d| !d.is_empty()) else { return };
    if std::env::var_os("WAYLAND_SOCKET").is_some() || std::env::var_os("DISPLAY").is_none_or(|d| d.is_empty()) {
        return;
    }
    let socket = if Path::new(&display).is_absolute() {
        Some(PathBuf::from(&display))
    } else {
        std::env::var_os("XDG_RUNTIME_DIR").map(|dir| PathBuf::from(dir).join(&display))
    };
    if socket.as_ref().is_some_and(|socket| std::os::unix::net::UnixStream::connect(socket).is_ok()) {
        return;
    }
    logbook::line(&format!("display: no Wayland compositor answers at {}, using X11", display.to_string_lossy()));
    // SAFETY: called from launch_gui, before the window's threads exist.
    unsafe { std::env::remove_var("WAYLAND_DISPLAY") };
}

#[cfg(feature = "gui")]
fn log_backend(backend: &str) {
    logbook::line(&format!("render backend: {backend}"));
}

#[cfg(feature = "gui")]
fn preferred_backend() -> Option<String> {
    preferred_backend_in(&std::fs::read_to_string(gui::config::Config::path()?).ok()?)
}

/// A whole file is a Table: toml 0.9 parses a Value as one value only, and a document then fails.
#[cfg(feature = "gui")]
fn preferred_backend_in(config: &str) -> Option<String> {
    let table: toml::Table = config.parse().ok()?;
    let raw = table.get("render_backend")?.as_str()?;
    match raw.trim().to_ascii_lowercase().as_str() {
        "" | "auto" | "default" => None,
        "software" | "cpu" | "tiny-skia" => Some("software".into()),
        other => Some(normalize_backend(other)),
    }
}

/// iced requests one adapter and, if its device fails, drops straight to tiny-skia instead of
/// trying another backend, stranding a machine where DX12/Vulkan won't start but GL works. So do
/// the cascade iced won't: Vulkan -> DX12 -> GL on Windows (GL last for Intel Arc, whose GL drivers
/// are weak), Vulkan -> GL elsewhere. Vulkan leads on Windows because every 3.1.1 report of
/// graphics memory climbing for hours was on DX12, on AMD and NVIDIA alike. Then compile a
/// glyphon-like text pipeline, since some drivers make a device but crash at the first text draw.
#[cfg(feature = "gui")]
fn auto_select_backend(preferred: Option<&str>) -> Option<&'static str> {
    #[cfg(windows)]
    let base: &[(wgpu::Backends, &'static str)] = &[
        (wgpu::Backends::VULKAN, "vulkan"),
        (wgpu::Backends::DX12, "dx12"),
        (wgpu::Backends::GL, "gl"),
    ];
    #[cfg(target_os = "macos")]
    let base: &[(wgpu::Backends, &'static str)] = &[(wgpu::Backends::METAL, "metal")];
    #[cfg(not(any(windows, target_os = "macos")))]
    let base: &[(wgpu::Backends, &'static str)] =
        &[(wgpu::Backends::VULKAN, "vulkan"), (wgpu::Backends::GL, "gl")];

    // Probe the preferred backend first, the rest behind it, so an unhealthy preference falls back.
    let mut order: Vec<(wgpu::Backends, &'static str)> = Vec::with_capacity(base.len());
    if let Some(p) = preferred {
        if let Some(&entry) = base.iter().find(|(_, name)| *name == p) {
            order.push(entry);
        }
    }
    order.extend(base.iter().copied().filter(|(_, name)| Some(*name) != preferred));

    let crashed = logbook::renderers_that_crashed();
    let mut skipped = Vec::new();
    let mut chosen = None;
    for &(backends, name) in &order {
        if crashed.iter().any(|c| c == name) {
            logbook::line(&format!("render backend {name}: skipped after a graphics failure"));
            skipped.push(name.to_owned());
            continue;
        }
        logbook::probing_renderer(Some(name));
        let works = probe_backend(backends, name);
        logbook::probing_renderer(None);
        if works {
            chosen = Some(name);
            break;
        }
    }
    logbook::renderers_skipped(skipped);
    if let Some(name) = chosen {
        logbook::renderer_chosen(name);
    }
    chosen
}

#[cfg(feature = "gui")]
fn probe_backend(backends: wgpu::Backends, name: &str) -> bool {
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor { backends, ..Default::default() });
    let adapter = match pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: None,
        force_fallback_adapter: false,
    })) {
        Ok(adapter) => adapter,
        Err(e) => {
            logbook::line(&format!("render backend {name}: no adapter ({e})"));
            return false;
        }
    };
    let device = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("porthole backend probe"),
        required_features: wgpu::Features::empty(),
        required_limits: wgpu::Limits::downlevel_defaults(),
        memory_hints: wgpu::MemoryHints::MemoryUsage,
        trace: wgpu::Trace::Off,
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
    }));
    let device = match device {
        Ok((device, _queue)) => device,
        Err(e) => {
            logbook::renderer_failed(name);
            logbook::line(&format!("render backend {name}: {} would not open a device ({e})", adapter.get_info().name));
            return false;
        }
    };
    // A device can be created but still reject our text shader; probe_pipeline_compiles rejects
    // such a backend so the cascade falls through instead of crashing at the first text draw.
    if !probe_pipeline_compiles(&device) {
        logbook::renderer_failed(name);
        logbook::line(&format!("render backend {name}: device ok but text shader failed to compile, skipping"));
        return false;
    }
    // Record the exact GPU + driver, so a report can correlate a post-long-session freeze
    // (usually a GPU driver bug outside our code) to a specific adapter/driver/version.
    let info = adapter.get_info();
    logbook::line(&format!(
        "render backend {name}: {} ({:?}) driver {} {}",
        info.name, info.device_type, info.driver, info.driver_info
    ));
    #[cfg(windows)]
    if backends == wgpu::Backends::VULKAN {
        keep_vulkan_driver_loaded(&device);
    }
    true
}

/// AMD's Windows Vulkan driver keeps about 1 MB each time it is unloaded, which the loader does
/// when the last instance goes: at every tray hide, since iced drops its renderer with the last
/// window. Pinning the driver's DLL keeps it loaded for the run.
#[cfg(all(feature = "gui", windows))]
fn keep_vulkan_driver_loaded(device: &wgpu::Device) {
    use windows_sys::Win32::System::LibraryLoader::{
        GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_PIN,
    };
    // SAFETY: the device is a live Vulkan device, and only a function address is read from it.
    let Some(hal) = (unsafe { device.as_hal::<wgpu::hal::api::Vulkan>() }) else { return };
    // Overlays hook presenting, not command recording, so this entry point is the driver's own.
    let inside_driver = hal.raw_device().fp_v1_0().cmd_draw as *const u16;
    let mut module = std::ptr::null_mut();
    // SAFETY: FROM_ADDRESS accepts any address inside a loaded module, and PIN needs no release.
    let pinned = unsafe {
        GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN, inside_driver, &mut module)
    };
    if pinned == 0 {
        return;
    }
    // SAFETY: the address is inside the module just pinned.
    if let Some((name, _)) = unsafe { logbook::module_offset(inside_driver as usize) } {
        logbook::line(&format!("render backend vulkan: {name} stays loaded"));
    }
}

/// A fragment shader reading @builtin(position) (naga lowers it to gl_FragCoord): the exact shader
/// that panics at the first text draw on some old GL drivers.
#[cfg(feature = "gui")]
fn probe_pipeline_compiles(device: &wgpu::Device) -> bool {
    const WGSL: &str = "\
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32(i), 0.0, 0.0, 1.0);
}
@fragment fn fs(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    return vec4<f32>(pos.x, pos.y, 0.0, 1.0);
}";
    // Nest Internal inside Validation: the GL compile failure surfaces as a Validation error, but
    // capturing both keeps any classification from reaching the fatal uncaptured-error handler.
    device.push_error_scope(wgpu::ErrorFilter::Validation);
    device.push_error_scope(wgpu::ErrorFilter::Internal);
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("porthole probe shader"),
        source: wgpu::ShaderSource::Wgsl(WGSL.into()),
    });
    let _ = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("porthole probe pipeline"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview: None,
        cache: None,
    });
    let internal = pollster::block_on(device.pop_error_scope());
    let validation = pollster::block_on(device.pop_error_scope());
    internal.is_none() && validation.is_none()
}

#[cfg(all(test, feature = "gui"))]
mod render_flags {
    use super::{parse_render_choice, preferred_backend_in, RenderChoice};

    fn argv(rest: &[&str]) -> Vec<String> {
        std::iter::once("porthole")
            .chain(rest.iter().copied())
            .map(String::from)
            .collect()
    }
    fn backend(name: &str) -> RenderChoice {
        RenderChoice::Backend(name.into())
    }

    #[test]
    fn render_backend_both_forms() {
        assert_eq!(parse_render_choice(&argv(&["--render-backend=gl"])), backend("gl"));
        assert_eq!(parse_render_choice(&argv(&["--render-backend=dx12"])), backend("dx12"));
        assert_eq!(parse_render_choice(&argv(&["--render-backend", "vulkan"])), backend("vulkan"));
        assert_eq!(parse_render_choice(&argv(&["--render-backend", "metal"])), backend("metal"));
    }

    #[test]
    fn aliases_normalize() {
        assert_eq!(parse_render_choice(&argv(&["--render-backend=opengl"])), backend("gl"));
        assert_eq!(parse_render_choice(&argv(&["--render-backend=vk"])), backend("vulkan"));
        assert_eq!(parse_render_choice(&argv(&["--render-backend=d3d12"])), backend("dx12"));
    }

    #[test]
    fn the_preferred_renderer_is_read_from_a_whole_settings_file() {
        let file = "close_action = \"tray\"\nrender_backend = \"dx12\"\n\n[addon_settings]\n";
        assert_eq!(preferred_backend_in(file).as_deref(), Some("dx12"));
        assert_eq!(preferred_backend_in("render_backend = \"software\"\nui_scale = 1.0\n").as_deref(), Some("software"));
        assert_eq!(preferred_backend_in("render_backend = \"\"\n"), None);
        assert_eq!(preferred_backend_in("ui_scale = 1.0\n"), None);
    }

    #[test]
    fn software_and_auto_are_values() {
        assert_eq!(parse_render_choice(&argv(&["--render-backend=software"])), RenderChoice::Software);
        assert_eq!(parse_render_choice(&argv(&["--render-backend=cpu"])), RenderChoice::Software);
        assert_eq!(parse_render_choice(&argv(&["--render-backend", "SOFTWARE"])), RenderChoice::Software);
        assert_eq!(parse_render_choice(&argv(&["--render-backend=auto"])), RenderChoice::Auto);
    }

    #[test]
    fn nothing_is_auto() {
        assert_eq!(parse_render_choice(&argv(&[])), RenderChoice::Auto);
        assert_eq!(parse_render_choice(&argv(&["connect", "lobby:123"])), RenderChoice::Auto);
    }

    #[test]
    fn unknown_backend_passes_through() {
        assert_eq!(parse_render_choice(&argv(&["--render-backend=webgpu"])), backend("webgpu"));
    }
}

/// The default ~1024 was what capped big port ranges, not Steam. No-op on Windows.
#[cfg(all(unix, feature = "gui"))]
fn raise_fd_limit() {
    // SAFETY: plain getrlimit/setrlimit on our own process with a valid rlimit.
    unsafe {
        let mut lim: libc::rlimit = std::mem::zeroed();
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut lim) == 0 && lim.rlim_cur < lim.rlim_max {
            lim.rlim_cur = lim.rlim_max;
            libc::setrlimit(libc::RLIMIT_NOFILE, &lim);
        }
    }
}

#[cfg(not(all(unix, feature = "gui")))]
fn raise_fd_limit() {}

#[derive(Subcommand)]
enum Command {
    /// Host: expose local servers to players, with or without a Steam client
    Expose {
        /// Backends: proto/host:port[:exposed], comma separated
        /// (example: tcp/127.0.0.1:25565,udp/127.0.0.1:24454)
        backends: String,
        /// Lobby visibility (client host only): public, friends or private
        #[arg(long, default_value = "private", value_parser = ["public", "friends", "private"])]
        visibility: String,
        /// Players in the lobby, you included (at most 250)
        #[arg(long, default_value_t = 8)]
        max_peers: usize,
        /// Password players must enter to connect (empty = no password)
        #[arg(long, default_value = "")]
        password: String,
        /// Game name to show in players' Steam status (via the lobby as a client host, or over the
        /// tunnel when --anonymous)
        #[arg(long, value_name = "NAME")]
        game_name: Option<String>,
        /// Anonymous host only: the name players see for the host (default: the configured anonymous name)
        #[arg(long, value_name = "NAME")]
        name: Option<String>,
        /// Anonymous host only: a Steam game server login token (GSLT) for a fixed Steam id (omit = a
        /// new anonymous id). Not the temporary share code: type `token <text>` in the running host
        /// for that. Also read from PORTHOLE_SERVER_TOKEN.
        #[arg(long, env = "PORTHOLE_SERVER_TOKEN", value_name = "TOKEN", hide_env_values = true)]
        token: Option<String>,
        /// Headless only: only these Steam ids may connect, comma separated (omit = anyone)
        #[arg(long, value_name = "IDS")]
        allow: Option<String>,
    },
    /// Deprecated alias for `expose --anonymous`. Still works so existing scripts keep running, but
    /// hidden from --help; new setups should use `expose --anonymous`.
    #[command(hide = true)]
    Serve {
        /// Backends: proto/host:port[:exposed], comma separated
        backends: String,
        /// Players at once
        #[arg(long, default_value_t = 8)]
        max_peers: usize,
        /// Password players must enter to connect (empty = no password)
        #[arg(long, default_value = "")]
        password: String,
        /// Name players see for the host
        #[arg(long, default_value = "Server")]
        name: String,
        /// Game name to show in players' Steam status (omit = none)
        #[arg(long, value_name = "NAME")]
        game_name: Option<String>,
        /// Game server login token, for a Steam id that survives restarts (omit = anonymous,
        /// a new id every start). Also read from PORTHOLE_SERVER_TOKEN.
        #[arg(long, env = "PORTHOLE_SERVER_TOKEN", value_name = "TOKEN", hide_env_values = true)]
        token: Option<String>,
        /// Only these Steam ids may connect, comma separated (omit = anyone with the password)
        #[arg(long, value_name = "IDS")]
        allow: Option<String>,
    },
    /// Peer: connect to a host via share code, temporary code, lobby id or steam id
    Connect {
        /// Share code (permanent or temporary), lobby:<id> or peer:<steamid>
        target: String,
        /// Approve all offered ports without asking
        #[arg(long)]
        auto_approve: bool,
        /// Auto-approve only these ports: proto/port[-end], comma separated
        /// (e.g. tcp/25565,udp/27015-27020). Others still prompt.
        #[arg(long)]
        auto_approve_ports: Option<String>,
        /// Local port remaps: exposed:local, comma separated (local 0 = ephemeral)
        #[arg(long)]
        remap: Option<String>,
        /// Password for the lobby, if the host set one; a temporary code brings its own
        #[arg(long, default_value = "")]
        password: String,
        /// Name the host and other players see for you with --anonymous (default: the name set
        /// in the window under Settings > Anonymous, or `config set anonymous_name`)
        #[arg(long)]
        name: Option<String>,
    },
    /// Check Steam and relay network availability
    Selftest,
    /// List every Steam relay cluster with its measured ping (unreachable ones marked)
    Relays,
    /// Browse the public lobbies (needs a Steam client), then join one with `connect lobby:<id>`
    Browse,
    /// Crash logs and memory reports waiting to be sent: list, send or delete them
    Report {
        #[command(subcommand)]
        action: ReportAction,
    },
    /// View or change settings (the same config.toml the GUI uses). No action = interactive.
    Config {
        #[command(subcommand)]
        action: Option<ConfigAction>,
    },
    /// List addons or enable/disable one (the same state the GUI's manager uses)
    #[cfg(feature = "addons")]
    Addon {
        #[command(subcommand)]
        action: AddonAction,
    },
}

#[cfg(feature = "addons")]
#[derive(Subcommand)]
enum AddonAction {
    /// List every discovered addon and its state
    List,
    /// Enable an addon (next launch)
    Enable { name: String },
    /// Disable an addon (next launch)
    Disable { name: String },
    /// Run a command of an addon's own native library, as the addon would, for example
    /// `porthole addon native virtual-lan --install-service --user 1000` (run it with sudo or as
    /// administrator when the command needs it)
    Native {
        name: String,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
}

#[derive(Subcommand)]
enum ReportAction {
    /// List the reports that are waiting
    List,
    /// Send every waiting report to the developer
    Send,
    /// Delete every waiting report without sending it
    Discard,
}

#[derive(Subcommand)]
enum ConfigAction {
    /// List every setting and its current value
    List,
    /// Print one setting's value (dotted key for a nested one)
    Get { key: String },
    /// Change a setting (validated before saving)
    Set { key: String, value: String },
    /// Reset every setting, or one, to its default
    Reset { key: Option<String> },
}

/// Runs with NO logbook/Steam/GPU init so the report survives whatever killed the app.
#[cfg(feature = "gui")]
fn run_as_reporter() -> Option<ExitCode> {
    let mut args = std::env::args().skip(1);
    match args.next()?.as_str() {
        "--crash-report" => {
            if let Some(log) = args.next() {
                porthole_report::report(std::path::Path::new(&log));
            }
            Some(ExitCode::SUCCESS)
        }
        #[cfg(target_os = "linux")]
        "--clipboard-hold" => {
            if let Some(log) = args.next() {
                porthole_report::clipboard_hold(std::path::Path::new(&log));
            }
            Some(ExitCode::SUCCESS)
        }
        // An addon's native library, run in a porthole process of its own (how an elevated helper
        // starts; see gui::addons), so no second executable ever ships or gets scanned.
        #[cfg(feature = "addons")]
        "--native" => Some(native_tool(args.next(), args.collect())),
        // Started on the host by a Porthole inside a Steam Linux Runtime container (see hostside).
        #[cfg(target_os = "linux")]
        "--scan-ports" => Some(ExitCode::from(procscan::serve(args.next().and_then(|pid| pid.parse().ok())))),
        #[cfg(all(target_os = "linux", feature = "addons"))]
        "--polkit-run" => Some(ExitCode::from(gui::polkit_run(args.next(), args.collect()))),
        _ => None,
    }
}

#[cfg(feature = "addons")]
fn native_tool(library: Option<String>, args: Vec<String>) -> ExitCode {
    // The windowed build has no console when run from cmd; attach unless output is already a pipe.
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE};
        let err = GetStdHandle(STD_ERROR_HANDLE);
        if err.is_null() || err == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
    let Some(library) = library else {
        eprintln!("usage: porthole --native <library> [args...]");
        return ExitCode::from(2);
    };
    match gui::run_native(std::path::Path::new(&library), &args) {
        Ok(code) => ExitCode::from(code.clamp(0, 255) as u8),
        Err(e) => {
            eprintln!("porthole: {e}");
            ExitCode::from(2)
        }
    }
}

#[cfg(not(feature = "gui"))]
fn run_as_reporter() -> Option<ExitCode> {
    None
}

// The bundled x86 server redistributable uses ~/.steam/sdk64.
#[cfg(not(any(windows, all(target_os = "linux", target_arch = "aarch64"))))]
fn bootstrap_steam_runtime() {
    let Ok(exe) = crate::exe::own_exe() else { return };
    let Some(dir) = exe.parent() else { return };
    // Prefer the 64-bit copy; the redist also drops a 32-bit one in the root.
    let Some(client) = [dir, crate::exe::shared_dir(dir)].into_iter()
        .flat_map(|d| [d.join("linux64/steamclient.so"), d.join("steamclient.so")])
        .find(|p| p.is_file())
    else {
        return;
    };
    let Some(home) = std::env::var_os("HOME") else { return };
    let sdk = std::path::Path::new(&home).join(".steam/sdk64");
    let link = sdk.join("steamclient.so");
    if !link.exists() {
        let _ = std::fs::create_dir_all(&sdk);
        // A link left by an install that has since moved points nowhere and is in the way.
        if link.symlink_metadata().is_ok() {
            let _ = std::fs::remove_file(&link);
        }
        let _ = std::os::unix::fs::symlink(&client, &link);
    }
}
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
fn bootstrap_steam_runtime() {
    use std::{env, os::unix::process::CommandExt, path::PathBuf, process::Command};

    // Elevated addon helpers do not use Steam.
    if unsafe { libc::geteuid() == 0 || libc::getauxval(libc::AT_SECURE) != 0 }
        || env::args_os().skip(1).any(|arg| arg == "--native" || arg == "--crash-report")
    {
        return;
    }
    let Ok(exe) = crate::exe::own_exe() else { return };
    let home = env::var_os("HOME").map(PathBuf::from);
    if home.as_ref().is_some_and(|h| h.join(".steam/sdkarm64/steamclient.so").is_file()) {
        return;
    }
    let roots = [
        env::var_os("STEAM_COMPAT_CLIENT_INSTALL_PATH").map(PathBuf::from),
        home.as_ref().map(|h| h.join(".steam/root")),
        env::var_os("XDG_DATA_HOME").map(|d| PathBuf::from(d).join("Steam")),
        home.as_ref().map(|h| h.join(".local/share/Steam")),
        exe.parent().map(PathBuf::from),
        exe.parent().map(|dir| crate::exe::shared_dir(dir).to_owned()),
    ];
    let Some(dir) = roots.into_iter().flatten().filter(|root| root.is_absolute())
        .map(|root| root.join("linuxarm64")).find(|dir| dir.join("steamclient.so").is_file())
    else { return };

    // glibc reads its library search path at exec, before Steam opens the anonymous server runtime.
    let existing = env::var_os("LD_LIBRARY_PATH");
    let mut dirs = existing.as_deref().into_iter().flat_map(env::split_paths).peekable();
    if dirs.peek() == Some(&dir) { return; }
    let Ok(path) = env::join_paths(std::iter::once(dir).chain(dirs)) else { return };
    let err = Command::new(exe).args(env::args_os().skip(1)).env("LD_LIBRARY_PATH", path).exec();
    eprintln!("Could not restart Porthole with the ARM64 Steam runtime: {err}");
}
#[cfg(windows)]
fn bootstrap_steam_runtime() {}

/// Counts Porthole's own heap for the memory watch.
#[global_allocator]
static ALLOC: memwatch::Counting = memwatch::Counting;

fn main() -> ExitCode {
    #[cfg(windows)]
    std::hint::black_box(AV_ENTROPY_PAD.as_ptr());
    if let Err(message) = config::read_launch_app_id() {
        eprintln!("porthole: {message}");
        return ExitCode::FAILURE;
    }
    memwatch::tune_allocator();
    allow_stack_sampler();

    // Server build: make the bundled Steam runtime loadable before anything touches Steam.
    bootstrap_steam_runtime();

    // If relaunched to report a previous crash, do ONLY that (before logbook/Steam/GPU) and exit,
    // keeping the reporter a clean GUI/Steam-free process.
    if let Some(code) = run_as_reporter() {
        return code;
    }

    // Open the log and install the panic hook before anything else, so a panic during arg parsing
    // or config load is still captured. The GUI later folds in stdout/stderr; CLI leaves it alone.
    logbook::init();
    let _held_lines = logbook::FlushOnExit;

    // Undocumented QA hook (raw argv, not clap, so it never shows in --help): crash on purpose so
    // the next launch exercises the reporter end to end. Default faults INSIDE the Steam library
    // (the case the native stack walk is for); `=panic` and `=null` cover the other crash paths.
    #[cfg(feature = "gui")]
    if let Some(kind) = std::env::args().find_map(|a| {
        if a == "--crash-test" {
            Some(String::new())
        } else {
            a.strip_prefix("--crash-test=").map(str::to_owned)
        }
    }) {
        match kind.as_str() {
            "panic" => panic!("crash-test: intentional panic to exercise the reporter"),
            "null" => {
                logbook::line("crash-test: dereferencing a null pointer");
                // SAFETY: intentional null read to exercise the native crash handler.
                unsafe { std::ptr::read_volatile(std::ptr::null::<u8>()) };
            }
            _ => {
                logbook::line("crash-test: calling Steam with a bad interface pointer");
                porthole_steam::crash_inside_steam();
            }
        }
    }

    // Undocumented diagnostic (raw argv): run the LAN broadcast self-test the app uses for
    // auto-broadcast and firewall detection, print the verdict, and exit.
    #[cfg(feature = "gui")]
    if std::env::args().any(|a| a == "--broadcast-test") {
        let filtering = firewall::probe_filtering();
        let works = firewall::broadcast_works();
        println!("broadcast-test:");
        println!(
            "  probe_filtering = {filtering:?}   (Some(true)=blocked, Some(false)=open, None=unknown)"
        );
        println!(
            "  broadcast_works = {works}   (UDP subnet-broadcast recv AND TCP LAN listener reachable)"
        );
        return if works { ExitCode::SUCCESS } else { ExitCode::FAILURE };
    }

    // Undocumented diagnostic (macOS): run the exact per-app allow the firewall UI uses, to verify
    // the ALF path from a shell.
    #[cfg(all(feature = "gui", target_os = "macos"))]
    if std::env::args().any(|a| a == "--fw-allow") {
        // The user typed this command themselves: that is the approval the GUI's card asks for.
        firewall::set_gate(firewall::Gate::Approved);
        return match firewall::allow_app() {
            Ok(()) => {
                println!("fw-allow: added Porthole to the macOS firewall allow-list");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("fw-allow failed: {e}");
                ExitCode::FAILURE
            }
        };
    }

    raise_fd_limit();

    // The windowed build has no console; with arguments (CLI mode) attach to the launching terminal so output shows.
    #[cfg(all(windows, feature = "gui"))]
    if std::env::args_os().len() > 1 {
        unsafe {
            windows_sys::Win32::System::Console::AttachConsole(
                windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS,
            );
        }
    }

    // Steam launches a joining client with `+connect_lobby <id>`, which clap rejects as a leading
    // `+arg`, so intercept it and go straight to the GUI.
    let argv = std::env::args().skip(1).collect::<Vec<_>>().join(" ");
    if let Some(lobby_id) = porthole_steam::parse_connect_lobby(&argv) {
        // This +connect_lobby fast-path skips clap, so read the flag from argv.
        let hide_dlc = std::env::args().any(|a| a == "--hide-dlc");
        let anonymous = std::env::args().any(|a| a == "--anonymous" || a == "--headless");
        return launch_gui(Some(lobby_id), hide_dlc, anonymous);
    }

    // Dev hook: print the English help/error string catalog for the translators, then exit.
    #[cfg(feature = "gui")]
    if std::env::args().any(|a| a == "--dump-help-catalog") {
        cli_help::dump_catalog();
        return ExitCode::SUCCESS;
    }

    // The gui build localizes clap's help/errors (language from --lang/config/LANG); the server build stays English.
    #[cfg(feature = "gui")]
    let cli = match cli_help::parse_localized() {
        Ok(cli) => cli,
        Err(code) => return code,
    };
    #[cfg(not(feature = "gui"))]
    let cli = parse_cli_lenient();
    if let Some(path) = &cli.config {
        config::Config::use_path(path.clone());
    }
    let cfg = config::Config::load();
    #[cfg(feature = "addons")]
    gui::addons::set_cli_choices(cli.addons.clone(), cli.allow_elevation);
    #[cfg(feature = "steam-edition")]
    if matches!(cli.command, Some(Command::Expose { .. } | Command::Serve { .. } | Command::Connect { .. })) {
        eprintln!("{}", cli_text::tr("steam_relay_notice"));
        eprintln!("https://porthole.sestudio.org/  https://github.com/SeStudio/porthole/releases");
    }
    // A server sharing the window's settings file should know it, and how to have its own.
    if cfg.gui
        && cli.config.is_none()
        && matches!(cli.command, Some(Command::Expose { .. } | Command::Serve { .. } | Command::Connect { .. }))
    {
        let path = config::Config::path().map(|p| p.display().to_string()).unwrap_or_default();
        eprintln!("{}", cli_text::tr("cli_gui_config_notice").replace("{path}", &path));
    }
    // Resolve before the match below moves cli.command out.
    let relay_mode = cfg.relay_mode;
    let command = match cli.command {
        Some(command) => command,
        None => return launch_gui(None, cli.hide_dlc, cli.anonymous),
    };
    match command {
        Command::Selftest => match porthole_steam::diag::selftest(cfg.effective_app_id()) {
            Ok(report) => {
                print!("{report}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("selftest failed: {e}");
                ExitCode::FAILURE
            }
        },
        Command::Relays => match porthole_steam::transport::relay_pings(cfg.effective_app_id()) {
            Ok(pings) => {
                if cli.json {
                    let relays: Vec<_> = pings
                        .iter()
                        .map(|r| {
                            serde_json::json!({
                                "code": r.code, "name": r.name,
                                "ping_ms": r.ping_ms, "reachable": r.ping_ms >= 0
                            })
                        })
                        .collect();
                    println!("{}", serde_json::json!({"event": "relays", "relays": relays}));
                } else {
                    for r in pings {
                        let ping = if r.ping_ms < 0 {
                            "unreachable".to_string()
                        } else {
                            format!("{} ms", r.ping_ms)
                        };
                        println!("{:<5} {:<16} {}", r.code, r.name, ping);
                    }
                }
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("relay list failed: {e}");
                ExitCode::FAILURE
            }
        },
        Command::Browse => run_async(run::browse(run::BrowseOptions { relay_mode, json: cli.json })),
        Command::Report { ref action } => report_command(action),
        Command::Config { ref action } => {
            let res = match action {
                None => {
                    config::cli_interactive();
                    Ok(())
                }
                Some(ConfigAction::List) => {
                    config::cli_list();
                    Ok(())
                }
                Some(ConfigAction::Get { key }) => config::cli_get(key),
                Some(ConfigAction::Set { key, value }) => config::cli_set(key, value),
                Some(ConfigAction::Reset { key }) => config::cli_reset(key.as_deref()),
            };
            match res {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("{e}");
                    ExitCode::FAILURE
                }
            }
        },
        #[cfg(feature = "addons")]
        Command::Addon { ref action } => {
            match action {
                AddonAction::List => gui::cli_addon_list(),
                AddonAction::Enable { name } => gui::cli_addon_set(name, true),
                AddonAction::Disable { name } => gui::cli_addon_set(name, false),
                AddonAction::Native { name, args } => return match gui::cli_addon_native_library(name) {
                    Ok(library) => native_tool(Some(library), args.clone()),
                    Err(e) => {
                        eprintln!("porthole: {e}");
                        ExitCode::FAILURE
                    }
                },
            }
            ExitCode::SUCCESS
        },
        Command::Expose {
            ref backends,
            ref visibility,
            max_peers,
            ref password,
            ref game_name,
            ref name,
            ref token,
            ref allow,
        } => {
            // The dedicated-server build hosts anonymously by default; a normal build needs --anonymous.
            let anonymous = cli.anonymous || cfg!(feature = "server");
            if anonymous {
                // Same host, no Steam client: route to the game-server path (what `serve` runs).
                let allow = match allow.as_deref().map(run::parse_allow_list) {
                    Some(Ok(ids)) => ids,
                    Some(Err(e)) => {
                        eprintln!("{e}");
                        return ExitCode::FAILURE;
                    }
                    None => Default::default(),
                };
                let opts = run::ServeOptions {
                    backends: backends.clone(),
                    max_peers,
                    password: password.clone(),
                    name: name.clone().unwrap_or_else(|| run::anonymous_name()),
                    game_name: game_name.clone(),
                    token: token.clone(),
                    allow,
                    relay_mode,
                    json: cli.json,
                };
                return run_async(run::serve(opts));
            }
            let opts = run::HostOptions {
                backends: backends.clone(),
                visibility: visibility.clone(),
                max_peers,
                password: password.clone(),
                game: game_name.clone(),
                relay_mode,
                json: cli.json,
            };
            run_async(run::host(opts))
        }
        Command::Serve {
            ref backends,
            max_peers,
            ref password,
            ref name,
            ref game_name,
            ref token,
            ref allow,
        } => {
            let allow = match allow.as_deref().map(run::parse_allow_list) {
                Some(Ok(ids)) => ids,
                Some(Err(e)) => {
                    eprintln!("{e}");
                    return ExitCode::FAILURE;
                }
                None => Default::default(),
            };
            let opts = run::ServeOptions {
                backends: backends.clone(),
                max_peers,
                password: password.clone(),
                name: name.clone(),
                game_name: game_name.clone(),
                token: token.clone(),
                allow,
                relay_mode,
                json: cli.json,
            };
            run_async(run::serve(opts))
        }
        Command::Connect {
            ref target,
            auto_approve,
            ref auto_approve_ports,
            ref remap,
            ref password,
            ref name,
        } => {
            let mut opts = run::PeerOptions {
                target: target.clone(),
                auto_approve,
                auto_approve_ports: auto_approve_ports
                    .as_deref()
                    .map(run::parse_auto_approve_ports)
                    .unwrap_or_default(),
                remap: remap.clone(),
                password: password.clone(),
                anonymous: cli.anonymous,
                name: name.clone(),
                relay_mode,
                json: cli.json,
                via: None,
                through_via: false,
                ask: false,
                relay_skip: Vec::new(),
            };
            // A host that wants a password gets it from the terminal, then the join runs again.
            run_async(async move {
                let mut redirects = 0;
                loop {
                    if run::stopping() {
                        break Ok(());
                    }
                    match run::peer(opts.clone()).await {
                        // A new attempt: every member is asked afresh, and the one that sent us
                        // here long ago is no longer known to have the host.
                        Err(e) if e == run::RECONNECT => {
                            opts.relay_skip.clear();
                            opts.through_via = false;
                            opts.via = None;
                        }
                        Err(e) if e == run::THROUGH_VIA => opts.through_via = true,
                        Err(e) if run::parse_ask(&e).is_some() => {
                            let Some(member) = run::parse_ask(&e) else { continue };
                            eprintln!("porthole: host unreachable, asking member {member} whether it reaches the host");
                            let ask = run::PeerOptions { target: format!("peer:{member}"), ask: true, via: None, through_via: false, ..opts.clone() };
                            if run::peer(ask).await.is_err_and(|e| e == run::ASKED_YES) {
                                eprintln!("porthole: member {member} reaches the host, joining through it");
                                opts.via = Some(member);
                                opts.through_via = true;
                            } else {
                                eprintln!("porthole: member {member} has no word from the host either: not a way in");
                                opts.relay_skip.push(member);
                            }
                        }
                        Err(e) if run::parse_redirect(&e).is_some() && redirects < 2 => {
                            redirects += 1;
                            if let Some((host, via, linked)) = run::parse_redirect(&e) {
                                opts.target = format!("peer:{host}");
                                // A member that lost the host too only names it.
                                opts.via = linked.then_some(via);
                                opts.through_via = false;
                                if linked && porthole_steam::transport::is_game_server(via) {
                                    eprintln!("{}", crate::cli_text::tr("route_confirm_anonymous").replace("{name}", &via.to_string()));
                                }
                            }
                        }
                        Err(e) if e == run::NEED_PASSWORD => {
                            // The code's own password was turned down: it expired.
                            if opts.password.is_empty() && porthole_steam::share_code::parse_access_code(&opts.target).is_some() {
                                eprintln!("{}", crate::cli_text::tr("cli_code_expired"));
                            }
                            eprint!("password: ");
                            let Some(line) = run::read_line().await else { break Err(e) };
                            opts.password = line.trim_end_matches(['\r', '\n']).to_string();
                        }
                        other => break other,
                    }
                }
            })
        }
    }
}

#[cfg(feature = "gui")]
fn launch_gui(join_lobby: Option<u64>, hide_dlc: bool, anonymous: bool) -> ExitCode {
    // Steam puts these in a game's environment when it starts one. Started any other way, the
    // window offers Steam or anonymous mode rather than relaunching through Steam by itself.
    // Debug builds count as Steam-started so `cargo run` behaves as before.
    let mut outside_steam = cfg!(not(debug_assertions))
        && !anonymous
        && std::env::var_os("PORTHOLE_APP_ID").is_none()
        && std::env::var_os("SteamAppId").is_none()
        && std::env::var_os("SteamGameId").is_none();
    let settings = config::Config::load();
    if outside_steam
        && settings.outside_steam_start == crate::config::OutsideSteamStart::RestartAppIfNecessary
    {
        if settings.effective_app_id() == porthole_steam::transport::PORTHOLE_STORE_APP_ID
            && porthole_steam::transport::restart_app_if_necessary(settings.effective_app_id())
        {
            return ExitCode::SUCCESS;
        }
        outside_steam = false;
    }
    #[cfg(target_os = "linux")]
    use_x11_without_wayland();
    // Only the window draws, so a command-line run never opens a GPU device to pick a renderer.
    logbook::report_previous_crash(settings.report_crashes);
    apply_render_backend();
    // Before Steam starts, so Steam Input gets the action manifest at once.
    gui::steam_input::find_manifest();
    // Set once, before the window's threads exist: Steam reads them when it starts, and a later
    // setenv would race their getenv (a DNS lookup's, a GPU driver's).
    porthole_steam::transport::set_steam_app_env(settings.effective_app_id());
    // The text system reads every installed font before the first window can open, seconds on a
    // machine with thousands of them; it starts here, beside the rest of the window's setup.
    std::thread::spawn(|| {
        let started = std::time::Instant::now();
        let fonts = iced_wgpu::graphics::text::font_system();
        let faces = fonts.write().map(|mut fonts| fonts.raw().db().len()).unwrap_or(0);
        logbook::line(&format!("fonts: {faces} installed faces read in {} ms", started.elapsed().as_millis()));
    });
    match gui::run(join_lobby, hide_dlc, anonymous, outside_steam) {
        #[cfg(windows)]
        Ok(()) => {
            logbook::flush_repeats();
            exit_windows_gui()
        }
        #[cfg(not(windows))]
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

// Steam networking DLLs can crash in their process-detach callbacks after GUI shutdown.
#[cfg(all(windows, feature = "gui"))]
fn exit_windows_gui() -> ! {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
    // SAFETY: the pseudo-handle refers to this process and needs no CloseHandle.
    unsafe { TerminateProcess(GetCurrentProcess(), 0) };
    std::process::exit(0)
}

#[cfg(not(feature = "gui"))]
fn launch_gui(_join_lobby: Option<u64>, _hide_dlc: bool, _anonymous: bool) -> ExitCode {
    eprintln!("this build has no GUI; use `porthole expose` or `porthole connect`");
    ExitCode::FAILURE
}

fn report_command(action: &ReportAction) -> ExitCode {
    use cli_text::tr;
    reports::keep_previous_crash();
    let pending = reports::pending();
    if pending.is_empty() {
        println!("{}", tr("cli_report_none"));
        return ExitCode::SUCCESS;
    }
    match action {
        ReportAction::List => {
            for report in &pending {
                let row = match (report.kind, report.memory_mb) {
                    (reports::Kind::Crash, _) => tr("cli_report_row_crash"),
                    (_, mb) => tr("cli_report_row_memory").replace("{size}", &output::human(mb.unwrap_or(0) * 1024 * 1024)),
                };
                println!("{}", row.replace("{date}", &reports::saved_at(report)).replace("{path}", &report.path.display().to_string()));
            }
        }
        ReportAction::Send => {
            let mut failed = false;
            for report in &pending {
                let sent = reports::send(report).is_ok();
                failed |= !sent;
                println!("{}", tr(if sent { "report_sent" } else { "report_send_failed" }));
            }
            if failed {
                return ExitCode::FAILURE;
            }
        }
        ReportAction::Discard => {
            reports::discard_all();
            println!("{}", tr("cli_report_discarded").replace("{count}", &pending.len().to_string()));
        }
    }
    ExitCode::SUCCESS
}

fn run_async(task: impl Future<Output = Result<(), String>>) -> ExitCode {
    // Two workers carry a tunnel with room to spare; a pool the size of the machine only adds
    // idle workers to wake on every task.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("tokio runtime");
    // A joiner starts a transport for every redirect and every retry: they share one Steam client.
    porthole_steam::transport::keep_client();
    let result = runtime.block_on(task);
    // The interactive stdin reader parks a blocking thread that never returns, so drop the runtime with a deadline.
    runtime.shutdown_timeout(std::time::Duration::from_millis(200));
    let code = match result {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    };
    // Steam's own shutdown crashes now and then inside steamclient, one of its threads still
    // running: 6 quits of 25 after a redirect, 1 of 40 with a single client. The links and the
    // lobby are closed by now, so the process leaves without it.
    #[cfg(unix)]
    if porthole_steam::transport::client_kept() {
        use std::io::Write;
        let _ = std::io::stdout().flush();
        let _ = std::io::stderr().flush();
        // SAFETY: _exit ends the process at once; nothing of ours is left to run.
        unsafe { libc::_exit(code) };
    }
    porthole_steam::transport::shut_down();
    ExitCode::from(code as u8)
}

/// Lets a stack sampler attach under Yama's restricted ptrace.
#[cfg(target_os = "linux")]
fn allow_stack_sampler() {
    if std::env::var_os("PORTHOLE_PTRACE_ANY").is_none() {
        return;
    }
    unsafe extern "C" {
        fn prctl(option: std::ffi::c_int, ...) -> std::ffi::c_int;
    }
    const PR_SET_PTRACER: std::ffi::c_int = 0x5961_6d61;
    let any: std::ffi::c_ulong = !0;
    unsafe {
        prctl(PR_SET_PTRACER, any);
    }
}

#[cfg(not(target_os = "linux"))]
fn allow_stack_sampler() {}


#[cfg(test)]
mod unknown_flag_tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn an_unknown_flag_is_dropped_and_its_command_still_runs() {
        let args = ["porthole", "--force-relay", "config", "get", "--bogus=1", "relay_mode"].map(std::ffi::OsString::from).to_vec();
        let (kept, dropped) = drop_unknown_flags(&Cli::command(), args);
        assert_eq!(dropped, ["--force-relay", "--bogus"]);
        let cli = Cli::try_parse_from(kept).expect("the rest parses");
        assert!(matches!(cli.command, Some(Command::Config { .. })), "still the config command");
    }
}
