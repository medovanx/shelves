//! `Updater`: checks GitHub Releases and installs a newer version. HTTP goes through WinHTTP (`windows::Win32::Networking::WinHttp`, synchronous, on a worker thread
//! started by `forms::app::spawn`): system proxy and certificate store, no extra crates. SHA-256 with `sha2`, JSON
//! with `serde_json`.

use crate::common::eq_ignore_case;
use crate::forms::app::Progress as UiProgress;
use crate::services::Log;
use serde_json::Value;
use sha2::{Digest, Sha256};
use shelves_core::compat::text::try_parse_int;
use std::fmt;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// C# `HttpClient.Timeout = TimeSpan.FromMinutes(5)`.
const HTTP_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// C# `Version` as the updater uses it (three parts, build normalised to >= 0).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default)]
pub struct Version3 {
    pub major: u32,
    pub minor: u32,
    pub build: u32,
}

impl Version3 {
    /// Parses "1.2.3" (a leading "v" trimmed; missing parts are 0). None for anything else.
    pub fn parse(s: &str) -> Option<Version3> {
        let s = s.trim().trim_start_matches(['v', 'V']);
        let mut it = s.split('.').map(|p| p.trim().parse::<u32>());
        let major = it.next()?.ok()?;
        let minor = it.next().unwrap_or(Ok(0)).ok()?;
        let build = it.next().unwrap_or(Ok(0)).ok()?;
        Some(Version3 { major, minor, build })
    }
}

/// C# `Version.ToString(3)`.
impl fmt::Display for Version3 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.build)
    }
}

/// C# `Updater.Release`: a newer tagged release with an asset named `Shelves.exe`.
#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: Version3,
    pub tag: String,
    pub page_url: String,
    pub asset_url: String,
    /// The SHA-256 GitHub publishes for the asset (`digest` "sha256:..."), when present.
    pub sha256: Option<String>,
}

/// C# `Updater.Progress`: bytes downloaded and the total (0 when unknown), and whether it is verifying now.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Progress {
    pub done: i64,
    pub total: i64,
    pub verifying: bool,
}

/// What made a check fail (C# caught HttpRequestException, TaskCanceledException and JsonException; anything else
/// escaped). Callers treat every variant the same: silent (tray) or "UpdateCheckFailed" (settings).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateError {
    Http(String),
    Timeout,
    Json(String),
}

impl fmt::Display for UpdateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UpdateError::Http(m) => write!(f, "HTTP request failed: {m}"),
            UpdateError::Timeout => write!(f, "The request timed out ({} s)", HTTP_TIMEOUT.as_secs()),
            UpdateError::Json(m) => write!(f, "Unexpected release JSON: {m}"),
        }
    }
}

/// Checks GitHub Releases for a newer tagged version (vMAJOR.MINOR.PATCH) and installs it in place: download next to
/// the running exe, verify the SHA-256 GitHub publishes for the asset, rename the running exe to .old (Windows allows
/// that), move the new one in, restart.
pub struct Updater;

impl Updater {
    pub const REPO: &'static str = "medovanx/shelves";
    pub const ASSET_NAME: &'static str = "Shelves.exe";
    /// The GitHub API endpoint the check asks.
    pub const LATEST_API: &'static str = "https://api.github.com/repos/medovanx/shelves/releases/latest";

