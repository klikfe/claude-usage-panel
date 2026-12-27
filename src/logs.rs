//! Follows Claude Code's session logs and turns them into live per-session token counts.
//! Only the newly written end of each file is ever read; message text is skipped, not kept.
use crate::util::{claude_dir, midnight, model_name, now_ms, parse_iso};
use memchr::memmem;
use serde::Deserialize;
use std::borrow::Cow;
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::fs::{self, File};
use std::hash::{Hash, Hasher};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{CloseHandle, WAIT_TIMEOUT};
use windows::Win32::System::Threading::*;

pub const WINDOW: i64 = 5 * 3_600_000;
pub const BINS: usize = 30;

/// Chart ranges: minutes covered by each bar.
pub const STEPS: [i64; 3] = [1, 2, 10];

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Tokens { pub input: u64, pub write: u64, pub read: u64, pub output: u64 }
impl Tokens {
    fn add(&mut self, o: Tokens) { self.input += o.input; self.write += o.write; self.read += o.read; self.output += o.output }
    fn less(self, o: Tokens) -> Tokens {
        Tokens { input: self.input.saturating_sub(o.input), write: self.write.saturating_sub(o.write), read: self.read.saturating_sub(o.read), output: self.output.saturating_sub(o.output) }
    }
    /// Roughly how much this counts toward the limits. Fitted to real readings: cached reads barely
    /// count, output counts about double. Only the proportions matter.
    fn weight(self) -> f64 { (self.input + self.write) as f64 + 2.0 * self.output as f64 + 0.01 * self.read as f64 }
    /// Input, cache writes and output, plus cache reads if wanted.
    pub fn total(self, reads: bool) -> u64 { self.input + self.write + self.output + if reads { self.read } else { 0 } }
}

#[derive(Clone, Default, PartialEq, Debug)]
pub struct Session {
    pub key: u64,
    pub name: String,
    pub project: String,
    pub model: String,
    pub busy: bool,
    /// Open in Claude Code right now.
    pub live: bool,
    pub agents: u32,
    pub last: i64,
    /// Since the 5-hour window began, and since local midnight.
    pub used: [Tokens; 2],
}

#[derive(Clone, Default, PartialEq)]
pub struct Snapshot {
    pub sessions: Vec<Session>,
    pub models: Vec<(String, [Tokens; 2])>,
    /// Tokens per bar for each range in `STEPS`, oldest first.
    pub flow: [[Tokens; BINS]; 3],
    /// The last 60 seconds.
    pub minute: Tokens,
    /// Weighted use in this window before the last limit reading, and since it.
    pub weight: (f64, f64),
    /// What the 5-hour limit gained while this PC was in use, and over how many stretches between readings.
    pub gain: (f32, u32),
    /// What it gained while this PC was idle, so on the web, a phone or another computer.
    pub away: f32,
    /// No Claude Code use on this PC for a week.
    pub quiet: bool,
}

struct Event { ms: i64, key: u64, model: u16, t: Tokens }
#[derive(Default)]
struct Tail { offset: u64, last: i64, session: u64, agent: bool }
#[derive(Default, Clone)]
struct Meta { title: String, project: String, model: String }

#[derive(Default)]
pub struct Logs {
    files: HashMap<PathBuf, Tail>,
    meta: HashMap<u64, Meta>,
    events: Vec<Event>,
    models: Vec<String>,
    /// Message id -> (time, tokens already counted). One reply is logged on several lines,
    /// and resumed sessions copy old lines, so each reply must be counted once.
    seen: HashMap<u64, (i64, Tokens)>,
    /// When any log was last written.
    latest: i64,
}

