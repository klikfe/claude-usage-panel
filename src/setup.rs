//! The setup window. One exe is installer, app and uninstaller: a copy named "...Setup" opens this window,
//! `--update` replaces the installed app without asking, and `--uninstall` removes it.
use crate::claude::{self, Auth, Found};
use crate::gfx::*;
use crate::hud::PAD;
use crate::panel::{button, toggle};
use crate::settings::{self, Settings};
use crate::update::VERSION;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const NAME: &str = "Claude usage panel";
const KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\ClaudeUsage");

fn var(k: &str) -> PathBuf { PathBuf::from(std::env::var_os(k).unwrap_or_default()) }
fn home() -> PathBuf { var("LOCALAPPDATA").join("Programs").join("ClaudeUsage") }
fn target() -> PathBuf { home().join("ClaudeUsage.exe") }
fn start_menu() -> PathBuf { var("APPDATA").join("Microsoft/Windows/Start Menu/Programs").join(format!("{NAME}.lnk")) }
fn desktop() -> Option<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as _));
        Some(PathBuf::from(s?).join(format!("{NAME}.lnk")))
    }
}

fn shortcut(at: &Path, exe: &Path) -> Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        l.SetPath(&HSTRING::from(exe))?;
        l.SetDescription(w!("Claude limits and live token use"))?;
        l.cast::<IPersistFile>()?.Save(&HSTRING::from(at), true)
    }
}

/// Asks a running panel to save and close, and waits until its file is free.
fn stop_app() -> bool {
    unsafe {
        let Ok(h) = FindWindowW(w!("ClaudeUsagePanel"), None) else { return true };
        let mut pid = 0;
        GetWindowThreadProcessId(h, Some(&mut pid));
        let Ok(p) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) else { return true };
        let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
        let gone = WaitForSingleObject(p, 10_000) == WAIT_OBJECT_0;
        let _ = CloseHandle(p);
        gone
    }
}

/// Copies this exe into place and registers it for the current user only, so no admin rights are needed.
/// `new` carries the choices of a fresh install; an update keeps what is there.
fn install(new: Option<Picks>) -> std::result::Result<(), String> {
    let exe = target();
    if !stop_app() { return Err("The running panel did not close. Quit it and try again.".into()) }
    let say = |e: std::io::Error| format!("Could not write the app: {e}");
    // Written rather than copied, so the browser's "downloaded file" mark does not come along.
    let body = std::env::current_exe().and_then(std::fs::read).map_err(say)?;
    std::fs::create_dir_all(home()).map_err(say)?;
    let tmp = exe.with_extension("new");
    std::fs::write(&tmp, &body).and_then(|_| std::fs::rename(&tmp, &exe)).map_err(say)?;
    if let Some(Picks { mini, startup, auto, desk }) = new {
        let mut st = Settings::load();
        (st.mini, st.auto_update) = (mini, auto);
        st.save();
        shortcut(&start_menu(), &exe).map_err(|e| format!("Could not add the Start menu entry: {}", e.message()))?;
        if let Some(d) = desktop() { if desk { let _ = shortcut(&d, &exe); } else { let _ = std::fs::remove_file(d); } }
        settings::set_autostart_to(startup, &exe);
    } else if settings::autostart() {
        settings::set_autostart_to(true, &exe);
    }
    let text = |k: PCWSTR, v: &str| unsafe { let v = HSTRING::from(v); let _ = RegSetKeyValueW(HKEY_CURRENT_USER, KEY, k, REG_SZ.0, Some(v.as_ptr() as _), (v.len() as u32 + 1) * 2); };
    text(w!("DisplayName"), NAME);
    text(w!("DisplayVersion"), VERSION);
    text(w!("DisplayIcon"), &exe.display().to_string());
    text(w!("InstallLocation"), &home().display().to_string());
    text(w!("UninstallString"), &format!("\"{}\" --uninstall", exe.display()));
    for (k, v) in [(w!("NoModify"), 1u32), (w!("NoRepair"), 1), (w!("EstimatedSize"), (body.len() >> 10) as u32)] {
        unsafe { let _ = RegSetKeyValueW(HKEY_CURRENT_USER, KEY, k, REG_DWORD.0, Some(&v as *const _ as _), 4); }
    }
    Ok(())
}

