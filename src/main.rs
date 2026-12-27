#![windows_subsystem = "windows"]
//! Claude usage panel: pinned to a screen corner, customized from its tray icon.
mod claude;
mod gfx;
mod hud;
mod logs;
mod panel;
mod settings;
mod setup;
mod update;
mod usage;
mod util;

use gfx::*;
use hud::{Hud, PAD};
use panel::{Act, Panel};
use settings::Settings;
use std::cell::RefCell;
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};
use util::now_ms;
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::*;
use windows::Win32::System::SystemServices::GUID_CONSOLE_DISPLAY_STATE;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const TRAY: u32 = WM_APP + 1;
const DATA: u32 = WM_APP + 2;
const SHOW: u32 = WM_APP + 3;
/// Sent by the account window: look again now.
pub const LOOK: u32 = WM_APP + 4;

/// Window messages only queue these; the main loop handles them, so no handler ever re-enters another.
enum Ev { Down(HWND, i32, i32), Move(HWND, i32, i32), Up(HWND, i32, i32), Wheel(i32), Leave, Menu, Key(u16), Blur, Data, Display, Screen(bool), Taskbar, Quit }
thread_local! { static EVENTS: RefCell<Vec<Ev>> = const { RefCell::new(Vec::new()) } }
static USAGE: Mutex<Option<usage::Usage>> = Mutex::new(None);
/// The 5-hour percentage at each reading, for the logs thread.
static SEEN: Mutex<Vec<(i64, f32)>> = Mutex::new(Vec::new());
static LOGS: Mutex<Option<logs::Snapshot>> = Mutex::new(None);
/// (refresh now, start of the 5-hour window, time of the last token use, time of the last limit reading)
static POLL: Mutex<(bool, i64, i64, i64)> = Mutex::new((false, 0, 0, 0));
/// Whether the pointer is over the resize corner: 0 no, 1 a "\" corner, 2 a "/" corner.
static ON_GRIP: AtomicU8 = AtomicU8::new(0);
static POKE: Condvar = Condvar::new();

fn refresh() { POLL.lock().unwrap().0 = true; POKE.notify_all() }
fn push(e: Ev) { EVENTS.with(|q| q.borrow_mut().push(e)) }

extern "system" fn wndproc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let (x, y) = ((l.0 & 0xFFFF) as i16 as i32, (l.0 >> 16 & 0xFFFF) as i16 as i32);
    match m {
        LOOK => refresh(),
        WM_LBUTTONDOWN => push(Ev::Down(h, x, y)),
        WM_LBUTTONUP => push(Ev::Up(h, x, y)),
        WM_MOUSEMOVE => push(Ev::Move(h, x, y)),
        WM_MOUSEWHEEL if w.0 & 8 != 0 => push(Ev::Wheel((w.0 >> 16) as i16 as i32)),
        WM_SETCURSOR if ON_GRIP.load(Relaxed) != 0 => { unsafe { SetCursor(LoadCursorW(None, if ON_GRIP.load(Relaxed) == 1 { IDC_SIZENWSE } else { IDC_SIZENESW }).ok()); } return LRESULT(1) }
        WM_MOUSELEAVE => push(Ev::Leave),
        WM_RBUTTONUP | SHOW => push(Ev::Menu),
        WM_KEYDOWN => push(Ev::Key(w.0 as u16)),
        WM_ACTIVATE if w.0 & 0xFFFF == 0 => push(Ev::Blur),
        TRAY => if matches!(l.0 as u32 & 0xFFFF, WM_LBUTTONUP | WM_RBUTTONUP) { push(Ev::Menu) },
        DATA => push(Ev::Data),
        WM_DISPLAYCHANGE | WM_SETTINGCHANGE | WM_DPICHANGED => push(Ev::Display),
        WM_POWERBROADCAST if w.0 as u32 == PBT_POWERSETTINGCHANGE && l.0 != 0 => {
            let s = unsafe { &*(l.0 as *const POWERBROADCAST_SETTING) };
            if s.PowerSetting == GUID_CONSOLE_DISPLAY_STATE { push(Ev::Screen(s.Data[0] != 0)) }
            return LRESULT(1);
        }
        WM_CLOSE | WM_ENDSESSION => push(Ev::Quit),
        _ if m == taskbar_created() => push(Ev::Taskbar),
        _ => return unsafe { DefWindowProcW(h, m, w, l) },
    }
    LRESULT(0)
}

