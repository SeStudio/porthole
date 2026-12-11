//! The root Steam Input manifest also serves local Cargo builds.

const MANIFEST: &str = "porthole_actions.vdf";

pub fn find_manifest() {
    let Ok(exe) = crate::exe::own_exe() else { return };
    let Some(dir) = exe.parent() else { return };
    let resources = dir.parent().filter(|_| cfg!(target_os = "macos")).map(|p| p.join("Resources"));
    let found = [Some(crate::exe::shared_dir(dir)), resources.as_deref(), dir.ancestors().nth(3)]
        .into_iter().flatten().map(|d| d.join(MANIFEST)).find(|p| p.is_file());
    match found {
        Some(path) => porthole_steam::input::use_manifest(path),
        None => crate::logbook::line(&format!("steam input: no {MANIFEST} beside {}", dir.display())),
    }
}