    pub fn repo_page() -> String {
        format!("https://github.com/{}", Updater::REPO)
    }
    pub fn releases_page() -> String {
        format!("https://github.com/{}/releases", Updater::REPO)
    }
    /// C# `Current`: this build's version (the package version, normalised to three parts).
    pub fn current() -> Version3 {
        Version3::parse(env!("CARGO_PKG_VERSION")).unwrap_or_default()
    }
    /// C# `CurrentText`: e.g. "1.2.3".
    pub fn current_text() -> String {
        Updater::current().to_string()
    }
    /// C# `await CheckAsync()`: runs the request on a worker thread and calls `done` on the UI thread with a newer
    /// release, None when up to date, or the error. (GET `LATEST_API`, User-Agent `Shelves/<ver>`, Accept
    /// `application/vnd.github+json`, 5 minute timeout; newer `tag_name` with an asset named `Shelves.exe`.)
    pub fn check_async(done: impl FnOnce(Result<Option<Release>, UpdateError>) + 'static) {
        // A panic comes back as an error, as the C# exception reached the caller's catch.
        crate::forms::app::spawn(
            || or_on_panic(Updater::check_blocking, || Err(UpdateError::Http("the update check failed unexpectedly".into()))),
            done,
        );
    }
    /// The blocking part of `check_async` (worker thread).
    pub(crate) fn check_blocking() -> Result<Option<Release>, UpdateError> {
        // C# HttpClient.GetStringAsync: the whole request, body included, within the client's 5 minute timeout; a
        // status outside 2xx fails (404 when there is no release, 403 when rate limited).
        let deadline = Instant::now() + HTTP_TIMEOUT;
        let mut resp = http::get(Updater::LATEST_API)?;
        resp.ensure_success()?;
        let mut body = Vec::new();
        let mut buf = vec![0u8; 16384];
        loop {
            let n = resp.read(&mut buf)?;
            if n == 0 {
                break;
            }
            body.extend_from_slice(&buf[..n]);
            if Instant::now() > deadline {
                return Err(UpdateError::Timeout);
            }
        }
        parse_release(&String::from_utf8_lossy(&body), Updater::current())
    }
    /// C# `await InstallAsync(rel, progress)`: downloads and swaps the exe, then starts the new version (`--updated`).
    /// `done(true)` on success; false if it couldn't (any failure). Progress is reported at most every 100 ms.
    pub fn install_async(rel: Release, progress: Option<UiProgress<Progress>>, done: impl FnOnce(bool) + 'static) {
        crate::forms::app::spawn(move || Updater::install_blocking(&rel, progress.as_ref()), done);
    }
    /// The blocking part of `install_async` (worker thread).
    pub(crate) fn install_blocking(rel: &Release, progress: Option<&UiProgress<Progress>>) -> bool {
        let fresh = Updater::sibling("new");
        // A panic fails the install like any error (the C# catch took every exception).
        let steps = or_on_panic(|| Updater::install_steps(rel, progress, &fresh), || Err("the update failed unexpectedly".into()));
        match steps {
            Ok(ok) => ok,
            Err(e) => {
                Log::error(&e);
                if fresh.is_file() {
                    let _ = std::fs::remove_file(&fresh);
                }
                false
            }
        }
    }
    /// Download, verify, swap, restart. `Ok(false)` when the download does not match its published SHA-256; `Err`
    /// for everything the C# caught (and logged) as an exception.
    fn install_steps(rel: &Release, progress: Option<&UiProgress<Progress>>, fresh: &Path) -> Result<bool, String> {
        let report = |done: i64, total: i64, verifying: bool| {
            if let Some(p) = progress {
                p.report(Progress { done, total, verifying });
            }
        };
        let exe = crate::sys::env::process_path();
        let old = Updater::sibling("old");
        {
            let mut resp = http::get(&rel.asset_url).map_err(|e| e.to_string())?;
            resp.ensure_success().map_err(|e| e.to_string())?;
            let total = resp.content_length().unwrap_or(0) as i64;
            let mut done = 0i64;
            let mut fs = File::create(fresh).map_err(|e| format!("{}: {e}", fresh.display()))?;
            let mut buf = vec![0u8; 81920];
            let mut last_report: Option<Instant> = None;
            report(0, total, false);
            loop {
                let n = resp.read(&mut buf).map_err(|e| e.to_string())?;
                if n == 0 {
                    break;
                }
                fs.write_all(&buf[..n]).map_err(|e| format!("{}: {e}", fresh.display()))?;
                done += n as i64;
                if last_report.is_none_or(|t| t.elapsed() >= Duration::from_millis(100)) {
                    last_report = Some(Instant::now());
                    report(done, total, false);
                }
            }
            fs.flush().map_err(|e| format!("{}: {e}", fresh.display()))?;
            report(done, total, false);
        }

        if let Some(sha) = &rel.sha256 {
            report(0, 0, true);
            let actual = sha256_hex(fresh).map_err(|e| format!("{}: {e}", fresh.display()))?;
            if actual != sha.to_lowercase() {
                let _ = std::fs::remove_file(fresh);
                return Ok(false);
            }
        }

        if old.is_file() {
            std::fs::remove_file(&old).map_err(|e| format!("{}: {e}", old.display()))?;
        }
        move_file(&exe, &old)?;
        if let Err(e) = move_file(fresh, &exe) {
            move_file(&old, &exe)?;
            return Err(e);
        }

        // C# Process.Start(exe, "--updated") with UseShellExecute = false (CreateProcess).
        if !crate::sys::process::start(&exe, &["--updated"]) {
            return Err(format!("{} could not be started", exe.display()));
        }
        Ok(true)
    }
    /// Removes the previous exe left behind by an update (`<exe>.old`, errors ignored).
    pub fn cleanup_old() {
        let old = Updater::sibling("old");
        if old.is_file() {
            // Still locked: try next start.
            let _ = std::fs::remove_file(&old);
        }
    }
    /// C# `OpenPage(url)`: opens a page in the default browser.
    pub fn open_page(url: &str) {
        crate::sys::process::shell_open(url);
    }
    /// The running exe's path with another extension (`.new`, `.old`).
    pub(crate) fn sibling(ext: &str) -> PathBuf {
        let mut p = crate::sys::env::process_path();
        let name = format!("{}.{ext}", p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
        p.set_file_name(name);
        p
    }
}

/// C# `Version.TryParse(s)`: two to four dot-separated components, each `int.TryParse` (invariant, white space and a
/// sign allowed) and not negative; then `Normalize` (a missing build is 0, the revision is dropped).
fn parse_dotnet_version(s: &str) -> Option<Version3> {
    let parts: Vec<&str> = s.split('.').collect();
    if !(2..=4).contains(&parts.len()) {
        return None;
    }
    let mut v = [0u32; 4];
    for (k, p) in parts.iter().enumerate() {
        let n = try_parse_int(p)?;
        if n < 0 {
            return None;
        }
        v[k] = n as u32;
    }
    Some(Version3 { major: v[0], minor: v[1], build: if parts.len() >= 3 { v[2] } else { 0 } })
}

/// A property of a JSON object (C# `JsonElement.GetProperty`: throws when missing or not an object).
fn prop<'a>(v: &'a Value, name: &str) -> Result<&'a Value, UpdateError> {
    match v {
        Value::Object(m) => m.get(name).ok_or_else(|| UpdateError::Json(format!("no \"{name}\""))),
        _ => Err(UpdateError::Json(format!("not an object where \"{name}\" was expected"))),
    }
}

