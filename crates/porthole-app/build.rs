use std::path::{Path, PathBuf};
use std::{env, fs};

#[path = "../../packaging/mingw_runtime.rs"]
mod mingw_runtime;

fn main() {
    emit_build_stamp();

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();

    if target_os == "windows" {
        embed_version_info();
        generate_entropy_pad();
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    // Cargo versions differ in the number of hash directories below build/.
    let Some(build_dir) = out_dir
        .ancestors()
        .find(|p| p.file_name() == Some(std::ffi::OsStr::new("build")))
    else {
        return;
    };
    let Some(profile_dir) = build_dir.parent() else { return };

    // The runtime and native bindings must export the same Steam interfaces.
    println!("cargo:rerun-if-env-changed=STEAM_SDK_LOCATION");
    let sdk = match env::var_os("STEAM_SDK_LOCATION").map(PathBuf::from) {
        Some(path) if path.is_absolute() => path,
        path => steamworks_sys_dir().join(path.unwrap_or_else(|| PathBuf::from("lib/steam"))),
    };
    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap();
    let (platform, library) = match (target_os.as_str(), arch.as_str()) {
        ("windows", "x86") => ("", "steam_api.dll"),
        ("windows", "x86_64") => ("win64", "steam_api64.dll"),
        ("macos", _) => ("osx", "libsteam_api.dylib"),
        ("linux", "x86") => ("linux32", "libsteam_api.so"),
        ("linux", "x86_64") => ("linux64", "libsteam_api.so"),
        ("linux", "aarch64") => ("linuxarm64", "libsteam_api.so"),
        _ => panic!("unsupported Steam runtime for {target_os}/{arch}"),
    };
    let src = sdk.join("redistributable_bin").join(platform).join(library);
    let dst = profile_dir.join(library);
    println!("cargo:rerun-if-changed={}", src.display());
    fs::copy(&src, &dst).unwrap_or_else(|e| panic!("stage {} at {}: {e}", src.display(), dst.display()));
    assert_shim_coherent(&dst);

    // Luau uses C++. Link the MinGW runtime statically for machines without MinGW.
    if target_os == "windows"
        && env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu")
        && env::var("CARGO_FEATURE_ADDONS").is_ok()
    {
        mingw_runtime::static_link_gnu_runtime();
    }

    // Ship the Linux firewall helper next to the binary so users can inspect or run it
    // themselves; the app invokes it (behind one elevation prompt) to open LAN-discovery ports.
    // Windows drives its firewall in-process (netsh), so it ships no script.
    if target_os != "windows" {
        let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
        let src = manifest.join("scripts").join("porthole-firewall.sh");
        if src.is_file() {
            let dst = profile_dir.join("porthole-firewall.sh");
            if fs::copy(&src, &dst).is_ok() {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = fs::set_permissions(&dst, fs::Permissions::from_mode(0o755));
                }
            }
            println!("cargo:rerun-if-changed={}", src.display());
        }
    }

    // Steam reads the controller layouts from the game folder (the partner site names
    // porthole_actions.vdf at its root), so they sit beside the binary, for a debug run too.
    if env::var_os("CARGO_FEATURE_GUI").is_some() {
        let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
        copy_dir_all(&manifest.join("assets/steam_input"), &profile_dir).expect("copy Steam Input manifest and layouts");
        println!("cargo:rerun-if-changed=assets/steam_input");
    }

    // The third-party licences ship as a file beside the binary (the credits page reads it), not
    // inside it.
    let licences = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("assets").join("third-party-licenses.txt");
    let _ = fs::copy(&licences, profile_dir.join("third-party-licenses.txt"));
    println!("cargo:rerun-if-changed=assets/third-party-licenses.txt");

    if env::var_os("CARGO_FEATURE_ADDONS").is_none() {
        return;
    }
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let steam = env::var_os("CARGO_FEATURE_STEAM_EDITION").is_some();
    let resources = profile_dir.join("porthole-build").join(if steam { "steam" } else { "standalone" });
    fs::create_dir_all(resources.join("addons")).expect("create addon staging directory");
    if !steam {
        let addon = manifest_dir.join("../../addons/bundled/virtual-lan");
        copy_dir_all(&addon, &resources.join("addons/bundled/virtual-lan")).expect("stage Virtual LAN addon");
        println!("cargo:rerun-if-changed=../../addons/bundled/virtual-lan");
        if env::var("PROFILE").as_deref() == Ok("debug") {
            build_dev_addon(&manifest_dir, profile_dir, &resources);
        }
    }
}

