//! Public GitHub Releases only. No library settings, credentials or document data.
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const LATEST: &str = "https://api.github.com/repos/iuxt/otter/releases/latest";
const MAX_PACKAGE: u64 = 512 << 20;

#[derive(Debug, PartialEq)]
pub(super) enum Error { Network, RateLimit, Invalid, Unsupported, Integrity, Save, Cancelled, Install, Busy }
type Result<T> = std::result::Result<T, Error>;

#[derive(Deserialize)]
struct Metadata {
    tag_name: String, draft: bool, prerelease: bool, body: Option<String>, assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String, state: String, size: u64, digest: Option<String>, browser_download_url: String,
}

#[derive(Debug)]
pub(super) struct Release {
    pub version: Version, pub notes: Notes, pub size: u64, pub automatic: bool,
    name: String, pub url: String, sha256: String,
}

#[derive(Debug, PartialEq)]
pub(super) enum Notes {
    Text(String),
    Changelog { entries: Vec<String>, history: Option<String> },
}

fn package(os: &str, arch: &str) -> Result<&'static str> {
    match (os, arch) {
        ("macos", "aarch64") => Ok("macos-arm64-unsigned.zip"),
        ("macos", "x86_64") => Ok("macos-x86_64-unsigned.zip"),
        ("windows", "x86_64") => Ok("windows-x64-setup.exe"),
        ("linux", "x86_64") => Ok("x86_64.AppImage"),
        _ => Err(Error::Unsupported),
    }
}

fn select(data: Metadata, current: &Version, os: &str, arch: &str) -> Result<Option<Release>> {
    let version = data.tag_name.strip_prefix('v').and_then(|v| Version::parse(v).ok()).ok_or(Error::Invalid)?;
    if data.draft || data.prerelease || !version.pre.is_empty() || !version.build.is_empty() { return Err(Error::Invalid) }
    if !version.cmp_precedence(current).is_gt() { return Ok(None) }
    let name = format!("otter-{version}-{}", package(os, arch)?);
    let asset = data.assets.iter().find(|a| a.name == name).ok_or(Error::Unsupported)?;
    // Neither a remote filename nor an arbitrary URL should reach the downloader.
    let url = format!("https://github.com/iuxt/otter/releases/download/v{version}/{name}");
    if asset.browser_download_url != url || asset.state != "uploaded" || !(1..=MAX_PACKAGE).contains(&asset.size) { return Err(Error::Invalid) }
    let sha256 = asset.digest.as_deref().and_then(|s| s.strip_prefix("sha256:"))
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())).ok_or(Error::Invalid)?.to_ascii_lowercase();
    let notes = release_notes(data.body.as_deref().unwrap_or_default(), &version);
    let automatic = cfg!(otter_sparkle) && !crate::devtools::scripted() && has_feed(&data, os, arch);
    Ok(Some(Release { version, notes, size: asset.size, name, url, sha256, automatic }))
}

fn has_feed(data: &Metadata, os: &str, arch: &str) -> bool {
    let feed = match (os, arch) {
        ("macos", "aarch64") => "appcast-macos-arm64.xml",
        ("macos", "x86_64") => "appcast-macos-x86_64.xml",
        _ => return false,
    };
    let url = format!("https://github.com/iuxt/otter/releases/download/{}/{feed}", data.tag_name);
    data.assets.iter().any(|a| a.name == feed && a.state == "uploaded" && (1..=1 << 20).contains(&a.size) && a.browser_download_url == url)
}

// scripts/changelog.py puts the list first. Treat subjects as literal text,
// including Markdown, and leave supplementary notes and installation help on GitHub.
fn release_notes(body: &str, version: &Version) -> Notes {
    let mut lines = body.trim().lines().filter(|l| !l.trim().is_empty());
    if lines.next() != Some("## 更新日志 / Changelog") { return Notes::Text(preview(body)) }
    let mut entries = Vec::new();
    let mut history = None;
    for line in lines {
        let Some(subject) = line.strip_prefix("- ") else {
            history = history_link(line, version);
            break
        };
        if entries.len() == 100 { continue }
        let mut chars = subject.chars().take(512).peekable();
        let mut title = String::new();
        while let Some(c) = chars.next() {
            title.push(if c == '\\' { chars.next_if(char::is_ascii_punctuation).unwrap_or(c) } else { c });
        }
        if !title.trim().is_empty() { entries.push(title); }
    }
    Notes::Changelog { entries, history }
}

