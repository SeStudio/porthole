//! Install portable Linux releases beside the running copy. The launcher reads the selection on startup.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt, symlink};
use std::path::{Component, Path, PathBuf};

const UPDATES: &str = ".porthole-updates";
const FILES: &str = ".porthole-files.json";
const MARKER: &str = ".porthole-portable";
const MAX_EXPANDED: u64 = 512 * 1024 * 1024;

fn package_shape(dir: &Path) -> Option<&'static str> {
    let present = |arch| {
        let bin = dir.join(format!("linux-{arch}"));
        bin.join("porthole")
            .metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            && bin.join("libsteam_api.so").is_file()
    };
    match (present("x86_64"), present("aarch64")) {
        (true, true) => Some("universal"),
        (true, false) => Some("x86_64"),
        (false, true) => Some("aarch64"),
        _ => None,
    }
}

fn selected(root: &Path) -> io::Result<PathBuf> {
    let updates = root.join(UPDATES);
    match fs::read_to_string(updates.join("current")) {
        Ok(name) => {
            let name = name.trim_end_matches('\n');
            if !name.starts_with("release-")
                || !name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
            {
                return Err(io::Error::other("invalid portable release selection"));
            }
            Ok(updates.join(name))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(root.into()),
        Err(e) => Err(e),
    }
}

fn installation() -> Option<(PathBuf, PathBuf, &'static str)> {
    if Path::new("/.flatpak-info").exists() {
        return None;
    }
    let root = PathBuf::from(std::env::var_os("PORTHOLE_PORTABLE_ROOT")?)
        .canonicalize()
        .ok()?;
    let active = selected(&root).ok()?;
    let exe = std::env::current_exe().ok()?;
    if exe.parent()?.parent()? != active
        || fs::read_to_string(active.join(MARKER)).ok()?.trim() != env!("CARGO_PKG_VERSION")
    {
        return None;
    }
    let arch = package_shape(&active)?;
    Some((root, active, arch))
}

pub(super) fn package_arch() -> Option<&'static str> {
    installation().map(|(_, _, arch)| arch)
}

#[cfg(debug_assertions)]
fn simulation_root() -> Option<PathBuf> {
    let archive = PathBuf::from(std::env::var_os("PORTHOLE_TEST_UPDATE")?);
    if archive.extension().is_none_or(|ext| ext != "zip")
        || !archive.is_file()
        || std::env::var_os("PORTHOLE_PORTABLE_ROOT").is_some()
        || Path::new("/.flatpak-info").exists()
    {
        return None;
    }
    let dirs = directories::ProjectDirs::from("", "", "porthole")?;
    Some(dirs.data_local_dir().join("update-test"))
}

pub(super) fn can_install() -> bool {
    #[cfg(debug_assertions)]
    if simulation_root().is_some() {
        return true;
    }
    installation().is_some()
}

pub(super) fn install_for_restart(verified_zip: &Path, version: &str) -> io::Result<PathBuf> {
    let version = version.trim_start_matches('v');
    if let Some((root, active, arch)) = installation() {
        stage(&root, &active, arch, verified_zip, version)?;
        return Ok(root.join("porthole"));
    }
    #[cfg(debug_assertions)]
    if let Some(root) = simulation_root() {
        return install_simulation(&root, std::env::consts::ARCH, verified_zip, version);
    }
    Err(io::Error::other(
        "open the portable launcher to install an update",
    ))
}

// Give a development run its own portable installation outside Cargo's target directory.
#[cfg(debug_assertions)]
fn install_simulation(
    root: &Path,
    arch: &str,
    archive: &Path,
    version: &str,
) -> io::Result<PathBuf> {
    match fs::symlink_metadata(root) {
        Ok(meta) if meta.is_dir() && root.join(MARKER).is_file() => {
            stage(root, &selected(root)?, arch, archive, version)?;
        }
        Ok(_) => {
            return Err(io::Error::other(
                "test update directory is not a portable installation",
            ));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let parent = root
                .parent()
                .ok_or_else(|| io::Error::other("missing test update directory"))?;
            fs::create_dir_all(parent)?;
            let temp = tempfile::tempdir_in(parent)?;
            unpack_release(archive, temp.path(), arch, version)?;
            sync_directories(temp.path())?;
            fs::rename(temp.path(), root)?;
            let _ = temp.keep();
            File::open(parent)?.sync_all()?;
        }
        Err(e) => return Err(e),
    }
    Ok(root.join("porthole"))
}

