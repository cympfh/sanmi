//! 最新版の確認とアップデート (設定画面の「このアプリについて」).
//!
//! Platform independent (tested on Linux): version comparison, picking the
//! release assets from the GitHub API answer, classifying a failed fetch
//! (rate limit, HTTP status, network, local I/O) into the short sentence
//! the screen shows, checking the downloaded zip against its `.sha256`,
//! unpacking it and preparing the folder that `launch-install.cmd` installs
//! from. The network and the launch are in `app.rs` (Windows only).
//!
//! Nothing here touches `config.toml`, the history file or the user
//! dictionary: only the files of the release are written.

use std::cmp::Ordering;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::Value;
use sha2::{Digest, Sha256};

/// The newest published release.
pub const LATEST_URL: &str = "https://api.github.com/repos/cympfh/sanmi/releases/latest";

/// Release assets are only taken from here.
const DOWNLOAD_PREFIX: &str = "https://github.com/cympfh/sanmi/releases/download/";

/// Why a fetch failed, before the screen picks a sentence.
///
/// `app.rs` maps WinHTTP and local I/O onto this. The sentences live here
/// so Linux tests can lock them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FetchError {
    /// HTTP 403 with `X-RateLimit-Remaining: 0`, or HTTP 429.
    RateLimit,
    /// Any other status outside 200..299.
    Http(u16),
    /// No HTTP response: offline, DNS, TLS, proxy, timeout.
    Network,
    /// A local directory or file could not be created, written or read.
    Save,
}

impl FetchError {
    /// `確認できません (…)` for an update check.
    pub fn check_message(self) -> String {
        self.message("確認できません")
    }

    /// `ダウンロードできません (…)` for a release asset (and a dictionary).
    pub fn download_message(self) -> String {
        self.message("ダウンロードできません")
    }

    fn message(self, prefix: &str) -> String {
        match self {
            FetchError::RateLimit => format!("{prefix} (API 制限)"),
            FetchError::Http(status) => format!("{prefix} (HTTP {status})"),
            FetchError::Network => format!("{prefix} (通信エラー)"),
            FetchError::Save => format!("{prefix} (保存エラー)"),
        }
    }
}

/// `Ok(())` when `status` is 2xx.
///
/// HTTP 429, and HTTP 403 whose `X-RateLimit-Remaining` header is `0`, are
/// [`FetchError::RateLimit`]. `remaining` is that header when the server
/// sent one; surrounding whitespace is ignored. Any other non-2xx status,
/// including a 403 without that header, is [`FetchError::Http`].
pub fn classify_http(status: u16, remaining: Option<&str>) -> Result<(), FetchError> {
    if (200..300).contains(&status) {
        return Ok(());
    }
    let exhausted = remaining.is_some_and(|v| v.trim() == "0");
    if status == 429 || (status == 403 && exhausted) {
        Err(FetchError::RateLimit)
    } else {
        Err(FetchError::Http(status))
    }
}

/// A version as `major.minor.patch` with an optional pre-release part (a
/// build suffix `+...` is dropped).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Option<String>,
}

impl Version {
    /// Reads `0.14.0`, `v0.14.0`, `0.14.0+7e237a5`, `0.14.0-rc.1`.
    pub fn parse(s: &str) -> Option<Version> {
        let s = s.trim();
        let s = s.strip_prefix('v').unwrap_or(s);
        let s = s.split('+').next()?;
        let (core, pre) = match s.split_once('-') {
            Some((c, p)) if !p.is_empty() => (c, Some(p.to_string())),
            Some(_) => return None,
            None => (s, None),
        };
        let mut it = core.split('.');
        let mut num = || -> Option<u64> {
            let p = it.next()?;
            if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            p.parse().ok()
        };
        let (major, minor, patch) = (num()?, num()?, num()?);
        if it.next().is_some() {
            return None;
        }
        Some(Version {
            major,
            minor,
            patch,
            pre,
        })
    }

