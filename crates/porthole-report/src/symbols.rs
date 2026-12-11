//! Resolves <module>+0xRVA frames against a Breakpad .sym shipped next to the reporter, so no
//! dev-side symbol archive is kept. Best-effort. The exe ships under several names (porthole.exe,
//! porthole-gnu.exe, porthole), each with its own <stem>.sym picked by the frame's module name.

use std::collections::HashMap;

struct LineRec {
    addr: u64,
    size: u64,
    line: u32,
    file: u32,
}

struct Func {
    addr: u64,
    size: u64,
    name: String,
    lines: Vec<LineRec>,
}

pub struct Symbols {
    files: HashMap<u32, String>,
    funcs: Vec<Func>,           // sorted by addr
    publics: Vec<(u64, String)>, // sorted by addr, fallback for gaps
}

impl Symbols {
    pub fn parse(text: &str) -> Symbols {
        let mut files = HashMap::new();
        let mut funcs: Vec<Func> = Vec::new();
        let mut publics: Vec<(u64, String)> = Vec::new();
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("FILE ") {
                // FILE <id> <path>
                if let Some((id, path)) = rest.split_once(' ') {
                    if let Ok(id) = id.parse::<u32>() {
                        files.insert(id, path.to_string());
                    }
                }
            } else if let Some(rest) = line.strip_prefix("FUNC ") {
                // FUNC [m] <addr> <size> <param> <name>
                let rest = rest.strip_prefix("m ").unwrap_or(rest);
                let mut it = rest.splitn(4, ' ');
                if let (Some(a), Some(s), Some(_p), Some(name)) =
                    (it.next(), it.next(), it.next(), it.next())
                {
                    if let (Ok(addr), Ok(size)) =
                        (u64::from_str_radix(a, 16), u64::from_str_radix(s, 16))
                    {
                        funcs.push(Func { addr, size, name: name.to_string(), lines: Vec::new() });
                    }
                }
            } else if let Some(rest) = line.strip_prefix("PUBLIC ") {
                // PUBLIC [m] <addr> <param> <name>
                let rest = rest.strip_prefix("m ").unwrap_or(rest);
                let mut it = rest.splitn(3, ' ');
                if let (Some(a), Some(_p), Some(name)) = (it.next(), it.next(), it.next()) {
                    if let Ok(addr) = u64::from_str_radix(a, 16) {
                        publics.push((addr, name.to_string()));
                    }
                }
            } else if line
                .as_bytes()
                .first()
                .is_some_and(|b| b.is_ascii_hexdigit())
            {
                // A line record for the current FUNC: <addr> <size> <line> <file_id>
                // (addr/size hex, line/file decimal). Ignored if it precedes any FUNC.
                if let Some(func) = funcs.last_mut() {
                    let mut it = line.split(' ');
                    if let (Some(a), Some(s), Some(l), Some(f)) =
                        (it.next(), it.next(), it.next(), it.next())
                    {
                        if let (Ok(addr), Ok(size), Ok(ln), Ok(file)) = (
                            u64::from_str_radix(a, 16),
                            u64::from_str_radix(s, 16),
                            l.parse::<u32>(),
                            f.parse::<u32>(),
                        ) {
                            func.lines.push(LineRec { addr, size, line: ln, file });
                        }
                    }
                }
            }
            // MODULE / INFO / STACK / INLINE / INLINE_ORIGIN: not needed here.
        }
        funcs.sort_by_key(|f| f.addr);
        publics.sort_by_key(|p| p.0);
        Symbols { files, funcs, publics }
    }

    pub fn resolve(&self, rva: u64) -> Option<String> {
        // The last FUNC whose start is <= rva, if it also contains rva.
        let i = self.funcs.partition_point(|f| f.addr <= rva);
        if i > 0 {
            let f = &self.funcs[i - 1];
            if rva < f.addr.saturating_add(f.size) {
                // dump_syms names an unresolved function `<unknown in MODULE>` (common for
                // MinGW/DWARF glue). Leave the raw frame, and do NOT fall through to a PUBLIC -
                // that would mis-attribute the address to a neighbouring symbol.
                if is_placeholder(&f.name) {
                    return None;
                }
                let li = f.lines.partition_point(|l| l.addr <= rva);
                if li > 0 {
                    let l = &f.lines[li - 1];
                    if rva < l.addr.saturating_add(l.size) {
                        let file = self.files.get(&l.file).map(|p| basename(p)).unwrap_or("?");
                        return Some(format!("{} ({}:{})", f.name, file, l.line));
                    }
                }
                return Some(f.name.clone());
            }
        }
        let p = self.publics.partition_point(|p| p.0 <= rva);
        (p > 0).then(|| self.publics[p - 1].1.clone()).filter(|name| !is_placeholder(name))
    }
}