fn taskbar_created() -> u32 {
    static ID: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *ID.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) })
}

/// Work area and scale of the monitor at a point.
fn monitor(p: (i32, i32)) -> (RECT, f32, RECT) {
    unsafe {
        let m = MonitorFromPoint(POINT { x: p.0, y: p.1 }, MONITOR_DEFAULTTOPRIMARY);
        let mut i = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(m, &mut i);
        let (mut x, mut y) = (96, 96);
        let _ = GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut x, &mut y);
        (i.rcWork, x as f32 / 96.0, i.rcMonitor)
    }
}
fn cursor() -> (i32, i32) { let mut p = POINT::default(); unsafe { let _ = GetCursorPos(&mut p); } (p.x, p.y) }

struct App {
    g: Gfx, st: Settings, saved: Settings, hud: Hud, panel: Panel,
    hud_w: HWND, panel_w: HWND, hud_s: Surface, panel_s: Surface,
    scale: f32, panel_scale: f32, panel_at: (i32, i32), /// Where the pointer was when the menu opened.
    panel_from: (i32, i32),
    /// Distance from the docked spot, which springs back to zero.
    off: (f32, f32), drag: Option<(i32, i32)>, sizing: bool, /// Alert level already announced for each limit.
    told: Option<[u8; 2]>, told_update: String, at: (i32, i32), size: (i32, i32),
    fade: f32, hidden: bool, covered: bool, panel_open: bool, closed: Instant, screen_on: bool,
    icon: HICON, tip: String, t: f32, slow: f32, frame: u32, second: u64, redraw: bool, parts: Vec<R>, fx: Vec<Fx>,
    moving: bool, live: bool,
}

impl App {
    fn dock(&self) -> (f32, f32) {
        let (wa, dpi, _) = monitor(self.st.monitor);
        let edge = (self.st.gap - PAD) * dpi;
        let (w, h) = (self.size.0 as f32, self.size.1 as f32);
        (if self.st.corner % 2 == 0 { wa.left as f32 + edge } else { wa.right as f32 - w - edge },
         if self.st.corner < 2 { wa.top as f32 + edge } else { wa.bottom as f32 - h - edge })
    }

    fn resize(&mut self) {
        let (wa, dpi, _) = monitor(self.st.monitor);
        // Never taller than the screen, whatever the size setting.
        self.scale = (dpi * self.st.scale).min((wa.bottom - wa.top) as f32 / (self.hud.height + 2.0 * PAD));
        self.size = (((self.hud.width + 2.0 * PAD) * self.scale).ceil() as i32, ((self.hud.height + 2.0 * PAD) * self.scale).ceil() as i32);
    }

