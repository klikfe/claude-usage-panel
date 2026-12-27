use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::System::Registry::*;

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Settings {
    pub accent: usize,
    pub ivory: bool,
    pub bars: bool,
    /// Just the two limits and the time.
    pub mini: bool,
    pub auto_update: bool,
    /// 0 full, 1 calm, 2 off
    pub motion: usize,
    pub scale: f32,
    pub glass: f32,
    pub glow: f32,
    /// The line that slides down the panel and the menu.
    pub sweep: bool,
    /// 0 top left, 1 top right, 2 bottom left, 3 bottom right
    pub corner: usize,
    pub gap: f32,
    /// A point on the chosen monitor.
    pub monitor: (i32, i32),
    pub name: bool,
    pub clock: bool,
    pub seconds: bool,
    pub h24: bool,
    pub flow: bool,
    pub sessions: bool,
    pub width: f32,
    pub menu_scale: f32,
    /// Show what is left instead of what is used.
    pub left: bool,
    /// Whole percentages rounded up, as Claude shows them, instead of one decimal.
    pub round_up: bool,
    pub reset_time: bool,
    pub warn: f32,
    pub crit: f32,
    pub notify: bool,
    /// 0 since the 5-hour window began, 1 since midnight
    pub period: usize,
    pub line: bool,
    /// What the activity chart follows: 0 decides by itself, 1 the limits (every device), 2 tokens on this PC
    pub activity: usize,
    /// Index into `logs::STEPS`
    pub range: usize,
    pub breakdown: bool,
    pub models: bool,
    pub by_size: bool,
    pub active_only: bool,
    pub max_sessions: f32,
    pub cache_reads: bool,
    pub topmost: bool,
    pub click_through: bool,
    pub hide_fullscreen: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            accent: 0, ivory: false, bars: true, mini: false, auto_update: true, motion: 0, scale: 1.0, glass: 0.92, glow: 0.7, sweep: true, corner: 1, gap: 14.0,
            monitor: (0, 0), name: true, clock: true, seconds: true, h24: false, flow: true, sessions: true, width: 316.0, menu_scale: 1.0, left: false, round_up: false, reset_time: false, warn: 75.0, crit: 90.0, notify: false,
            period: 0, line: false, activity: 0, range: 0, breakdown: false, models: false, by_size: false, active_only: false, max_sessions: 4.0,
            cache_reads: false, topmost: true, click_through: false, hide_fullscreen: false,
        }
    }
}

pub fn folder() -> PathBuf { PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("ClaudeUsage") }
fn path() -> PathBuf { folder().join("settings.json") }

impl Settings {
    pub fn load() -> Self {
        let mut s: Settings = std::fs::read(path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        s.scale = s.scale.clamp(0.5, 2.5);
        s.width = s.width.clamp(280.0, 480.0);
        s.menu_scale = s.menu_scale.clamp(0.7, 1.5);
        s.warn = s.warn.clamp(10.0, 100.0);
        s.crit = s.crit.clamp(s.warn, 100.0);
        s.period = s.period.min(1);
        s.range = s.range.min(2);
        s.activity = s.activity.min(2);
        s.glass = s.glass.clamp(0.2, 1.0);
        s.glow = s.glow.clamp(0.0, 1.0);
        s.gap = s.gap.clamp(0.0, 80.0);
        s.max_sessions = s.max_sessions.clamp(1.0, 12.0);
        s.accent = s.accent.min(crate::gfx::ACCENTS.len() - 1);
        s.corner = s.corner.min(3);
        s.motion = s.motion.min(2);
        s
    }
    pub fn save(&self) {
        let p = path();
        let _ = std::fs::create_dir_all(p.parent().unwrap());
        // Write then swap, so a crash cannot leave a half-written file.
        let tmp = p.with_extension("tmp");
        if std::fs::write(&tmp, serde_json::to_vec_pretty(self).unwrap()).is_ok() { let _ = std::fs::rename(tmp, p); }
    }
}

const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const NAME: PCWSTR = w!("ClaudeUsage");

pub fn autostart() -> bool {
    unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN, NAME, RRF_RT_REG_SZ, None, None, None).is_ok() }
}

pub fn set_autostart(on: bool) { if let Ok(exe) = std::env::current_exe() { set_autostart_to(on, &exe) } }
pub fn set_autostart_to(on: bool, exe: &std::path::Path) {
    unsafe {
        if on {
            let v = HSTRING::from(format!("\"{}\"", exe.display()));
            let _ = RegSetKeyValueW(HKEY_CURRENT_USER, RUN, NAME, REG_SZ.0, Some(v.as_ptr() as _), (v.len() as u32 + 1) * 2);
        } else {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, NAME);
        }
    }
}
