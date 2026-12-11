use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use ring::digest::{Context, SHA256};
use serde::Deserialize;

const LATEST_URL: &str = "https://api.github.com/repos/SeStudio/porthole/releases/latest";
const DOWNLOAD_BASE: &str = "https://github.com/SeStudio/porthole/releases/download";
const MAX_METADATA: u64 = 512 * 1024;
const MAX_PACKAGE: u64 = 512 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    pub filename: String,
    size: u64,
    sha256: String,
    #[cfg(debug_assertions)]
    test_package: Option<TestPackage>,
}

#[cfg(debug_assertions)]
#[derive(Clone, Debug)]
enum TestPackage {
    Preview,
    File(PathBuf),
}

#[derive(Deserialize)]
struct Metadata {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    state: String,
    size: u64,
    digest: Option<String>,
}

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .resolver(super::news::AfterSteamInit)
        .user_agent(concat!("Porthole/", env!("CARGO_PKG_VERSION")))
        .https_only(true)
        .timeout(timeout)
        .build()
}

pub fn check() -> Result<Option<Release>, String> {
    if let Ok(cache) = cache_dir()
        && cache.is_dir()
    {
        let _ = lock_cache(&cache);
    }
    #[cfg(debug_assertions)]
    if let Some(value) = std::env::var_os("PORTHOLE_TEST_UPDATE") {
        return test_update(Path::new(&value), env!("CARGO_PKG_VERSION"), package_name);
    }
    let response = match agent(Duration::from_secs(12))
        .get(LATEST_URL)
        .set("Accept", "application/vnd.github+json")
        .call()
    {
        Ok(response) => response,
        Err(ureq::Error::Status(404, _)) => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    let mut body = Vec::new();
    response
        .into_reader()
        .take(MAX_METADATA + 1)
        .read_to_end(&mut body)
        .map_err(|e| e.to_string())?;
    if body.len() as u64 > MAX_METADATA {
        return Err("Release metadata is too large".into());
    }
    let metadata = serde_json::from_slice(&body).map_err(|e| e.to_string())?;
    select_release(metadata, env!("CARGO_PKG_VERSION"), package_name)
}

// Release tags and archive names both use the workflow's vMAJOR.MINOR.PATCH format.
fn version_parts(value: &str) -> Option<[u64; 3]> {
    let mut parts = value.split('.');
    let mut result = [0; 3];
    for part in &mut result {
        let digits = parts.next()?;
        if !digits.bytes().all(|c| c.is_ascii_digit())
            || (digits.len() > 1 && digits.starts_with('0'))
        {
            return None;
        }
        *part = digits.parse().ok()?;
    }
    parts.next().is_none().then_some(result)
}

fn select_release(
    metadata: Metadata,
    current: &str,
    filename: impl FnOnce(&str) -> String,
) -> Result<Option<Release>, String> {
    let Some(version) = metadata.tag_name.strip_prefix('v') else {
        return Ok(None);
    };
    let Some(candidate) = version_parts(version) else {
        return Ok(None);
    };
    let installed = version_parts(current).ok_or("Invalid installed version")?;
    if metadata.draft || metadata.prerelease || candidate <= installed {
        return Ok(None);
    }

    let filename = filename(version);
    let Some(asset) = metadata
        .assets
        .into_iter()
        .find(|a| a.name == filename && a.state == "uploaded")
    else {
        return Ok(None);
    };
    release_from_asset(version, asset).map(Some)
}

fn release_from_asset(version: &str, asset: Asset) -> Result<Release, String> {
    if !(1..=MAX_PACKAGE).contains(&asset.size) {
        return Err("Invalid release asset size".into());
    }
    let sha256 = asset
        .digest
        .as_deref()
        .and_then(|s| s.strip_prefix("sha256:"))
        .filter(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
        .ok_or("Release asset has no valid SHA-256 digest")?
        .to_ascii_lowercase();
    Ok(Release {
        version: version.into(),
        filename: asset.name,
        size: asset.size,
        sha256,
        #[cfg(debug_assertions)]
        test_package: None,
    })
}

// A version previews the offer. An archive exercises the normal checksum and installation paths.
#[cfg(debug_assertions)]
fn test_update(
    value: &Path,
    current: &str,
    filename: impl FnOnce(&str) -> String,
) -> Result<Option<Release>, String> {
    let installed = version_parts(current).ok_or("Invalid installed version")?;
    if let Some(version) = value.to_str().filter(|v| version_parts(v).is_some()) {
        if version_parts(version) <= Some(installed) {
            return Ok(None);
        }
        return Ok(Some(Release {
            version: version.into(),
            filename: filename(version),
            size: 0,
            sha256: String::new(),
            test_package: Some(TestPackage::Preview),
        }));
    }

    let name = value
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("Expected an update archive")?;
    let version = name
        .strip_prefix("porthole-bin-")
        .or_else(|| name.strip_prefix("porthole-"))
        .and_then(|rest| rest.split_once('-'))
        .map(|(version, _)| version)
        .filter(|v| version_parts(v).is_some())
        .ok_or("Expected a release version or a Porthole package path")?;
    if name != filename(version) || version_parts(version) < Some(installed) {
        return Err("Test package does not match this installation".into());
    }
    let sums =
        std::fs::read_to_string(value.with_file_name("SHA256SUMS")).map_err(|e| e.to_string())?;
    let digest = sums
        .lines()
        .filter_map(|line| line.split_once("  "))
        .find_map(|(digest, file)| (file == name).then_some(digest))
        .ok_or("Test package missing from SHA256SUMS")?;
    let asset = Asset {
        name: name.into(),
        state: "uploaded".into(),
        size: std::fs::metadata(value).map_err(|e| e.to_string())?.len(),
        digest: Some(format!("sha256:{digest}")),
    };
    let mut release = release_from_asset(version, asset)?;
    release.test_package = Some(TestPackage::File(value.to_owned()));
    Ok(Some(release))
}

#[cfg(target_os = "linux")]
fn package_name(version: &str) -> String {
    let arch = std::env::consts::ARCH;
    #[cfg(feature = "addons")]
    if let Some(slice) = super::portable_update::package_arch() {
        return format!("porthole-{version}-linux-{slice}.zip");
    }

    let exe = std::env::current_exe().ok();
    let root = exe.as_deref().and_then(Path::parent).and_then(Path::parent);
    let universal = root.is_some_and(|p| {
        p.join("linux-aarch64/porthole").is_file() && p.join("linux-x86_64/porthole").is_file()
    });
    let slice = if universal { "universal" } else { arch };
    format!("porthole-{version}-linux-{slice}.zip")
}

#[cfg(target_os = "macos")]
fn package_name(version: &str) -> String {
    format!("porthole-{version}-macos-universal.dmg")
}

#[cfg(windows)]
fn package_name(version: &str) -> String {
    format!("porthole-{version}-windows-x86_64.zip")
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn package_name(_version: &str) -> String {
    String::new()
}

#[derive(Debug)]
pub struct Download {
    pub path: PathBuf,
    _lock: CacheLock,
}

impl Drop for Download {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn cache_dir() -> io::Result<PathBuf> {
    directories::ProjectDirs::from("", "", "porthole")
        .map(|dirs| dirs.cache_dir().join("updates"))
        .ok_or_else(|| io::Error::other("No application cache directory"))
}

#[derive(Debug)]
struct CacheLock(std::fs::File);

impl Drop for CacheLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

fn lock_cache(cache: &Path) -> io::Result<CacheLock> {
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(cache.join(".lock"))?;
    lock.try_lock().map_err(io::Error::other)?;
    let lock = CacheLock(lock);
    for entry in std::fs::read_dir(cache)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let legacy_package = name
            .strip_prefix("porthole-")
            .map(|s| s.strip_prefix("bin-").unwrap_or(s))
            .and_then(|s| s.split_once('-'))
            .is_some_and(|(version, suffix)| {
                version_parts(version).is_some()
                    && matches!(
                        suffix,
                        "linux-x86_64.zip"
                            | "linux-aarch64.zip"
                            | "linux-universal.zip"
                            | "windows-x86_64.zip"
                            | "windows-x86_64-setup.exe"
                            | "macos-universal.dmg"
                            | "linux-x86_64.flatpak"
                            | "linux-aarch64.flatpak"
                            | "1-x86_64.pkg.tar.zst"
                            | "1-aarch64.pkg.tar.zst"
                    )
            });
        if (legacy_package || name.starts_with(".incoming-")) && entry.file_type()?.is_file() {
            std::fs::remove_file(entry.path())?;
        }
    }
    Ok(lock)
}

impl Release {
    pub fn can_download(&self) -> bool {
        #[cfg(debug_assertions)]
        if matches!(self.test_package, Some(TestPackage::Preview)) {
            return false;
        }
        true
    }

    pub fn download(&self) -> Result<std::sync::Arc<Download>, String> {
        let cache = cache_dir().map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&cache).map_err(|e| e.to_string())?;
        let lock = lock_cache(&cache).map_err(|e| format!("Update cache: {e}"))?;
        let path = self.download_to(&cache)?;
        Ok(std::sync::Arc::new(Download { path, _lock: lock }))
    }

    fn download_to(&self, cache: &Path) -> Result<PathBuf, String> {
        #[cfg(debug_assertions)]
        match &self.test_package {
            Some(TestPackage::File(path)) => {
                let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
                return self.store(file, cache);
            }
            Some(TestPackage::Preview) => return Err("No package supplied for this preview".into()),
            None => {}
        }

        let url = format!("{DOWNLOAD_BASE}/v{}/{}", self.version, self.filename);
        let response = agent(Duration::from_secs(300))
            .get(&url)
            .call()
            .map_err(|e| e.to_string())?;
        self.store(response.into_reader(), cache)
    }

    fn store(&self, mut source: impl Read, cache: &Path) -> Result<PathBuf, String> {
        let mut file = tempfile::Builder::new()
            .prefix(".incoming-")
            .tempfile_in(cache)
            .map_err(|e| e.to_string())?;
        let mut hash = Context::new(&SHA256);
        let mut size = 0u64;
        let mut buffer = [0u8; 64 * 1024];
        loop {
            let count = match source.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => count,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e.to_string()),
            };
            size += count as u64;
            if size > self.size {
                return Err("Update exceeds its published size".into());
            }
            hash.update(&buffer[..count]);
            file.write_all(&buffer[..count])
                .map_err(|e| e.to_string())?;
        }
        let digest: String = hash
            .finish()
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if size != self.size || digest != self.sha256 {
            return Err("Update size or SHA-256 digest differs from the published release".into());
        }
        file.as_file().sync_all().map_err(|e| e.to_string())?;
        let path = cache.join(&self.filename);
        file.persist(&path).map_err(|e| e.to_string())?;
        Ok(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    fn metadata(tag: &str) -> Metadata {
        serde_json::from_value(json!({
            "tag_name": tag, "prerelease": false, "draft": false,
            "assets": [{ "name": "package.zip", "state": "uploaded", "size": 3, "digest": format!("sha256:{ABC}") }]
        })).unwrap()
    }

    fn select(metadata: Metadata) -> Result<Option<Release>, String> {
        select_release(metadata, "4.9.9", |_| "package.zip".into())
    }

    #[test]
    fn only_new_stable_releases_with_a_matching_upload_are_offered() {
        assert_eq!(
            select(metadata("v4.10.0")).unwrap().unwrap().version,
            "4.10.0"
        );
        for tag in [
            "v4.9.9",
            "v4.8.10",
            "v4.10.0-rc.1",
            "v4.010.0",
            "v4.10.0/../other",
            "4.10.0",
        ] {
            assert!(select(metadata(tag)).unwrap().is_none());
        }
        let mut draft = metadata("v5.0.0");
        draft.draft = true;
        assert!(select(draft).unwrap().is_none());
        let mut preview = metadata("v5.0.0");
        preview.prerelease = true;
        assert!(select(preview).unwrap().is_none());
        let mut incomplete = metadata("v5.0.0");
        incomplete.assets[0].state = "starter".into();
        assert!(select(incomplete).unwrap().is_none());
    }

    #[cfg(debug_assertions)]
    #[test]
    fn previews_or_verifies_a_local_update_without_contacting_github() {
        let filename = |v: &str| format!("porthole-{v}-test.zip");
        let preview = test_update(Path::new("4.1.0"), "4.0.0", filename)
            .unwrap()
            .unwrap();
        assert_eq!(preview.version, "4.1.0");
        assert!(!preview.can_download());
        assert!(
            test_update(Path::new("4.0.0"), "4.0.0", filename)
                .unwrap()
                .is_none()
        );

        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join(filename("4.0.0"));
        std::fs::write(&package, b"abc").unwrap();
        assert!(test_update(&package, "4.0.0", filename).is_err());
        std::fs::write(
            dir.path().join("SHA256SUMS"),
            format!("{ABC}  {}\n", filename("4.0.0")),
        )
        .unwrap();
        assert!(test_update(&package, "4.0.1", filename).is_err());
        let release = test_update(&package, "4.0.0", filename).unwrap().unwrap();
        let cache = tempfile::tempdir().unwrap();
        let stored = release.download_to(cache.path()).unwrap();
        assert_eq!(std::fs::read(&stored).unwrap(), b"abc");
        std::fs::write(&package, b"bad").unwrap();
        assert!(release.download_to(cache.path()).is_err());
        assert_eq!(std::fs::read(stored).unwrap(), b"abc");
    }

    #[test]
    fn cache_cleanup_respects_active_downloads_and_unrelated_files() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path();
        let lock = lock_cache(cache).unwrap();
        let path = cache.join("porthole-4.1.0-linux-x86_64.zip");
        std::fs::write(&path, []).unwrap();
        let pending = Download {
            path: path.clone(),
            _lock: lock,
        };
        assert!(lock_cache(cache).is_err());
        assert!(path.exists());
        drop(pending);
        assert!(!path.exists());
        for name in [
            ".incoming-crash",
            "porthole-4.0.0-macos-universal.dmg",
            "notes.zip",
        ] {
            std::fs::write(cache.join(name), []).unwrap();
        }
        let _lock = lock_cache(cache).unwrap();
        assert_eq!(std::fs::read_dir(cache).unwrap().count(), 2);
        assert!(cache.join("notes.zip").exists());
    }

    #[test]
    fn verifies_metadata_and_atomically_stores_only_complete_packages() {
        let mut invalid = metadata("v5.0.0");
        invalid.assets[0].digest = None;
        assert!(select(invalid).is_err());
        let mut oversized = metadata("v5.0.0");
        oversized.assets[0].size = MAX_PACKAGE + 1;
        assert!(select(oversized).is_err());
        let release = select(metadata("v5.0.0")).unwrap().unwrap();
        let cache = tempfile::tempdir().unwrap();
        let path = release.store(b"abc".as_slice(), cache.path()).unwrap();
        for bad in [b"ab".as_slice(), b"abcd", b"xyz"] {
            assert!(release.store(bad, cache.path()).is_err());
            assert_eq!(std::fs::read(&path).unwrap(), b"abc");
            assert_eq!(std::fs::read_dir(cache.path()).unwrap().count(), 1);
        }
    }
}