struct UpdateLock(File);

impl Drop for UpdateLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

fn stage(root: &Path, active: &Path, arch: &str, archive: &Path, version: &str) -> io::Result<()> {
    let updates = root.join(UPDATES);
    match fs::create_dir(&updates) {
        Ok(()) => (),
        Err(e)
            if e.kind() == io::ErrorKind::AlreadyExists && updates.symlink_metadata()?.is_dir() =>
        {
            ()
        }
        Err(e) => return Err(e),
    }
    let lock = File::open(&updates)?;
    lock.try_lock().map_err(io::Error::other)?;
    let lock = UpdateLock(lock);
    if selected(root)? != active {
        return Err(io::Error::other(
            "another instance already selected an update",
        ));
    }
    let release = tempfile::Builder::new()
        .prefix("release-")
        .tempdir_in(&updates)?;
    unpack_release(archive, release.path(), arch, version)?;
    let manifest = release.path().join(FILES);
    let manifest_hash = hex(hash_file(&manifest)?.as_ref());
    if active != root {
        carry_files(
            root,
            active,
            release.path(),
            Path::new(""),
            &inventory(active),
        )?;
    }
    carry_files(root, root, release.path(), Path::new(""), &inventory(root))?;
    let tree_hash = hex(fingerprint(release.path())?.as_ref());
    let mut record = tempfile::NamedTempFile::new_in(&updates)?;
    serde_json::to_writer(&mut record, &(tree_hash, manifest_hash))?;
    record.as_file().sync_all()?;
    record.persist_noclobber(receipt(release.path()))?;
    let mut next = tempfile::NamedTempFile::new_in(&updates)?;
    writeln!(
        next,
        "{}",
        release.path().file_name().unwrap().to_string_lossy()
    )?;
    next.as_file().sync_all()?;
    sync_directories(release.path())?;
    lock.0.sync_all()?;
    File::open(root)?.sync_all()?;
    // Keep the new directory before publishing its name. A crash here leaves an unused copy.
    let installed = release.keep();
    next.persist(updates.join("current"))?;
    lock.0.sync_all()?;
    // Selection is durable. A cleanup error must not suppress the restart.
    if let Err(error) = prune(&updates, &installed, active) {
        eprintln!("Could not remove older Porthole updates: {error}");
    }
    Ok(())
}

type Inventory = std::collections::BTreeMap<String, String>;

// Receipts live outside the release. A missing or unreadable receipt leaves that release alone.
fn receipt(dir: &Path) -> PathBuf {
    dir.with_file_name(format!(
        ".receipt-{}",
        dir.file_name().unwrap().to_string_lossy()
    ))
}

fn read_receipt(dir: &Path) -> Option<(String, String)> {
    let path = receipt(dir);
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn hash_file(path: &Path) -> io::Result<ring::digest::Digest> {
    let mut input = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !input.metadata()?.is_file() {
        return Err(io::Error::other("expected a regular file"));
    }
    let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buf = [0; 65536];
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        digest.update(&buf[..n]);
    }
    Ok(digest.finish())
}