    pub fn is_prerelease(&self) -> bool {
        self.pre.is_some()
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if let Some(p) = &self.pre {
            write!(f, "-{p}")?;
        }
        Ok(())
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (&self.pre, &other.pre) {
                // A release is newer than its own pre-releases.
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => cmp_pre(a, b),
            })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Pre-release parts compared by dot-separated identifier: numbers as
/// numbers (and below words), words as text.
fn cmp_pre(a: &str, b: &str) -> Ordering {
    let mut x = a.split('.');
    let mut y = b.split('.');
    loop {
        match (x.next(), y.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(p), Some(q)) => {
                let o = match (p.parse::<u64>(), q.parse::<u64>()) {
                    (Ok(m), Ok(n)) => m.cmp(&n),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => p.cmp(q),
                };
                if o != Ordering::Equal {
                    return o;
                }
            }
        }
    }
}

/// A release that can be installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Latest {
    pub version: Version,
    pub zip_url: String,
    pub sha256_url: String,
}

impl Latest {
    pub fn zip_name(&self) -> String {
        zip_name(&self.version)
    }
}

/// `sanmi-0.14.0-windows-x64.zip`.
pub fn zip_name(v: &Version) -> String {
    format!("sanmi-{v}-windows-x64.zip")
}

/// How the check went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Check {
    /// The newest release is not newer than the running version.
    UpToDate(Version),
    /// A newer release.
    Newer(Latest),
}

/// Reads the answer of [`LATEST_URL`]. `Ok(None)`: no stable release (a
/// draft or a pre-release is ignored). `Err`: the answer is not usable.
pub fn parse_latest(json: &str) -> Result<Option<Latest>, String> {
    let v: Value = serde_json::from_str(json).map_err(|_| "応答を読めません".to_string())?;
    let tag = v
        .get("tag_name")
        .and_then(Value::as_str)
        .ok_or_else(|| "応答を読めません".to_string())?;
    let flag = |k: &str| v.get(k).and_then(Value::as_bool).unwrap_or(false);
    let version = Version::parse(tag).ok_or_else(|| "応答を読めません".to_string())?;
    if flag("draft") || flag("prerelease") || version.is_prerelease() {
        return Ok(None);
    }
    let assets = v
        .get("assets")
        .and_then(Value::as_array)
        .ok_or_else(|| "応答を読めません".to_string())?;
    let zip = zip_name(&version);
    let sum = format!("{zip}.sha256");
    let url_of = |name: &str| -> Option<String> {
        assets
            .iter()
            .find(|a| a.get("name").and_then(Value::as_str) == Some(name))
            .and_then(|a| a.get("browser_download_url").and_then(Value::as_str))
            .filter(|u| u.starts_with(DOWNLOAD_PREFIX))
            .map(str::to_string)
    };
    match (url_of(&zip), url_of(&sum)) {
        (Some(zip_url), Some(sha256_url)) => Ok(Some(Latest {
            version,
            zip_url,
            sha256_url,
        })),
        _ => Err("配布ファイルがありません".into()),
    }
}

/// Compares the newest release with the running version (`current` may
/// carry a build suffix: `0.14.0+7e237a5`). A release that is not newer
/// (the same one, or an older one) is "up to date".
pub fn decide(current: &str, latest: Option<Latest>) -> Result<Check, String> {
    let cur = Version::parse(current).ok_or_else(|| "版を読めません".to_string())?;
    match latest {
        Some(l) if l.version > cur => Ok(Check::Newer(l)),
        Some(l) => Ok(Check::UpToDate(l.version.max(cur))),
        None => Ok(Check::UpToDate(cur)),
    }
}

/// [`parse_latest`] and [`decide`].
pub fn check_from_json(current: &str, json: &str) -> Result<Check, String> {
    decide(current, parse_latest(json)?)
}

