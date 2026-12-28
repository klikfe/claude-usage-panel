//! The account's own limits, as Claude Code reports them: the same numbers as its /usage.
use crate::claude::{self, Auth, Found};
use crate::util::{claude_dir, now_ms, parse_iso};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

#[derive(Clone, Copy, PartialEq, Debug, Default, Serialize, Deserialize)]
pub enum Status { #[default] Loading, Ok, NoClaude, Old, SignedOut, NoPlan, Busy, Offline }

impl Status {
    /// Problems only the user can fix.
    pub fn needs_user(self) -> bool { matches!(self, Status::NoClaude | Status::Old | Status::SignedOut | Status::NoPlan) }
}

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub struct Limit { pub label: String, pub pct: f32, pub resets: Option<i64> }

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub struct Usage {
    pub status: Status,
    pub plan: String,
    /// The account's display name.
    #[serde(default)]
    pub name: String,
    pub five: Limit,
    pub week: Limit,
    pub extra: Vec<Limit>,
    pub fetched: i64,
    /// No request before this time, so restarting cannot dodge a back-off.
    pub not_before: i64,
    /// Seconds between checks while in use; grows when the service says to slow down.
    #[serde(default)]
    pub pace: i64,
    /// Weekly percent gained per 5-hour percent, learned from readings.
    #[serde(default)]
    pub ratio: f32,
    /// The 5-hour percentage at each reading of the last hours. It counts use on every device.
    #[serde(default)]
    pub seen: Vec<(i64, f32)>,
    /// Claude's own split of this week's use: chats, Claude Code and so on.
    #[serde(default)]
    pub apps: Vec<App>,
}
/// Percent of the weekly limit used through one part of Claude, on every device.
#[derive(Clone, Default, Debug, PartialEq, Serialize, Deserialize)]
pub struct App { pub key: String, pub name: String, pub pct: f32 }

fn cache() -> std::path::PathBuf { crate::settings::folder().join("usage.json") }
impl Usage {
    /// The last reading (percentages and reset times only, never the sign-in).
    pub fn load() -> Self { std::fs::read(cache()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default() }
    fn note(&mut self) {
        let new = (self.fetched, self.five.pct);
        // While nothing changes, only the end of the flat stretch moves.
        if let [.., a, b] = &mut self.seen[..] { if a.1 == new.1 && b.1 == new.1 { b.0 = new.0; return } }
        self.seen.push(new);
        self.seen.retain(|s| s.0 > new.0 - 6 * 3_600_000);
    }
    /// Whether the last reading found new use, on any device.
    pub fn moved(&self) -> bool { matches!(self.seen[..], [.., a, b] if a.1 != b.1) }
    /// Percent of the 5-hour limit used in each `step` ms, the newest last. Use between two readings is spread evenly.
    pub fn gains<const N: usize>(&self, now: i64, step: i64) -> [f32; N] {
        let mut v = [0.0; N];
        // Until the next reading is due, the chart ends at the last one instead of showing a false gap.
        let end = if now - self.fetched < 400_000 { self.fetched } else { now };
        for w in self.seen.windows(2) {
            let ((t0, a), (t1, b)) = (w[0], w[1]);
            let gain = gained(a, b);
            if gain <= 0.0 || t1 <= t0 { continue }
            for (i, v) in v.iter_mut().enumerate() {
                let to = end - (N - 1 - i) as i64 * step;
                let part = (t1.min(to) - t0.max(to - step)).max(0);
                *v += gain * part as f32 / (t1 - t0) as f32;
            }
        }
        v
    }
    /// Takes the account name, and Claude Code's own latest limit reading when it is newer than ours,
    /// from Claude Code's profile file. Returns true when there is a newer reading.
    pub fn read_profile(&mut self) -> bool {
        let dir = claude_dir();
        let file = if std::env::var_os("CLAUDE_CONFIG_DIR").is_some() { dir.join(".claude.json") } else { dir.with_file_name(".claude.json") };
        // The file can be mid-write; then what we already know stays.
        std::fs::read(file).is_ok_and(|b| self.take_profile(&b))
    }
    fn take_profile(&mut self, b: &[u8]) -> bool {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Profile { oauth_account: Option<Account>, cached_usage_utilization: Option<Reading> }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Account { display_name: Option<String>, full_name: Option<String>, account_uuid: Option<String>, organization_type: Option<String> }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Reading { fetched_at_ms: i64, account_uuid: Option<String>, utilization: Value }
        let Ok(p) = serde_json::from_slice::<Profile>(b) else { return false };
        let Some(a) = p.oauth_account else { return false };
        self.name = a.display_name.filter(|n| !n.is_empty()).or(a.full_name).unwrap_or_default();
        // "claude_pro" -> "Pro"
        if let Some(p) = a.organization_type.as_deref().and_then(|t| t.strip_prefix("claude_")) {
            let mut ch = p.chars();
            self.plan = ch.next().map(|f| f.to_uppercase().chain(ch).collect()).unwrap_or_default();
        }
        let Some(r) = p.cached_usage_utilization else { return false };
        let last = (self.fetched, self.five.pct);
        if r.fetched_at_ms <= self.fetched || r.account_uuid != a.account_uuid || !apply(&r.utilization, self) { return false }
        // A copy from an older version has one reading and no history yet.
        if self.seen.is_empty() && self.fetched > 0 { self.seen.push(last) }
        self.fetched = r.fetched_at_ms;
        self.note();
        if now_ms() - self.fetched < 600_000 { self.status = Status::Ok }
        true
    }
    pub fn save(&self) {
        let _ = std::fs::create_dir_all(crate::settings::folder());
        let _ = std::fs::write(cache(), serde_json::to_vec(self).unwrap());
    }
}

/// Percent used between two readings; a lower second one means a new window began.
pub fn gained(a: f32, b: f32) -> f32 { if b >= a { b - a } else { b } }

fn limit(v: &Value, label: &str) -> Limit {
    let pct = ["utilization_precise", "percent_precise", "utilization", "percent"].iter().find_map(|k| v[*k].as_f64());
    Limit { label: label.into(), pct: pct.unwrap_or(0.0) as f32, resets: v["resets_at"].as_str().and_then(parse_iso) }
}

fn find_name(v: &Value) -> Option<String> {
    let o = v.as_object()?;
    o.get("display_name").and_then(|n| n.as_str()).map(Into::into).or_else(|| o.values().find_map(find_name))
}

#[cfg(test)]
fn parse(body: &[u8], u: &mut Usage) -> bool { serde_json::from_slice::<Value>(body).is_ok_and(|v| apply(&v, u)) }
fn apply(v: &Value, u: &mut Usage) -> bool {
    if v.get("five_hour").is_none() && v.get("seven_day").is_none() { return false }
    let (five, week) = (limit(&v["five_hour"], "5-hour"), limit(&v["seven_day"], "Weekly"));
    let (df, dw) = (five.pct - u.five.pct, week.pct - u.week.pct);
    if u.fetched > 0 && five.resets == u.five.resets && week.resets == u.week.resets && df >= 5.0 && dw > 0.0 { u.ratio = (dw / df).clamp(0.02, 1.0) }
    (u.five, u.week) = (five, week);
    // "percent" is the share of the week's use; its "percent_of_limit" is the same rounded to whole percents.
    u.apps = v["seven_day_breakdown"]["rows"].as_array().into_iter().flatten().filter_map(|a| Some(App {
        key: a["key"].as_str()?.into(), name: a["display_name"].as_str()?.into(), pct: a["percent"].as_f64()? as f32 / 100.0 * u.week.pct,
    })).take(8).collect();
    // Per-model weekly limits exist only on some plans.
    u.extra = v["limits"].as_array().into_iter().flatten()
        .filter(|l| l["group"] == "weekly" && l["kind"] != "weekly_all")
        .map(|l| limit(l, &find_name(&l["scope"]).map_or("Weekly, model".into(), |n| format!("Weekly, {n}"))))
        .take(3).collect();
    if u.extra.is_empty() {
        for (k, n) in [("seven_day_opus", "Weekly, Opus"), ("seven_day_sonnet", "Weekly, Sonnet")] {
            if v[k].is_object() { u.extra.push(limit(&v[k], n)) }
        }
    }
    true
}

/// Updates `u` in place, keeping the last good numbers on failure. Returns seconds to wait when Claude Code
/// could not get a fresh reading.
pub fn poll(u: &mut Usage) -> i64 {
    static STOP: AtomicBool = AtomicBool::new(false);
    let exe = match claude::find() {
        Found::At(_) if STOP.load(Relaxed) => { u.status = Status::Old; return 0 }
        Found::At(p) => p,
        Found::Old => { u.status = Status::Old; return 0 }
        Found::Missing => { u.status = Status::NoClaude; return 0 }
    };
    if !claude::refresh(&exe) { STOP.store(true, Relaxed) }
    // Claude Code answers from its saved reading when that is only seconds old.
    if u.read_profile() || now_ms() - u.fetched < 60_000 { u.status = Status::Ok; return 0 }
    match claude::auth(&exe) {
        Auth::Out => { u.status = Status::SignedOut; 0 }
        Auth::NoPlan => { u.status = Status::NoPlan; 0 }
        Auth::In => { u.status = Status::Busy; 120 }
        Auth::Unknown => { u.status = Status::Offline; 0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn history_shows_use_from_any_device() {
        let mut u = Usage::default();
        for (min, pct) in [(0, 10.0), (2, 10.0), (4, 10.0), (6, 14.0), (8, 1.0)] { u.fetched = min * 60_000; u.five.pct = pct; u.note() }
        assert_eq!(u.seen, [(0, 10.0), (240_000, 10.0), (360_000, 14.0), (480_000, 1.0)]);
        assert!(u.moved());
        assert_eq!(u.gains::<5>(480_000, 60_000), [0.0, 2.0, 2.0, 0.5, 0.5]);
        assert_eq!(u.gains::<1>(480_000, 3_600_000), [5.0]);
        u.fetched += 60_000; u.note();
        assert!(!u.moved());
    }
    #[test]
    fn reads_limits() {
        let mut u = Usage::default();
        assert!(parse(br#"{"five_hour":{"utilization":11.0,"resets_at":"2026-12-27T07:40:00+00:00"},"seven_day":{"utilization":21.0,"utilization_precise":20.7,"resets_at":null},
          "limits":[{"kind":"weekly_all","group":"weekly","percent":21},{"kind":"weekly_scoped","group":"weekly","percent":40,"scope":{"model":{"display_name":"Opus"}}}]}"#, &mut u));
        assert_eq!((u.five.pct, u.week.pct, u.week.resets), (11.0, 20.7, None));
        assert_eq!((u.extra.len(), u.extra[0].label.as_str(), u.extra[0].pct), (1, "Weekly, Opus", 40.0));
        assert!(!parse(b"{\"error\":1}", &mut u) && u.apps.is_empty());
        let mut w = Usage::default();
        assert!(parse(br#"{"five_hour":{"utilization":1},"seven_day":{"utilization":28,"utilization_precise":20.0},"seven_day_breakdown":{"rows":[{"key":"claude_code","display_name":"Claude Code","percent":95},{"key":"chat","display_name":"Chats","percent":5}]}}"#, &mut w));
        assert_eq!(w.apps[1], App { key: "chat".into(), name: "Chats".into(), pct: 1.0 });
        // Claude Code's saved reading: used when newer and for the same account, ignored otherwise.
        let p = |at: i64, id: &str| format!(r#"{{"oauthAccount":{{"displayName":"Ed","organizationType":"claude_max","accountUuid":"a"}},"cachedUsageUtilization":{{"fetchedAtMs":{at},"accountUuid":"{id}","utilization":{{"five_hour":{{"utilization":33}},"seven_day":{{"utilization":44}}}}}}}}"#);
        u.fetched = 100;
        assert!(!u.take_profile(p(99, "a").as_bytes()) && !u.take_profile(p(101, "b").as_bytes()) && u.five.pct == 11.0);
        assert!(u.take_profile(p(101, "a").as_bytes()));
        assert_eq!((u.five.pct, u.week.pct, u.fetched, u.name.as_str(), u.plan.as_str()), (33.0, 44.0, 101, "Ed", "Max"));
    }
}