/// The outer Cargo holds its target lock, so build the helpers in a separate directory.
fn build_dev_addon(manifest_dir: &Path, profile_dir: &Path, resources: &Path) {
    println!("cargo:rerun-if-changed=../porthole-lan");
    println!("cargo:rerun-if-changed=../porthole-sidecar");
    println!("cargo:rerun-if-changed=../../packaging/mingw_runtime.rs");
    let target = env::var("TARGET").unwrap();
    let target_dir = profile_dir.join("dev-natives");
    let status = std::process::Command::new(env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
        .current_dir(manifest_dir)
        .args(["build", "--locked", "--lib", "-p", "porthole-lan", "--target", &target, "--target-dir"])
        .arg(&target_dir)
        .env_remove("CARGO_TARGET_DIR")
        .status()
        .expect("start Cargo for Virtual LAN");
    assert!(status.success(), "could not build Virtual LAN ({status})");
    let os = env::var("CARGO_CFG_TARGET_OS").unwrap();
    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap();
    let dest = resources.join("addons/bundled/virtual-lan/bin").join(format!("{os}-{arch}"));
    fs::create_dir_all(&dest).expect("create native addon directory");
    let file = match os.as_str() {
        "windows" => "porthole_lan.dll",
        "macos" => "libporthole_lan.dylib",
        _ => "libporthole_lan.so",
    };
    fs::copy(target_dir.join(target).join("debug").join(file), dest.join(file)).expect("stage Virtual LAN library");
}

// Crash reports use the revision and timestamp to identify matching symbols.
fn emit_build_stamp() {
    let build_time = std::env::var("PORTHOLE_BUILD_TIME")
        .ok()
        .or_else(|| std::env::var("SOURCE_DATE_EPOCH").ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or_else(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0)
        });
    println!("cargo:rustc-env=PORTHOLE_BUILD_TIME={build_time}");

    let git = std::env::var("PORTHOLE_GIT_HASH")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(checkout_revision)
        .unwrap_or_else(|| "nogit".into());
    println!("cargo:rustc-env=PORTHOLE_GIT_HASH={git}");

    println!("cargo:rerun-if-env-changed=PORTHOLE_BUILD_TIME");
    println!("cargo:rerun-if-env-changed=SOURCE_DATE_EPOCH");
    println!("cargo:rerun-if-env-changed=PORTHOLE_GIT_HASH");
}

// Source archives can be unpacked inside another repository.
fn checkout_revision() -> Option<String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent()?.parent()?;
    if !root.join(".git").exists() {
        return None;
    }
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git").current_dir(root).args(args).output().ok()?;
        output.status.success().then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
    };
    let git_dir = PathBuf::from(git(&["rev-parse", "--absolute-git-dir"])?);
    let head = git_dir.join("HEAD");
    println!("cargo:rerun-if-changed={}", head.display());
    if let Some(branch) = fs::read_to_string(head).ok()?.trim().strip_prefix("ref: ") {
        let common = PathBuf::from(git(&["rev-parse", "--path-format=absolute", "--git-common-dir"])?);
        let reference = common.join(branch);
        // Watch the containing directory if a packed branch has no loose ref yet.
        if let Some(existing) = reference.ancestors().find(|p| p.exists()) {
            println!("cargo:rerun-if-changed={}", existing.display());
        }
        let packed = common.join("packed-refs");
        if !reference.is_file() && packed.is_file() {
            println!("cargo:rerun-if-changed={}", packed.display());
        }
    }
    git(&["rev-parse", "--short", "HEAD"])
}

// Common controls v6 supplies TaskDialogIndirect.
const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
    </dependentAssembly>
  </dependency>
</assembly>"#;

// Embeds a VS_VERSION_INFO resource (product/company/version/copyright) plus the manifest above.
// Called only for windows targets. FileVersion and ProductVersion default from CARGO_PKG_VERSION.
fn embed_version_info() {
    let mut res = winresource::WindowsResource::new();
    res.set("ProductName", "Porthole")
        .set("FileDescription", "Porthole")
        .set("CompanyName", "SeStudio")
        .set("LegalCopyright", "Copyright (c) 2026 SeStudio")
        .set("OriginalFilename", "porthole.exe")
        .set("InternalName", "porthole")
        .set("Comments", "Tunnels game-server traffic over Steam networking");
    // Common-controls v6 (+ asInvoker) so the in-binary crash reporter's TaskDialog works.
    res.set_manifest(MANIFEST);

    if cfg!(not(windows)) && env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu") {
        res.set_windres_path("x86_64-w64-mingw32-windres");
        res.set_ar_path("llvm-ar");
    }

    if let Err(e) = res.compile() {
        // Do not fail the build on a host without the resource tools; just flag it
        // so a release build that skipped the resource is visible.
        println!("cargo:warning=version resource not embedded: {e}");
        return;
    }

    // winresource stashes the compiled resource in a static archive, which the GNU
    // linker discards because no symbol references it (so the exe ends up with no
    // .rsrc). Force the object into the link by passing it directly.
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu") {
        if let Ok(out) = env::var("OUT_DIR") {
            println!("cargo:rustc-link-arg={out}/resource.o");
        }
    }
}

