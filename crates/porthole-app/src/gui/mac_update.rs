use std::collections::BTreeMap;
use std::ffi::{CStr, CString};
use std::fs::{self, File};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const BUNDLE: &str = "Porthole.app";
const EXECUTABLE: &str = "Contents/MacOS/porthole";

pub(super) fn can_install() -> bool {
    #[cfg(debug_assertions)]
    if test_image_supplied() {
        return true;
    }
    installed_bundle().is_ok()
}

pub(super) fn install_for_restart(image: &Path, version: &str) -> io::Result<PathBuf> {
    let dirs = directories::ProjectDirs::from("", "", "porthole")
        .ok_or_else(|| io::Error::other("Missing Porthole directories"))?;
    let addons = dirs.config_dir().join("addons");
    #[cfg(debug_assertions)]
    if test_image_supplied() {
        return install_test_image(dirs.cache_dir(), image, version, &addons);
    }
    replace(
        &installed_bundle()?,
        image,
        version,
        env!("CARGO_PKG_VERSION"),
        &addons,
    )
}

#[cfg(debug_assertions)]
fn test_image_supplied() -> bool {
    std::env::var_os("PORTHOLE_TEST_UPDATE").is_some_and(|path| Path::new(&path).is_file())
}

#[cfg(any(debug_assertions, test))]
fn install_test_image(
    cache: &Path,
    image: &Path,
    version: &str,
    addons: &Path,
) -> io::Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;

    fs::create_dir_all(cache)?;
    let root = cache.join("update-test");
    match fs::DirBuilder::new().mode(0o700).create(&root) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
        result => result?,
    }
    let meta = fs::symlink_metadata(&root)?;
    // SAFETY: geteuid takes no arguments.
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err(io::Error::other("Unsafe test update directory"));
    }
    let _lock = locked_dir(&root)?;
    let installed = root.join(BUNDLE);
    match fs::symlink_metadata(&installed) {
        Ok(_) => {
            let current = property(&installed, "CFBundleShortVersionString")?;
            return replace(&installed, image, version, &current, addons);
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e),
    }
    let staging = Staging::new(&root)?;
    fs::rename(stage_image(&staging, image, version)?, &installed)?;
    Ok(installed.join(EXECUTABLE))
}

fn installed_bundle() -> io::Result<PathBuf> {
    let exe = crate::exe::own_exe()?;
    let bundle = exe
        .ancestors()
        .nth(3)
        .ok_or_else(|| io::Error::other("Missing app bundle"))?;
    let parent = bundle
        .parent()
        .ok_or_else(|| io::Error::other("Missing Applications folder"))?;
    let home_apps = std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Applications"));
    if bundle.file_name().is_none_or(|name| name != BUNDLE)
        || bundle.join(EXECUTABLE) != exe
        || !(parent == Path::new("/Applications") || home_apps.as_deref() == Some(parent))
    {
        return Err(io::Error::other(
            "Install Porthole in Applications to update it here",
        ));
    }
    let dir = c_path(parent)?;
    // SAFETY: dir is a live NUL-terminated path; geteuid takes no arguments.
    if fs::symlink_metadata(bundle)?.uid() != unsafe { libc::geteuid() }
        || unsafe { libc::access(dir.as_ptr(), libc::W_OK | libc::X_OK) } != 0
    {
        return Err(io::Error::other(
            "This Applications folder requires a manual update",
        ));
    }
    Ok(bundle.to_owned())
}

fn property(bundle: &Path, key: &str) -> io::Result<String> {
    let output = Command::new("/usr/libexec/PlistBuddy")
        .args(["-c", &format!("Print :{key}")])
        .arg(bundle.join("Contents/Info.plist"))
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!("Missing {key} in Porthole.app")));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn verify_identity(bundle: &Path, version: &str) -> io::Result<()> {
    if !fs::symlink_metadata(bundle)?.is_dir()
        || !fs::symlink_metadata(bundle.join(EXECUTABLE))?.is_file()
        || property(bundle, "CFBundleExecutable")? != "porthole"
        || property(bundle, "CFBundleIdentifier")? != "org.sestudio.porthole"
        || property(bundle, "CFBundleShortVersionString")? != version
    {
        return Err(io::Error::other(
            "Porthole.app does not match the expected release",
        ));
    }
    Ok(())
}