/// The hash a `.sha256` file holds (`<hex>  <name>` or just `<hex>`).
pub fn parse_sha256(text: &str) -> Option<String> {
    let t = text
        .trim_start_matches('\u{feff}')
        .split_whitespace()
        .next()?;
    (t.len() == 64 && t.bytes().all(|b| b.is_ascii_hexdigit())).then(|| t.to_ascii_lowercase())
}

/// SHA-256 of a file, as lowercase hex.
pub fn sha256_file(path: &Path) -> io::Result<String> {
    let mut f = fs::File::open(path)?;
    let mut h = Sha256::new();
    io::copy(&mut f, &mut h)?;
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Checks `zip` against the published `.sha256` text.
pub fn verify_zip(zip: &Path, sha256_text: &str) -> Result<(), String> {
    let want = parse_sha256(sha256_text).ok_or_else(|| "ハッシュを読めません".to_string())?;
    let got = sha256_file(zip).map_err(|_| "ファイルを読めません".to_string())?;
    if got == want {
        Ok(())
    } else {
        Err("ハッシュが一致しません".into())
    }
}

/// Unpacks `zip` into `dest` and returns the folder of the release
/// (`sanmi-<v>-windows-x64`), which must hold `sanmi.dll` and
/// `launch-install.cmd`. Names that leave `dest` are refused.
pub fn extract_release(zip: &Path, dest: &Path, version: &Version) -> Result<PathBuf, String> {
    let fail = |_: &dyn std::fmt::Debug| "展開できません".to_string();
    let file = fs::File::open(zip).map_err(|e| fail(&e))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| fail(&e))?;
    fs::create_dir_all(dest).map_err(|e| fail(&e))?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| fail(&e))?;
        let Some(rel) = entry.enclosed_name() else {
            return Err("展開できません".into());
        };
        let out = dest.join(rel);
        if entry.is_dir() {
            fs::create_dir_all(&out).map_err(|e| fail(&e))?;
            continue;
        }
        if let Some(p) = out.parent() {
            fs::create_dir_all(p).map_err(|e| fail(&e))?;
        }
        let mut f = fs::File::create(&out).map_err(|e| fail(&e))?;
        io::copy(&mut entry, &mut f).map_err(|e| fail(&e))?;
    }
    let root = dest.join(format!("sanmi-{version}-windows-x64"));
    if root.join("sanmi.dll").is_file() && root.join("launch-install.cmd").is_file() {
        Ok(root)
    } else {
        Err("配布ファイルが足りません".into())
    }
}

/// Copies the files of `from` into `to` (folders too), replacing files
/// of the same name and leaving everything else in `to` alone.
pub fn copy_contents(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for e in fs::read_dir(from)? {
        let e = e?;
        let target = to.join(e.file_name());
        if e.file_type()?.is_dir() {
            copy_contents(&e.path(), &target)?;
        } else {
            fs::copy(e.path(), target)?;
        }
    }
    Ok(())
}

/// Whether `dir` looks like an earlier manual install folder (the zip
/// contents copied there).
pub fn is_install_folder(dir: &Path) -> bool {
    dir.join("launch-install.cmd").is_file() || dir.join("sanmi.dll").is_file()
}

