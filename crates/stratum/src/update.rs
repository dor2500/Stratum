//! Update check: asks GitHub for the latest Stratum release and, when it is newer,
//! downloads its installer. Network work runs on a background thread and reports
//! back to the main window with `WM_APP_UPDATE`.

use std::ffi::c_void;
use std::path::PathBuf;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Networking::WinHttp::*;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::ids::WM_APP_UPDATE;

const API_URL: &str = "https://api.github.com/repos/dor2500/Stratum/releases/latest";
pub const RELEASES_URL: &str = "https://github.com/dor2500/Stratum/releases/latest";

pub enum Outcome {
    /// A newer release exists.
    Newer { version: String, setup_url: String },
    /// This copy is the latest release.
    Current,
    /// The installer of a newer release was saved here.
    Downloaded { path: PathBuf },
    Failed(String),
}

/// wParam values sent with `WM_APP_UPDATE`.
pub const AUTO: usize = 0;
pub const MANUAL: usize = 1;
pub const DOWNLOAD: usize = 2;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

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

fn last_error() -> String {
    std::io::Error::last_os_error().to_string()
}

/// HTTPS GET through WinHTTP (system proxy settings, redirects followed).
pub fn http_get(url: &str) -> Result<Vec<u8>, String> {
    let rest = url.strip_prefix("https://").ok_or("Only https addresses are supported.")?;
    let (host, path) = rest.split_once('/').map(|(h, p)| (h, format!("/{p}"))).unwrap_or((rest, "/".into()));
    let agent = wide(&format!("Stratum/{}", env!("CARGO_PKG_VERSION")));
    let host_w = wide(host);
    let path_w = wide(&path);
    let verb = wide("GET");
    unsafe {
        let session = Handle(WinHttpOpen(
            PCWSTR(agent.as_ptr()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ));
        if session.0.is_null() {
            return Err(last_error());
        }
        let _ = WinHttpSetTimeouts(session.0, 10_000, 10_000, 15_000, 30_000);
        let conn = Handle(WinHttpConnect(session.0, PCWSTR(host_w.as_ptr()), 443, 0));
        if conn.0.is_null() {
            return Err(last_error());
        }
        let req = Handle(WinHttpOpenRequest(
            conn.0,
            PCWSTR(verb.as_ptr()),
            PCWSTR(path_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        ));
        if req.0.is_null() {
            return Err(last_error());
        }
        let headers: Vec<u16> = "Accept: application/vnd.github+json\r\n".encode_utf16().collect();
        WinHttpSendRequest(req.0, Some(&headers), None, 0, 0, 0).map_err(|e| e.message())?;
        WinHttpReceiveResponse(req.0, std::ptr::null_mut()).map_err(|e| e.message())?;
        let mut status = 0u32;
        let mut len = 4u32;
        let mut index = 0u32;
        WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status as *mut u32 as *mut c_void),
            &mut len,
            &mut index,
        )
        .map_err(|e| e.message())?;
        if status != 200 {
            return Err(format!("HTTP {status}"));
        }
        let mut body = Vec::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let mut read = 0u32;
            WinHttpReadData(req.0, buf.as_mut_ptr() as *mut c_void, buf.len() as u32, &mut read).map_err(|e| e.message())?;
            if read == 0 {
                break;
            }
            body.extend_from_slice(&buf[..read as usize]);
        }
        Ok(body)
    }
}

/// The string value that follows `"key":` at `from` or later, with its end offset.
fn json_string(text: &str, key: &str, from: usize) -> Option<(String, usize)> {
    let pat = format!("\"{key}\"");
    let at = from + text[from..].find(&pat)? + pat.len();
    let rest = text[at..].trim_start().strip_prefix(':')?.trim_start();
    let start = text.len() - rest.len();
    let rest = rest.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = rest.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => return Some((out, start + 1 + i + 1)),
            '\\' => {
                if let Some((_, e)) = chars.next() {
                    out.push(match e {
                        'n' => '\n',
                        't' => '\t',
                        other => other,
                    });
                }
            }
            c => out.push(c),
        }
    }
    None
}

fn parse_version(v: &str) -> Vec<u64> {
    v.trim().trim_start_matches(['v', 'V']).split(['.', '-']).map_while(|p| p.parse().ok()).collect()
}

/// True if version `a` is newer than `b` ("1.10.0" > "1.9.2").
pub fn is_newer(a: &str, b: &str) -> bool {
    let (mut a, mut b) = (parse_version(a), parse_version(b));
    let n = a.len().max(b.len());
    a.resize(n, 0);
    b.resize(n, 0);
    a > b
}