#[derive(Deserialize)]
struct Line<'a> {
    #[serde(borrow, rename = "type")] kind: Cow<'a, str>,
    timestamp: Option<Cow<'a, str>>,
    cwd: Option<Cow<'a, str>>,
    #[serde(rename = "aiTitle")] title: Option<Cow<'a, str>>,
    message: Option<Msg<'a>>,
}
#[derive(Deserialize)]
struct Msg<'a> { id: Option<Cow<'a, str>>, model: Option<Cow<'a, str>>, usage: Option<Counts> }
#[derive(Deserialize)]
struct Counts {
    #[serde(default)] input_tokens: u64,
    #[serde(default)] cache_creation_input_tokens: u64,
    #[serde(default)] cache_read_input_tokens: u64,
    #[serde(default)] output_tokens: u64,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Live { pid: u32, session_id: String, #[serde(default)] name: String, #[serde(default)] cwd: String, #[serde(default)] status: String }

fn hash(s: &str) -> u64 { let mut h = DefaultHasher::new(); s.hash(&mut h); h.finish() }
fn leaf(p: &str) -> String { p.trim_end_matches(['\\', '/']).rsplit(['\\', '/']).next().unwrap_or("").into() }

fn alive(pid: u32) -> bool {
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) else { return false };
        let r = WaitForSingleObject(h, 0) == WAIT_TIMEOUT;
        let _ = CloseHandle(h);
        r
    }
}

/// Finds where to start in a long log, so a 100 MB file costs a few MB of reading.
fn start_offset(f: &mut File, len: u64, cutoff: i64) -> u64 {
    let mut back = 4 << 20;
    while back < len {
        let at = len - back;
        if f.seek(SeekFrom::Start(at)).is_err() { return 0 }
        let mut r = BufReader::new(&mut *f);
        let mut line = Vec::new();
        let _ = r.read_until(b'\n', &mut line);
        let begin = at + line.len() as u64;
        for _ in 0..50 {
            line.clear();
            if r.read_until(b'\n', &mut line).unwrap_or(0) == 0 { break }
            if let Some(i) = memmem::find(&line, b"\"timestamp\":\"") {
                let t = std::str::from_utf8(&line[i + 13..(i + 37).min(line.len())]).ok().and_then(parse_iso);
                if let Some(t) = t { if t < cutoff { return begin } else { break } }
            }
        }
        back *= 4;
    }
    0
}

impl Logs {
    fn read(&mut self, path: &Path, cutoff: i64) {
        let Ok(mut f) = File::open(path) else { return };
        let len = f.metadata().map_or(0, |m| m.len());
        let known = self.files.get(path).map(|t| t.offset);
        if known == Some(len) { return }
        let stem = |p: &Path| p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        // <project>/<session>.jsonl, or <project>/<session>/subagents/agent-*.jsonl
        let agent = path.parent().is_some_and(|p| p.ends_with("subagents"));
        let id = if agent { path.ancestors().nth(2).map(stem).unwrap_or_default() } else { stem(path) };
        let key = hash(&id);
        let mut offset = match known { Some(o) if o < len => o, _ => start_offset(&mut f, len, cutoff) };
        if f.seek(SeekFrom::Start(offset)).is_err() { return }
        let mut last = self.files.get(path).map_or(0, |t| t.last);
        let mut r = BufReader::with_capacity(64 << 10, f.take(len - offset));
        let mut line = Vec::new();
        loop {
            line.clear();
            let n = r.read_until(b'\n', &mut line).unwrap_or(0);
            if n == 0 || line.last() != Some(&b'\n') { break } // a half-written line waits for the next pass
            offset += n as u64;
            let reply = memmem::find(&line, b"\"type\":\"assistant\"").is_some();
            if !reply && memmem::find(&line[..n.min(64)], b"\"ai-title\"").is_none() { continue }
            let Ok(l) = serde_json::from_slice::<Line>(&line) else { continue };
            if let Some(t) = l.title { self.meta.entry(key).or_default().title = t.into_owned() }
            if l.kind != "assistant" { continue }
            let Some(m) = l.message else { continue };
            let (Some(mid), Some(u)) = (m.id, m.usage) else { continue };
            let ms = l.timestamp.and_then(|t| parse_iso(&t)).unwrap_or(0);
            if ms < cutoff { continue }
            last = last.max(ms);
            let meta = self.meta.entry(key).or_default();
            let name = m.model.filter(|m| m.starts_with("claude")).map(|m| model_name(&m)).unwrap_or_default();
            if !agent && !name.is_empty() { meta.model.clone_from(&name) }
            if let (true, Some(c)) = (meta.project.is_empty(), l.cwd) { meta.project = leaf(&c) }
            let now = Tokens { input: u.input_tokens, write: u.cache_creation_input_tokens, read: u.cache_read_input_tokens, output: u.output_tokens };
            let (_, had) = self.seen.insert(hash(&mid), (ms, now)).unwrap_or_default();
            let t = now.less(had);
            if t.total(true) == 0 { continue }
            let model = self.models.iter().position(|m| *m == name).unwrap_or_else(|| { self.models.push(name); self.models.len() - 1 }) as u16;
            self.events.push(Event { ms, key, model, t });
        }
        self.files.insert(path.into(), Tail { offset, last, session: key, agent });
    }

