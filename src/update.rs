//! Finds, checks and starts updates. Releases live on GitHub; see release.ps1.
use std::ffi::c_void;
use std::sync::Mutex;
use std::time::Duration;
use windows::core::{w, Error, Result, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Networking::WinHttp::*;
use windows::Win32::Security::Cryptography::{BCryptHash, BCRYPT_SHA256_ALG_HANDLE};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const REPO: &str = "big1111big/claude-usage-panel";
/// Tests build with this set to a local folder server; real builds always use GitHub over HTTPS.
const BASE: Option<&str> = option_env!("UPDATE_BASE");

#[derive(Clone, PartialEq, Debug)]
pub enum State { Idle, Checking, Current, Ready(String, String), Getting, Failed }
static STATE: Mutex<State> = Mutex::new(State::Idle);

pub fn state() -> State { STATE.lock().unwrap().clone() }
fn set(s: State) { *STATE.lock().unwrap() = s }

struct H(*mut c_void);
impl Drop for H { fn drop(&mut self) { unsafe { let _ = WinHttpCloseHandle(self.0); } } }

pub fn get(url: &str, max: usize) -> Result<Vec<u8>> {
    unsafe {
        let ok = |p: *mut c_void| if p.is_null() { Err(Error::from_thread()) } else { Ok(H(p)) };
        let wide: Vec<u16> = url.encode_utf16().collect();
        let mut u = URL_COMPONENTS { dwStructSize: size_of::<URL_COMPONENTS>() as u32, dwHostNameLength: u32::MAX, dwUrlPathLength: u32::MAX, ..Default::default() };
        WinHttpCrackUrl(&wide, 0, &mut u)?;
        let part = |p: PWSTR, n: u32| HSTRING::from_wide(std::slice::from_raw_parts(p.0, n as usize));
        let (host, path) = (part(u.lpszHostName, u.dwHostNameLength), part(u.lpszUrlPath, u.dwUrlPathLength));
        let secure = u.nScheme == WINHTTP_INTERNET_SCHEME_HTTPS;
        let s = ok(WinHttpOpen(w!("claude-usage-panel"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0))?;
        WinHttpSetTimeouts(s.0, 10_000, 10_000, 15_000, 30_000)?;
        let c = ok(WinHttpConnect(s.0, &host, u.nPort, 0))?;
        // Redirects are followed, but never from HTTPS to plain HTTP (WinHTTP's default).
        let r = ok(WinHttpOpenRequest(c.0, w!("GET"), &path, PCWSTR::null(), PCWSTR::null(), std::ptr::null(), if secure { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) }))?;
        WinHttpSendRequest(r.0, None, None, 0, 0, 0)?;
        WinHttpReceiveResponse(r.0, std::ptr::null_mut())?;
        let (mut code, mut n) = (0u32, 4u32);
        WinHttpQueryHeaders(r.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, PCWSTR::null(), Some(&mut code as *mut _ as _), &mut n, std::ptr::null_mut())?;
        let fail = || Error::from_hresult(windows::Win32::Foundation::E_FAIL);
        if code != 200 { return Err(fail()) }
        let mut body = Vec::new();
        let mut buf = vec![0u8; 32 << 10];
        loop {
            let mut n = 0;
            WinHttpReadData(r.0, buf.as_mut_ptr() as _, buf.len() as u32, &mut n)?;
            if n == 0 { return Ok(body) }
            body.extend_from_slice(&buf[..n as usize]);
            if body.len() > max { return Err(fail()) }
        }
    }
}

fn sha256(b: &[u8]) -> String {
    let mut h = [0u8; 32];
    if unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, b, &mut h) }.is_err() { return String::new() }
    h.iter().map(|b| format!("{b:02x}")).collect()
}

fn parts(v: &str) -> Option<[u32; 3]> {
    let mut p = v.split('.').map(|n| n.parse().ok());
    let r = [p.next()??, p.next()??, p.next()??];
    p.next().is_none().then_some(r)
}
fn newer(v: &str) -> bool { parts(v) > parts(VERSION) }

fn look() -> State {
    let url = match BASE { Some(b) => format!("{b}/latest.json"), None => format!("https://github.com/{REPO}/releases/latest/download/latest.json") };
    let Some(j) = get(&url, 64 << 10).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()) else { return State::Failed };
    match (j["version"].as_str(), j["sha256"].as_str()) {
        (Some(v), Some(h)) if newer(v) => State::Ready(v.into(), h.to_lowercase()),
        (Some(_), Some(_)) => State::Current,
        _ => State::Failed,
    }
}

/// Downloads the new setup, checks it arrived intact, and hands over to it.
fn fetch(v: &str, hash: &str) -> bool {
    let url = match BASE { Some(b) => format!("{b}/ClaudeUsageSetup.exe"), None => format!("https://github.com/{REPO}/releases/download/v{v}/ClaudeUsageSetup.exe") };
    let Ok(b) = get(&url, 64 << 20) else { return false };
    if sha256(&b) != hash { return false }
    let dir = std::env::temp_dir().join("ClaudeUsageUpdate");
    let exe = dir.join("ClaudeUsageSetup.exe");
    let _ = std::fs::write(tried_file(), v);
    std::fs::create_dir_all(&dir).is_ok() && std::fs::write(&exe, b).is_ok() && std::process::Command::new(exe).arg("--update").spawn().is_ok()
}

/// The last version handed to its setup. Automatic updating tries each version once, so an install that
/// fails cannot restart the panel over and over; the button still works.
fn tried_file() -> std::path::PathBuf { crate::settings::folder().join("update.txt") }
pub fn tried(v: &str) -> bool { std::fs::read_to_string(tried_file()).is_ok_and(|t| t == v) }

/// What the menu button does: check, or install the update already found. `done` runs after each change.
pub fn press(done: impl Fn() + Send + 'static) {
    let now = state();
    if matches!(now, State::Checking | State::Getting) { return }
    std::thread::spawn(move || {
        if let State::Ready(v, h) = now {
            set(State::Getting);
            done();
            // On success the new setup closes this app, so the button stays on "Updating".
            if !fetch(&v, &h) { set(State::Failed) }
        } else {
            set(State::Checking);
            done();
            set(look());
        }
        done();
    });
}

/// Looks shortly after start and then every six hours. Installing is up to the panel: by itself if the
/// user allows that, otherwise from the button.
pub fn watch(done: impl Fn()) {
    std::thread::sleep(Duration::from_secs(20));
    loop {
        if !matches!(state(), State::Ready(..) | State::Getting | State::Checking) {
            let s = look();
            if matches!(s, State::Ready(..)) { set(s); done() }
        }
        std::thread::sleep(Duration::from_secs(6 * 3600));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn versions_and_hash() {
        assert!(newer("99.0.0") && !newer(VERSION) && !newer("0.9.9") && !newer("99.0") && !newer("v99.0.0"));
        assert_eq!(sha256(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
}