// Include names, types, permissions, file contents and link targets. Never follow a user symlink.
fn fingerprint(path: &Path) -> io::Result<ring::digest::Digest> {
    let meta = path.symlink_metadata()?;
    let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
    ctx.update(&meta.permissions().mode().to_le_bytes());
    if meta.is_file() {
        ctx.update(hash_file(path)?.as_ref());
    } else if meta.is_symlink() {
        ctx.update(fs::read_link(path)?.as_os_str().as_bytes());
    } else if meta.is_dir() {
        let mut children = fs::read_dir(path)?.collect::<io::Result<Vec<_>>>()?;
        children.sort_by_key(|e| e.file_name());
        for child in children {
            let name = child.file_name();
            ctx.update(&(name.as_bytes().len() as u64).to_le_bytes());
            ctx.update(name.as_bytes());
            ctx.update(fingerprint(&child.path())?.as_ref());
        }
    } else {
        return Err(io::Error::other(format!(
            "unsupported file: {}",
            path.display()
        )));
    }
    Ok(ctx.finish())
}

fn inventory(dir: &Path) -> Inventory {
    let manifest = dir.join(FILES);
    if !manifest.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Inventory::new();
    }
    let Ok(bytes) = fs::read(&manifest) else {
        return Inventory::new();
    };
    let digest = hex(ring::digest::digest(&ring::digest::SHA256, &bytes).as_ref());
    let managed = dir.parent().is_some_and(|p| p.ends_with(UPDATES));
    if managed && read_receipt(dir).is_none_or(|(_, expected)| expected != digest) {
        return Inventory::new();
    }
    let Ok(mut files) = serde_json::from_slice::<Inventory>(&bytes) else {
        return Inventory::new();
    };
    files.insert(FILES.into(), digest);
    files
}

fn copy_node(source: &Path, dest: &Path) -> io::Result<()> {
    let meta = source.symlink_metadata()?;
    if meta.is_symlink() {
        return symlink(fs::read_link(source)?, dest);
    }
    if meta.is_file() {
        let mut input = File::options()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(source)?;
        if !input.metadata()?.is_file() {
            return Err(io::Error::other("expected a regular file"));
        }
        let mut out = File::options().write(true).create_new(true).open(dest)?;
        io::copy(&mut input, &mut out)?;
        out.set_permissions(fs::Permissions::from_mode(
            meta.permissions().mode() & 0o777,
        ))?;
        return out.sync_all();
    }
    if !meta.is_dir() {
        return Err(io::Error::other(format!(
            "move {} out of the installation before updating",
            source.display()
        )));
    }
    fs::create_dir(dest)?;
    for item in fs::read_dir(source)? {
        let item = item?;
        copy_node(&item.path(), &dest.join(item.file_name()))?;
    }
    fs::set_permissions(
        dest,
        fs::Permissions::from_mode(meta.permissions().mode() & 0o777),
    )?;
    File::open(dest)?.sync_all()
}

// A newly shipped path wins a collision. Keep the other entry separately, once per distinct copy.
fn preserve_conflict(updates: &Path, source: &Path, relative: &Path) -> io::Result<()> {
    let value = fingerprint(source)?;
    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
    hash.update(relative.as_os_str().as_bytes());
    hash.update(value.as_ref());
    let saved = updates.join(format!("preserved-{}", hex(hash.finish().as_ref())));
    match saved.symlink_metadata() {
        Ok(meta)
            if meta.is_dir() && fingerprint(&saved.join(relative))?.as_ref() == value.as_ref() =>
        {
            return Ok(());
        }
        Ok(_) => {
            return Err(io::Error::other(format!(
                "existing update backup differs: {}",
                saved.display()
            )));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e),
    }
    let pending = tempfile::tempdir_in(updates)?;
    let dest = pending.path().join(relative);
    fs::create_dir_all(dest.parent().unwrap())?;
    copy_node(source, &dest)?;
    if fingerprint(&dest)?.as_ref() != value.as_ref() {
        return Err(io::Error::other(format!(
            "file changed while saving {}",
            source.display()
        )));
    }
    sync_directories(pending.path())?;
    fs::rename(pending.path(), &saved)?;
    let _ = pending.keep();
    eprintln!(
        "Preserved {} in {}",
        source.display(),
        saved.join(relative).display()
    );
    Ok(())
}