// Only the Otter commit list or a comparison ending at this release can be opened.
fn history_link(line: &str, version: &Version) -> Option<String> {
    let path = line.strip_prefix("[完整提交记录 / Full changelog](https://github.com/iuxt/otter/")?.strip_suffix(')')?;
    if path != format!("commits/v{version}") {
        let tag = path.strip_prefix("compare/")?.strip_suffix(&format!("...v{version}"))?;
        let previous = Version::parse(tag.strip_prefix('v').unwrap_or(tag)).ok()?;
        if !previous.pre.is_empty() || !previous.build.is_empty() || previous >= *version { return None }
    }
    Some(format!("https://github.com/iuxt/otter/{path}"))
}

// Older releases have free-form Markdown. Show a bounded plain-text excerpt.
fn preview(body: &str) -> String {
    let body = body.trim();
    let mut excerpt: String = body.chars().take(3000).collect();
    if excerpt.len() < body.len() { excerpt.push('…'); }
    crate::markdown::parse_file(&excerpt, "", None).plain_text()
}

fn get(url: &str, timeout: u64) -> Result<ureq::Body> {
    let agent: ureq::Agent = ureq::Agent::config_builder().https_only(true).user_agent(concat!("Otter/", env!("CARGO_PKG_VERSION")))
        .timeout_global(Some(Duration::from_secs(timeout))).timeout_connect(Some(Duration::from_secs(10)))
        .timeout_per_read(Some(Duration::from_secs(20))).build().into();
    match agent.get(url).call() {
        Ok(response) if response.status() == 200 => Ok(response.into_body()),
        Err(ureq::Error::StatusCode(403 | 429)) => Err(Error::RateLimit),
        _ => Err(Error::Network),
    }
}

pub(super) fn check(current: &str) -> Result<Option<Release>> {
    let data = get(LATEST, 20)?.with_config().limit(2 << 20).read_json().map_err(|_| Error::Invalid)?;
    select(data, &Version::parse(current).map_err(|_| Error::Invalid)?, std::env::consts::OS, std::env::consts::ARCH)
}

pub(super) fn download(release: &Release, dir: &Path, cancel: &AtomicBool, progress: impl FnMut(u64)) -> Result<PathBuf> {
    if cancel.load(Ordering::Relaxed) { return Err(Error::Cancelled) }
    save(release, get(&release.url, 1800)?.as_reader(), dir, cancel, progress)
}

// Keep the system's normal protections for files downloaded from the Internet.
fn mark_download(file: &tempfile::NamedTempFile) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use xattr::FileExt;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
        file.as_file().set_xattr("com.apple.quarantine", format!("0081;{now:x};Otter;{}", uuid::Uuid::new_v4()).as_bytes())?;
    }
    #[cfg(target_os = "windows")]
    {
        let mut zone = file.path().as_os_str().to_owned();
        zone.push(":Zone.Identifier");
        std::fs::write(zone, b"[ZoneTransfer]\r\nZoneId=3\r\n")?;
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let _ = file;
    Ok(())
}