/// C# `JsonElement.GetString()`: the string, None for null, an error for anything else.
fn string_of(v: &Value, name: &str) -> Result<Option<String>, UpdateError> {
    match v {
        Value::String(s) => Ok(Some(s.clone())),
        Value::Null => Ok(None),
        _ => Err(UpdateError::Json(format!("\"{name}\" is not a string"))),
    }
}

/// The C# `CheckAsync` after the download: the newest release (GitHub's `releases/latest` JSON) if it is newer than
/// `current` and carries an asset named `Shelves.exe`.
fn parse_release(json: &str, current: Version3) -> Result<Option<Release>, UpdateError> {
    let r: Value = serde_json::from_str(json).map_err(|e| UpdateError::Json(e.to_string()))?;
    let tag = string_of(prop(&r, "tag_name")?, "tag_name")?.unwrap_or_default();
    let Some(v) = parse_dotnet_version(tag.trim_start_matches(['v', 'V'])) else { return Ok(None) };
    if v <= current {
        return Ok(None);
    }
    let Value::Array(assets) = prop(&r, "assets")? else { return Err(UpdateError::Json("\"assets\" is not an array".into())) };
    for a in assets {
        let name = string_of(prop(a, "name")?, "name")?;
        if !name.is_some_and(|n| eq_ignore_case(&n, Updater::ASSET_NAME)) {
            continue;
        }
        let sha = match a.get("digest") {
            Some(d) => string_of(d, "digest")?.and_then(|ds| ds.strip_prefix("sha256:").map(String::from)),
            None => None,
        };
        let page_url = string_of(prop(&r, "html_url")?, "html_url")?.unwrap_or_else(Updater::releases_page);
        let asset_url = string_of(prop(a, "browser_download_url")?, "browser_download_url")?.unwrap_or_default();
        return Ok(Some(Release { version: v, tag, page_url, asset_url, sha256: sha }));
    }
    Ok(None)
}

/// C# `Convert.ToHexString(SHA256.HashData(file)).ToLowerInvariant()`.
fn sha256_hex(path: &Path) -> std::io::Result<String> {
    let mut f = File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 81920];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// C# `File.Move(from, to)`: fails when `to` exists (MoveFileEx without MOVEFILE_REPLACE_EXISTING). Renaming the