fn carry_files(
    root: &Path,
    source: &Path,
    dest: &Path,
    relative: &Path,
    shipped: &Inventory,
) -> io::Result<()> {
    for entry in fs::read_dir(source.join(relative))? {
        let entry = entry?;
        let rel = relative.join(entry.file_name());
        if source == root && rel == Path::new(UPDATES) {
            continue;
        }
        let path = entry.path();
        let kind = entry.file_type()?;
        let new = dest.join(&rel);
        let old_hash = rel.to_str().and_then(|name| shipped.get(name));
        if let Some(expected) = old_hash.filter(|_| kind.is_file()) {
            if hex(hash_file(&path)?.as_ref()) == *expected {
                continue;
            }
        }
        let existing = match new.symlink_metadata() {
            Ok(meta) => Some(meta),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        if kind.is_dir() && existing.as_ref().is_none_or(|m| m.is_dir()) {
            if existing.is_none() {
                fs::create_dir(&new)?;
            }
            carry_files(root, source, dest, &rel, shipped)?;
            if existing.is_none() && fs::read_dir(&new)?.next().is_none() {
                let managed = rel.to_str().is_some_and(|name| {
                    let prefix = format!("{name}/");
                    shipped
                        .range(prefix.clone()..)
                        .next()
                        .is_some_and(|(key, _)| key.starts_with(&prefix))
                });
                if managed {
                    fs::remove_dir(&new)?;
                }
            }
            continue;
        }
        // Keep links to root additions relative so moving the entire installation still works.
        let root_target = || {
            let mut target = PathBuf::new();
            for _ in 0..(2 + relative.components().count()) {
                target.push("..");
            }
            target.join(&rel)
        };
        if let Some(meta) = existing {
            if meta.is_symlink() && source == root && fs::read_link(&new)? == root_target() {
                continue;
            }
            if fingerprint(&path)?.as_ref() != fingerprint(&new)?.as_ref() {
                preserve_conflict(&root.join(UPDATES), &path, &rel)?;
            }
        } else if source == root && (kind.is_file() || kind.is_symlink()) {
            symlink(root_target(), new)?;
        } else {
            copy_node(&path, &new)?;
        }
    }
    Ok(())
}

fn prune(updates: &Path, current: &Path, previous: &Path) -> io::Result<()> {
    for entry in fs::read_dir(updates)? {
        let entry = entry?;
        let path = entry.path();
        if path == current || path == previous || !entry.file_type()?.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let generated = name
            .to_str()
            .and_then(|n| n.strip_prefix("release-"))
            .is_some_and(|suffix| {
                suffix.len() == 6 && suffix.bytes().all(|b| b.is_ascii_alphanumeric())
            });
        if !generated {
            continue;
        }
        let Some((expected, _)) = read_receipt(&path) else {
            continue;
        };
        if fingerprint(&path).is_ok_and(|hash| hex(hash.as_ref()) == expected) {
            fs::remove_dir_all(&path)?;
            fs::remove_file(receipt(&path))?;
        }
    }
    Ok(())
}

fn unpack_release(archive: &Path, dest: &Path, arch: &str, version: &str) -> io::Result<()> {
    unpack(archive, dest)?;
    if fs::read_to_string(dest.join(MARKER))?.trim() != version
        || package_shape(dest) != Some(arch)
        || !dest
            .join("porthole")
            .metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    {
        return Err(io::Error::other(
            "update package has a different version or architecture, or lacks its launcher",
        ));
    }
    fn collect(dir: &Path, relative: &Path, files: &mut Inventory) -> io::Result<()> {
        for entry in fs::read_dir(dir.join(relative))? {
            let entry = entry?;
            let rel = relative.join(entry.file_name());
            if rel == Path::new(FILES) {
                continue;
            }
            if entry.file_type()?.is_dir() {
                collect(dir, &rel, files)?;
            } else {
                let key = rel
                    .to_str()
                    .ok_or_else(|| io::Error::other("invalid package filename"))?;
                files.insert(key.to_owned(), hex(hash_file(&entry.path())?.as_ref()));
            }
        }
        Ok(())
    }
    let mut files = Inventory::new();
    collect(dest, Path::new(""), &mut files)?;
    let manifest = dest.join(FILES);
    match fs::read(&manifest) {
        Ok(bytes) if serde_json::from_slice::<Inventory>(&bytes)? == files => (),
        Ok(_) => {
            return Err(io::Error::other(
                "update file inventory differs from package",
            ));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let mut out = File::create_new(manifest)?;
            serde_json::to_writer(&mut out, &files)?;
            out.sync_all()?;
        }
        Err(e) => return Err(e),
    }
    Ok(())
}

fn sync_directories(dir: &Path) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            sync_directories(&entry.path())?;
        }
    }
    File::open(dir)?.sync_all()
}

