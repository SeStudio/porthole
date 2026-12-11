use std::path::PathBuf;
use std::{env, fs};

/// Static-link the MinGW C++/pthread runtime so the Windows (gnu) binary needs no libstdc++-6.dll
/// etc. at load time. Stages a dir with ONLY the static archives (`.a`, never the `.dll.a` import
/// libs) and puts it on the link search path ahead of the sysroot, so `-lstdc++`/`-lwinpthread`/
/// `-lgcc` resolve statically. Falls back to a warning if an archive is missing (then the exe would
/// need the DLLs beside it).
pub fn static_link_gnu_runtime() {
    let staging = PathBuf::from(env::var("OUT_DIR").unwrap()).join("static-gnu-runtime");
    let _ = fs::create_dir_all(&staging);

    // Resolve each STATIC archive through the cross compiler (`g++ -print-file-name`, since g++ knows
    // libstdc++/libwinpthread and gcc may not), so nothing is tied to a specific sysroot layout.
    // Stage only the `.a` (never the `.dll.a` import libs) into a dir put on the link search path
    // ahead of the sysroot, so -lstdc++/-lwinpthread/-lgcc resolve against the static archive.
    let mut have_stdcxx = false;
    for name in ["libstdc++.a", "libwinpthread.a", "libgcc.a", "libgcc_eh.a"] {
        let src = ["x86_64-w64-mingw32-g++", "x86_64-w64-mingw32-gcc"]
            .iter()
            .find_map(|cc| {
                let out = std::process::Command::new(cc)
                    .arg(format!("-print-file-name={name}"))
                    .output()
                    .ok()?;
                let p = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim().to_string());
                p.is_file().then_some(p)
            });
        if let Some(src) = src {
            if fs::copy(&src, staging.join(name)).is_ok() {
                println!("cargo:rerun-if-changed={}", src.display());
                have_stdcxx |= name == "libstdc++.a";
            }
        }
    }
    // Only redirect the search path if the critical archive is staged; otherwise leave the build to
    // the (dynamic) sysroot libs rather than half-redirecting into a broken link.
    if have_stdcxx {
        println!("cargo:rustc-link-search=native={}", staging.display());
    } else {
        println!(
            "cargo:warning=libstdc++.a not found via the cross g++; the Windows addons build may need libstdc++-6.dll beside it"
        );
    }
}