fn save(release: &Release, mut body: impl Read, dir: &Path, cancel: &AtomicBool, mut progress: impl FnMut(u64)) -> Result<PathBuf> {
    let mut file = tempfile::Builder::new().prefix(".otter-").suffix(".part").tempfile_in(dir).map_err(|_| Error::Save)?;
    let mut hash = Sha256::new();
    let mut buf = [0; 64 * 1024];
    let mut written = 0;
    loop {
        if cancel.load(Ordering::Relaxed) { return Err(Error::Cancelled) }
        let n = body.read(&mut buf).map_err(|_| Error::Network)?;
        if n == 0 { break }
        written += n as u64;
        if written > release.size { return Err(Error::Integrity) }
        file.write_all(&buf[..n]).map_err(|_| Error::Save)?;
        hash.update(&buf[..n]);
        progress(written);
    }
    if written != release.size || format!("{:x}", hash.finalize()) != release.sha256 { return Err(Error::Integrity) }
    mark_download(&file).map_err(|_| Error::Save)?;
    file.as_file().sync_all().map_err(|_| Error::Save)?;
    // Commit in the same directory, without replacing even a concurrently created file.
    let (stem, ext) = release.name.rsplit_once('.').ok_or(Error::Invalid)?;
    for i in 0..1000 {
        if cancel.load(Ordering::Relaxed) { return Err(Error::Cancelled) }
        let path = if i == 0 { dir.join(&release.name) } else { dir.join(format!("{stem} ({i}).{ext}")) };
        match file.persist_noclobber(&path) {
            Ok(_) => return Ok(path),
            Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => file = e.file,
            Err(_) => return Err(Error::Save),
        }
    }
    Err(Error::Save)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metadata() -> Metadata {
        let assets = ["macos-arm64-unsigned.zip", "macos-x86_64-unsigned.zip", "windows-x64-setup.exe", "x86_64.AppImage"].map(|suffix| {
            let name = format!("otter-2.0.10-{suffix}");
            Asset { browser_download_url: format!("https://github.com/iuxt/otter/releases/download/v2.0.10/{name}"),
                name, state: "uploaded".into(), size: 3, digest: Some(format!("sha256:{:x}", Sha256::digest(b"abc"))) }
        });
        Metadata { tag_name: "v2.0.10".into(), draft: false, prerelease: false, body: Some("Changes".into()), assets: assets.into() }
    }

    fn newer(data: Metadata) -> Result<Release> {
        select(data, &Version::new(2, 0, 9), "macos", "aarch64").map(Option::unwrap)
    }

    #[test]
    fn feed_must_match_platform_version_and_github_url() {
        let mut data = metadata();
        assert!(!has_feed(&data, "macos", "aarch64"));
        data.assets.push(Asset { name: "appcast-macos-arm64.xml".into(), state: "uploaded".into(), size: 900, digest: None,
            browser_download_url: "https://github.com/iuxt/otter/releases/download/v2.0.10/appcast-macos-arm64.xml".into() });
        assert!(has_feed(&data, "macos", "aarch64"));
        assert!(!has_feed(&data, "macos", "x86_64"));
        assert!(!has_feed(&data, "windows", "aarch64"));
        data.tag_name = "v2.0.11".into();
        assert!(!has_feed(&data, "macos", "aarch64"));
    }

    #[test]
    fn release_notes_are_plain_text_and_bounded() {
        assert_eq!(preview("**Changes**\r\n\r\n[More](https://example.org)"), "Changes\nMore");
        assert_eq!(preview(&"新".repeat(3001)), format!("{}…", "新".repeat(3000)));
        assert_eq!(newer(Metadata { body: None, ..metadata() }).unwrap().notes, Notes::Text(String::new()));
    }

    #[test]
    fn generated_notes_keep_literal_subjects_and_skip_other_sections() {
        let url = "https://github.com/iuxt/otter/compare/v2.0.9...v2.0.10";
        let body = format!(r#"## 更新日志 / Changelog

- Fix \[links\]\(https://example.org\) and \*style\*
- 保留 \\# 和 \<html\>

[完整提交记录 / Full changelog]({url})

# Otter 2.0.10
- Extra notes
**安装说明 / Installation**"#);
        let release = newer(Metadata { body: Some(body.replace('\n', "\r\n")), ..metadata() }).unwrap();
        assert_eq!(release.notes, Notes::Changelog {
            entries: vec!["Fix [links](https://example.org) and *style*".into(), r"保留 \# 和 <html>".into()],
            history: Some(url.into()),
        });
    }

    #[test]
    fn changelog_limits_entries_instead_of_truncating_the_whole_list() {
        let mut body = String::from("## 更新日志 / Changelog\n\n");
        for i in 1..=101 { body.push_str(&format!("- {i} {}\n", "文".repeat(60))); }
        body.push_str("\n[完整提交记录 / Full changelog](https://github.com/iuxt/otter/commits/v2.0.10)");
        let Notes::Changelog { entries, history } = release_notes(&body, &Version::new(2, 0, 10)) else { panic!() };
        assert_eq!(entries.len(), 100);
        assert_eq!(entries[99], format!("100 {}", "文".repeat(60)));
        assert_eq!(history.as_deref(), Some("https://github.com/iuxt/otter/commits/v2.0.10"));
    }

    #[test]
    fn only_otter_history_for_this_release_is_clickable() {
        let version = Version::new(2, 0, 10);
        let link = |url: &str| history_link(&format!("[完整提交记录 / Full changelog]({url})"), &version);
        assert!(link("https://example.org/compare/v1.0.0...v2.0.10").is_none());
        for path in ["commits/v2.0.11", "compare/v2.0.9...v2.0.11", "compare/v1.0.0/../../...v2.0.10",
                     "compare/v1.0.0-rc.1...v2.0.10", "compare/v2.0.10...v2.0.10", "commits/v2.0.10?x"] {
            assert!(link(&format!("https://github.com/iuxt/otter/{path}")).is_none());
        }
    }

    #[test]
    fn only_newer_stable_releases() {
        assert_eq!(newer(metadata()).unwrap().notes, Notes::Text("Changes".into()));
        for version in ["2.0.10", "2.0.10+local", "2.1.0", "3.0.0"] {
            assert!(select(metadata(), &Version::parse(version).unwrap(), "linux", "x86_64").unwrap().is_none());
        }
        for tag in ["2.0.10", "v2.0.10-rc.1", "v2.0.10/../", "v2.0.10+dev"] {
            let mut data = metadata();
            data.tag_name = tag.into();
            assert_eq!(newer(data).unwrap_err(), Error::Invalid);
        }
        assert_eq!(newer(Metadata { draft: true, ..metadata() }).unwrap_err(), Error::Invalid);
        assert_eq!(newer(Metadata { prerelease: true, ..metadata() }).unwrap_err(), Error::Invalid);
    }

    #[test]
    fn requires_uploaded_package_and_digest_for_exact_target() {
        for ((os, arch), asset) in [("macos", "aarch64"), ("macos", "x86_64"), ("windows", "x86_64"), ("linux", "x86_64")].into_iter().zip(metadata().assets) {
            assert_eq!(select(metadata(), &Version::new(1, 0, 0), os, arch).unwrap().unwrap().name, asset.name);
        }
        assert_eq!(select(metadata(), &Version::new(1, 0, 0), "linux", "aarch64").unwrap_err(), Error::Unsupported);
        assert_eq!(newer(Metadata { assets: vec![], ..metadata() }).unwrap_err(), Error::Unsupported);
        let changes: [fn(&mut Asset); 6] = [|a| a.digest = None, |a| a.digest = Some("sha256:123".into()), |a| a.state.clear(),
            |a| a.size = 0, |a| a.size = MAX_PACKAGE + 1, |a| a.browser_download_url = "https://example.org/file".into()];
        for change in changes {
            let mut data = metadata();
            change(&mut data.assets[0]);
            assert_eq!(newer(data).unwrap_err(), Error::Invalid);
        }
    }

    #[test]
    fn failed_or_cancelled_downloads_leave_no_files() {
        let dir = tempfile::tempdir().unwrap();
        let release = newer(metadata()).unwrap();
        let cancel = AtomicBool::new(false);
        for body in ["ab", "abcd", "abd"] {
            assert_eq!(save(&release, body.as_bytes(), dir.path(), &cancel, |_| {}).unwrap_err(), Error::Integrity);
        }
        assert_eq!(save(&release, &b"abc"[..], dir.path(), &cancel, |_| cancel.store(true, Ordering::Relaxed)).unwrap_err(), Error::Cancelled);
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }

    #[test]
    fn verified_download_never_replaces_an_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let release = newer(metadata()).unwrap();
        let existing = dir.path().join(&release.name);
        std::fs::write(&existing, "old").unwrap();
        let mut n = 0;
        let path = save(&release, &b"abc"[..], dir.path(), &AtomicBool::new(false), |bytes| n = bytes).unwrap();
        assert_eq!(n, 3);
        assert_eq!(std::fs::read(existing).unwrap(), b"old");
        assert_eq!(std::fs::read(&path).unwrap(), b"abc");
        assert_eq!(path.extension().unwrap(), "zip");
        assert_eq!(dir.path().read_dir().unwrap().count(), 2);
        #[cfg(target_os = "macos")]
        assert!(xattr::get(path, "com.apple.quarantine").unwrap().is_some());
    }

    #[test]
    #[ignore = "downloads the public release to a temporary directory"]
    fn live_github_download() {
        let dir = tempfile::tempdir().unwrap();
        let release = check("0.0.0").unwrap().unwrap();
        let path = download(&release, dir.path(), &AtomicBool::new(false), |_| {}).unwrap();
        eprintln!("Verified {} ({} bytes)", release.name, release.size);
        assert_eq!(std::fs::metadata(path).unwrap().len(), release.size);
    }
}