/// Prepares the folder to install from and returns it.
///
/// A manual install copies the zip contents into a folder such as
/// `%USERPROFILE%\Downloads\Tools\sanmi` and installs from there; the
/// installer keeps the build it replaces in `previous\` of that folder (for
/// `rollback.cmd`). When `manual` is such a folder, the release is copied
/// into it in the same way; otherwise the unpacked release folder is used
/// as it is. `SOURCE.txt` is written (what the install log records) and the
/// last `install.exit` is removed.
pub fn prepare_install_folder(
    unpacked: &Path,
    manual: Option<&Path>,
    source: &str,
) -> io::Result<PathBuf> {
    let target = match manual.filter(|m| is_install_folder(m)) {
        Some(m) => {
            copy_contents(unpacked, m)?;
            m.to_path_buf()
        }
        None => unpacked.to_path_buf(),
    };
    fs::write(target.join("SOURCE.txt"), format!("{source}\n"))?;
    for stale in ["install.exit", "install.result.json"] {
        match fs::remove_file(target.join(stale)) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(target)
}

/// What `run-install.ps1` wrote to `install.exit`: `Some(true)` installed,
/// `Some(false)` failed (the UAC prompt timed out or was refused too),
/// `None` not finished.
pub fn install_exit(folder: &Path) -> Option<bool> {
    let t = fs::read_to_string(folder.join("install.exit")).ok()?;
    let t = t.trim();
    (!t.is_empty()).then(|| t == "0")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn tmp(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("sanmi-selfupdate-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn latest_release_is_the_github_api() {
        assert_eq!(
            LATEST_URL,
            "https://api.github.com/repos/cympfh/sanmi/releases/latest"
        );
    }

    #[test]
    fn fetch_failures_name_the_cause() {
        fn expect(status: u16, remaining: Option<&str>, check: &str, download: &str) {
            let err = classify_http(status, remaining).expect_err("non-2xx");
            assert_eq!(err.check_message(), check, "check {status} {remaining:?}");
            assert_eq!(
                err.download_message(),
                download,
                "download {status} {remaining:?}"
            );
        }
        // 403 with the counter exhausted, and 429, are the API rate limit.
        expect(
            403,
            Some("0"),
            "確認できません (API 制限)",
            "ダウンロードできません (API 制限)",
        );
        expect(
            403,
            Some(" 0 "),
            "確認できません (API 制限)",
            "ダウンロードできません (API 制限)",
        );
        expect(
            429,
            None,
            "確認できません (API 制限)",
            "ダウンロードできません (API 制限)",
        );
        expect(
            429,
            Some("8"),
            "確認できません (API 制限)",
            "ダウンロードできません (API 制限)",
        );
        // 403 with calls left, or with no such header, is just that status.
        expect(
            403,
            None,
            "確認できません (HTTP 403)",
            "ダウンロードできません (HTTP 403)",
        );
        expect(
            403,
            Some("1"),
            "確認できません (HTTP 403)",
            "ダウンロードできません (HTTP 403)",
        );
        expect(
            403,
            Some(""),
            "確認できません (HTTP 403)",
            "ダウンロードできません (HTTP 403)",
        );
        expect(
            404,
            None,
            "確認できません (HTTP 404)",
            "ダウンロードできません (HTTP 404)",
        );
        expect(
            503,
            None,
            "確認できません (HTTP 503)",
            "ダウンロードできません (HTTP 503)",
        );
        // A leftover counter on some other status is not a rate limit.
        expect(
            404,
            Some("0"),
            "確認できません (HTTP 404)",
            "ダウンロードできません (HTTP 404)",
        );
        assert_eq!(
            FetchError::Network.check_message(),
            "確認できません (通信エラー)"
        );
        assert_eq!(
            FetchError::Network.download_message(),
            "ダウンロードできません (通信エラー)"
        );
        assert_eq!(
            FetchError::Save.check_message(),
            "確認できません (保存エラー)"
        );
        assert_eq!(
            FetchError::Save.download_message(),
            "ダウンロードできません (保存エラー)"
        );
        // A 2xx body is usable even when the counter happens to be 0.
        assert_eq!(classify_http(200, Some("0")), Ok(()));
        assert_eq!(classify_http(204, None), Ok(()));
        assert_eq!(classify_http(299, Some(" 0 ")), Ok(()));
    }

    #[test]
    fn versions_parse() {
        assert_eq!(v("0.14.0").to_string(), "0.14.0");
        assert_eq!(v("v0.14.0").to_string(), "0.14.0");
        assert_eq!(v("0.14.0+7e237a5").to_string(), "0.14.0");
        assert_eq!(v("0.14.0+7e237a5.dirty").to_string(), "0.14.0");
        assert_eq!(v("1.2.3-rc.1").pre.as_deref(), Some("rc.1"));
        for bad in [
            "", "0.14", "0.14.0.1", "a.b.c", "0.14.x", "0.14.0-", "-1.0.0", "0..1",
        ] {
            assert!(Version::parse(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn versions_compare_as_numbers() {
        assert!(v("0.14.1") > v("0.14.0"));
        assert!(v("0.15.0") > v("0.14.9"));
        assert!(v("1.0.0") > v("0.99.99"));
        // Not as text.
        assert!(v("0.10.0") > v("0.9.0"));
        assert!(v("0.14.10") > v("0.14.9"));
        assert_eq!(v("0.14.0"), v("0.14.0+abc"));
        // Pre-releases come before their release.
        assert!(v("0.14.0") > v("0.14.0-rc.1"));
        assert!(v("0.14.0-rc.2") > v("0.14.0-rc.1"));
        assert!(v("0.14.0-rc.10") > v("0.14.0-rc.2"));
        assert!(v("0.14.0-rc.1") > v("0.14.0-beta"));
        assert!(v("0.14.0-rc.1.1") > v("0.14.0-rc.1"));
        assert!(v("0.14.0-1") < v("0.14.0-a"));
    }

    fn release_json(tag: &str, extra: &str, names: &[&str]) -> String {
        let assets: Vec<String> = names
            .iter()
            .map(|n| {
                format!(
                    r#"{{"name":"{n}","browser_download_url":"https://github.com/cympfh/sanmi/releases/download/{tag}/{n}"}}"#
                )
            })
            .collect();
        format!(
            r#"{{"tag_name":"{tag}","draft":false,"prerelease":false{extra},"assets":[{}]}}"#,
            assets.join(",")
        )
    }

    const ZIP: &str = "sanmi-0.14.1-windows-x64.zip";

    #[test]
    fn picks_the_zip_and_its_checksum() {
        let sum = format!("{ZIP}.sha256");
        let j = release_json(
            "v0.14.1",
            "",
            &["other.txt", &sum, ZIP, "sanmi-0.14.1-linux.tar.gz"],
        );
        let l = parse_latest(&j).unwrap().unwrap();
        assert_eq!(l.version, v("0.14.1"));
        assert_eq!(
            l.zip_url,
            format!("https://github.com/cympfh/sanmi/releases/download/v0.14.1/{ZIP}")
        );
        assert!(l.sha256_url.ends_with(&format!("{ZIP}.sha256")));
        assert_eq!(l.zip_name(), ZIP);
    }

    #[test]
    fn unusable_answers_are_errors() {
        // No checksum asset, no zip, or another version's zip.
        let j = release_json("v0.14.1", "", &[ZIP]);
        assert!(parse_latest(&j).is_err());
        let j = release_json("v0.14.1", "", &["sanmi-0.14.0-windows-x64.zip"]);
        assert!(parse_latest(&j).is_err());
        // Rate limit and garbage.
        assert!(parse_latest(r#"{"message":"API rate limit exceeded"}"#).is_err());
        assert!(parse_latest("<html>").is_err());
        assert!(parse_latest(r#"{"tag_name":"nightly","assets":[]}"#).is_err());
        // Assets from somewhere else are not taken.
        let j = release_json("v0.14.1", "", &[ZIP, &format!("{ZIP}.sha256")])
            .replace("github.com/cympfh/sanmi/", "example.com/evil/");
        assert!(parse_latest(&j).is_err());
    }

    #[test]
    fn prereleases_and_drafts_are_ignored() {
        let names = [ZIP, "sanmi-0.14.1-windows-x64.zip.sha256"];
        let j = release_json("v0.14.1", "", &names)
            .replace(r#""prerelease":false"#, r#""prerelease":true"#);
        assert_eq!(parse_latest(&j).unwrap(), None);
        let j = release_json("v0.14.1", "", &names).replace(r#""draft":false"#, r#""draft":true"#);
        assert_eq!(parse_latest(&j).unwrap(), None);
        let j = release_json("v0.14.1-rc.1", "", &["sanmi-0.14.1-rc.1-windows-x64.zip"]);
        assert_eq!(parse_latest(&j).unwrap(), None);
        assert_eq!(
            check_from_json("0.14.0", &j).unwrap(),
            Check::UpToDate(v("0.14.0"))
        );
    }

    #[test]
    fn newer_same_and_older() {
        let sum = format!("{ZIP}.sha256");
        let j = release_json("v0.14.1", "", &[ZIP, &sum]);
        assert!(matches!(
            check_from_json("0.14.0+abc1234", &j).unwrap(),
            Check::Newer(l) if l.version == v("0.14.1")
        ));
        assert_eq!(
            check_from_json("0.14.1+abc1234.dirty", &j).unwrap(),
            Check::UpToDate(v("0.14.1"))
        );
        // A running build newer than the newest release is not downgraded.
        assert_eq!(
            check_from_json("0.15.0+abc", &j).unwrap(),
            Check::UpToDate(v("0.15.0"))
        );
        assert!(check_from_json("unknown", &j).is_err());
    }

    #[test]
    fn checksum_text_forms() {
        let h = "8564c0914d11f351c471a22f03134e30aa4c794816e502abfb1548ce812c3ebc";
        assert_eq!(parse_sha256(&format!("{h}  {ZIP}\n")).as_deref(), Some(h));
        assert_eq!(parse_sha256(h).as_deref(), Some(h));
        assert_eq!(
            parse_sha256(&format!("\u{feff}{}  x", h.to_uppercase())).as_deref(),
            Some(h)
        );
        for bad in ["", "abc", &h[..63], &format!("{}g", &h[..63])] {
            assert_eq!(parse_sha256(bad), None, "{bad}");
        }
    }

    #[test]
    fn hash_is_verified() {
        let d = tmp("hash");
        let zip = d.join("a.zip");
        fs::write(&zip, b"hello").unwrap();
        let good = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
        assert_eq!(sha256_file(&zip).unwrap(), good);
        assert!(verify_zip(&zip, &format!("{good}  a.zip\r\n")).is_ok());
        assert_eq!(
            verify_zip(&zip, &format!("{}  a.zip", "0".repeat(64))).unwrap_err(),
            "ハッシュが一致しません"
        );
        assert!(verify_zip(&zip, "not a hash").is_err());
        assert!(verify_zip(&d.join("missing.zip"), good).is_err());
        fs::remove_dir_all(&d).ok();
    }

    fn make_zip(path: &Path, files: &[(&str, &str)]) {
        let f = fs::File::create(path).unwrap();
        let mut w = zip::ZipWriter::new(f);
        let o = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, body) in files {
            w.start_file(*name, o).unwrap();
            w.write_all(body.as_bytes()).unwrap();
        }
        w.finish().unwrap();
    }

    const ROOT: &str = "sanmi-0.14.1-windows-x64";

    fn release_zip(path: &Path) {
        make_zip(
            path,
            &[
                (&format!("{ROOT}/sanmi.dll"), "dll"),
                (&format!("{ROOT}/launch-install.cmd"), "cmd"),
                (&format!("{ROOT}/data/x.txt"), "x"),
            ],
        );
    }

    #[test]
    fn unpacks_a_release() {
        let d = tmp("unpack");
        let zip = d.join("r.zip");
        release_zip(&zip);
        let root = extract_release(&zip, &d.join("out"), &v("0.14.1")).unwrap();
        assert_eq!(fs::read_to_string(root.join("sanmi.dll")).unwrap(), "dll");
        assert_eq!(fs::read_to_string(root.join("data/x.txt")).unwrap(), "x");
        // Not the release asked for.
        assert!(extract_release(&zip, &d.join("out2"), &v("0.14.2")).is_err());
        // Incomplete, escaping and broken zips.
        make_zip(&d.join("p.zip"), &[(&format!("{ROOT}/sanmi.dll"), "dll")]);
        assert!(extract_release(&d.join("p.zip"), &d.join("o3"), &v("0.14.1")).is_err());
        make_zip(&d.join("e.zip"), &[("../evil.txt", "x")]);
        assert!(extract_release(&d.join("e.zip"), &d.join("o4"), &v("0.14.1")).is_err());
        assert!(!d.join("evil.txt").exists());
        fs::write(d.join("b.zip"), b"nope").unwrap();
        assert!(extract_release(&d.join("b.zip"), &d.join("o5"), &v("0.14.1")).is_err());
        fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn manual_install_folder_is_refreshed_and_nothing_else() {
        let d = tmp("manual");
        let zip = d.join("r.zip");
        release_zip(&zip);
        let root = extract_release(&zip, &d.join("stage"), &v("0.14.1")).unwrap();
        // An earlier manual install with the state the installer keeps.
        let tools = d.join("Tools").join("sanmi");
        fs::create_dir_all(tools.join("previous")).unwrap();
        fs::write(tools.join("sanmi.dll"), "old").unwrap();
        fs::write(tools.join("launch-install.cmd"), "old").unwrap();
        fs::write(tools.join("installed.txt"), "v0.14.0").unwrap();
        fs::write(tools.join("previous").join("sanmi.dll"), "older").unwrap();
        fs::write(tools.join("install.exit"), "0").unwrap();
        fs::write(tools.join("install.result.json"), "{}").unwrap();
        fs::write(tools.join("SOURCE.txt"), "old source").unwrap();
        let got = prepare_install_folder(&root, Some(&tools), "release v0.14.1").unwrap();
        assert_eq!(got, tools);
        assert_eq!(fs::read_to_string(tools.join("sanmi.dll")).unwrap(), "dll");
        assert_eq!(fs::read_to_string(tools.join("data/x.txt")).unwrap(), "x");
        assert_eq!(
            fs::read_to_string(tools.join("SOURCE.txt")).unwrap(),
            "release v0.14.1\n"
        );
        assert!(!tools.join("install.exit").exists());
        assert!(!tools.join("install.result.json").exists());
        // The state of earlier installs stays (rollback.cmd needs it).
        assert_eq!(
            fs::read_to_string(tools.join("installed.txt")).unwrap(),
            "v0.14.0"
        );
        assert_eq!(
            fs::read_to_string(tools.join("previous").join("sanmi.dll")).unwrap(),
            "older"
        );
        fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn without_a_manual_folder_the_unpacked_release_is_used() {
        let d = tmp("staged");
        let zip = d.join("r.zip");
        release_zip(&zip);
        let root = extract_release(&zip, &d.join("stage"), &v("0.14.1")).unwrap();
        // No folder, or a folder that is not an install folder (some
        // other thing called sanmi): the staged release.
        for manual in [None, Some(d.join("Tools").join("sanmi"))] {
            let got = prepare_install_folder(&root, manual.as_deref(), "src").unwrap();
            assert_eq!(got, root);
            assert_eq!(
                fs::read_to_string(root.join("SOURCE.txt")).unwrap(),
                "src\n"
            );
        }
        assert!(!d.join("Tools").exists());
        let other = d.join("other");
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("notes.txt"), "mine").unwrap();
        let got = prepare_install_folder(&root, Some(&other), "src").unwrap();
        assert_eq!(got, root);
        assert!(!other.join("sanmi.dll").exists());
        fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn install_result_is_read_from_install_exit() {
        let d = tmp("exit");
        assert_eq!(install_exit(&d), None);
        fs::write(d.join("install.exit"), "").unwrap();
        assert_eq!(install_exit(&d), None);
        fs::write(d.join("install.exit"), "0\r\n").unwrap();
        assert_eq!(install_exit(&d), Some(true));
        fs::write(d.join("install.exit"), "1").unwrap();
        assert_eq!(install_exit(&d), Some(false));
        fs::remove_dir_all(&d).ok();
    }
}
