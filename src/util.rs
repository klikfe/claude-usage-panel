use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// Local midnight at the start of today, in Unix milliseconds.
pub fn midnight() -> i64 {
    let n = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    now_ms() - ((n.wHour as i64 * 60 + n.wMinute as i64) * 60 + n.wSecond as i64) * 1000 - n.wMilliseconds as i64
}

/// `3:40 AM`, or `Fri 1:00 PM` when it is not within the next 20 hours.
pub fn local_time(ms: i64, h24: bool) -> String {
    use windows::Win32::{Foundation::{FILETIME, SYSTEMTIME}, System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime}};
    let ft = (ms + 11_644_473_600_000) as u64 * 10_000;
    let (mut u, mut l) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        let _ = FileTimeToSystemTime(&FILETIME { dwLowDateTime: ft as u32, dwHighDateTime: (ft >> 32) as u32 }, &mut u);
        let _ = SystemTimeToTzSpecificLocalTime(None, &u, &mut l);
    }
    let t = if h24 { format!("{:02}:{:02}", l.wHour, l.wMinute) } else { format!("{}:{:02} {}", (l.wHour + 11) % 12 + 1, l.wMinute, if l.wHour < 12 { "AM" } else { "PM" }) };
    if ms - now_ms() < 20 * 3_600_000 { return t }
    format!("{} {t}", ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"][l.wDayOfWeek as usize % 7])
}

/// Claude Code's data folder, honouring the same override Claude Code does.
pub fn claude_dir() -> PathBuf {
    match std::env::var_os("CLAUDE_CONFIG_DIR") {
        Some(d) => d.into(),
        None => PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join(".claude"),
    }
}

/// Parses `2026-12-27T07:40:00.123Z` or the same with a `+hh:mm` offset into Unix milliseconds.
pub fn parse_iso(s: &str) -> Option<i64> {
    let num = |a: usize, z: usize| s.get(a..z)?.parse::<i64>().ok();
    let (y, m, d) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
    let (hh, mm, ss) = (num(11, 13)?, num(14, 16)?, num(17, 19)?);
    let mut rest = s.get(19..)?;
    let mut ms = 0;
    if let Some(f) = rest.strip_prefix('.') {
        let n = f.bytes().take_while(u8::is_ascii_digit).count();
        ms = format!("{:0<3}", &f[..n]).get(..3)?.parse().ok()?;
        rest = &f[n..];
    }
    let mut off = 0;
    if rest.len() >= 6 {
        let o = rest.get(1..3)?.parse::<i64>().ok()? * 60 + rest.get(4..6)?.parse::<i64>().ok()?;
        off = if rest.starts_with('-') { -o } else { o };
    }
    // Days from civil date (Howard Hinnant's algorithm).
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let days = era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468;
    Some((((days * 24 + hh) * 60 + mm - off) * 60 + ss) * 1000 + ms)
}

/// `claude-opus-5-6-20260101` -> `Opus 5.6`
pub fn model_name(id: &str) -> String {
    let mut name = String::new();
    let mut ver = String::new();
    for p in id.trim_start_matches("claude-").split(['-', '[']) {
        if p.bytes().all(|b| b.is_ascii_digit()) && !p.is_empty() {
            if p.len() < 4 {
                if !ver.is_empty() { ver.push('.') }
                ver.push_str(p);
            }
        } else if name.is_empty() {
            let mut c = p.chars();
            if let Some(f) = c.next() { name = f.to_uppercase().chain(c).collect() }
        }
    }
    if ver.is_empty() { name } else { format!("{name} {ver}") }
}

pub fn commas(n: u64) -> String {
    let s = n.to_string();
    let mut o = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 { o.push(',') }
        o.push(c);
    }
    o
}

pub fn short(n: u64) -> String {
    match n {
        0..=999 => n.to_string(),
        1_000..=999_949 => format!("{:.1}k", n as f64 / 1e3),
        _ => format!("{:.2}M", n as f64 / 1e6),
    }
}

pub fn countdown(ms: i64) -> String {
    let m = (ms.max(0) + 59_999) / 60_000;
    let (d, h) = (m / 1440, m / 60 % 24);
    if d > 0 { format!("{d}d {h}h") } else if h > 0 { format!("{h}h {}m", m % 60) } else { format!("{m}m") }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn iso() {
        assert_eq!(parse_iso("1970-01-02T00:00:00Z"), Some(86_400_000));
        assert_eq!(parse_iso("2026-12-27T05:12:51.928Z"), Some(1_798_348_371_928));
        assert_eq!(parse_iso("2026-12-27T07:12:51.928000+02:00"), Some(1_798_348_371_928));
        assert_eq!(parse_iso("nonsense"), None);
    }
    #[test]
    fn names_and_numbers() {
        assert_eq!(model_name("claude-opus-5-6"), "Opus 5.6");
        assert_eq!(model_name("claude-haiku-4-5-20251001"), "Haiku 4.5");
        assert_eq!(commas(1234567), "1,234,567");
        assert_eq!(countdown(3 * 3_600_000), "3h 0m");
    }
}