/// Match the exact `<unknown in ` prefix, not just `<`: dump_syms names an unresolved symbol
/// `<unknown in MODULE>`, but a genuine Rust symbol can start with `<` (a trait impl).
fn is_placeholder(name: &str) -> bool {
    name.starts_with("<unknown in ")
}

fn basename(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

pub fn annotate_log(raw: Vec<u8>) -> Vec<u8> {
    // Cheap early-out: no "+0x" frame markers (a pure Rust-panic log) means nothing to resolve.
    if !raw.windows(3).any(|w| w == b"+0x") {
        return raw;
    }
    let text = match String::from_utf8(raw) {
        Ok(t) => t,
        Err(e) => return e.into_bytes(),
    };
    // Load each module's .sym at most once; a cached None ("no symbols for this module") avoids
    // re-stating the disk per frame.
    let mut cache: HashMap<String, Option<Symbols>> = HashMap::new();
    let mut out = String::with_capacity(text.len() + 512);
    for line in text.lines() {
        out.push_str(line);
        if let Some((module, rva)) = frame_module_rva(line) {
            let syms = cache.entry(module.to_string()).or_insert_with(|| load_beside_exe(module));
            if let Some(sym) = syms.as_ref().and_then(|s| s.resolve(rva)) {
                out.push_str("  ->  ");
                out.push_str(&sym);
            }
        }
        out.push('\n');
    }
    out.into_bytes()
}

fn frame_module_rva(line: &str) -> Option<(&str, u64)> {
    let at = line.find("+0x")?;
    let before = &line[..at];
    let start = before.rfind(char::is_whitespace).map_or(0, |i| i + 1);
    let module = &before[start..];
    if !module.starts_with("porthole") {
        return None;
    }
    let hex: String = line[at + 3..].chars().take_while(|c| c.is_ascii_hexdigit()).collect();
    Some((module, u64::from_str_radix(&hex, 16).ok()?))
}

fn sym_filename(module: &str) -> String {
    let stem = if module.len() > 4 && module[module.len() - 4..].eq_ignore_ascii_case(".exe") {
        &module[..module.len() - 4]
    } else {
        module
    };
    format!("{stem}.sym")
}

fn load_beside_exe(module: &str) -> Option<Symbols> {
    // Through a link (the macOS depot starts Porthole through one), the .sym files sit by the target.
    let exe = std::env::current_exe().ok()?;
    let exe = exe.canonicalize().unwrap_or(exe);
    let exe_dir = exe.parent()?.to_path_buf();
    let plain = sym_filename(module);
    // A universal macOS binary ships one .sym per slice (porthole.<arch>.sym), since the slices
    // have different addresses; prefer this process's arch (std::env::consts::ARCH), else the plain
    // name (single-arch builds ship just porthole.sym).
    let arch_named = plain
        .strip_suffix(".sym")
        .map(|stem| format!("{stem}.{}.sym", std::env::consts::ARCH));
    let names: Vec<String> = arch_named.into_iter().chain(std::iter::once(plain)).collect();
    // Also look in a macOS .app's sibling Contents/Resources (current_exe is Contents/MacOS/porthole,
    // so Resources is ../Resources); on other platforms that path just does not exist.
    let mut dirs = vec![exe_dir.clone()];
    if let Some(parent) = exe_dir.parent() {
        dirs.push(parent.join("Resources"));
    }
    for dir in &dirs {
        for name in &names {
            if let Ok(text) = std::fs::read_to_string(dir.join(name)) {
                return Some(Symbols::parse(&text));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
MODULE windows x86_64 ABC porthole.pdb
FILE 22 /rustc/hash/library/std/src/sys/io/error/windows.rs
FUNC 78e0 1c5 0 std::sys::io::error::windows::decode_error_kind()
78e0 31 19 22
7911 3 94 22
FUNC m 1030 37 0 core::ptr::drop_glue<alloc::string::String>()
1030 37 5 22
PUBLIC 1000 0 __rustc::__rust_dealloc
PUBLIC 7df940 0 main
";

    #[test]
    fn resolves_func_with_file_and_line() {
        let s = Symbols::parse(SAMPLE);
        assert_eq!(
            s.resolve(0x78e0).as_deref(),
            Some("std::sys::io::error::windows::decode_error_kind() (windows.rs:19)")
        );
        assert_eq!(
            s.resolve(0x7912).as_deref(),
            Some("std::sys::io::error::windows::decode_error_kind() (windows.rs:94)")
        );
        assert_eq!(
            s.resolve(0x1040).as_deref(),
            Some("core::ptr::drop_glue<alloc::string::String>() (windows.rs:5)")
        );
    }

    #[test]
    fn falls_back_to_public_in_a_gap() {
        let s = Symbols::parse(SAMPLE);
        assert_eq!(s.resolve(0x800000).as_deref(), Some("main"));
        assert_eq!(s.resolve(0x10), None);
    }

    #[test]
    fn parses_frame_module_rva() {
        assert_eq!(frame_module_rva("    porthole.exe+0x78e0"), Some(("porthole.exe", 0x78e0)));
        assert_eq!(
            frame_module_rva("    porthole-gnu.exe+0x8FEAC0"),
            Some(("porthole-gnu.exe", 0x8feac0))
        );
        assert_eq!(frame_module_rva("  porthole+0x5e3d50"), Some(("porthole", 0x5e3d50)));
        assert_eq!(frame_module_rva("    steam_api64.dll+0x19F0"), None);
        assert_eq!(frame_module_rva("    KERNEL32.DLL+0x17034"), None);
        assert_eq!(frame_module_rva("    nvoglv64.dll+0x1234"), None);
        assert_eq!(frame_module_rva("no frame here"), None);
    }

    #[test]
    fn placeholder_names_are_unresolved_not_misattributed() {
        let s = Symbols::parse(
            "MODULE windows x86_64 ABC porthole.exe\n\
             PUBLIC 7d1000 0 real_symbol_below\n\
             FUNC 7d1280 46 0 <unknown in porthole.exe>\n",
        );
        assert_eq!(s.resolve(0x7d12bd), None);
        assert_eq!(s.resolve(0x7d1000).as_deref(), Some("real_symbol_below"));
    }

    #[test]
    fn maps_module_to_sym_file() {
        assert_eq!(sym_filename("porthole.exe"), "porthole.sym");
        assert_eq!(sym_filename("porthole-gnu.exe"), "porthole-gnu.sym");
        assert_eq!(sym_filename("porthole"), "porthole.sym");
        assert_eq!(sym_filename("porthole-gnu"), "porthole-gnu.sym");
    }

    #[test]
    fn annotate_is_noop_without_symbols() {
        let log = b"line one\n    porthole.exe+0x78e0\n".to_vec();
        assert_eq!(annotate_log(log.clone()), log);
    }

    #[test]
    fn annotates_renamed_module_against_its_sym() {
        let dir = std::env::current_exe().unwrap().parent().unwrap().to_path_buf();
        let sym = dir.join("porthole-gnu.sym");
        std::fs::write(&sym, SAMPLE).unwrap();
        let out = annotate_log(b"    porthole-gnu.exe+0x78e0\n".to_vec());
        std::fs::remove_file(&sym).ok();
        let out = String::from_utf8(out).unwrap();
        assert!(
            out.contains("->  std::sys::io::error::windows::decode_error_kind() (windows.rs:19)"),
            "expected resolved symbol, got: {out:?}"
        );
    }
}