    fn apply_window_flags(&self) {
        unsafe {
            let ex = GetWindowLongPtrW(self.hud_w, GWL_EXSTYLE);
            let bit = WS_EX_TRANSPARENT.0 as isize;
            SetWindowLongPtrW(self.hud_w, GWL_EXSTYLE, if self.st.click_through { ex | bit } else { ex & !bit });
            let _ = SetWindowPos(self.hud_w, Some(if self.st.topmost { HWND_TOPMOST } else { HWND_NOTOPMOST }), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }

    fn tray(&mut self, what: NOTIFY_ICON_MESSAGE) {
        let mut n = NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: self.hud_w, uID: 1, uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP, uCallbackMessage: TRAY, hIcon: self.icon, ..Default::default() };
        for (d, s) in n.szTip.iter_mut().zip(self.tip.encode_utf16().take(127)) { *d = s }
        unsafe { let _ = Shell_NotifyIconW(what, &n); }
    }
    fn set_icon(&mut self) {
        let size = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForSystem()) };
        if let Ok(i) = self.hud_s.icon(&self.g, Palette::of(&self.st), size) {
            let old = std::mem::replace(&mut self.icon, i);
            self.tray(NIM_MODIFY);
            if !old.is_invalid() { unsafe { let _ = DestroyIcon(old); } }
        }
    }

    /// True over the panel corner that faces into the screen.
    fn on_grip(&self, x: i32, y: i32) -> bool {
        let near = ((PAD + 20.0) * self.scale) as i32;
        let gx = if self.st.corner % 2 == 0 { self.size.0 - x } else { x };
        let gy = if self.st.corner < 2 { self.size.1 - y } else { y };
        gx < near && gy < near
    }

    fn fit_panel(&mut self) {
        let (wa, dpi, _) = monitor(self.panel_from);
        let (w, h) = ((wa.right - wa.left) as f32, (wa.bottom - wa.top) as f32);
        self.panel_scale = (dpi * self.st.menu_scale).min(h / (self.panel.tallest() + 2.0 * PAD)).min(w / (panel::W + 2.0 * PAD));
        self.panel_at.0 = self.panel_at.0.min(wa.right - self.panel_size().0).max(wa.left);
    }
    /// Tabs differ in height, so the edge nearest the taskbar stays still.
    fn panel_y(&self) -> i32 {
        let (wa, ..) = monitor(self.panel_from);
        if self.panel_from.1 > (wa.top + wa.bottom) / 2 { wa.bottom - self.panel_size().1 } else { wa.top }
    }

    /// A Windows notification when a limit first reaches the amber or red level.
    fn alert(&mut self) {
        let u = &self.hud.usage;
        if u.status != usage::Status::Ok { return }
        let level = |p: f32| (p >= self.st.warn) as u8 + (p >= self.st.crit) as u8;
        let now = [level(u.five.pct), level(u.week.pct)];
        // The first reading only sets the baseline, so starting the app never raises an alert.
        let old = self.told.replace(now).unwrap_or(now);
        if !self.st.notify { return }
        for (i, (l, name)) in [(&u.five, "5-hour"), (&u.week, "Weekly")].into_iter().enumerate() {
            if now[i] <= old[i] { continue }
            let reset = l.resets.map_or(String::new(), |t| format!("It resets in {}.", util::countdown(t - now_ms())));
            self.toast(&format!("{name} limit at {}", hud::percent(l.pct, self.st.round_up)), if reset.is_empty() { "Claude usage" } else { &reset }, NIIF_WARNING);
        }
    }
    fn toast(&self, title: &str, body: &str, kind: NOTIFY_ICON_INFOTIP_FLAGS) {
        let mut n = NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: self.hud_w, uID: 1, uFlags: NIF_INFO, dwInfoFlags: kind, ..Default::default() };
        for (d, s) in n.szInfoTitle.iter_mut().zip(title.encode_utf16().take(63)) { *d = s }
        for (d, s) in n.szInfo.iter_mut().zip(body.encode_utf16().take(255)) { *d = s }
        unsafe { let _ = Shell_NotifyIconW(NIM_MODIFY, &n); }
    }

    fn open_panel(&mut self) {
        let c = cursor();
        let (wa, dpi, _) = monitor(c);
        self.panel_from = c;
        self.fit_panel();
        let w = self.panel_size().0;
        let h = ((self.panel.tallest() + 2.0 * PAD) * self.panel_scale) as i32;
        let gap = (4.0 * dpi) as i32;
        let mut x = (c.0 - w / 2).clamp(wa.left, (wa.right - w).max(wa.left));
        let y = if c.1 > (wa.top + wa.bottom) / 2 { wa.bottom - h } else { wa.top };
        // Keep the live panel visible beside the controls that change it.
        let (hl, hr) = (self.at.0, self.at.0 + self.size.0);
        if !self.hidden && x < hr && x + w > hl && y < self.at.1 + self.size.1 && y + h > self.at.1 {
            if hl - w - gap >= wa.left { x = hl - w - gap } else if hr + w + gap <= wa.right { x = hr + gap }
        }
        self.panel_at = (x, self.panel_y());
        self.panel_open = true;
        self.panel.hud_hidden = self.hidden;
        unsafe { let _ = ShowWindow(self.panel_w, SW_SHOW); let _ = SetForegroundWindow(self.panel_w); }
    }
    fn close_panel(&mut self) {
        if self.panel_open { self.panel_open = false; self.closed = Instant::now(); self.save() }
    }
    fn panel_size(&self) -> (i32, i32) {
        (((panel::W + 2.0 * PAD) * self.panel_scale) as i32, ((self.panel.height + 2.0 * PAD) * self.panel_scale) as i32)
    }
    fn save(&mut self) { if self.saved != self.st { self.st.save(); self.saved = self.st.clone() } }

    /// Applies whatever a control just changed. Returns true to quit.
    fn act(&mut self, a: Act, before: &Settings) -> bool {
        match a {
            Act::None => {}
            Act::Changed => {
                if before.corner != self.st.corner || before.gap != self.st.gap {
                    let d = self.dock();
                    self.off = (self.at.0 as f32 - d.0, self.at.1 as f32 - d.1);
                }
                if (before.topmost, before.click_through) != (self.st.topmost, self.st.click_through) { self.apply_window_flags() }
                if (before.accent, before.ivory) != (self.st.accent, self.st.ivory) { self.set_icon() }
            }
            Act::Close => self.close_panel(),
            Act::Refresh => refresh(),
            Act::Connect => setup::open_account(),
            Act::Hide => { self.hidden = !self.hidden; self.panel.hud_hidden = self.hidden }
            Act::Update => { let h = self.hud_w.0 as isize; update::press(move || wake(h)) }
            Act::Quit => return true,
        }
        self.moving = true;
        self.redraw |= a != Act::None;
        false
    }

    fn handle(&mut self, e: Ev) -> bool {
        let before = self.st.clone();
        let c = cursor();
        let k = self.panel_scale;
        match e {
            Ev::Quit => return true,
            Ev::Down(h, x, y) if h == self.hud_w => {
                unsafe { SetCapture(h); }
                if self.on_grip(x, y) { self.sizing = true } else { self.drag = Some((c.0 - self.at.0, c.1 - self.at.1)) }
            }
            Ev::Wheel(d) => {
                self.st.scale = ((self.st.scale + d as f32 / 120.0 * 0.05) * 100.0).round().clamp(50.0, 250.0) / 100.0;
                self.moving = true;
            }
            Ev::Down(h, x, y) => {
                unsafe { SetCapture(h); }
                let (x, y) = (x as f32 / k - PAD, y as f32 / k - PAD);
                let a = self.panel.down(&mut self.st, x, y);
                return self.act(a, &before);
            }
            Ev::Move(h, x, y) => {
                if h == self.panel_w {
                    unsafe { let _ = TrackMouseEvent(&mut TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 }); }
                    let a = self.panel.moved(&mut self.st, x as f32 / k - PAD, y as f32 / k - PAD);
                    return self.act(a, &before);
                }
                if self.sizing {
                    // The docked corner stays put; the size follows the pointer.
                    let (_, dpi, _) = monitor(self.st.monitor);
                    let (l, t) = (self.at.0, self.at.1);
                    let dx = if self.st.corner % 2 == 0 { c.0 - l } else { l + self.size.0 - c.0 } as f32 / (self.hud.width + 2.0 * PAD);
                    let dy = if self.st.corner < 2 { c.1 - t } else { t + self.size.1 - c.1 } as f32 / (self.hud.height + 2.0 * PAD);
                    self.st.scale = (dx.max(dy) / dpi).clamp(0.5, 2.5);
                    self.moving = true;
                } else {
                    ON_GRIP.store(if self.drag.is_none() && self.on_grip(x, y) { if matches!(self.st.corner, 0 | 3) { 1 } else { 2 } } else { 0 }, Relaxed);
                }
                if self.drag.is_some() { self.moving = true }
            }
            Ev::Up(h, ..) if h == self.hud_w => {
                unsafe { let _ = ReleaseCapture(); }
                if std::mem::take(&mut self.sizing) { self.save() }
                if self.drag.take().is_some() {
                    // Snap to the nearest corner of the monitor it was dropped on.
                    let mid = (self.at.0 + self.size.0 / 2, self.at.1 + self.size.1 / 2);
                    let (wa, ..) = monitor(c);
                    self.st.monitor = c;
                    self.st.corner = (mid.0 > (wa.left + wa.right) / 2) as usize + 2 * (mid.1 > (wa.top + wa.bottom) / 2) as usize;
                    self.resize();
                    let d = self.dock();
                    self.off = (self.at.0 as f32 - d.0, self.at.1 as f32 - d.1);
                    self.save();
                    self.moving = true;
                }
            }
            Ev::Up(_, x, y) => {
                unsafe { let _ = ReleaseCapture(); }
                let (x, y) = (x as f32 / k - PAD, y as f32 / k - PAD);
                let a = self.panel.up(&mut self.st, x, y);
                // The menu resizes on release, so it does not slide away under the pointer.
                self.fit_panel();
                return self.act(a, &before);
            }
            Ev::Leave => { self.panel.leave(); self.moving = true }
            Ev::Key(vk) => {
                let a = self.panel.key(&mut self.st, vk, unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0);
                return self.act(a, &before);
            }
            Ev::Menu => {
                // The click that closed the panel by taking focus must not reopen it.
                if self.panel_open { self.close_panel() } else if self.closed.elapsed() > Duration::from_millis(250) { self.open_panel() }
                self.moving = true;
            }
            Ev::Blur => { self.close_panel(); self.moving = true }
            Ev::Data => {
                if let Some(u) = USAGE.lock().unwrap().take() { self.hud.usage = u; self.redraw = true; self.alert() }
                if let Some(l) = LOGS.lock().unwrap().take() { self.hud.logs = l }
                if let update::State::Ready(v, _) = update::state() {
                    if self.st.auto_update && !update::tried(&v) {
                        // Not while the menu is in use: updating restarts the panel.
                        if !self.panel_open { let h = self.hud_w.0 as isize; update::press(move || wake(h)) }
                    } else if self.told_update != v {
                        self.toast(&format!("Update {v} is ready"), "Click the Claude icon, then App, to install it.", NIIF_INFO);
                        self.told_update = v;
                    }
                }
                let tip = self.hud.tooltip();
                if tip != self.tip { self.tip = tip; self.tray(NIM_MODIFY) }
                self.moving = true;
            }
            Ev::Display => { self.moving = true; self.redraw = true }
            Ev::Screen(on) => { self.screen_on = on; self.moving = true; self.redraw = true }
            Ev::Taskbar => self.tray(NIM_ADD),
        }
        false
    }

    /// One frame. Returns whether anything is still animating.
    fn tick(&mut self, dt: f32) -> bool {
        self.frame = self.frame.wrapping_add(1);
        self.t += dt * if self.st.motion == 0 { 1.0 } else if self.st.motion == 1 { 0.45 } else { 0.0 };
        let (whole, live) = self.hud.tick(&self.st, dt);
        self.live = live;
        let mut m = false;
        self.resize();
        let show = !self.hidden && !self.covered;
        m |= ease(&mut self.fade, show as u8 as f32, 9.0, dt, 0.004);
        if let Some(d) = self.drag {
            let c = cursor();
            self.at = (c.0 - d.0, c.1 - d.1);
        } else {
            m |= ease(&mut self.off.0, 0.0, 11.0, dt, 0.4);
            m |= ease(&mut self.off.1, 0.0, 11.0, dt, 0.4);
            let d = self.dock();
            self.at = ((d.0 + self.off.0).round() as i32, (d.1 + self.off.1).round() as i32);
        }
        // A full redraw every half second, in step with the clock; in between only small areas change.
        let sec = (now_ms() / 500) as u64;
        let full = whole || self.redraw || sec != self.second;
        if full { self.slow = self.t; self.second = sec; self.redraw = false }
        let pal = Palette::of(&self.st);
        let visible = unsafe { IsWindowVisible(self.hud_w).as_bool() };
        if self.fade > 0.0 {
            let (hud, st, t, slow) = (&self.hud, &self.st, self.t, self.slow);
            hud.parts(st, live, self.frame, &mut self.parts);
            hud.fx(st, t, &mut self.fx);
            let parts = if full { None } else { Some(&self.parts[..]) };
            let _ = self.hud_s.frame(self.hud_w, &self.g, pal, st.glow, self.at, self.size, self.scale, self.fade, parts, &self.fx, |c| hud.draw(c, st, slow, t));
            if !visible { unsafe { let _ = ShowWindow(self.hud_w, SW_SHOWNOACTIVATE); } }
        } else if visible {
            unsafe { let _ = ShowWindow(self.hud_w, SW_HIDE); }
            self.hud_s.release();
        }
        if self.panel_open || self.panel.open > 0.0 {
            let busy = self.panel.tick(&self.st, self.panel_open, dt);
            m |= busy;
            if self.panel.open > 0.0 || self.panel_open {
                self.panel_at.1 = self.panel_y();
                let size = self.panel_size();
                let (p, st, t, slow) = (&self.panel, &self.st, self.t, self.slow);
                let parts = if full || busy { None } else { Some(&[][..]) };
                self.fx.clear();
                if st.motion < 2 && st.sweep && p.open == 1.0 { self.fx.push(beam(PAD, PAD, panel::W, p.height, t)) }
                let _ = self.panel_s.frame(self.panel_w, &self.g, pal, st.glow, self.panel_at, size, self.panel_scale, p.open, parts, &self.fx, |c| p.draw(c, st, slow));
            } else {
                unsafe { let _ = ShowWindow(self.panel_w, SW_HIDE); }
                self.panel_s.release();
            }
        }
        m || whole || self.drag.is_some()
    }
}