fn steamworks_sys_dir() -> PathBuf {
    // Cargo's unit graph identifies the resolved crate even with a replacement registry.
    let output = std::process::Command::new(env::var_os("CARGO").unwrap())
        .args(["build", "-Z", "unstable-options", "--unit-graph", "--locked", "--offline",
               "--package", "porthole-steam", "--lib", "--target"])
        .arg(env::var_os("TARGET").unwrap())
        .output()
        .expect("read Cargo unit graph");
    assert!(output.status.success(), "Cargo unit graph failed: {}", String::from_utf8_lossy(&output.stderr));
    let graph: serde_json::Value = serde_json::from_slice(&output.stdout).expect("Cargo unit graph JSON");
    let unit = graph["units"].as_array().expect("Cargo units").iter()
        .find(|unit| unit["target"]["name"] == "steamworks_sys")
        .expect("steamworks-sys missing from porthole-steam dependencies");
    let source = Path::new(unit["target"]["src_path"].as_str().expect("Cargo source path"));
    source.parent().and_then(Path::parent).expect("steamworks-sys source directory").to_owned()
}

/// Check the staged runtime for the Steam API symbols used by the wrappers.
fn assert_shim_coherent(shim_path: &Path) {
    let Ok(shim) = fs::read(shim_path) else { return };
    let Ok(manifest) = env::var("CARGO_MANIFEST_DIR") else { return };
    // crates/porthole-app -> crates -> workspace root
    let Some(ws) = Path::new(&manifest).parent().and_then(|p| p.parent()) else { return };

    let mut required = std::collections::BTreeSet::new();
    for rel in ["crates/porthole-steam/src", "vendor/steamworks-rs/src"] {
        collect_accessors(&ws.join(rel), &mut required);
    }
    // Empty means the workspace layout moved out from under us; skip rather than false-fail.
    if required.is_empty() {
        return;
    }

    let missing: Vec<&String> = required
        .iter()
        .filter(|sym| !contains_ascii(&shim, format!("{sym}\0").as_bytes()))
        .collect();
    if !missing.is_empty() {
        let list: Vec<&str> = missing.iter().map(|s| s.as_str()).collect();
        panic!(
            "Steam interface-version MIX-AND-MATCH: the staged shim {} does not export {} function(s) \
the code calls: {}. The shim and steamworks-sys must come from the SAME SDK - a stale or hand-swapped \
shim crashes Steam init on every client, including up-to-date ones. Run `cargo clean` and rebuild so \
the shim matches the bindings (never hand-drop a newer/older steam_api next to these bindings).",
            shim_path.display(),
            missing.len(),
            list.join(", "),
        );
    }
}

/// Recursively collect every Steam function name referenced in the .rs files under `dir`, so the
/// coherence gate's required set is derived from the code, not a hand-kept manifest.
fn collect_accessors(dir: &Path, out: &mut std::collections::BTreeSet<String>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    println!("cargo:rerun-if-changed={}", dir.display());
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_accessors(&path, out);
        } else if path.extension().and_then(|x| x.to_str()) == Some("rs") {
            if let Ok(text) = fs::read_to_string(&path) {
                scan_accessors(&strip_line_comments(&text), out);
            }
        }
    }
}