fn verify(bundle: &Path, version: &str) -> io::Result<()> {
    verify_identity(bundle, version)?;
    signature(bundle)
}

fn signature(bundle: &Path) -> io::Result<()> {
    run(Command::new("/usr/bin/codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(bundle))
}

fn run(command: &mut Command) -> io::Result<()> {
    let out = command.output()?;
    if out.status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "{} ({}): {}",
            command.get_program().to_string_lossy(),
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        )))
    }
}

fn c_path(path: &Path) -> io::Result<CString> {
    CString::new(path.as_os_str().as_bytes()).map_err(io::Error::other)
}

struct Staging(PathBuf);

impl Staging {
    fn new(parent: &Path) -> io::Result<Self> {
        let mut template = c_path(&parent.join(".porthole-update-XXXXXX"))?.into_bytes_with_nul();
        // SAFETY: mkdtemp writes the unique name into this writable, NUL-terminated template.
        let ptr = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
        if ptr.is_null() {
            return Err(io::Error::last_os_error());
        }
        let name = CStr::from_bytes_until_nul(&template).map_err(io::Error::other)?;
        Ok(Self(PathBuf::from(std::ffi::OsStr::from_bytes(
            name.to_bytes(),
        ))))
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(self.0.join(BUNDLE));
        // A failed detach must never trigger recursive cleanup inside a mounted image.
        let _ = fs::remove_dir(self.0.join("mount"));
        let _ = fs::remove_dir(&self.0);
    }
}

fn replace(
    installed: &Path,
    image: &Path,
    version: &str,
    current: &str,
    addons: &Path,
) -> io::Result<PathBuf> {
    let parent = installed
        .parent()
        .ok_or_else(|| io::Error::other("Missing Applications folder"))?;
    let lock = locked_dir(installed)?;
    verify_identity(installed, current)?;
    let staging = Staging::new(parent)?;
    let staged = stage_image(&staging, image, version)?;
    let resources = installed.join("Contents/Resources");
    let inventory = read_inventory(&resources);
    migrate_addons(installed, &staged, inventory.as_ref(), addons)?;
    let live = fs::symlink_metadata(installed)?;
    let original = lock.metadata()?;
    if (live.dev(), live.ino()) != (original.dev(), original.ino()) {
        return Err(io::Error::other("Porthole.app changed during the update"));
    }
    // Exchange at the recovery path so an interruption always leaves the old bundle intact.
    let previous = reserve_backup(parent, &staged)?;
    if let Err(e) = swap_bundles(installed, &previous) {
        let _ = fs::rename(&previous, &staged);
        return Err(e);
    }
    // Check the actual displaced tree before deleting it. Editors don't take the updater lock.
    if inventory.as_ref().is_some_and(|files| {
        signature(&previous).is_ok()
            && original_layout(&previous, Path::new(""), files).unwrap_or(false)
    }) {
        let _ = fs::remove_dir_all(&previous);
        let _ = fs::remove_dir(previous.parent().unwrap());
    }
    Ok(installed.join(EXECUTABLE))
}

type Inventory = BTreeMap<PathBuf, String>;
const INVENTORY: &str = ".porthole-files.json";

fn read_inventory(resources: &Path) -> Option<Inventory> {
    let path = resources.join(INVENTORY);
    if !fs::symlink_metadata(&path).ok()?.is_file() {
        return None;
    }
    let files: Inventory = serde_json::from_reader(File::open(path).ok()?).ok()?;
    files
        .iter()
        .all(|(name, digest)| {
            !name.as_os_str().is_empty()
                && name
                    .components()
                    .all(|c| matches!(c, std::path::Component::Normal(_)))
                && digest.len() == 64
                && digest.bytes().all(|b| b.is_ascii_hexdigit())
        })
        .then_some(files)
}