/// Removes everything `install` and the app created. Claude Code and its sign-in are not touched.
fn uninstall() -> std::result::Result<(), String> {
    if !stop_app() { return Err("The running panel did not close. Quit it and try again.".into()) }
    settings::set_autostart_to(false, &target());
    let _ = std::fs::remove_file(start_menu());
    if let Some(d) = desktop() { let _ = std::fs::remove_file(d); }
    for f in ["settings.json", "usage.json", "update.txt"] { let _ = std::fs::remove_file(settings::folder().join(f)); }
    // Only goes if nothing else is in it.
    let _ = std::fs::remove_dir(settings::folder());
    unsafe { let _ = RegDeleteTreeW(HKEY_CURRENT_USER, KEY); }
    Ok(())
}
/// A program cannot delete itself while it runs, so a hidden command does it a moment later.
fn erase() {
    use std::os::windows::process::CommandExt;
    let (exe, dir) = (target(), home());
    if exe.is_file() { let _ = claude::hidden("cmd.exe").current_dir(std::env::temp_dir()).raw_arg(format!("/c ping -n 3 127.0.0.1 >nul & del /q \"{}\" & rmdir \"{}\"", exe.display(), dir.display())).spawn(); }
}

fn launch() { let _ = std::process::Command::new(target()).current_dir(home()).spawn(); }