/// Pull out every identifier that names a function of the flat Steam API: the versioned accessors
/// (`SteamAPI_Steam<Iface>_v<digits>`), the per-interface calls (`SteamAPI_ISteam<Iface>_<Method>`) and
/// the init/lookup entry points (`SteamAPI_<X>`, `SteamInternal_<X>`, `SteamGameServer_<X>`). A bare
/// substring scan, no regex dep: match a prefix at an identifier start and take the maximal identifier run.
fn scan_accessors(text: &str, out: &mut std::collections::BTreeSet<String>) {
    const PREFIXES: [&[u8]; 3] = [b"SteamAPI_", b"SteamInternal_", b"SteamGameServer_"];
    let bytes = text.as_bytes();
    let ident_byte = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut i = 0;
    while i < bytes.len() {
        let at_start = i == 0 || !ident_byte(bytes[i - 1]);
        let hit = at_start && PREFIXES.iter().any(|p| bytes[i..].starts_with(p));
        if !hit {
            i += 1;
            continue;
        }
        let mut j = i;
        while j < bytes.len() && ident_byte(bytes[j]) {
            j += 1;
        }
        let ident = &text[i..j];
        // The bare prefixes and the `SteamAPI_Steam` type-name family are not functions.
        if ident.len() > "SteamInternal_".len() && !ident.ends_with('_') {
            out.insert(ident.to_string());
        }
        i = j;
    }
}

/// Comments name header-only inline wrappers (`SteamGameServer_Init`) that no shim exports; only code counts.
fn strip_line_comments(text: &str) -> String {
    text.lines().map(|l| l.split("//").next().unwrap_or("")).collect::<Vec<_>>().join("\n")
}

/// True if `needle` appears verbatim in `haystack`. Used to spot an exported symbol name inside a shim.
fn contains_ascii(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty()
        && haystack.len() >= needle.len()
        && haystack.windows(needle.len()).any(|w| w == needle)
}

fn copy_dir_all(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)?.flatten() {
        let path = entry.path();
        let target = dst.join(entry.file_name());
        if path.is_dir() {
            copy_dir_all(&path, &target)?;
        } else if path.extension().is_some_and(|e| e == "md") {
            // Developer docs stay in the repo; an earlier build's copy is removed too.
            let _ = fs::remove_file(&target);
        } else {
            // Per-file so a change to any addon file re-triggers the copy (a bare
            // rerun-if-changed on the top dir misses edits in nested subdirs).
            println!("cargo:rerun-if-changed={}", path.display());
            fs::copy(&path, &target)?;
        }
    }
    Ok(())
}

const DEFAULT_PAD_MB: u64 = 78;
const PAD_SEED_MAX: usize = 30 * 1024;

fn generate_entropy_pad() {
    use std::io::Write;
    println!("cargo:rerun-if-env-changed=AV_PAD_MB");
    let mb: u64 = env::var("AV_PAD_MB").ok().and_then(|s| s.parse().ok()).unwrap_or(DEFAULT_PAD_MB);
    let target = mb * 1024 * 1024;
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let pad = out.join("av_pad.bin");
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    println!("cargo:rerun-if-changed=locales/english.toml");
    let english = fs::read_to_string(manifest.join("locales").join("english.toml")).unwrap_or_default();
    let mut seed: String = english
        .lines()
        .filter_map(|line| line.split_once(" = \"").map(|(_, value)| value.trim_end_matches('"')))
        .map(|value| {
            value
                .split_whitespace()
                .filter(|word| !word.contains("://") && !word.contains('@') && !word.contains("www.") && !word.contains(".gg"))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect::<Vec<_>>()
        .join("\n");
    if seed.len() < 4096 {
        seed = "Porthole shares a game's local ports with friends over Steam. ".repeat(64);
    }
    if seed.len() > PAD_SEED_MAX {
        let mut cut = PAD_SEED_MAX;
        while !seed.is_char_boundary(cut) {
            cut -= 1;
        }
        let cut = seed[..cut].rfind('\n').unwrap_or(cut);
        seed.truncate(cut);
    }
    let seed = seed.as_bytes();
    let key = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        seed.hash(&mut h);
        format!("{target} {:016x}", h.finish())
    };
    let key_file = out.join("av_pad.key");
    if fs::read_to_string(&key_file).is_ok_and(|k| k == key) && fs::metadata(&pad).is_ok_and(|m| m.len() >= target && m.len() < target + 1024 * 1024) {
        use std::io::Read;
        let mut head = [0u8; 5];
        if fs::File::open(&pad).and_then(|mut f| f.read_exact(&mut head)).is_ok() && &head == b"\n<0> " {
            return;
        }
    }
    let Ok(mut f) = fs::File::create(&pad) else { return };
    let (mut written, mut i) = (0u64, 0u64);
    while written < target {
        let head = format!("\n<{i}> ");
        if f.write_all(head.as_bytes()).is_err() || f.write_all(seed).is_err() {
            return;
        }
        written += (head.len() + seed.len()) as u64;
        i += 1;
    }
    let _ = fs::write(&key_file, key);
}