    fn walk(&mut self, dir: &Path, depth: u32, cutoff: i64) {
        for e in fs::read_dir(dir).into_iter().flatten().flatten() {
            let Ok(t) = e.file_type() else { continue };
            let p = e.path();
            if t.is_dir() {
                // projects / <project> / <session> / subagents
                if depth < 2 || p.ends_with("subagents") { self.walk(&p, depth + 1, cutoff) }
            } else if p.extension().is_some_and(|x| x == "jsonl") {
                let at = e.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as i64);
                self.latest = self.latest.max(at);
                let fresh = at >= cutoff;
                if fresh || self.files.contains_key(&p) { self.read(&p, cutoff) }
            }
        }
    }

    /// `since` is when the current 5-hour window began, `read` when the limits were last read.
    pub fn scan(&mut self, since: i64, read: i64, seen: &[(i64, f32)]) -> Snapshot {
        let now = now_ms();
        let day = midnight();
        let cutoff = (now - WINDOW).min(day);
        self.walk(&claude_dir().join("projects"), 0, cutoff);
        self.events.retain(|e| e.ms >= cutoff);
        self.seen.retain(|_, v| v.0 >= cutoff);

        let mut snap = Snapshot { quiet: now - self.latest > 7 * 86_400_000, ..Default::default() };
        (snap.weight, snap.gain, snap.away) = weigh(self.events.iter().map(|e| (e.ms, e.t.weight())), since, read, seen);
        let mut map: HashMap<u64, Session> = HashMap::new();
        let mut models = vec![[Tokens::default(); 2]; self.models.len()];
        for e in &self.events {
            for (bars, step) in snap.flow.iter_mut().zip(STEPS) {
                let ago = (now / (step * 60_000) - e.ms / (step * 60_000)).max(0) as usize;
                if ago < BINS { bars[BINS - 1 - ago].add(e.t) }
            }
            if now - e.ms < 60_000 { snap.minute.add(e.t) }
            for (i, from) in [since, day].into_iter().enumerate() {
                if e.ms < from { continue }
                let s = map.entry(e.key).or_default();
                s.used[i].add(e.t);
                s.last = s.last.max(e.ms);
                models[e.model as usize][i].add(e.t);
            }
        }
        snap.models = self.models.iter().cloned().zip(models).filter(|(n, t)| !n.is_empty() && t.iter().any(|t| t.total(true) > 0)).collect();
        for (k, s) in &mut map {
            let m = self.meta.get(k).cloned().unwrap_or_default();
            s.name = if m.title.is_empty() { m.project.clone() } else { m.title };
            s.project = m.project; s.model = m.model;
            s.busy = now - s.last < 15_000;
        }
        for t in self.files.values().filter(|t| t.agent && now - t.last < 45_000) {
            if let Some(s) = map.get_mut(&t.session) { s.agents += 1 }
        }
        // Claude Code registers each open session here, with its title and busy state.
        for e in fs::read_dir(claude_dir().join("sessions")).into_iter().flatten().flatten() {
            if e.path().extension().is_none_or(|x| x != "json") { continue }
            let Some(l) = fs::read(e.path()).ok().and_then(|b| serde_json::from_slice::<Live>(&b).ok()) else { continue };
            // Our own limit checks run from this folder and are not sessions.
            if std::path::Path::new(&l.cwd) == crate::settings::folder() || !alive(l.pid) { continue }
            let s = map.entry(hash(&l.session_id)).or_default();
            if !l.name.is_empty() { s.name = l.name }
            if s.project.is_empty() { s.project = leaf(&l.cwd) }
            if s.name.is_empty() { s.name = s.project.clone() }
            s.live = true;
            s.busy |= l.status == "busy";
        }
        snap.sessions = map.into_iter().map(|(key, s)| Session { key, ..s }).collect();
        snap.sessions.sort_by_key(|s| (!s.busy, std::cmp::Reverse(s.last), s.key));
        snap
    }
}