fn original_layout(old: &Path, dir: &Path, files: &Inventory) -> io::Result<bool> {
    for entry in fs::read_dir(old.join(dir))? {
        let entry = entry?;
        let name = dir.join(entry.file_name());
        let kind = entry.file_type()?;
        if let Ok(resource) = name.strip_prefix("Contents/Resources") {
            if kind.is_dir() {
                if !resource.as_os_str().is_empty()
                    && !files.keys().any(|p| p.starts_with(resource))
                {
                    return Ok(false);
                }
            } else if resource != Path::new(INVENTORY) {
                let Some(expected) = files.get(resource) else {
                    return Ok(false);
                };
                if !kind.is_file() || file_digest(&entry.path())? != *expected {
                    return Ok(false);
                }
            }
        } else if !matches!(
            name.to_str(),
            Some(
                "Contents"
                    | "Contents/Info.plist"
                    | "Contents/MacOS"
                    | "Contents/MacOS/porthole"
                    | "Contents/MacOS/libsteam_api.dylib"
                    | "Contents/_CodeSignature"
                    | "Contents/_CodeSignature/CodeResources"
            )
        ) {
            return Ok(false);
        }
        if kind.is_symlink() || (kind.is_dir() && !original_layout(old, &name, files)?) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn file_digest(path: &Path) -> io::Result<String> {
    use std::io::Read;
    let mut file = File::open(path)?;
    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buffer = [0; 65536];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    Ok(hash
        .finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

fn real_dir(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(meta.is_dir()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

fn migrate_addons(
    old: &Path,
    new: &Path,
    files: Option<&Inventory>,
    dest: &Path,
) -> io::Result<()> {
    let signed_legacy = files.is_none() && signature(old).is_ok();
    for location in ["Contents/Resources/addons", "Contents/MacOS/addons"] {
        let root = old.join(location);
        if !real_dir(&old.join("Contents"))?
            || !real_dir(root.parent().unwrap())?
            || !real_dir(&root)?
        {
            continue;
        }
        for (sub, tier) in [
            ("bundled", "bundled"),
            ("", "bundled"),
            ("workshop", "workshop"),
            ("user", "user"),
        ] {
            let source = root.join(sub);
            if !real_dir(&source)? {
                continue;
            }
            for entry in fs::read_dir(source)? {
                let entry = entry?;
                if !entry.file_type()?.is_dir()
                    || !fs::symlink_metadata(entry.path().join("addon.toml"))
                        .is_ok_and(|m| m.is_file())
                {
                    continue;
                }
                let name = entry.file_name();
                let manifest = Path::new("addons").join(sub).join(&name).join("addon.toml");
                if sub == "bundled" && location == "Contents/Resources/addons" {
                    let was_stock = files.is_some_and(|files| {
                        files.contains_key(&manifest)
                            && original_layout(old, entry.path().strip_prefix(old).unwrap(), files)
                                .unwrap_or(false)
                    });
                    let legacy_stock =
                        signed_legacy && matches!(name.to_str(), Some("voice" | "virtual-lan"));
                    if was_stock
                        || legacy_stock
                        || new.join("Contents/Resources").join(manifest).is_file()
                    {
                        continue;
                    }
                }
                let target = dest.join(tier).join(&name);
                if fs::symlink_metadata(&target).is_ok() {
                    continue;
                }
                fs::create_dir_all(dest)?;
                if !real_dir(dest)? {
                    return Err(io::Error::other("Invalid addon directory"));
                }
                let tier_dir = dest.join(tier);
                match fs::create_dir(&tier_dir) {
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists && real_dir(&tier_dir)? => {
                        ()
                    }
                    result => result?,
                }
                let scratch = tempfile::tempdir_in(&tier_dir)?;
                let copy = scratch.path().join("addon");
                run(Command::new("/usr/bin/ditto").arg(entry.path()).arg(&copy))?;
                match rename_exclusive(&copy, &target) {
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
                    result => result?,
                }
            }
        }
    }
    Ok(())
}

fn reserve_backup(parent: &Path, staged: &Path) -> io::Result<PathBuf> {
    let root = parent.join("Porthole Update Backups");
    use std::os::unix::fs::DirBuilderExt;
    match fs::DirBuilder::new().mode(0o700).create(&root) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
        result => result?,
    }
    let meta = fs::symlink_metadata(&root)?;
    // SAFETY: geteuid takes no arguments.
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err(io::Error::other("Invalid Porthole backup directory"));
    }
    for number in 1u64.. {
        let dest = root.join(format!("Previous Porthole {number}.app"));
        match rename_exclusive(staged, &dest) {
            Ok(()) => return Ok(dest),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e),
        }
    }
    unreachable!()
}

fn rename_exclusive(from: &Path, to: &Path) -> io::Result<()> {
    let from = c_path(from)?;
    let to = c_path(to)?;
    // SAFETY: both paths live for the call. RENAME_EXCL prevents replacing any existing path.
    if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn locked_dir(path: &Path) -> io::Result<File> {
    let lock = File::open(path)?;
    // SAFETY: flock borrows the open directory fd; dropping it releases the lock.
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(lock)
}

fn stage_image(staging: &Staging, image: &Path, version: &str) -> io::Result<PathBuf> {
    let mount = staging.0.join("mount");
    fs::create_dir(&mount)?;
    let image = image.canonicalize()?;
    run(Command::new("/usr/bin/hdiutil")
        .args(["attach", "-readonly", "-nobrowse", "-mountpoint"])
        .arg(&mount)
        .arg(image))?;
    let staged = staging.0.join(BUNDLE);
    let source = mount.join(BUNDLE);
    let copied = (|| {
        if !fs::symlink_metadata(&source)?.is_dir() {
            return Err(io::Error::other(
                "Missing Porthole.app in the release image",
            ));
        }
        run(Command::new("/usr/bin/ditto").arg(source).arg(&staged))
    })();
    let detached = run(Command::new("/usr/bin/hdiutil").arg("detach").arg(&mount));
    copied?;
    detached?;
    verify(&staged, version)?;
    Ok(staged)
}

fn swap_bundles(installed: &Path, staged: &Path) -> io::Result<()> {
    let old = c_path(installed)?;
    let new = c_path(staged)?;
    // SAFETY: both paths are live; RENAME_SWAP exchanges whole bundles on one filesystem.
    if unsafe { libc::renamex_np(old.as_ptr(), new.as_ptr(), libc::RENAME_SWAP) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bundle(dir: &Path, version: &str) -> io::Result<PathBuf> {
        let bundle = dir.join(BUNDLE);
        fs::create_dir_all(bundle.join("Contents/MacOS"))?;
        let scratch = tempfile::tempdir()?;
        let source = scratch.path().join("main.c");
        fs::write(&source, "int main(void) { return 0; }\n")?;
        run(Command::new("/usr/bin/xcrun")
            .arg("clang")
            .arg(source)
            .arg("-o")
            .arg(bundle.join(EXECUTABLE)))?;
        let resources = bundle.join("Contents/Resources");
        fs::create_dir(&resources)?;
        let mut files = Inventory::new();
        if version == "4.0.0" {
            let shipped = Path::new("addons/bundled/retired/addon.toml");
            fs::create_dir_all(resources.join(shipped).parent().unwrap())?;
            fs::write(resources.join(shipped), "retired addon")?;
            files.insert(shipped.to_owned(), file_digest(&resources.join(shipped))?);
        }
        fs::write(resources.join(INVENTORY), serde_json::to_vec(&files)?)?;
        let plist = include_str!("../../../../packaging/Info.plist").replace("@VERSION@", version);
        fs::write(bundle.join("Contents/Info.plist"), plist)?;
        run(Command::new("/usr/bin/codesign")
            .args(["--force", "--sign", "-"])
            .arg(&bundle))?;
        Ok(bundle)
    }

    #[test]
    fn signed_legacy_voice_is_retired_but_an_edited_copy_is_migrated() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let incoming = tempfile::tempdir()?;
        let old = bundle(root.path(), "4.0.0")?;
        let new = bundle(incoming.path(), "4.0.1")?;
        let resources = old.join("Contents/Resources");
        fs::remove_file(resources.join(INVENTORY))?;
        let voice = resources.join("addons/bundled/voice");
        fs::create_dir_all(&voice)?;
        fs::write(voice.join("addon.toml"), "voice")?;
        fs::write(voice.join("main.luau"), "original")?;
        run(Command::new("/usr/bin/codesign")
            .args(["--force", "--sign", "-"])
            .arg(&old))?;
        let dest = root.path().join("addons");
        migrate_addons(&old, &new, None, &dest)?;
        assert!(!dest.join("bundled/voice").exists());
        fs::write(voice.join("main.luau"), "my edited voice addon")?;
        migrate_addons(&old, &new, None, &dest)?;
        assert_eq!(
            fs::read_to_string(dest.join("bundled/voice/main.luau"))?,
            "my edited voice addon"
        );
        Ok(())
    }

    #[test]
    fn dmg_update_preserves_installed_bundle_on_version_mismatch() -> io::Result<()> {
        let installed_dir = Staging::new(&std::env::temp_dir())?;
        let addons = installed_dir.0.join("custom-addons");
        let installed = bundle(&installed_dir.0, "4.0.0")?;
        let release_dir = Staging::new(&std::env::temp_dir())?;
        let _release = bundle(&release_dir.0, "4.0.1")?;
        let image = installed_dir.0.join("release.dmg");
        run(Command::new("/usr/bin/hdiutil")
            .args(["create", "-quiet", "-format", "UDZO", "-srcfolder"])
            .arg(&release_dir.0)
            .arg(&image))?;
        assert!(replace(&installed, &image, "4.1.0", "4.0.0", &addons).is_err());
        verify(&installed, "4.0.0")?;
        let resources = installed.join("Contents/Resources");
        for (src, body) in [
            ("loose", "loose"),
            ("user/own", "mounted copy"),
            ("bundled/extra", "extra"),
            ("workshop/mod", "restricted"),
        ] {
            let source = resources.join("addons").join(src);
            fs::create_dir_all(&source)?;
            fs::write(source.join("addon.toml"), body)?;
        }
        fs::create_dir_all(addons.join("user/own"))?;
        fs::write(addons.join("user/own/addon.toml"), "keep existing")?;
        fs::write(installed.join("notes.txt"), "original notes")?;
        fs::create_dir_all(installed.join("my empty folder"))?;
        fs::write(resources.join("local-data"), "my data")?;
        std::os::unix::fs::symlink("local-data", resources.join("my link"))?;
        let executable = replace(&installed, &image, "4.0.1", "4.0.0", &addons)?;
        assert_eq!(executable, installed.join(EXECUTABLE));
        run(&mut Command::new(executable))?;
        verify(&installed, "4.0.1")?;
        let backups = installed_dir.0.join("Porthole Update Backups");
        let first = backups.join("Previous Porthole 1.app");
        assert_eq!(
            fs::read_to_string(first.join("notes.txt"))?,
            "original notes"
        );
        assert!(first.join("my empty folder").is_dir());
        assert_eq!(
            fs::read_link(first.join("Contents/Resources/my link"))?,
            Path::new("local-data")
        );
        assert_eq!(
            fs::read_to_string(first.join("Contents/Resources/addons/user/own/addon.toml"))?,
            "mounted copy"
        );
        for (file, body) in [
            ("bundled/loose", "loose"),
            ("user/own", "keep existing"),
            ("bundled/extra", "extra"),
            ("workshop/mod", "restricted"),
        ] {
            assert_eq!(
                fs::read_to_string(addons.join(file).join("addon.toml"))?,
                body
            );
        }
        assert!(!addons.join("bundled/retired").exists());
        assert!(!installed.join("notes.txt").exists());
        replace(&installed, &image, "4.0.1", "4.0.1", &addons)?;
        assert_eq!(fs::read_dir(&backups)?.count(), 1);
        fs::write(installed.join("notes.txt"), "second customization")?;
        replace(&installed, &image, "4.0.1", "4.0.1", &addons)?;
        assert_eq!(
            fs::read_to_string(backups.join("Previous Porthole 2.app/notes.txt"))?,
            "second customization"
        );
        let cached = install_test_image(&installed_dir.0, &image, "4.0.1", &addons)?;
        assert_eq!(
            cached,
            installed_dir
                .0
                .join("update-test")
                .join(BUNDLE)
                .join(EXECUTABLE)
        );
        run(&mut Command::new(&cached))?;
        let simulated = installed_dir.0.join("update-test");
        fs::write(simulated.join(BUNDLE).join("notes.txt"), "test notes")?;
        assert_eq!(
            install_test_image(&installed_dir.0, &image, "4.0.1", &addons)?,
            cached
        );
        assert!(install_test_image(&installed_dir.0, &image, "4.1.0", &addons).is_err());
        run(&mut Command::new(&cached))?;
        assert_eq!(
            fs::read_to_string(
                simulated.join("Porthole Update Backups/Previous Porthole 1.app/notes.txt")
            )?,
            "test notes"
        );
        fs::remove_dir_all(simulated)?;
        fs::remove_dir_all(addons)?;
        fs::remove_dir_all(backups)?;
        fs::remove_file(image)
    }
}