/// running exe is allowed.
fn move_file(from: &Path, to: &Path) -> Result<(), String> {
    use windows::Win32::Storage::FileSystem::{MOVEFILE_COPY_ALLOWED, MoveFileExW};
    use windows::core::HSTRING;
    unsafe { MoveFileExW(&HSTRING::from(from.as_os_str()), &HSTRING::from(to.as_os_str()), MOVEFILE_COPY_ALLOWED) }
        .map_err(|e| format!("Moving {} to {}: {}", from.display(), to.display(), e.message()))
}

/// A minimal blocking HTTP GET over WinHTTP (system proxy settings, SChannel and the system certificate store, redirects
/// followed), with the C# client's default headers.
mod http {
    use super::{HTTP_TIMEOUT, UpdateError, Updater};
    use std::ffi::c_void;
    use windows::Win32::Networking::WinHttp::*;
    use windows::core::{HSTRING, PCWSTR};

    /// A WinHTTP handle, closed on drop.
    struct Handle(*mut c_void);

    impl Drop for Handle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = WinHttpCloseHandle(self.0);
                }
            }
        }
    }

    /// An open response. Fields drop in order: request, connection, session.
    pub(super) struct Response {
        req: Handle,
        _conn: Handle,
        _session: Handle,
    }

    fn fail(e: windows::core::Error) -> UpdateError {
        // WinHTTP errors arrive as HRESULT_FROM_WIN32(code).
        let code = e.code().0 as u32 & 0xFFFF;
        if code == ERROR_WINHTTP_TIMEOUT {
            UpdateError::Timeout
        } else {
            let msg = e.message();
            UpdateError::Http(if msg.is_empty() { format!("WinHTTP error {code}") } else { format!("{msg} ({code})") })
        }
    }

    fn last_error() -> UpdateError {
        fail(windows::core::Error::from_thread())
    }

    /// `https://host[:port]/path?query` split into (secure, host, port, path and query).
    pub(super) fn split_url(url: &str) -> Option<(bool, String, u16, String)> {
        let (secure, rest) = if let Some(r) = url.strip_prefix("https://") {
            (true, r)
        } else {
            let r = url.strip_prefix("http://")?;
            (false, r)
        };
        let cut = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let (authority, tail) = rest.split_at(cut);
        let tail = tail.split('#').next().unwrap_or("");
        let path = if tail.is_empty() {
            "/".to_owned()
        } else if tail.starts_with('?') {
            format!("/{tail}")
        } else {
            tail.to_owned()
        };
        let authority = authority.rsplit('@').next().unwrap_or(authority);
        // (GitHub's URLs have no IPv6 literals; a bracketed host is not handled.)
        let (host, port) = match authority.rsplit_once(':') {
            Some((h, p)) => (h.to_owned(), p.parse::<u16>().ok()?),
            None => (authority.to_owned(), if secure { 443 } else { 80 }),
        };
        if host.is_empty() {
            return None;
        }
        Some((secure, host, port, path))
    }

    /// Sends a GET and waits for the response headers.
    pub(super) fn get(url: &str) -> Result<Response, UpdateError> {
        let (secure, host, port, path) = split_url(url).ok_or_else(|| UpdateError::Http(format!("Invalid URL: {url}")))?;
        let timeout = HTTP_TIMEOUT.as_millis() as i32;
        unsafe {
            let agent = HSTRING::from(format!("Shelves/{}", Updater::current_text()));
            let session = Handle(WinHttpOpen(&agent, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0));
            if session.0.is_null() {
                return Err(last_error());
            }
            WinHttpSetTimeouts(session.0, timeout, timeout, timeout, timeout).map_err(fail)?;
            let conn = Handle(WinHttpConnect(session.0, &HSTRING::from(host.as_str()), port, 0));
            if conn.0.is_null() {
                return Err(last_error());
            }
            let flags = if secure { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
            let req = Handle(WinHttpOpenRequest(
                conn.0,
                &HSTRING::from("GET"),
                &HSTRING::from(path.as_str()),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                flags,
            ));
            if req.0.is_null() {
                return Err(last_error());
            }
            let accept: Vec<u16> = "Accept: application/vnd.github+json".encode_utf16().collect();
            WinHttpAddRequestHeaders(req.0, &accept, WINHTTP_ADDREQ_FLAG_ADD).map_err(fail)?;
            WinHttpSendRequest(req.0, None, None, 0, 0, 0).map_err(fail)?;
            WinHttpReceiveResponse(req.0, std::ptr::null_mut()).map_err(fail)?;
            Ok(Response { req, _conn: conn, _session: session })
        }
    }

    impl Response {
        /// The final status code (after redirects).
        pub(super) fn status(&self) -> u32 {
            let mut status = 0u32;
            let mut size = std::mem::size_of::<u32>() as u32;
            let ok = unsafe {
                WinHttpQueryHeaders(
                    self.req.0,
                    WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                    PCWSTR::null(),
                    Some(&mut status as *mut u32 as *mut c_void),
                    &mut size,
                    std::ptr::null_mut(),
                )
            };
            if ok.is_ok() { status } else { 0 }
        }
        /// C# `EnsureSuccessStatusCode()`: 200..=299.
        pub(super) fn ensure_success(&self) -> Result<(), UpdateError> {
            let s = self.status();
            if (200..=299).contains(&s) {
                Ok(())
            } else {
                Err(UpdateError::Http(format!("Response status code does not indicate success: {s}.")))
            }
        }
        /// The Content-Length header, if any.
        pub(super) fn content_length(&self) -> Option<u64> {
            let mut len = 0u64;
            let mut size = std::mem::size_of::<u64>() as u32;
            let ok = unsafe {
                WinHttpQueryHeaders(
                    self.req.0,
                    WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER64,
                    PCWSTR::null(),
                    Some(&mut len as *mut u64 as *mut c_void),
                    &mut size,
                    std::ptr::null_mut(),
                )
            };
            ok.is_ok().then_some(len)
        }
        /// Reads body bytes into `buf`; 0 at the end.
        pub(super) fn read(&mut self, buf: &mut [u8]) -> Result<usize, UpdateError> {
            let mut n = 0u32;
            unsafe { WinHttpReadData(self.req.0, buf.as_mut_ptr() as *mut c_void, buf.len() as u32, &mut n) }.map_err(fail)?;
            Ok(n as usize)
        }
    }
}