/// Sets use on this PC against what the limit gained, only over the stretches between readings when this PC
/// was in use, so that use on other devices is not mistaken for ours.
/// Returns (weight in those stretches, weight since the last reading), (percent gained in them, how many),
/// and the percent gained in the stretches when this PC was idle.
fn weigh(events: impl Iterator<Item = (i64, f64)>, since: i64, read: i64, seen: &[(i64, f32)]) -> ((f64, f64), (f32, u32), f32) {
    let points: Vec<(i64, f32)> = std::iter::once((since, 0.0)).chain(seen.iter().copied().filter(|s| s.0 > since && s.0 <= read)).collect();
    let mut used = vec![0.0; points.len()];
    // Use within a minute of a stretch may belong to it, so then it cannot be called idle.
    let mut near = vec![false; points.len()];
    let mut after = 0.0;
    for (ms, w) in events {
        let (a, b) = (points.partition_point(|p| p.0 < ms - 60_000), points.partition_point(|p| p.0 <= ms + 60_000));
        for n in near.iter_mut().take(b + 1).skip(a) { *n = true }
        if ms > read { after += w } else if ms >= since { if let Some(u) = used.get_mut(points.partition_point(|p| p.0 < ms).max(1)) { *u += w } }
    }
    let (mut gain, mut n, mut away) = (0.0, 0, 0.0);
    for i in 1..points.len() {
        let g = crate::usage::gained(points[i - 1].1, points[i].1);
        if used[i] > 0.0 { gain += g; n += 1 } else if !near[i] { away += g }
    }
    ((used.iter().sum(), after), (gain, n), away)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn use_elsewhere_is_not_counted_as_ours() {
        let m = |v: i64| v * 6_000; // so 100 is ten minutes
        let seen = [(m(100), 10.0), (m(200), 30.0), (m(300), 50.0), (m(400), 52.0)];
        // Only the last stretch had use here: 2% for a weight of 4, not 52%.
        assert_eq!(weigh([(m(350), 4.0), (m(450), 1.0)].into_iter(), 0, m(400), &seen), ((4.0, 1.0), (2.0, 1), 50.0));
        assert_eq!(weigh([(m(50), 5.0), (m(150), 10.0), (m(250), 10.0), (m(350), 1.0)].into_iter(), 0, m(400), &seen), ((26.0, 0.0), (52.0, 4), 0.0));
        // Use just after a reading leaves the stretch before it in doubt.
        assert_eq!(weigh([(m(305), 4.0)].into_iter(), 0, m(400), &seen).2, 30.0);
    }
    use std::io::Write;
    #[test]
    fn counts_each_reply_once_and_resumes() {
        let dir = std::env::temp_dir().join(format!("usage-hud-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let p = dir.join("s1.jsonl");
        let line = |id: &str, out: u32| format!("{{\"type\":\"assistant\",\"timestamp\":\"2026-12-27T05:00:00.000Z\",\"cwd\":\"c:\\\\a\\\\proj\",\"message\":{{\"id\":\"{id}\",\"model\":\"claude-opus-5-6\",\"content\":[],\"usage\":{{\"input_tokens\":2,\"cache_read_input_tokens\":100,\"output_tokens\":{out}}}}}}}\n");
        let mut f = File::create(&p).unwrap();
        write!(f, "{}{}{}", line("a", 10), line("a", 10), line("a", 15)).unwrap();
        let mut l = Logs::default();
        l.read(&p, 0);
        let sum = |l: &Logs| l.events.iter().fold((0, 0), |a, e| (a.0 + e.t.total(false), a.1 + e.t.read));
        assert_eq!(sum(&l), (17, 100));
        let b = line("b", 5);
        f.write_all(&b.as_bytes()[..40]).unwrap();
        l.read(&p, 0);
        assert_eq!(sum(&l), (17, 100));
        f.write_all(&b.as_bytes()[40..]).unwrap();
        l.read(&p, 0);
        assert_eq!(sum(&l), (24, 200));
        assert_eq!(l.meta.values().next().unwrap().project, "proj");
        fs::remove_dir_all(&dir).unwrap();
    }
}