fn update() {
    if let Err(e) = install(None) { unsafe { MessageBoxW(None, &HSTRING::from(format!("The update was not installed.\n\n{e}")), &HSTRING::from(NAME), MB_ICONWARNING); } }
    launch();
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode { Setup, Update, Remove }
fn mode() -> Option<Mode> {
    let a = std::env::args().nth(1).unwrap_or_default();
    let named = std::env::current_exe().ok().and_then(|p| p.file_stem().map(|s| s.to_string_lossy().to_lowercase().contains("setup"))).unwrap_or(false);
    match a.as_str() { "--update" => Some(Mode::Update), "--uninstall" => Some(Mode::Remove), "--setup" => Some(Mode::Setup), _ if named => Some(Mode::Setup), _ => None }
}
/// Handles the setup duties of this exe. Returns false when it should run as the panel.
pub fn run() -> bool {
    match mode() {
        None => return false,
        Some(Mode::Update) => update(),
        Some(m) => { let _ = window(m == Mode::Remove); }
    }
    true
}

const W: f32 = 460.0;
const H: f32 = 424.0;
const L: f32 = 32.0;
const CW: f32 = W - 2.0 * L;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Id { Next, Back, Close, Full, Mini, Startup, Auto, Desktop, GetClaude, SignIn }
#[derive(Clone, Copy, PartialEq, Debug)]
enum Page { Welcome, Options, Claude, Done, Remove, Removed }
/// What the user picked on the options page.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Picks { mini: bool, startup: bool, auto: bool, desk: bool }

/// What the background work has found out so far.
struct Link { found: Option<Found>, homes: String, auth: Option<Auth>, getting: bool, signing: bool, failed: bool, installed: Option<std::result::Result<(), String>> }
static LINK: Mutex<Link> = Mutex::new(Link { found: None, homes: String::new(), auth: None, getting: false, signing: false, failed: false, installed: None });
static PAGE: AtomicUsize = AtomicUsize::new(0);

#[derive(PartialEq)]
enum Look { Button, Main, Switch, Card, Close }
struct Item { id: Id, q: R, icon: &'static str, label: &'static str, look: Look, on: bool, live: bool }
struct Wizard { page: Page, fade: f32, pick: Picks, busy: bool, error: String, hover: Vec<(Id, f32, f32)>, hot: Option<Id>, held: Option<Id>, focus: Option<Id> }

impl Wizard {
    fn new(remove: bool) -> Self {
        // Reinstalling starts from what is set up now.
        let (had, st) = (target().is_file(), Settings::load());
        let pick = Picks { mini: st.mini, startup: !had || settings::autostart(), auto: st.auto_update, desk: had && desktop().is_some_and(|d| d.is_file()) };
        Wizard { page: if remove { Page::Remove } else { Page::Welcome }, fade: 0.0, pick, busy: false, error: String::new(), hover: vec![], hot: None, held: None, focus: None }
    }

    fn items(&self) -> Vec<Item> {
        let k = LINK.lock().unwrap();
        let (y, free) = (H - 60.0, !self.busy);
        let mut v = vec![Item { id: Id::Close, q: r(W - 42.0, 14.0, 28.0, 28.0), icon: "", label: "", look: Look::Close, on: false, live: free }];
        let mut add = |id, q, icon, label, look, on, live| v.push(Item { id, q, icon, label, look, on, live });
        let next = r(L + CW - 160.0, y, 160.0, 34.0);
        let back = r(L, y, 100.0, 34.0);
        match self.page {
            Page::Welcome => add(Id::Next, next, "\u{E72A}", "Get started", Look::Main, false, true),
            Page::Options => {
                let w = (CW - 12.0) / 2.0;
                add(Id::Full, r(L, 126.0, w, 84.0), "", "Full", Look::Card, !self.pick.mini, free);
                add(Id::Mini, r(L + w + 12.0, 126.0, w, 84.0), "", "Minimal", Look::Card, self.pick.mini, free);
                add(Id::Startup, r(L, 224.0, CW, 32.0), "", "Start with Windows", Look::Switch, self.pick.startup, free);
                add(Id::Auto, r(L, 258.0, CW, 32.0), "", "Update automatically", Look::Switch, self.pick.auto, free);
                add(Id::Desktop, r(L, 292.0, CW, 32.0), "", "Desktop shortcut", Look::Switch, self.pick.desk, free);
                add(Id::Next, next, "\u{E896}", if self.busy { "Installing" } else { "Install" }, Look::Main, false, free);
                add(Id::Back, back, "\u{E72B}", "Back", Look::Button, false, free);
            }
            Page::Claude => {
                let at = |y: f32| r(L + CW - 116.0, y, 104.0, 34.0);
                if matches!(k.found, Some(Found::Missing | Found::Old)) { add(Id::GetClaude, at(158.0), "\u{E896}", if k.getting { "Installing" } else if k.found == Some(Found::Old) { "Update" } else { "Install" }, Look::Button, false, !k.getting) }
                if matches!(k.found, Some(Found::At(_))) && matches!(k.auth, Some(Auth::Out | Auth::NoPlan)) { add(Id::SignIn, at(226.0), "\u{E77B}", if k.signing { "Waiting" } else { "Sign in" }, Look::Button, false, !k.signing) }
                add(Id::Next, next, "\u{E72A}", if k.auth == Some(Auth::In) { "Continue" } else { "Skip for now" }, Look::Main, false, !k.getting);
            }
            Page::Done => add(Id::Next, next, "\u{E8A7}", "Open the panel", Look::Main, false, true),
            Page::Remove => {
                add(Id::Next, next, "\u{E74D}", if self.busy { "Removing" } else { "Remove" }, Look::Main, false, free);
                add(Id::Back, back, "\u{E711}", "Keep it", Look::Button, false, free);
            }
            Page::Removed => add(Id::Next, next, "\u{E73E}", "Close", Look::Main, false, true),
        }
        v
    }

    fn go(&mut self, p: Page) { self.page = p; self.fade = 0.0; self.focus = None; self.error.clear(); PAGE.store((p == Page::Claude) as usize, Relaxed) }

    /// Returns true when the window should close.
    fn press(&mut self, id: Id) -> bool {
        match id {
            Id::Close => return !self.busy,
            Id::Full => self.pick.mini = false,
            Id::Mini => self.pick.mini = true,
            Id::Startup => self.pick.startup = !self.pick.startup,
            Id::Auto => self.pick.auto = !self.pick.auto,
            Id::Desktop => self.pick.desk = !self.pick.desk,
            Id::Back => if self.page == Page::Remove { return true } else { self.go(Page::Welcome) },
            Id::Next => match self.page {
                Page::Welcome => self.go(Page::Options),
                Page::Options | Page::Remove => {
                    self.busy = true;
                    self.error.clear();
                    let (remove, pick) = (self.page == Page::Remove, self.pick);
                    std::thread::spawn(move || { let r = if remove { uninstall() } else { install(Some(pick)) }; LINK.lock().unwrap().installed = Some(r) });
                }
                Page::Claude => self.go(Page::Done),
                Page::Done => { launch(); return true }
                Page::Removed => return true,
            },
            Id::GetClaude => {
                let mut k = LINK.lock().unwrap();
                (k.getting, k.failed) = (true, false);
                std::thread::spawn(|| { let ok = claude::install(); let mut k = LINK.lock().unwrap(); (k.getting, k.failed) = (false, !ok); k.found = None });
            }
            Id::SignIn => if let Some(Found::At(p)) = { let f = LINK.lock().unwrap().found.clone(); f } {
                LINK.lock().unwrap().signing = true;
                std::thread::spawn(move || { if let Ok(mut c) = claude::sign_in(&p) { let _ = c.wait(); } LINK.lock().unwrap().signing = false });
            },
        }
        false
    }

    /// Returns whether anything is still moving.
    fn tick(&mut self, dt: f32) -> bool {
        let mut m = ease(&mut self.fade, 1.0, 11.0, dt, 0.004);
        let done = LINK.lock().unwrap().installed.take();
        if let Some(d) = done {
            self.busy = false;
            m = true;
            match d { Ok(()) => self.go(if self.page == Page::Remove { Page::Removed } else { Page::Claude }), Err(e) => self.error = e }
        }
        for i in self.items() {
            let on = i.on as u8 as f32;
            if !self.hover.iter().any(|h| h.0 == i.id) { self.hover.push((i.id, 0.0, on)) }
            let h = self.hover.iter_mut().find(|h| h.0 == i.id).unwrap();
            m |= ease(&mut h.1, (i.live && self.hot == Some(i.id)) as u8 as f32, 16.0, dt, 0.01);
            m |= ease(&mut h.2, on, 15.0, dt, 0.002);
        }
        m
    }

    fn draw(&self, c: &Canvas) {
        let p = c.pal;
        c.with(PAD, PAD, 1.0, || {
            c.sheet(r(0.0, 0.0, W, H), 1.0);
            c.logo(L + 9.0, 29.0, 9.5, 1.0);
            c.text(NAME, Font::Value, r(L + 27.0, 18.0, 220.0, 22.0), Align::L, p.text, 1.0);
            if !matches!(self.page, Page::Remove | Page::Removed) {
                let w = (CW - 18.0) / 4.0;
                for i in 0..4 { let at = i <= self.page as usize; c.fill(r(L + i as f32 * (w + 6.0), 56.0, w, 2.0), 1.0, if at { p.accent } else { p.line }, if at { 1.0 } else { 0.14 }) }
            }
            let lines = |y: f32, col: Rgb, s: &str| for (i, l) in s.lines().enumerate() { c.text(l, Font::Body, r(L, y + i as f32 * 20.0, CW + 20.0, 20.0), Align::L, col, 1.0) };
            let head = |s: &str| c.text(s, Font::Head, r(L, 76.0, CW + 20.0, 38.0), Align::L, p.text, 1.0);
            c.with((1.0 - self.fade) * 10.0, 0.0, self.fade * self.fade, || {
                match self.page {
                    Page::Welcome => {
                        head("Your Claude limits, in view");
                        lines(130.0, p.text, "Keeps your 5-hour and weekly limits, live token use and\na clock in a corner of your screen.");
                        lines(188.0, p.dim, "You need a paid Claude plan. If you don't have Claude Code\nyet, this setup can install it for you.");
                        lines(246.0, p.dim, "It installs just for you, with no admin password.");
                    }
                    Page::Options => head("Choose your setup"),
                    Page::Claude => {
                        head("Connect Claude");
                        let k = LINK.lock().unwrap();
                        let card = |y: f32, name: &str, msg: &str, ok: Option<bool>| {
                            c.cut(r(L, y, CW, 58.0), 8.0, Some((p.line, 0.04)), Some((p.line, 0.14)));
                            let col = match ok { Some(true) => p.accent, Some(false) => p.warn, None => p.dim };
                            c.text(match ok { Some(true) => "\u{E73E}", Some(false) => "\u{E7BA}", None => "\u{E895}" }, Font::Icon, r(L + 12.0, y + 19.0, 20.0, 20.0), Align::C, col, 1.0);
                            c.text(name, Font::Value, r(L + 44.0, y + 10.0, 200.0, 18.0), Align::L, p.text, 1.0);
                            c.text(msg, Font::Small, r(L + 44.0, y + 30.0, if ok == Some(true) { CW - 56.0 } else { CW - 166.0 }, 16.0), Align::L, p.dim, 1.0);
                        };
                        let there = format!("Found in {}", k.homes);
                        let (msg, ok) = match &k.found {
                            _ if k.getting => ("Downloading, a few minutes", None),
                            _ if k.failed => ("Couldn't install, try again", Some(false)),
                            None => ("Looking on this PC", None),
                            Some(Found::Missing) => ("Not found in any editor or terminal", Some(false)),
                            Some(Found::Old) => ("Needs a newer version", Some(false)),
                            Some(Found::At(_)) => (there.as_str(), Some(true)),
                        };
                        card(146.0, "Claude Code", msg, ok);
                        let (msg, ok) = match (ok, k.auth) {
                            (Some(true), Some(Auth::In)) => ("Signed in", Some(true)),
                            (Some(true), _) if k.signing => ("Finish in your browser", None),
                            (Some(true), Some(Auth::Out)) => ("Not signed in", Some(false)),
                            (Some(true), Some(Auth::NoPlan)) => ("No Claude plan on this login", Some(false)),
                            (Some(true), _) => ("Checking", None),
                            _ => ("Needs Claude Code first", None),
                        };
                        card(214.0, "Your account", msg, ok);
                        lines(288.0, p.dim, "You sign in on Anthropic's own page. This app never sees\nyour password or login.");
                    }
                    Page::Done => {
                        head("You're all set");
                        lines(130.0, p.text, "Drag the panel to any corner you like.");
                        lines(162.0, p.dim, "To change how it looks, click the Claude icon in the\ntaskbar tray, next to the clock.");
                    }
                    Page::Remove => { head("Remove the panel?"); lines(130.0, p.dim, "This removes the app and its settings. Claude Code stays\ninstalled and signed in."); }
                    Page::Removed => { head("It's removed"); lines(130.0, p.dim, "The app and its settings are gone."); }
                }
                if !self.error.is_empty() { c.text(&self.error, Font::Small, r(L, H - 86.0, CW, 16.0), Align::L, p.crit, 1.0) }
                for i in self.items().iter().filter(|i| i.id != Id::Close) {
                    let (_, hov, val) = *self.hover.iter().find(|h| h.0 == i.id).unwrap_or(&(i.id, 0.0, 0.0));
                    let q = i.q;
                    c.with(0.0, 0.0, if i.live { 1.0 } else { 0.5 }, || match i.look {
                        Look::Switch => {
                            c.text(i.label, Font::Body, r(q.x, q.y, 240.0, q.h), Align::L, p.text, 1.0);
                            toggle(c, q, val, hov);
                        }
                        Look::Card => {
                            c.cut(q, 8.0, Some((mix(p.line, p.accent, val), 0.04 + 0.08 * val)), Some((mix(p.line, p.accent, val), 0.14 + 0.2 * hov + 0.6 * val)));
                            c.text(i.label, Font::Value, r(q.x + 14.0, q.y + 9.0, 80.0, 18.0), Align::L, p.text, 1.0);
                            c.text(if i.id == Id::Full { "Everything" } else { "Limits and time" }, Font::Small, r(q.x + 14.0, q.y + 27.0, 90.0, 16.0), Align::L, p.dim, 1.0);
                            // A small sketch of each style.
                            let (x, w) = (q.x + q.w - 70.0, 56.0);
                            let bar = |y: f32, f: f32| { c.fill(r(x + 6.0, y, w - 12.0, 2.5), 1.0, p.line, 0.2); c.fill(r(x + 6.0, y, (w - 12.0) * f, 2.5), 1.0, p.accent, 1.0) };
                            if i.id == Id::Full {
                                c.cut(r(x, q.y + 9.0, w, 66.0), 5.0, Some((p.bottom, 1.0)), Some((p.line, 0.25)));
                                c.fill(r(x + 6.0, q.y + 16.0, 20.0, 5.0), 1.0, p.text, 0.8);
                                bar(q.y + 28.0, 0.45);
                                bar(q.y + 36.0, 0.25);
                                for (n, h) in [5.0, 9.0, 4.0, 11.0, 7.0, 10.0, 6.0].into_iter().enumerate() { c.fill(r(x + 6.0 + n as f32 * 6.4, q.y + 56.0 - h, 4.0, h), 0.0, p.accent, 0.6) }
                                for n in 0..2 { c.fill(r(x + 6.0, q.y + 61.0 + n as f32 * 5.0, 44.0 - 10.0 * n as f32, 2.0), 1.0, p.line, 0.3) }
                            } else {
                                c.cut(r(x, q.y + 25.0, w, 34.0), 5.0, Some((p.bottom, 1.0)), Some((p.line, 0.25)));
                                c.dot(x + 9.0, q.y + 34.0, 2.5, p.accent, 1.0);
                                c.fill(r(x + 14.0, q.y + 32.0, 14.0, 4.0), 1.0, p.text, 0.8);
                                bar(q.y + 42.0, 0.45);
                                bar(q.y + 50.0, 0.25);
                            }
                        }
                        _ => button(c, q, i.icon, i.label, if self.page == Page::Remove && i.look == Look::Main { p.crit } else { p.accent }, hov, self.held == Some(i.id), i.look == Look::Main),
                    });
                    if self.focus == Some(i.id) { c.cut(q.grow(3.0), 8.0, None, Some((p.soft, 1.0))) }
                }
            });
            let hov = self.hover.iter().find(|h| h.0 == Id::Close).map_or(0.0, |h| h.1);
            let (x, y, k) = (W - 28.0, 28.0, 4.0);
            c.line(x - k, y - k, x + k, y + k, 1.3, mix(p.dim, p.accent, hov), 1.0);
            c.line(x + k, y - k, x - k, y + k, 1.3, mix(p.dim, p.accent, hov), 1.0);
        });
    }

    fn at(&self, x: f32, y: f32) -> Option<Id> { self.items().into_iter().find(|i| i.live && i.q.has(x, y)).map(|i| i.id) }
}

enum Ev { Down(f32, f32), Move(f32, f32), Up(f32, f32), Key(u16), Leave, Close }
thread_local! { static EVENTS: RefCell<Vec<Ev>> = const { RefCell::new(Vec::new()) } }

extern "system" fn wndproc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let k = unsafe { GetDpiForWindow(h) } as f32 / 96.0;
    let k = if k > 0.0 { fit(h, k) } else { 1.0 };
    let (x, y) = ((l.0 & 0xFFFF) as i16 as f32 / k - PAD, (l.0 >> 16 & 0xFFFF) as i16 as f32 / k - PAD);
    let push = |e| EVENTS.with(|q| q.borrow_mut().push(e));
    match m {
        WM_LBUTTONDOWN => push(Ev::Down(x, y)),
        WM_LBUTTONUP => push(Ev::Up(x, y)),
        WM_MOUSEMOVE => push(Ev::Move(x, y)),
        windows::Win32::UI::Controls::WM_MOUSELEAVE => push(Ev::Leave),
        WM_KEYDOWN => push(Ev::Key(w.0 as u16)),
        WM_CLOSE => push(Ev::Close),
        _ => return unsafe { DefWindowProcW(h, m, w, l) },
    }
    LRESULT(0)
}
/// The drawing scale: the monitor's own, or smaller if the window would not fit.
fn fit(h: HWND, dpi: f32) -> f32 {
    use windows::Win32::Graphics::Gdi::*;
    unsafe {
        let mut i = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut i);
        let a = i.rcWork;
        dpi.min((a.right - a.left) as f32 / (W + 2.0 * PAD)).min((a.bottom - a.top) as f32 / (H + 2.0 * PAD)).max(0.5)
    }
}