/// True when a full-screen app is in front on the panel's monitor.
fn full_screen(st: &Settings) -> bool {
    unsafe {
        let f = GetForegroundWindow();
        if f.is_invalid() || f == GetShellWindow() { return false }
        let mut name = [0u16; 32];
        let n = GetClassNameW(f, &mut name) as usize;
        if String::from_utf16_lossy(&name[..n]) == "WorkerW" { return false }
        let mut q = RECT::default();
        let _ = GetWindowRect(f, &mut q);
        let (_, _, m) = monitor(st.monitor);
        q.left <= m.left && q.top <= m.top && q.right >= m.right && q.bottom >= m.bottom && GetWindowLongPtrW(f, GWL_STYLE) as u32 & WS_CAPTION.0 != WS_CAPTION.0
    }
}

fn wake(hwnd: isize) { unsafe { let _ = PostMessageW(Some(HWND(hwnd as _)), DATA, WPARAM(0), LPARAM(0)); } }
fn update_thread(hwnd: isize) { update::watch(|| wake(hwnd)) }

fn usage_thread(hwnd: isize) {
    let share = |u: &usage::Usage| {
        {
            let mut g = POLL.lock().unwrap();
            if let Some(t) = u.five.resets { g.1 = t - logs::WINDOW }
            g.3 = u.fetched;
        }
        *SEEN.lock().unwrap() = u.seen.clone();
        *USAGE.lock().unwrap() = Some(u.clone());
        unsafe { let _ = PostMessageW(Some(HWND(hwnd as _)), DATA, WPARAM(0), LPARAM(0)); }
    };
    let mut u = usage::Usage::load();
    if u.read_profile() { u.save() }
    u.pace = u.pace.clamp(120, 1800);
    share(&u);
    loop {
        let mut looked = Instant::now();
        loop {
            {
                let mut g = POLL.lock().unwrap();
                let now = now_ms();
                let reset = u.five.resets.is_some_and(|t| t < now);
                // Use on the web or a phone only shows as a moving percentage, so that counts as being in use too.
                let gap = if now - g.2 < 180_000 || u.moved() || reset || u.status != usage::Status::Ok { u.pace } else { u.pace.max(300) };
                // A manual refresh is honoured at most every 10 seconds, and never during a back-off.
                let gap = if g.0 { 10 } else { gap };
                // Something the user just fixed, such as signing in, need not wait.
                let hold = if g.0 && u.status.needs_user() { 0 } else { u.not_before };
                if now >= hold.max(u.fetched + gap * 1000) { g.0 = false; break }
                drop(POKE.wait_timeout(g, Duration::from_secs(2)).unwrap());
            }
            // Claude Code may have looked up the limits itself; that saves us a request.
            if looked.elapsed() > Duration::from_secs(10) {
                looked = Instant::now();
                if u.read_profile() { u.save(); share(&u) }
            }
        }
        let retry = usage::poll(&mut u);
        if retry > 0 { u.pace = (u.pace * 2).min(1800) } else if u.status == usage::Status::Ok { u.pace = (u.pace - 30).max(120) }
        u.not_before = now_ms() + 1000 * if retry > 0 { retry.max(u.pace) } else if u.status == usage::Status::Ok { 0 } else { 60 };
        u.save();
        share(&u);
    }
}