/// `work()`, or `fallback()` when it panics (the panic hook has logged it): worker results still reach the UI.
fn or_on_panic<T>(work: impl FnOnce() -> T, fallback: impl FnOnce() -> T) -> T {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).unwrap_or_else(|_| fallback())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panicking_worker_still_reports_a_failure() {
        let r: Result<Option<Release>, UpdateError> =
            or_on_panic(|| panic!("check failed"), || Err(UpdateError::Http("the update check failed unexpectedly".into())));
        assert!(matches!(r, Err(UpdateError::Http(_))));
        assert_eq!(or_on_panic(|| 7, || 0), 7);
    }

    #[test]
    fn versions_parse_and_compare_like_the_csharp() {
        assert_eq!(Version3::parse("v1.2.3"), Some(Version3 { major: 1, minor: 2, build: 3 }));
        assert_eq!(Version3::parse("1.3"), Some(Version3 { major: 1, minor: 3, build: 0 }));
        assert_eq!(Version3::parse("x1.2"), None);
        assert!(Version3::parse("1.10.0").unwrap() > Version3::parse("1.9.9").unwrap());
        assert_eq!(Version3::parse("2.0.1").unwrap().to_string(), "2.0.1");
        assert_eq!(Updater::current_text(), env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn dotnet_version_parse_needs_two_to_four_parts() {
        assert_eq!(parse_dotnet_version("1.2.3"), Some(Version3 { major: 1, minor: 2, build: 3 }));
        assert_eq!(parse_dotnet_version("1.2"), Some(Version3 { major: 1, minor: 2, build: 0 }));
        assert_eq!(parse_dotnet_version("1.2.3.4"), Some(Version3 { major: 1, minor: 2, build: 3 }));
        assert_eq!(parse_dotnet_version(" 1 . 2 "), Some(Version3 { major: 1, minor: 2, build: 0 }));
        assert_eq!(parse_dotnet_version("1"), None);
        assert_eq!(parse_dotnet_version("1.2.3.4.5"), None);
        assert_eq!(parse_dotnet_version("1.2.3-beta"), None);
        assert_eq!(parse_dotnet_version("1.-2"), None);
        assert_eq!(parse_dotnet_version(""), None);
    }

    fn release_json(tag: &str, assets: &str) -> String {
        format!(r#"{{"tag_name": "{tag}", "html_url": "https://github.com/medovanx/shelves/releases/tag/{tag}", "assets": [{assets}]}}"#)
    }

    const ASSET: &str = r#"{"name": "shelves.EXE", "browser_download_url": "https://example.test/Shelves.exe", "digest": "sha256:ABCdef"}"#;

    #[test]
    fn a_newer_release_with_the_exe_is_offered() {
        let cur = Version3 { major: 1, minor: 2, build: 3 };
        let other = r#"{"name": "Shelves.zip", "browser_download_url": "x"}"#;
        let r = parse_release(&release_json("v1.3.0", &format!("{other}, {ASSET}")), cur).unwrap().unwrap();
        assert_eq!(r.version, Version3 { major: 1, minor: 3, build: 0 });
        assert_eq!(r.tag, "v1.3.0");
        assert_eq!(r.page_url, "https://github.com/medovanx/shelves/releases/tag/v1.3.0");
        assert_eq!(r.asset_url, "https://example.test/Shelves.exe");
        assert_eq!(r.sha256.as_deref(), Some("ABCdef"));
    }

    #[test]
    fn same_older_odd_or_assetless_releases_are_not_offered() {
        let cur = Version3 { major: 1, minor: 2, build: 3 };
        assert_eq!(parse_release(&release_json("v1.2.3", ASSET), cur), Ok(None));
        assert_eq!(parse_release(&release_json("V1.2", ASSET), cur), Ok(None));
        assert_eq!(parse_release(&release_json("v2", ASSET), cur), Ok(None));
        assert_eq!(parse_release(&release_json("v2.0.0-rc1", ASSET), cur), Ok(None));
        assert_eq!(parse_release(&release_json("v2.0", ""), cur), Ok(None));
    }

    #[test]
    fn digest_and_page_fallbacks() {
        let cur = Version3 { major: 1, minor: 0, build: 0 };
        let a = r#"{"name": "Shelves.exe", "browser_download_url": "u", "digest": "md5:00"}"#;
        let json = r#"{"tag_name": "v2.0", "html_url": null, "assets": [A]}"#.replace('A', a);
        let r = parse_release(&json, cur).unwrap().unwrap();
        assert_eq!(r.sha256, None);
        assert_eq!(r.page_url, Updater::releases_page());
        let a = r#"{"name": "Shelves.exe", "browser_download_url": "u", "digest": null}"#;
        let r = parse_release(&release_json("v2.0", a), cur).unwrap().unwrap();
        assert_eq!(r.sha256, None);
    }

    #[test]
    fn broken_json_is_an_error() {
        let cur = Version3 { major: 1, minor: 0, build: 0 };
        assert!(matches!(parse_release("not json", cur), Err(UpdateError::Json(_))));
        assert!(matches!(parse_release(r#"{"assets": []}"#, cur), Err(UpdateError::Json(_))));
        assert!(matches!(parse_release(r#"{"tag_name": 5}"#, cur), Err(UpdateError::Json(_))));
        assert!(matches!(parse_release(r#"{"tag_name": "v2.0"}"#, cur), Err(UpdateError::Json(_))));
        // A tag that is not a version stops before the assets are read.
        assert_eq!(parse_release(r#"{"tag_name": null}"#, cur), Ok(None));
    }

    #[test]
    fn urls_split_into_host_port_and_path() {
        assert_eq!(
            http::split_url(Updater::LATEST_API),
            Some((true, "api.github.com".to_owned(), 443, "/repos/medovanx/shelves/releases/latest".to_owned()))
        );
        assert_eq!(
            http::split_url("http://example.test:8080/a/b?x=1#frag"),
            Some((false, "example.test".to_owned(), 8080, "/a/b?x=1".to_owned()))
        );
        assert_eq!(http::split_url("https://example.test"), Some((true, "example.test".to_owned(), 443, "/".to_owned())));
        assert_eq!(http::split_url("https://example.test?q"), Some((true, "example.test".to_owned(), 443, "/?q".to_owned())));
        assert_eq!(http::split_url("ftp://example.test/"), None);
        assert_eq!(http::split_url(""), None);
    }

    #[test]
    fn sha256_of_a_file_is_lower_hex() {
        let dir = std::env::temp_dir().join(format!("shelves-sha-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("abc.bin");
        std::fs::write(&p, b"abc").unwrap();
        assert_eq!(sha256_hex(&p).unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