/// Latest release: (version without the "v", installer URL).
pub fn latest() -> Result<(String, String), String> {
    let body = http_get(API_URL)?;
    let text = String::from_utf8_lossy(&body);
    let (tag, _) = json_string(&text, "tag_name", 0).ok_or("The answer from GitHub had no version.")?;
    let mut pos = 0;
    let mut setup = None;
    while let Some((url, end)) = json_string(&text, "browser_download_url", pos) {
        if url.to_ascii_lowercase().ends_with("-setup.exe") {
            setup = Some(url);
            break;
        }
        pos = end;
    }
    let setup = setup.ok_or("The latest release has no installer.")?;
    Ok((tag.trim_start_matches(['v', 'V']).to_string(), setup))
}

fn post(hwnd: HWND, kind: usize, outcome: Outcome) {
    let p = Box::into_raw(Box::new(outcome));
    unsafe {
        if PostMessageW(Some(hwnd), WM_APP_UPDATE, WPARAM(kind), LPARAM(p as isize)).is_err() {
            drop(Box::from_raw(p));
        }
    }
}

/// Starts a check; the result arrives as `WM_APP_UPDATE` with `kind` (AUTO or MANUAL).
pub fn check(hwnd: HWND, kind: usize) {
    let h = hwnd.0 as isize;
    std::thread::spawn(move || {
        let hwnd = HWND(h as *mut c_void);
        let outcome = match latest() {
            Ok((version, setup_url)) if is_newer(&version, env!("CARGO_PKG_VERSION")) => Outcome::Newer { version, setup_url },
            Ok(_) => Outcome::Current,
            Err(e) => Outcome::Failed(e),
        };
        post(hwnd, kind, outcome);
    });
}

/// Downloads the installer into %TEMP%; the result arrives as `WM_APP_UPDATE` / DOWNLOAD.
pub fn download(hwnd: HWND, version: String, url: String) {
    let h = hwnd.0 as isize;
    std::thread::spawn(move || {
        let hwnd = HWND(h as *mut c_void);
        let outcome = match http_get(&url) {
            Ok(bytes) if bytes.starts_with(b"MZ") => {
                let path = std::env::temp_dir().join(format!("Stratum-{version}-setup.exe"));
                match std::fs::write(&path, &bytes) {
                    Ok(()) => Outcome::Downloaded { path },
                    Err(e) => Outcome::Failed(e.to_string()),
                }
            }
            Ok(_) => Outcome::Failed("The downloaded file is not a program.".into()),
            Err(e) => Outcome::Failed(e),
        };
        post(hwnd, DOWNLOAD, outcome);
    });
}

/// True when this copy runs from the installer's folder (%LOCALAPPDATA%\Programs\Stratum).
pub fn is_installed() -> bool {
    let (Ok(exe), Some(local)) = (std::env::current_exe(), std::env::var_os("LOCALAPPDATA")) else {
        return false;
    };
    let dir = PathBuf::from(local).join("Programs").join("Stratum");
    exe.parent().is_some_and(|p| p.to_string_lossy().eq_ignore_ascii_case(&dir.to_string_lossy()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(is_newer("1.2.0", "1.1.0"));
        assert!(is_newer("v1.10.0", "1.9.9"));
        assert!(is_newer("2.0", "1.9.9"));
        assert!(!is_newer("1.1.0", "1.1.0"));
        assert!(!is_newer("1.0.9", "1.1"));
    }

    #[test]
    fn json() {
        let t = r#"{"tag_name": "v1.2.0","assets":[{"browser_download_url":"https://x/Stratum-1.2.0-portable.zip"},{"browser_download_url":"https://x/Stratum-1.2.0-setup.exe"}]}"#;
        assert_eq!(json_string(t, "tag_name", 0).unwrap().0, "v1.2.0");
        let (a, end) = json_string(t, "browser_download_url", 0).unwrap();
        assert!(a.ends_with(".zip"));
        assert!(json_string(t, "browser_download_url", end).unwrap().0.ends_with("setup.exe"));
    }
}

#[cfg(test)]
mod network_tests {
    /// Talks to GitHub: `cargo test -p stratum -- --ignored`.
    #[test]
    #[ignore]
    fn latest_release_installer_downloads() {
        let (version, url) = super::latest().expect("latest release");
        assert!(!version.is_empty());
        let bytes = super::http_get(&url).expect("installer download");
        assert!(bytes.starts_with(b"MZ") && bytes.len() > 1_000_000, "{} bytes", bytes.len());
    }
}