fn unpack(archive: &Path, dest: &Path) -> io::Result<()> {
    let mut zip = zip::ZipArchive::new(File::open(archive)?)?;
    let mut remaining = MAX_EXPANDED;
    if zip.len() > 8192 {
        return Err(io::Error::other("too many files in update package"));
    }
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        let name = entry
            .enclosed_name()
            .filter(|p| p.components().all(|c| matches!(c, Component::Normal(_))))
            .ok_or_else(|| io::Error::other("invalid update path"))?;
        if name.components().count() > 32 {
            return Err(io::Error::other("update path is too deep"));
        }
        let path = dest.join(name);
        let mode = entry.unix_mode().unwrap_or(0);
        if entry.is_dir() {
            if mode & 0o170000 != 0o040000 && mode & 0o170000 != 0 {
                return Err(io::Error::other("invalid directory in update package"));
            }
            fs::create_dir_all(&path)?;
        } else {
            if !matches!(mode & 0o170000, 0 | 0o100000) || entry.size() > remaining {
                return Err(io::Error::other("invalid file in update package"));
            }
            let size = entry.size();
            fs::create_dir_all(path.parent().unwrap())?;
            let mut output = OpenOptions::new().write(true).create_new(true).open(path)?;
            if io::copy(&mut (&mut entry).take(size + 1), &mut output)? != size {
                return Err(io::Error::other("invalid file length in update package"));
            }
            output.set_permissions(fs::Permissions::from_mode(if mode & 0o111 != 0 {
                0o755
            } else {
                0o644
            }))?;
            output.sync_all()?;
            remaining -= size;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn package(path: &Path, version: &str, extra: Option<&str>) {
        let options = zip::write::FileOptions::default().unix_permissions(0o755);
        let mut zip = zip::ZipWriter::new(File::create(path).unwrap());
        for (name, data) in [
            (MARKER, version),
            ("porthole", include_str!("../../scripts/porthole")),
            ("linux-x86_64/porthole", "#!/bin/sh\necho updated\n"),
            ("linux-x86_64/libsteam_api.so", ""),
        ] {
            zip.start_file(name, options).unwrap();
            zip.write_all(data.as_bytes()).unwrap();
        }
        if let Some(extra) = extra {
            zip.start_file(extra, options).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn install_selects_next_launch_and_keeps_original_files() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        fs::write(dir.join(MARKER), "1.0.0").unwrap();
        fs::write(
            dir.join("porthole"),
            include_bytes!("../../scripts/porthole"),
        )
        .unwrap();
        fs::create_dir(dir.join("linux-x86_64")).unwrap();
        fs::write(dir.join("linux-x86_64/porthole"), "original").unwrap();
        fs::write(dir.join("custom.txt"), "user file").unwrap();
        let archive = dir.join("update.zip");
        package(&archive, "2.0.0", None);
        stage(dir, dir, "x86_64", &archive, "2.0.0").unwrap();
        assert!(stage(dir, dir, "x86_64", &archive, "2.0.0").is_err());
        assert_eq!(
            fs::read_to_string(dir.join("linux-x86_64/porthole")).unwrap(),
            "original"
        );
        assert_eq!(
            fs::read_to_string(dir.join("custom.txt")).unwrap(),
            "user file"
        );
        let run = Command::new("sh")
            .arg(dir.join("porthole"))
            .env("PORTHOLE_ARCH", "x86_64")
            .output()
            .unwrap();
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        assert_eq!(run.stdout, b"updated\n");
    }

    #[test]
    fn keeps_only_the_previous_and_selected_updates() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let archive = root.join("update.zip");
        let updates = root.join(UPDATES);
        fs::create_dir(&updates).unwrap();
        let unrelated = updates.join("release-user");
        fs::create_dir(&unrelated).unwrap();
        let mut releases = Vec::new();
        for version in ["2.0.0", "3.0.0", "4.0.0", "5.0.0"] {
            package(&archive, version, None);
            stage(root, &selected(root).unwrap(), "x86_64", &archive, version).unwrap();
            releases.push(selected(root).unwrap());
        }
        assert!(!releases[0].exists() && !releases[1].exists());
        assert!(releases[2].is_dir() && releases[3].is_dir());
        assert!(unrelated.is_dir());
    }

    #[test]
    fn keeps_custom_files_and_conflicts_across_upgrades() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("app");
        fs::create_dir(&root).unwrap();
        let archive = temp.path().join("update.zip");
        let install = |version| {
            package(&archive, version, None);
            stage(
                &root,
                &selected(&root).unwrap(),
                "x86_64",
                &archive,
                version,
            )
            .unwrap();
            selected(&root).unwrap()
        };
        fs::create_dir_all(root.join("addons/manual")).unwrap();
        fs::write(root.join("addons/manual/main.luau"), "manual").unwrap();
        symlink("../external", root.join("custom-link")).unwrap();
        fs::write(temp.path().join("external"), "outside").unwrap();
        let first = install("2.0.0");
        assert_eq!(fs::read(first.join("custom-link")).unwrap(), b"outside");
        fs::write(first.join("linux-x86_64/porthole"), "local executable").unwrap();
        fs::write(root.join("addons/manual/replacement"), "edited").unwrap();
        fs::rename(
            root.join("addons/manual/replacement"),
            root.join("addons/manual/main.luau"),
        )
        .unwrap();
        assert_eq!(
            fs::read(first.join("addons/manual/main.luau")).unwrap(),
            b"edited"
        );
        fs::write(root.join("addons/manual/late.luau"), "extra script").unwrap();
        fs::write(first.join("addons/manual/active.luau"), "active script").unwrap();
        fs::write(first.join("active-only"), "active").unwrap();
        fs::write(root.join("root-only"), "root").unwrap();
        let second = install("3.0.0");
        fs::write(first.join("later"), "late edit").unwrap();
        let third = install("4.0.0");
        let fourth = install("5.0.0");
        assert!(first.join("later").exists());
        assert!(!second.exists());
        assert!(third.is_dir());
        assert_eq!(
            fs::read(fourth.join("addons/manual/main.luau")).unwrap(),
            b"edited"
        );
        assert_eq!(
            fs::read(fourth.join("addons/manual/late.luau")).unwrap(),
            b"extra script"
        );
        assert_eq!(
            fs::read(fourth.join("addons/manual/active.luau")).unwrap(),
            b"active script"
        );
        assert_eq!(fs::read(fourth.join("active-only")).unwrap(), b"active");
        assert_eq!(fs::read(fourth.join("root-only")).unwrap(), b"root");
        assert_eq!(fs::read(fourth.join("custom-link")).unwrap(), b"outside");
        assert_eq!(
            fs::read(fourth.join("linux-x86_64/porthole")).unwrap(),
            b"#!/bin/sh\necho updated\n"
        );
        assert!(
            fs::read_dir(root.join(UPDATES))
                .unwrap()
                .flatten()
                .any(
                    |e| e.file_name().to_string_lossy().starts_with("preserved-")
                        && fs::read(e.path().join("linux-x86_64/porthole"))
                            .as_deref()
                            .ok()
                            == Some(b"local executable")
                )
        );
    }

    #[test]
    fn preserves_legacy_conflicts_and_unrecognized_releases() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("app");
        fs::create_dir_all(root.join(UPDATES).join("release-Abc123")).unwrap();
        fs::create_dir(root.join("linux-x86_64")).unwrap();
        symlink("../../outside", root.join("linux-x86_64/porthole")).unwrap();
        fs::write(temp.path().join("outside"), "unchanged").unwrap();
        let archive = temp.path().join("update.zip");
        let advance = |version| {
            package(&archive, version, None);
            stage(
                &root,
                &selected(&root).unwrap(),
                "x86_64",
                &archive,
                version,
            )
            .unwrap();
            selected(&root).unwrap()
        };
        let first = advance("2");
        fs::write(first.join(FILES), r#"{"personal.txt":"modified"}"#).unwrap();
        fs::write(first.join("personal.txt"), "keep").unwrap();
        advance("3");
        let last = advance("4");
        assert!(first.is_dir());
        assert!(root.join(UPDATES).join("release-Abc123").is_dir());
        assert_eq!(fs::read(last.join("personal.txt")).unwrap(), b"keep");
        assert_eq!(fs::read(temp.path().join("outside")).unwrap(), b"unchanged");
        assert!(
            last.join("linux-x86_64/porthole")
                .symlink_metadata()
                .unwrap()
                .is_file()
        );
        assert!(
            fs::read_dir(root.join(UPDATES))
                .unwrap()
                .flatten()
                .any(|entry| {
                    entry
                        .file_name()
                        .to_string_lossy()
                        .starts_with("preserved-")
                        && fs::read_link(entry.path().join("linux-x86_64/porthole"))
                            .ok()
                            .as_deref()
                            == Some(Path::new("../../outside"))
                })
        );
    }

    #[test]
    fn refuses_special_files_and_leaves_the_selected_release_intact() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("app");
        fs::create_dir(&root).unwrap();
        let archive = temp.path().join("update.zip");
        package(&archive, "2", None);
        let _socket = std::os::unix::net::UnixListener::bind(root.join("local.sock")).unwrap();
        assert!(stage(&root, &root, "x86_64", &archive, "2").is_err());
        assert_eq!(selected(&root).unwrap(), root);
        assert!(root.join("local.sock").exists());
    }

    #[cfg(debug_assertions)]
    #[test]
    fn development_install_returns_a_persistent_working_launcher() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("data/porthole/update-test");
        let archive = dir.path().join("update.zip");
        package(&archive, "2.0.0", None);
        assert!(install_simulation(&root, "x86_64", &archive, "3.0.0").is_err());
        assert!(!root.exists());
        for version in ["2.0.0", "3.0.0"] {
            package(&archive, version, None);
            let launcher = install_simulation(&root, "x86_64", &archive, version).unwrap();
            assert_eq!(launcher, root.join("porthole"));
            let run = Command::new(launcher)
                .env("PORTHOLE_ARCH", "x86_64")
                .output()
                .unwrap();
            assert!(run.status.success());
            assert_eq!(run.stdout, b"updated\n");
            assert_eq!(
                fs::read_to_string(selected(&root).unwrap().join(MARKER)).unwrap(),
                version
            );
        }
    }

    #[test]
    fn invalid_archives_leave_the_current_release_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("update.zip");
        package(&archive, "2.0.0", Some("../outside"));
        assert!(stage(dir.path(), dir.path(), "x86_64", &archive, "2.0.0").is_err());
        package(&archive, "2.0.0", None);
        assert!(stage(dir.path(), dir.path(), "universal", &archive, "2.0.0").is_err());
        assert!(stage(dir.path(), dir.path(), "x86_64", &archive, "3.0.0").is_err());
        assert_eq!(selected(dir.path()).unwrap(), dir.path());
        assert_eq!(fs::read_dir(dir.path().join(UPDATES)).unwrap().count(), 0);
    }
}