fn window(remove: bool) -> Result<()> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let inst: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = w!("ClaudeUsageSetup");
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: inst, lpszClassName: class, hCursor: LoadCursorW(None, IDC_ARROW)?, hIcon: LoadIconW(Some(inst), PCWSTR(1 as _)).unwrap_or_default(), ..Default::default() });
        let h = CreateWindowExW(WS_EX_LAYERED | WS_EX_APPWINDOW, class, &HSTRING::from(format!("{NAME} setup")), WS_POPUP | WS_SYSMENU | WS_MINIMIZEBOX, 0, 0, 1, 1, None, None, Some(inst), None)?;
        let mut scale = fit(h, GetDpiForWindow(h) as f32 / 96.0);
        let size = |k: f32| (((W + 2.0 * PAD) * k) as i32, ((H + 2.0 * PAD) * k) as i32);
        let mut at = {
            let mut a = RECT::default();
            SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut a as *mut _ as _), Default::default())?;
            let s = size(scale);
            ((a.left + a.right - s.0) / 2, (a.top + a.bottom - s.1) / 2)
        };
        if !remove {
            std::thread::spawn(|| loop {
                if PAGE.load(Relaxed) == 1 && !LINK.lock().unwrap().getting {
                    let f = claude::find();
                    let a = if let Found::At(p) = &f { Some(claude::auth(p)) } else { None };
                    let homes = claude::homes();
                    let mut k = LINK.lock().unwrap();
                    k.homes = homes;
                    if matches!(f, Found::At(_)) { k.failed = false }
                    (k.found, k.auth) = (Some(f), a);
                }
                std::thread::sleep(Duration::from_millis(1500));
            });
        }
        let g = Gfx::new()?;
        let mut s = Surface::new(&g)?;
        let mut w = Wizard::new(remove);
        let pal = Palette::of(&Settings::default());
        let (start, mut last) = (Instant::now(), Instant::now());
        let mut drag: Option<(i32, i32)> = None;
        let mut shown = false;
        let mut drawn = Instant::now();
        let mut msg = MSG::default();
        loop {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() { DispatchMessageW(&msg); }
            let mut c = POINT::default();
            let _ = GetCursorPos(&mut c);
            for e in EVENTS.with(|q| std::mem::take(&mut *q.borrow_mut())) {
                let quit = match e {
                    Ev::Close => !w.busy,
                    Ev::Down(x, y) => { SetCapture(h); w.held = w.at(x, y); w.focus = None; if w.held.is_none() { drag = Some((c.x - at.0, c.y - at.1)) } false }
                    Ev::Move(x, y) => {
                        let _ = TrackMouseEvent(&mut TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 });
                        w.hot = w.at(x, y);
                        false
                    }
                    Ev::Leave => { w.hot = None; false }
                    Ev::Up(x, y) => { let _ = ReleaseCapture(); drag = None; let i = w.held.take(); i.is_some() && i == w.at(x, y) && w.press(i.unwrap()) }
                    Ev::Key(0x1B) => !w.busy,
                    Ev::Key(0x09) => {
                        let v: Vec<Id> = w.items().into_iter().filter(|i| i.live && i.id != Id::Close).map(|i| i.id).collect();
                        let n = v.len().max(1);
                        let step = if GetKeyState(VK_SHIFT.0 as i32) < 0 { n - 1 } else { 1 };
                        w.focus = v.get(w.focus.and_then(|f| v.iter().position(|i| *i == f)).map_or(0, |i| (i + step) % n)).copied();
                        false
                    }
                    Ev::Key(0x0D | 0x20) => { let id = w.focus.unwrap_or(Id::Next); w.items().iter().any(|i| i.id == id && i.live) && w.press(id) }
                    Ev::Key(_) => false,
                };
                if quit {
                    let _ = ShowWindow(h, SW_HIDE);
                    if w.page == Page::Removed { erase() }
                    return Ok(());
                }
            }
            if let Some(d) = drag { at = (c.x - d.0, c.y - d.1) }
            scale = fit(h, GetDpiForWindow(h) as f32 / 96.0);
            // A mouse can send a thousand moves a second; drawing keeps its own pace.
            if last.elapsed() >= Duration::from_millis(if drag.is_some() { 7 } else { 15 }) {
                let dt = last.elapsed().as_secs_f32().min(0.05);
                last = Instant::now();
                let t = start.elapsed().as_secs_f32();
                // Drawn while something moves, and a few times a second for news from the background work.
                let full = w.tick(dt) || t < 0.4 || drawn.elapsed() > Duration::from_millis(250);
                if (full || drag.is_some()) && !IsIconic(h).as_bool() {
                    if full { drawn = last }
                    let _ = s.frame(h, &g, pal, 0.5, at, size(scale), scale, (t * 5.0).min(1.0), if full { None } else { Some(&[]) }, &[], |c| w.draw(c));
                }
                if !shown { shown = true; let _ = ShowWindow(h, SW_SHOW); let _ = SetForegroundWindow(h); }
            }
            MsgWaitForMultipleObjectsEx(None, 8, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Draws every page: `PREVIEW=<dir> cargo test wizard -- --ignored`
    #[test]
    #[ignore]
    fn wizard_pages() {
        let dir = std::env::var("PREVIEW").unwrap();
        let g = Gfx::new().unwrap();
        let mut s = Surface::new(&g).unwrap();
        let mut w = Wizard::new(false);
        let k = 1.5;
        let mut shot = |w: &mut Wizard, n: &str| {
            for _ in 0..200 { w.tick(0.05); }
            let _ = s.frame(HWND::default(), &g, Palette::of(&Settings::default()), 0.5, (0, 0), (((W + 2.0 * PAD) * k) as i32, ((H + 2.0 * PAD) * k) as i32), k, 1.0, None, &[], |c| w.draw(c));
            s.dump(&format!("{dir}/wiz-{n}"));
        };
        shot(&mut w, "0");
        w.page = Page::Options; shot(&mut w, "1");
        w.page = Page::Claude;
        (LINK.lock().unwrap().found) = Some(Found::Missing); shot(&mut w, "2a");
        { let mut l = LINK.lock().unwrap(); l.found = Some(Found::At("x".into())); l.homes = "VS Code, Cursor and the terminal".into(); l.auth = Some(Auth::Out); } shot(&mut w, "2b");
        LINK.lock().unwrap().auth = Some(Auth::In); shot(&mut w, "2c");
        w.page = Page::Done; shot(&mut w, "3");
        w.page = Page::Remove; shot(&mut w, "4");
        w.page = Page::Options; w.error = "Could not write the app: access is denied".into(); shot(&mut w, "5");
    }
    /// An idle setup window must settle, or it redraws all the time.
    #[test]
    fn settles_when_idle() {
        let mut w = Wizard::new(false);
        for _ in 0..600 { w.tick(0.016); }
        assert!(!w.tick(0.016));
    }
    #[test]
    fn pages_lead_to_the_end_and_controls_do_not_overlap() {
        let mut w = Wizard::new(false);
        let clear = |w: &Wizard| { let v = w.items(); for (i, a) in v.iter().enumerate() { for b in &v[i + 1..] { let (a, b) = (a.q, b.q); assert!(a.x + a.w <= b.x || b.x + b.w <= a.x || a.y + a.h <= b.y || b.y + b.h <= a.y) } } };
        clear(&w);
        assert!(!w.press(Id::Next) && w.page == Page::Options);
        clear(&w);
        let on = w.pick;
        assert!(!w.press(Id::Startup) && w.pick.startup != on.startup);
        assert!(!w.press(Id::Mini) && w.pick.mini && !w.press(Id::Full) && !w.pick.mini);
        assert!(!w.press(Id::Back) && w.page == Page::Welcome);
        w.go(Page::Claude);
        assert!(!w.press(Id::Next) && w.page == Page::Done);
    }
}