fn logs_thread(hwnd: isize) {
    let mut l = logs::Logs::default();
    let mut last = logs::Snapshot::default();
    let dir = HSTRING::from(util::claude_dir().join("projects").as_path());
    let open = || unsafe { FindFirstChangeNotificationW(&dir, true, FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_SIZE | FILE_NOTIFY_CHANGE_LAST_WRITE) }.ok();
    let mut watch = open();
    loop {
        let (since, read) = { let g = POLL.lock().unwrap(); (g.1.max(now_ms() - logs::WINDOW), g.3) };
        let seen = SEEN.lock().unwrap().clone();
        let s = l.scan(since, read, &seen);
        if s != last {
            if let Some(t) = s.sessions.iter().map(|s| s.last).max() { POLL.lock().unwrap().2 = t }
            last = s.clone();
            *LOGS.lock().unwrap() = Some(s);
            unsafe { let _ = PostMessageW(Some(HWND(hwnd as _)), DATA, WPARAM(0), LPARAM(0)); }
        }
        std::thread::sleep(Duration::from_millis(250));
        // Wake on a log write; the timeout keeps busy states and the flow chart moving.
        let wait = if last.sessions.iter().any(|s| s.busy) { 1500 } else { 4000 };
        match watch {
            Some(h) => unsafe { if WaitForSingleObject(h, wait) == WAIT_OBJECT_0 { let _ = FindNextChangeNotification(h); } },
            None => { std::thread::sleep(Duration::from_millis(wait as u64)); watch = open() }
        }
    }
}

fn main() -> Result<()> {
    if setup::run() { return Ok(()) }
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let class = w!("ClaudeUsagePanel");
        let _one = CreateMutexW(None, true, w!("Local\\ClaudeUsagePanel"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            // Already running: open its customization panel instead.
            if let Ok(h) = FindWindowW(class, None) { let _ = AllowSetForegroundWindow(ASFW_ANY); let _ = PostMessageW(Some(h), SHOW, WPARAM(0), LPARAM(0)); }
            return Ok(());
        }
        let inst: HINSTANCE = GetModuleHandleW(None)?.into();
        let cur = LoadCursorW(None, IDC_ARROW)?;
        for name in [class, w!("ClaudeUsageCustomize")] {
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: inst, lpszClassName: name, hCursor: cur, ..Default::default() });
        }
        let base = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
        let hud_w = CreateWindowExW(base | WS_EX_NOACTIVATE, class, w!("Claude usage"), WS_POPUP, 0, 0, 1, 1, None, None, Some(inst), None)?;
        let panel_w = CreateWindowExW(base, w!("ClaudeUsageCustomize"), w!("Customize Claude usage"), WS_POPUP, 0, 0, 1, 1, None, None, Some(inst), None)?;
        let _ = RegisterPowerSettingNotification(HANDLE(hud_w.0), &GUID_CONSOLE_DISPLAY_STATE, DEVICE_NOTIFY_WINDOW_HANDLE);

        let g = Gfx::new()?;
        let st = Settings::load();
        let (hud_s, panel_s) = (Surface::new(&g)?, Surface::new(&g)?);
        let mut app = App {
            g, saved: st.clone(), st, hud: Hud::new(), panel: Panel::new(), hud_w, panel_w, hud_s, panel_s, scale: 1.0, panel_scale: 1.0, panel_at: (0, 0), panel_from: (0, 0),
            off: (0.0, 0.0), drag: None, sizing: false, told: None, told_update: String::new(), at: (0, 0), size: (1, 1), fade: 0.0, hidden: false, covered: false, panel_open: false, closed: Instant::now() - Duration::from_secs(1),
            screen_on: true, icon: HICON::default(), tip: "Claude usage".into(), t: 0.0, slow: 0.0, frame: 0, second: 0, redraw: true, parts: vec![], fx: vec![], moving: true, live: false,
        };
        app.apply_window_flags();
        app.set_icon();
        app.tray(NIM_ADD);

        let h = hud_w.0 as isize;
        for (n, f) in [("usage", usage_thread as fn(isize)), ("logs", logs_thread), ("update", update_thread)] {
            std::thread::Builder::new().name(n.into()).stack_size(256 << 10).spawn(move || f(h)).expect("thread");
        }

        let timer = CreateWaitableTimerExW(None, None, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS.0)?;
        let mut last = Instant::now();
        let mut cost = 0f32;
        let mut checked = Instant::now();
        let mut msg = MSG::default();
        'run: loop {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() { DispatchMessageW(&msg); }
            let evs = EVENTS.with(|q| std::mem::take(&mut *q.borrow_mut()));
            for e in evs { if app.handle(e) { break 'run } }
            if checked.elapsed() > Duration::from_millis(500) {
                checked = Instant::now();
                let c = app.st.hide_fullscreen && full_screen(&app.st);
                if c != app.covered { app.covered = c; app.moving = true }
            }

            let on_view = app.screen_on && (app.fade > 0.0 || app.panel_open || app.panel.open > 0.0);
            // 120 fps while something moves, 60 for the ambient drift, otherwise just the clock.
            let step = if app.moving { (cost * 1.4).max(1.0 / 120.0) } else if !on_view { 0.5 } else if app.st.mini { 0.25 } else { match app.st.motion { 0 if !app.live => 1.0 / 60.0, 2 if !app.live => 0.25, _ => 1.0 / 30.0 } };
            let gone = last.elapsed().as_secs_f32();
            if gone >= step - 0.0005 {
                last = Instant::now();
                if app.moving || on_view { app.moving = app.tick(gone.min(0.05)) && app.screen_on; cost += (last.elapsed().as_secs_f32() - cost) * 0.2 }
                continue;
            }
            if EVENTS.with(|q| !q.borrow().is_empty()) { continue }
            let due = -(((step - gone) * 1e7) as i64).max(1);
            let _ = SetWaitableTimer(timer, &due, 0, None, None, false);
            MsgWaitForMultipleObjectsEx(Some(&[timer]), INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        }
        app.save();
        app.tray(NIM_DELETE);
        Ok(())
    }
}
