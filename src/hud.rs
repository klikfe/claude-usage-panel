//! The pinned panel.
use crate::gfx::*;
use crate::logs::{Snapshot, Tokens, BINS, STEPS};
use crate::settings::Settings;
use crate::usage::{Limit, Status, Usage};
use crate::util::*;
use windows::Win32::System::SystemInformation::GetLocalTime;

/// Transparent border that leaves room for the outer glow.
pub const PAD: f32 = 12.0;
const MINI: f32 = 180.0;
const IN: f32 = 18.0;

struct Row { s: crate::logs::Session, y: f32, vis: f32, shown: f64, flash: f32, delta: u64, here: bool }

#[derive(Default)]
struct Vis { name: f32, clock: f32, bars: f32, flow: f32, sessions: f32, secs: f32, extra: f32, left: f32, line: f32, breakdown: f32, models: f32, mini: f32, all: f32, apps: f32, local: f32 }

/// One model's share of the tokens.
struct Share { name: String, vis: f32, part: f32, shown: f64, here: bool }

/// Top edge of each section, then the heights of the sessions section and of the whole panel.
struct Tops { clock: f32, gauges: f32, extra: f32, flow: f32, parts: f32, models: f32, sessions: f32, sh: f32, end: f32 }

pub struct Hud {
    pub usage: Usage,
    pub logs: Snapshot,
    rows: Vec<Row>,
    shares: Vec<Share>,
    vis: Vis,
    five: f32,
    week: f32,
    extra: Vec<f32>,
    bins: [f32; BINS],
    peak: f32,
    total: f64,
    split: [f64; 4],
    rate: f64,
    /// Percent of the 5-hour limit used in the last hour.
    hour: f32,
    /// Use outside this PC's sessions, by part of Claude.
    apps: Vec<crate::usage::App>,
    busy: f32,
    counted: (bool, usize),
    /// The last reading moved forward by the tokens used since: 5-hour, weekly.
    now: (f32, f32),
    /// Percent per unit of weighted use.
    rate_of: f64,
    primed: bool,
    round_up: bool,
    pub width: f32,
    pub height: f32,
}

fn count(v: &mut f64, to: f64, dt: f32) -> bool {
    if *v == to { return false }
    *v += (to - *v) * (1.0 - (-3.2 * dt as f64).exp());
    if (*v - to).abs() < 0.6 { *v = to }
    true
}

/// The percentage as shown: one decimal, or rounded up the way Claude does (30.1 and 30.5 both become 31).
fn step(pct: f32, up: bool) -> f32 { if up { (pct - 0.01).ceil().max(0.0) } else { (pct * 10.0).round() / 10.0 } }
fn text(v: f32, up: bool) -> String { if up || v >= 99.95 { format!("{:.0}%", v.max(0.0)) } else { format!("{:.1}%", v.max(0.0)) } }
pub fn percent(pct: f32, up: bool) -> String { text(step(pct, up), up) }

impl Hud {
    pub fn new() -> Self {
        Hud { usage: Usage::default(), logs: Snapshot::default(), rows: vec![], vis: Vis::default(), five: 0.0, week: 0.0, shares: vec![], extra: vec![], bins: [0.0; BINS], peak: 1.0, total: 0.0, split: [0.0; 4], rate: 0.0, hour: 0.0, apps: vec![], busy: 0.0, counted: (false, 0), now: (0.0, 0.0), rate_of: 0.0, primed: false, round_up: false, width: 316.0, height: 200.0 }
    }

    /// Advances every animation. Returns (whole panel moving, only the live token area moving).
    pub fn tick(&mut self, st: &Settings, dt: f32) -> (bool, bool) {
        let mut m = std::mem::replace(&mut self.round_up, st.round_up) != st.round_up;
        let b = |x: bool| x as u8 as f32;
        // Someone who does not use Claude Code here has no tokens or sessions to show, only the limits' own movement.
        let local = !self.logs.quiet || st.activity == 2;
        let everywhere = st.activity == 1 || !local;
        // The sessions already show Claude Code. Chats stay listed at zero, so it is clear they are counted.
        let apps: Vec<_> = self.usage.apps.iter().filter(|a| a.key == "chat" || (a.pct > 0.0 && !(local && a.key == "claude_code"))).cloned().collect();
        if apps != self.apps { self.apps = apps; m = true }
        let v = &mut self.vis;
        for (a, on) in [(&mut v.name, st.name && !self.usage.name.is_empty()), (&mut v.clock, st.clock), (&mut v.bars, st.bars), (&mut v.flow, st.flow), (&mut v.sessions, st.sessions && (local || !self.apps.is_empty())), (&mut v.local, local), (&mut v.secs, st.seconds), (&mut v.extra, !self.usage.extra.is_empty()),
            (&mut v.left, st.left), (&mut v.line, st.line), (&mut v.breakdown, st.breakdown && local), (&mut v.models, st.models && local), (&mut v.mini, st.mini), (&mut v.all, everywhere)] {
            if self.primed { m |= ease(a, b(on), 11.0, dt, 0.003) } else { *a = b(on) }
        }
        let wide = if st.mini { MINI } else { st.width };
        if self.primed { m |= ease(&mut self.width, wide, 16.0, dt, 0.2) } else { self.width = wide }
        m |= ease(&mut self.vis.apps, self.apps.len() as f32, 10.0, dt, 0.01);
        self.estimate();
        m |= ease(&mut self.five, self.now.0, 4.0, dt, 0.02);
        m |= ease(&mut self.week, self.now.1, 4.0, dt, 0.02);
        self.extra.resize(self.usage.extra.len(), 0.0);
        for (a, l) in self.extra.iter_mut().zip(&self.usage.extra) { m |= ease(a, l.pct, 4.0, dt, 0.02) }

        let whole = std::mem::take(&mut m);
        // Changing what is counted is not usage, so it must not look like a burst of tokens.
        let recount = self.counted != (st.cache_reads, st.period);
        self.counted = (st.cache_reads, st.period);
        let of = |t: &Tokens| t.total(st.cache_reads);
        for r in &mut self.rows { r.here = false }
        let mut list: Vec<_> = self.logs.sessions.iter().filter(|s| s.live || s.busy || of(&s.used[st.period]) > 0).collect();
        let (mut slot, mut total, mut split) = (0.0, 0, [0; 4]);
        for s in &list {
            let t = s.used[st.period];
            total += of(&t);
            for (a, v) in split.iter_mut().zip([t.input, t.write, t.read, t.output]) { *a += v }
        }
        if st.active_only { list.retain(|s| s.busy) }
        if st.by_size { list.sort_by_key(|s| std::cmp::Reverse(of(&s.used[st.period]))) }
        for s in list.into_iter().take(st.max_sessions as usize) {
            let is = of(&s.used[st.period]);
            let row = match self.rows.iter_mut().position(|r| r.s.key == s.key) {
                Some(i) => &mut self.rows[i],
                None => { self.rows.push(Row { s: s.clone(), y: slot, vis: 0.0, shown: 0.0, flash: 0.0, delta: 0, here: true }); self.rows.last_mut().unwrap() }
            };
            let was = of(&row.s.used[st.period]);
            if is > was && !recount { row.delta = if row.flash > 0.25 { row.delta + is - was } else { is - was }; row.flash = 1.0 }
            if row.s != *s { row.s = s.clone() }
            row.here = true;
            m |= ease(&mut row.y, slot, 10.0, dt, 0.01);
            m |= count(&mut row.shown, is as f64, dt);
            slot += 1.0;
        }
        for r in &mut self.rows {
            m |= ease(&mut r.vis, b(r.here), 9.0, dt, 0.004);
            if r.flash > 0.0 { r.flash = (r.flash - dt / 3.0).max(0.0); m = true }
        }
        self.rows.retain(|r| r.here || r.vis > 0.0);
        m |= count(&mut self.total, total as f64, dt);
        for (a, v) in self.split.iter_mut().zip(split) { m |= count(a, v as f64, dt) }

        for s in &mut self.shares { s.here = false }
        let mut models: Vec<_> = self.logs.models.iter().map(|(n, t)| (n, of(&t[st.period]))).filter(|m| m.1 > 0).collect();
        models.sort_by_key(|m| std::cmp::Reverse(m.1));
        let all = models.iter().map(|m| m.1).sum::<u64>().max(1) as f32;
        for (n, v) in models.into_iter().take(4) {
            let i = self.shares.iter().position(|s| s.name == *n).unwrap_or_else(|| { self.shares.push(Share { name: n.clone(), vis: 0.0, part: 0.0, shown: 0.0, here: true }); self.shares.len() - 1 });
            let s = &mut self.shares[i];
            s.here = true;
            m |= ease(&mut s.part, v as f32 / all * 100.0, 6.0, dt, 0.05);
            m |= count(&mut s.shown, v as f64, dt);
        }
        for s in &mut self.shares { m |= ease(&mut s.vis, b(s.here), 9.0, dt, 0.004) }
        self.shares.retain(|s| s.here || s.vis > 0.0);
        if !self.shares.is_sorted_by(|a, b| a.part >= b.part) { self.shares.sort_by(|a, b| b.part.total_cmp(&a.part)) }

        let now = now_ms();
        let flow = if everywhere { self.usage.gains(now, STEPS[st.range] * 60_000) } else { self.logs.flow[st.range].map(|t| of(&t) as f32) };
        if everywhere { m |= ease(&mut self.hour, self.usage.gains::<1>(now, 3_600_000)[0], 5.0, dt, 0.02) }
        m |= count(&mut self.rate, of(&self.logs.minute) as f64, dt);
        let top = flow.iter().cloned().fold(if everywhere { 0.2 } else { 1.0 }, f32::max);
        m |= ease(&mut self.peak, top, 6.0, dt, top * 0.002);
        for (a, f) in self.bins.iter_mut().zip(flow) { m |= ease(a, f, 7.0, dt, top * 0.002) }
        m |= ease(&mut self.busy, b(self.logs.sessions.iter().any(|s| s.busy)), 3.0, dt, 0.01);

        self.primed = true;
        let was = self.height;
        let (full, mini) = (self.layout().end, 112.0);
        self.height = full + (mini - full) * self.vis.mini;
        (whole || was != self.height, m && self.vis.mini < 1.0)
    }

    /// Between readings, use on this PC is the best guide to where the limits stand. This window's own
    /// history gives the scale, so it fits any plan. Use on other devices only shows at the next reading.
    fn estimate(&mut self) {
        let u = &self.usage;
        let ((before, after), (gained, stretches)) = (self.logs.weight, self.logs.gain);
        let ended = u.five.resets.is_some_and(|t| t <= now_ms());
        if !ended && gained >= 3.0 && before > 0.0 { self.rate_of = gained as f64 / before }
        // With little to go on, use elsewhere may be mixed in, so the guess stays small.
        let gain = ((after * self.rate_of) as f32).min(if stretches < 3 { 5.0 } else { f32::MAX });
        let ratio = if u.ratio > 0.0 { u.ratio } else { 0.13 };
        let top = |v: f32, read: f32| v.min(99.0).max(read);
        self.now = (top(if ended { gain } else { u.five.pct + gain }, if ended { 0.0 } else { u.five.pct }), top(u.week.pct + gain * ratio, u.week.pct));
    }

    /// The areas Direct2D must redraw between full frames.
    pub fn parts(&self, st: &Settings, live: bool, n: u32, out: &mut Vec<R>) {
        out.clear();
        if self.vis.mini > 0.0 { return }
        let flow = self.layout().flow;
        if live { out.push(r(PAD + 5.0, PAD + flow, self.width - 10.0, self.height - flow - 5.0)) }
        // The spark turns slowly enough that it need not keep up with every frame.
        if st.motion < 2 && n % 4 == 0 && self.busy > 0.0 { out.push(r(PAD + 2.0, PAD + 1.0, 53.0, 53.0)) }
    }

    pub fn fx(&self, st: &Settings, t: f32, out: &mut Vec<Fx>) {
        out.clear();
        if self.vis.mini > 0.0 { return }
        if st.motion < 2 && st.sweep { out.push(beam(PAD, PAD, self.width, self.height, t)) }
        let top = self.layout().sessions;
        for r in self.rows.iter().filter(|r| r.s.busy) {
            let y = top + 47.0 + r.y * 40.0;
            let alpha = r.vis * self.vis.sessions.powi(2);
            if alpha > 0.01 && y < self.height - 12.0 { out.push(Fx::Pulse { x: PAD + IN + 4.0 + (1.0 - r.vis) * 14.0, y: PAD + y, beat: 0.5 + 0.5 * (t * 4.0).sin(), alpha }) }
        }
    }

    fn layout(&self) -> Tops {
        let v = &self.vis;
        let clock = 48.0;
        let gauges = clock + 60.0 * v.clock;
        let (rings, bars) = (172.0, 104.0);
        let extra = gauges + rings + (bars - rings) * v.bars;
        let flow = extra + 30.0 * self.extra.len() as f32 * v.extra;
        let parts = flow + 68.0 * v.flow;
        let models = parts + 54.0 * v.breakdown;
        let shares: f32 = self.shares.iter().map(|s| s.vis).sum();
        let sessions = models + (12.0 + 30.0 * shares) * v.models * shares.min(1.0);
        let rows: f32 = self.rows.iter().map(|r| r.vis).sum::<f32>() * 40.0;
        let empty = (1.0 - self.rows.iter().map(|r| r.vis).fold(0.0, f32::max)) * 30.0 * v.local;
        let sh = (34.0 + rows + empty + 40.0 * v.apps) * v.sessions;
        Tops { clock, gauges, extra, flow, parts, models, sessions, sh, end: sessions + sh + 12.0 }
    }

    pub fn tooltip(&self) -> String {
        match self.usage.fetched {
            0 => "Claude usage".into(),
            _ => format!("Claude usage\n5-hour {}\nWeekly {}", percent(self.now.0, self.round_up), percent(self.now.1, self.round_up)),
        }
    }

    /// `slow` drives motion too gentle to need every frame; it only advances on full redraws.
    pub fn draw(&self, c: &Canvas, st: &Settings, slow: f32, t: f32) {
        let mini = self.vis.mini;
        if mini > 0.0 { c.with(PAD, PAD, mini, || self.mini(c, st)) }
        if mini >= 1.0 { return }
        let p = c.pal;
        c.with(PAD, PAD, (1.0 - mini).powi(2), || {
            c.glass(r(0.0, 0.0, self.width, self.height), st.glass, slow);
            let Tops { clock, gauges, extra, flow, parts, models, sessions, sh, .. } = self.layout();
            self.header(c, st, t);
            if !c.skip(r(0.0, clock, self.width, 60.0)) { c.with(0.0, clock, self.vis.clock.powi(2), || self.clock(c, st)) }
            let b = self.vis.bars;
            if !c.skip(r(0.0, gauges, self.width, 188.0)) { c.with(0.0, gauges, 1.0, || {
                c.with(0.0, 0.0, (1.0 - b * 2.0).max(0.0), || {
                    self.dial(c, st, self.width * 0.272, &self.usage.five, self.five, 5 * 60, slow);
                    self.dial(c, st, self.width * 0.728, &self.usage.week, self.week, 7 * 1440, -slow);
                });
                c.with(0.0, 0.0, (b * 2.0 - 1.0).max(0.0), || {
                    self.bar(c, st, 4.0, &self.usage.five, self.five, 5 * 60);
                    self.bar(c, st, 52.0, &self.usage.week, self.week, 7 * 1440);
                });
            }) }
            for (i, (l, v)) in self.usage.extra.iter().zip(&self.extra).enumerate() {
                c.with(0.0, extra + i as f32 * 30.0, self.vis.extra, || {
                    c.text(&l.label, Font::Small, r(IN, 0.0, 180.0, 16.0), Align::L, p.dim, 1.0);
                    c.text(&text(self.fill(step(*v, self.round_up)), self.round_up), Font::Small, r(self.width - IN - 60.0, 0.0, 60.0, 16.0), Align::R, p.text, 1.0);
                    self.track(c, IN, 20.0, self.width - 2.0 * IN, 3.0, self.fill(*v), p.level(*v));
                });
            }
            if !c.skip(r(0.0, flow, self.width, 68.0)) { c.with(0.0, flow, self.vis.flow.powi(2), || self.flow(c)) }
            if !c.skip(r(0.0, parts, self.width, 54.0)) { c.with(0.0, parts, self.vis.breakdown.powi(2), || self.breakdown(c)) }
            if !c.skip(r(0.0, models, self.width, sessions - models)) { c.with(0.0, models, self.vis.models.powi(2), || self.models(c)) }
            if self.vis.sessions > 0.0 {
                c.clip(r(0.0, sessions, self.width, sh), || c.with(0.0, sessions, self.vis.sessions.powi(2), || self.sessions(c, st)));
            }
        });
    }

    /// The minimal style: no effects, just the numbers.
    fn mini(&self, c: &Canvas, st: &Settings) {
        let p = c.pal;
        let (x, w) = (14.0, self.width - 28.0);
        c.sheet(r(0.0, 0.0, self.width, self.height), st.glass);
        c.clip(r(0.0, 0.0, self.width, self.height), || {
            let n = unsafe { GetLocalTime() };
            let time = if st.h24 { format!("{:02}:{:02}", n.wHour, n.wMinute) } else { format!("{}:{:02} {}", (n.wHour + 11) % 12 + 1, n.wMinute, if n.wHour < 12 { "AM" } else { "PM" }) };
            c.logo(x + 9.0, 21.0, 9.0, 1.0);
            c.text("Claude", Font::Title, r(x + 24.0, 8.0, 80.0, 26.0), Align::L, p.text, 1.0);
            c.text(&time, Font::Small, r(x, 11.5, w, 20.0), Align::R, p.text, self.vis.clock);
            let top = 39.0;
            // Something to fix, such as signing in, matters more than empty gauges.
            if self.usage.fetched == 0 {
                let (msg, col) = self.status(c, st);
                c.text(&msg, Font::Small, r(x, top + 22.0, w, 18.0), Align::C, col, 1.0);
                return;
            }
            for (i, (l, v, minutes)) in [(&self.usage.five, self.five, 300), (&self.usage.week, self.week, 7 * 1440)].into_iter().enumerate() {
                let y = top + i as f32 * 33.0;
                c.text(&self.label(l, minutes), Font::Small, r(x, y, w, 20.0), Align::L, p.dim, 1.0);
                c.text(&self.percent(v), Font::Value, r(x, y - 0.5, w, 20.0), Align::R, p.text, 1.0);
                c.fill(r(x, y + 22.0, w, 3.0), 1.5, p.line, 0.12);
                c.fill(r(x, y + 22.0, w * (self.fill(v) / 100.0).clamp(0.02, 1.0), 3.0), 1.5, p.level(v), 1.0);
            }
        });
    }

    fn status(&self, c: &Canvas, st: &Settings) -> (String, Rgb) {
        let p = c.pal;
        let u = &self.usage;
        let kept = u.fetched > 0;
        match u.status {
            Status::Loading => ("Connecting".into(), p.dim),
            Status::Ok => (format!("{} plan", u.plan), p.dim),
            Status::SignedOut | Status::NoClaude | Status::Old => ("Open menu to connect".into(), p.warn),
            Status::NoPlan => ("No paid plan found".into(), p.warn),
            // Say how old the numbers are, or when the next try is, rather than just that something is wrong.
            Status::Busy | Status::Offline if kept => (format!("Estimated, last read {}", local_time(u.fetched, st.h24)), p.dim),
            Status::Busy => (format!("Next check {}", local_time(u.not_before, st.h24)), p.warn),
            Status::Offline => ("Offline".into(), p.warn),
        }
    }

    fn header(&self, c: &Canvas, st: &Settings, t: f32) {
        let p = c.pal;
        // Breathes gently while a session is working.
        c.logo(29.0, 27.0, 11.0, 1.0 - 0.07 * self.busy * (0.5 + 0.5 * (t * 2.5).sin()));
        c.text("Claude", Font::Title, r(46.0, 14.0, 90.0, 26.0), Align::L, p.text, 1.0);
        let (msg, col) = self.status(c, st);
        // Name over plan, lined up with the day and date below; the plan centres itself when the name is off.
        let n = self.vis.name;
        c.text(&self.usage.name, Font::Value, r(120.0, 9.0, self.width - IN - 120.0, 18.0), Align::R, p.text, n);
        c.text(&msg, Font::Small, r(110.0, 18.0 + 8.0 * n, self.width - IN - 110.0, 18.0), Align::R, col, 1.0);
    }

    fn clock(&self, c: &Canvas, st: &Settings) {
        let p = c.pal;
        let n = unsafe { GetLocalTime() };
        let h = if st.h24 { n.wHour } else { (n.wHour + 11) % 12 + 1 };
        let hm = if st.h24 { format!("{h:02}:{:02}", n.wMinute) } else { format!("{h}:{:02}", n.wMinute) };
        let x = c.measure(&hm, Font::Clock);
        c.text(&hm, Font::Clock, r(IN - 1.0, 0.0, 170.0, 52.0), Align::L, p.text, 1.0);
        c.text(&format!("{:02}", n.wSecond), Font::Value, r(IN + x + 6.0, 24.0, 30.0, 18.0), Align::L, p.accent, self.vis.secs);
        if !st.h24 { c.text(if n.wHour < 12 { "AM" } else { "PM" }, Font::Small, r(IN + x + 6.0, 9.0, 30.0, 16.0), Align::L, p.dim, 1.0) }
        const D: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
        const M: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
        c.text(D[n.wDayOfWeek as usize % 7], Font::Body, r(self.width - IN - 110.0, 9.0, 110.0, 18.0), Align::R, p.text, 1.0);
        c.text(&format!("{} {}", M[(n.wMonth as usize + 11) % 12], n.wDay), Font::Small, r(self.width - IN - 110.0, 26.0, 110.0, 16.0), Align::R, p.dim, 1.0);
    }

    fn resets(&self, l: &Limit, st: &Settings) -> String {
        match l.resets {
            _ if self.usage.fetched == 0 => "Waiting for data".into(),
            Some(t) if t <= now_ms() => "Resetting".into(),
            Some(t) if st.reset_time => format!("Resets {}", local_time(t, st.h24)),
            Some(t) => format!("Resets in {}", countdown(t - now_ms())),
            None => "Not started".into(),
        }
    }
    /// The displayed gauge value: used, or left, sliding between the two.
    fn fill(&self, pct: f32) -> f32 { pct + (100.0 - 2.0 * pct) * self.vis.left }
    fn percent(&self, pct: f32) -> String {
        if self.usage.fetched == 0 { "–".into() } else { text(self.fill(step(pct, self.round_up)), self.round_up) }
    }
    fn dial(&self, c: &Canvas, st: &Settings, x: f32, l: &Limit, pct: f32, minutes: i64, t: f32) {
        let p = c.pal;
        let (y, rad) = (66.0, 47.0);
        let col = p.level(pct);
        let shown = self.fill(pct);
        let f = (shown / 100.0).clamp(0.0, 1.0);
        c.halo(x, y, 66.0, col, 0.2);
        // Slowly turning outer scale.
        for i in 0..48 {
            let a = (i as f32 / 48.0 + t * 0.004) * std::f32::consts::TAU;
            let (s, k) = a.sin_cos();
            let long = i % 12 == 0;
            let (r0, r1) = (rad + 8.0, rad + if long { 12.5 } else { 10.0 });
            c.line(x + s * r0, y - k * r0, x + s * r1, y - k * r1, 1.0, if long { p.accent } else { p.line }, if long { 0.75 } else { 0.2 });
        }
        c.ring(x, y, rad, 5.0, p.line, 0.09);
        c.ring(x, y, rad - 7.0, 0.8, p.line, 0.12);
        let g = c.glow;
        c.arc(x, y, rad, 0.0, f, &[(13.0, col, 0.09 * g), (9.0, col, 0.16 * g), (5.0, col, 1.0), (1.4, mix(col, 0xFFFFFF, 0.6), 0.75)]);
        if f > 0.0 {
            let (s, k) = (f * std::f32::consts::TAU).sin_cos();
            c.halo(x + s * rad, y - k * rad, 15.0, col, 0.95);
            c.dot(x + s * rad, y - k * rad, 2.6, 0xFFFFFF, 0.95);
        }
        c.text(&self.percent(pct), if self.round_up { Font::Big } else { Font::Dial }, r(x - 45.0, y - 18.0, 90.0, 34.0), Align::C, p.text, 1.0);
        c.text(&self.label(l, minutes), Font::Value, r(x - 65.0, 130.0, 130.0, 18.0), Align::C, p.text, 1.0);
        c.text(&self.resets(l, st), Font::Small, r(x - 70.0, 147.0, 140.0, 16.0), Align::C, p.dim, 1.0);
    }

    fn label(&self, l: &Limit, minutes: i64) -> String {
        let n = if !l.label.is_empty() { &l.label } else if minutes == 300 { "5-hour" } else { "Weekly" };
        if self.vis.left > 0.5 { format!("{n} left") } else { n.into() }
    }

    fn track(&self, c: &Canvas, x: f32, y: f32, w: f32, h: f32, pct: f32, col: Rgb) {
        let p = c.pal;
        let fw = w * (pct / 100.0).clamp(0.0, 1.0);
        c.fill(r(x, y, w, h), h / 2.0, p.line, 0.1);
        if fw > 0.5 {
            c.fill(r(x, y, fw, h).grow(3.0), h / 2.0 + 3.0, col, 0.14 * c.glow);
            c.fill(r(x, y, fw.max(h), h), h / 2.0, col, 1.0);
            c.halo(x + fw, y + h / 2.0, 12.0, col, 0.8);
            c.dot(x + fw.max(h) - h / 2.0, y + h / 2.0, h * 0.32, 0xFFFFFF, 0.95);
        }
    }

    fn bar(&self, c: &Canvas, st: &Settings, y: f32, l: &Limit, pct: f32, minutes: i64) {
        let p = c.pal;
        let w = self.width - 2.0 * IN;
        let name = self.label(l, minutes);
        c.text(&name, Font::Value, r(IN, y, 90.0, 20.0), Align::L, p.text, 1.0);
        c.text(&self.resets(l, st), Font::Small, r(IN + c.measure(&name, Font::Value) + 9.0, y + 1.5, 150.0, 18.0), Align::L, p.dim, 1.0);
        c.text(&self.percent(pct), Font::Big, r(self.width - IN - 110.0, y - 8.0, 110.0, 30.0), Align::R, p.text, 1.0);
        self.track(c, IN, y + 27.0, w, 7.0, self.fill(pct), p.level(pct));
    }

    fn flow(&self, c: &Canvas) {
        let p = c.pal;
        c.line(IN, 0.0, self.width - IN, 0.0, 1.0, p.line, 0.1);
        let all = self.vis.all;
        for (num, what, a) in [(commas(self.rate as u64), "tokens in the last minute", 1.0 - all), (format!("+{:.1}%", self.hour), "used in the last hour", all)] {
            c.text(&num, Font::Big, r(IN, 9.0, 130.0, 30.0), Align::L, p.text, a);
            c.text(what, Font::Small, r(IN, 38.0, 140.0, 16.0), Align::L, p.dim, a);
        }
        let (x0, base, h) = (168.0, 53.0, 40.0);
        let step = (self.width - IN - x0) / BINS as f32;
        let at = |i: usize| {
            let k = (self.bins[i] / self.peak).clamp(0.0, 1.0).sqrt();
            (x0 + (i as f32 + 0.5) * step, base - (h * k).max(1.5), k)
        };
        c.with(0.0, 0.0, 1.0 - self.vis.line, || for i in 0..BINS {
            let (x, y, k) = at(i);
            let hot = i == BINS - 1;
            let bw = step - 1.4;
            if hot && k > 0.0 { c.halo(x, y, 16.0, p.accent, 0.7) }
            c.fill(r(x - bw / 2.0, y, bw, base - y), 0.0, if hot { p.soft } else { p.accent }, if k == 0.0 { 0.25 } else { 0.4 + 0.6 * i as f32 / BINS as f32 });
        });
        c.with(0.0, 0.0, self.vis.line, || {
            let mut area: Vec<(f32, f32)> = (0..BINS).map(|i| { let (x, y, _) = at(i); (x, y) }).collect();
            for w in area.windows(2) { c.line(w[0].0, w[0].1, w[1].0, w[1].1, 1.6, p.accent, 1.0) }
            let end = area[BINS - 1];
            area.extend([(end.0, base), (area[0].0, base)]);
            c.poly(&area, p.accent, 0.16);
            c.halo(end.0, end.1, 14.0, p.accent, 0.8);
            c.dot(end.0, end.1, 2.6, p.soft, 1.0);
        });
    }

    fn breakdown(&self, c: &Canvas) {
        let p = c.pal;
        c.line(IN, 0.0, self.width - IN, 0.0, 1.0, p.line, 0.1);
        let w = (self.width - 2.0 * IN) / 4.0;
        for (i, (n, v)) in ["Input", "Cache write", "Cache read", "Output"].iter().zip(self.split).enumerate() {
            let x = IN + i as f32 * w;
            c.text(&short(v as u64), Font::Value, r(x, 8.0, w - 4.0, 20.0), Align::L, p.text, 1.0);
            c.text(n, Font::Small, r(x, 27.0, w - 2.0, 16.0), Align::L, p.dim, 1.0);
        }
    }

    fn models(&self, c: &Canvas) {
        let p = c.pal;
        c.line(IN, 0.0, self.width - IN, 0.0, 1.0, p.line, 0.1);
        let mut y = 8.0;
        for s in &self.shares {
            c.with(0.0, y, s.vis, || {
                c.text(&s.name, Font::Small, r(IN, 0.0, 130.0, 17.0), Align::L, p.text, 1.0);
                c.text(&format!("{}  {:.0}%", short(s.shown as u64), s.part), Font::Small, r(self.width - IN - 130.0, 0.0, 130.0, 17.0), Align::R, p.dim, 1.0);
                self.track(c, IN, 20.0, self.width - 2.0 * IN, 3.0, s.part, p.accent);
            });
            y += 30.0 * s.vis;
        }
    }

    fn sessions(&self, c: &Canvas, st: &Settings) {
        let p = c.pal;
        c.line(IN, 0.5, self.width - IN, 0.5, 1.0, p.line, 0.1);
        let here = self.vis.local > 0.5;
        c.text(if here { "Sessions" } else { "This week" }, Font::Value, r(IN, 9.0, 120.0, 20.0), Align::L, p.text, 1.0);
        if here {
            c.text(&format!("{} tokens {}", commas(self.total as u64), if st.period == 1 { "today" } else { "this window" }), Font::Small, r(self.width - IN - 200.0, 10.0, 200.0, 18.0), Align::R, p.dim, 1.0);
            if self.rows.is_empty() { c.text(if st.active_only { "No active sessions" } else { "No sessions yet" }, Font::Small, r(IN, 32.0, 240.0, 22.0), Align::L, p.dim, 1.0) }
        }
        // Claude gives no tokens or titles for these, only their part of the weekly limit.
        let top = self.layout().sh / self.vis.sessions.max(0.01) - 40.0 * self.vis.apps;
        for (i, a) in self.apps.iter().enumerate() {
            let vis = (self.vis.apps - i as f32).clamp(0.0, 1.0);
            c.with((1.0 - vis) * 14.0, top + 40.0 * i as f32, vis, || {
                c.dot(IN + 4.0, 13.0, 3.0, p.accent, 0.8);
                c.text(&a.name, Font::Body, r(IN + 16.0, 3.0, 170.0, 19.0), Align::L, p.text, 1.0);
                c.text(&percent(a.pct, self.round_up), Font::Value, r(self.width - IN - 70.0, 3.0, 70.0, 19.0), Align::R, p.text, 1.0);
                c.text(match a.key.as_str() { "chat" => "Web, phone and desktop", "claude_code" => "All computers", _ => "All devices" }, Font::Small, r(IN + 16.0, 20.0, 170.0, 15.0), Align::L, p.dim, 1.0);
                c.text("of weekly limit", Font::Small, r(self.width - IN - 110.0, 20.0, 110.0, 15.0), Align::R, p.dim, 1.0);
            });
        }
        for row in &self.rows {
            if c.skip(r(0.0, 34.0 + row.y * 40.0, self.width, 40.0)) { continue }
            let s = &row.s;
            c.with((1.0 - row.vis) * 14.0, 34.0 + row.y * 40.0, row.vis, || {
                let hot = (row.flash * 1.6 - 0.6).max(0.0);
                c.fill(r(10.0, 0.0, self.width - 20.0, 38.0), 2.0, p.accent, 0.16 * hot);
                if !s.busy { c.dot(IN + 4.0, 13.0, 3.0, p.dim, 0.55) } // busy dots are drawn by `fx`
                let num = commas(row.shown as u64);
                let nw = c.measure(&num, Font::Value);
                c.text(&s.name, Font::Body, r(IN + 16.0, 3.0, self.width - 2.0 * IN - 26.0 - nw, 19.0), Align::L, p.text, 1.0);
                c.text(&num, Font::Value, r(self.width - IN - 110.0, 3.0, 110.0, 19.0), Align::R, mix(p.text, p.accent, hot), 1.0);
                let mut sub = s.project.clone();
                if !s.model.is_empty() { sub = format!("{sub}, {}", s.model) }
                if s.agents > 0 { sub = format!("{sub}, {} agent{}", s.agents, if s.agents == 1 { "" } else { "s" }) }
                c.text(&sub, Font::Small, r(IN + 16.0, 20.0, 170.0, 15.0), Align::L, p.dim, 1.0);
                let d = (row.flash * 5.0).min(1.0);
                let q = r(self.width - IN - 110.0, 20.0, 110.0, 15.0);
                c.text(&format!("+{}", commas(row.delta)), Font::Small, q, Align::R, p.accent, d);
                c.text(&format!("{} out", short(s.used[st.period].output)), Font::Small, q, Align::R, p.dim, 1.0 - d);
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn percentages_follow_use_between_readings() {
        let mut h = Hud::new();
        let limit = |pct, ms| Limit { pct, resets: Some(now_ms() + ms), ..Default::default() };
        h.usage = Usage { fetched: 1, five: limit(10.0, 3_600_000), week: limit(20.0, 9_000_000), ratio: 0.1, ..Default::default() };
        (h.logs.weight, h.logs.gain) = ((1000.0, 0.0), (10.0, 4));
        h.estimate();
        assert!(h.now == (10.0, 20.0));
        h.logs.weight.1 = 2000.0; // twice as much again: 10% + 20%
        h.estimate();
        assert!((h.now.0 - 30.0).abs() < 0.01 && (h.now.1 - 22.0).abs() < 0.01);
        h.logs.weight.1 = 1e9; // a guess never claims the limit is reached
        h.estimate();
        assert_eq!(h.now, (99.0, 99.0));
        h.logs.gain.1 = 1; // nor runs ahead when it cannot tell whose use it was
        h.estimate();
        assert!((h.now.0 - 15.0).abs() < 0.01);
        h.usage.five.resets = Some(1); // the window has ended, so it starts over
        h.logs.weight = (0.0, 500.0);
        h.estimate();
        assert!((h.now.0 - 5.0).abs() < 0.01);
    }
    #[test]
    fn without_claude_code_it_shows_use_on_all_devices() {
        let (mut h, mut st) = (Hud::new(), Settings::default());
        h.usage = Usage { fetched: now_ms(), seen: vec![(now_ms() - 600_000, 4.0), (now_ms(), 6.5)], ..Default::default() };
        let run = |h: &mut Hud, st: &Settings| { for _ in 0..300 { h.tick(st, 0.05); } (h.vis.all, h.vis.sessions, h.hour.round()) };
        assert_eq!(run(&mut h, &st), (0.0, 1.0, 0.0));
        h.logs.quiet = true;
        assert_eq!(run(&mut h, &st), (1.0, 0.0, 3.0));
        let app = |k: &str, pct| crate::usage::App { key: k.into(), name: k.into(), pct };
        h.usage.apps = vec![app("claude_code", 9.0), app("chat", 0.0), app("cowork", 0.0)];
        assert_eq!((run(&mut h, &st).1, h.apps.len()), (1.0, 2));
        h.logs.quiet = false;
        run(&mut h, &st);
        assert_eq!((h.apps.len(), h.apps[0].key.as_str()), (1, "chat"));
        (h.logs.quiet, h.usage.apps) = (true, vec![]);
        st.activity = 2;
        assert_eq!(run(&mut h, &st).1, 1.0);
        (st.activity, h.logs.quiet) = (1, false);
        assert_eq!(run(&mut h, &st).0, 1.0);
    }
    #[test]
    fn percentages_precise_or_rounded_up() {
        assert_eq!([30.5, 23.3, 31.0, 0.0, 100.0].map(|p| percent(p, true)), ["31%", "24%", "31%", "0%", "100%"]);
        assert_eq!([30.5, 23.3, 31.0, 0.0, 100.0].map(|p| percent(p, false)), ["30.5%", "23.3%", "31.0%", "0.0%", "100%"]);
    }
}

#[cfg(test)]
mod bench {
    use super::*;
    /// Frame costs: `cargo test --release bench -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn frame_cost() {
        let g = Gfx::new().unwrap();
        let mut s = Surface::new(&g).unwrap();
        let st = Settings::default();
        let mut h = Hud::new();
        h.logs.sessions = (0..3).map(|i| crate::logs::Session { key: i, name: "Session name".into(), busy: true, used: [Tokens { input: 1200, write: 98000, read: 2400000, output: 24256 }; 2], ..Default::default() }).collect();
        for _ in 0..200 { h.tick(&st, 0.05); }
        let k = 1.75;
        let size = (((h.width + 2.0 * PAD) * k) as i32, ((h.height + 2.0 * PAD) * k) as i32);
        let pal = Palette::of(&st);
        let mut fx = vec![];
        for (n, parts) in [("full", None), ("none", Some(&[][..])), ("spark", Some(&[r(14.0, 13.0, 53.0, 53.0)][..])), ("live", Some(&[r(17.0, 290.0, h.width - 10.0, 190.0)][..]))] {
            let t = std::time::Instant::now();
            for i in 0..100 { h.fx(&st, 3.0 + i as f32 * 0.016, &mut fx); let _ = s.frame(Default::default(), &g, pal, 0.7, (0, 0), size, k, 1.0, parts, &fx, |c| h.draw(c, &st, 1.0, 3.0 + i as f32 * 0.001)); }
            println!("{n}: {:.2} ms", t.elapsed().as_secs_f32() * 10.0);
        }
    }

    /// Renders both windows to raw files: set PREVIEW to a folder and run `cargo test preview -- --ignored`
    #[test]
    #[ignore]
    fn preview() {
        let dir = std::env::var("PREVIEW").unwrap();
        let g = Gfx::new().unwrap();
        for (n, ivory, accent) in [("dark", false, 0), ("ivory", true, 0), ("sky", false, 4), ("sage", false, 3)] {
            for mini in [false, true] { let st = Settings { ivory, accent, mini, ..Default::default() }; let mut h = Hud::new(); h.usage = Usage { status: Status::Ok, fetched: now_ms(), five: Limit { pct: 41.7, ..Default::default() }, week: Limit { pct: 78.0, ..Default::default() }, ..Default::default() }; if mini { for _ in 0..200 { h.tick(&st, 0.05); } let mut a = Surface::new(&g).unwrap(); let _ = a.frame(Default::default(), &g, Palette::of(&st), 0.7, (0, 0), (((h.width + 24.0) * 1.75) as i32, ((h.height + 24.0) * 1.75) as i32), 1.75, 1.0, None, &[], |c| h.draw(c, &st, 1.0, 1.0)); a.dump(&format!("{dir}/{n}-mini")); } }
            let st = Settings { ivory, accent, ..Default::default() };
            let pal = Palette::of(&st);
            let mut h = Hud::new();
            h.usage = Usage { status: Status::Ok, plan: "Pro".into(), name: "Account".into(), fetched: now_ms(), five: Limit { label: "5-hour".into(), pct: 41.7, resets: Some(now_ms() + 7_000_000) }, week: Limit { label: "Weekly".into(), pct: 78.0, resets: Some(now_ms() + 300_000_000) }, extra: vec![], apps: [("claude_code", "Claude Code", 70.0), ("chat", "Chats", 7.4), ("cowork", "Cowork", 0.6)].map(|(k, n, pct)| crate::usage::App { key: k.into(), name: n.into(), pct }).to_vec(), ..Default::default() };
            h.logs.sessions = (0..2).map(|i| crate::logs::Session { key: i, name: "Session name".into(), project: "project".into(), model: "Opus 5.6".into(), busy: i == 0, used: [Tokens { input: 1200, write: 98000, read: 2400000, output: 24256 }; 2], ..Default::default() }).collect();
            h.logs.models = vec![("Opus 5.6".into(), [Tokens { input: 900, ..Default::default() }; 2]), ("Haiku 5.5".into(), [Tokens { input: 200, ..Default::default() }; 2])];
            (h.logs.weight, h.logs.gain) = ((100.0, 2.0), (41.7, 4));
            for (i, b) in h.logs.flow[0].iter_mut().enumerate() { b.input = (i as u64 * 7919) % 1000 }
            let mut p = crate::panel::Panel::new();
            for _ in 0..200 { h.tick(&st, 0.05); p.tick(&st, true, 0.05); }
            let mut fx = vec![];
            h.fx(&st, 6.0, &mut fx);
            let k = 1.75;
            let px = |w: f32, h: f32| (((w + 2.0 * PAD) * k) as i32, ((h + 2.0 * PAD) * k) as i32);
            let (mut a, mut b) = (Surface::new(&g).unwrap(), Surface::new(&g).unwrap());
            let _ = a.frame(Default::default(), &g, pal, st.glow, (0, 0), px(h.width, h.height), k, 1.0, None, &fx, |c| h.draw(c, &st, 6.0, 6.0));
            for tab in 0..5 {
                p.show_tab(tab);
                for _ in 0..200 { p.tick(&st, true, 0.05); }
                let _ = b.frame(Default::default(), &g, pal, st.glow, (0, 0), px(crate::panel::W, p.height), k, 1.0, None, &[], |c| p.draw(c, &st, 6.0));
                b.dump(&format!("{dir}/{n}-tab{tab}"));
            }
            a.dump(&format!("{dir}/{n}-hud"));
            // The same account used only on the web and phone.
            h.logs = Snapshot { quiet: true, ..Default::default() };
            h.usage.seen = [(29, 33.0), (24, 33.4), (20, 33.4), (16, 36.0), (12, 38.5), (8, 39.0), (4, 39.0), (0, 41.7)].map(|(m, p)| (h.usage.fetched - m * 60_000, p)).to_vec();
            for _ in 0..200 { h.tick(&st, 0.05); }
            let _ = a.frame(Default::default(), &g, pal, st.glow, (0, 0), px(h.width, h.height), k, 1.0, None, &[], |c| h.draw(c, &st, 6.0, 6.0));
            a.dump(&format!("{dir}/{n}-all"));
            if n == "dark" {
                (h.usage.status, h.usage.fetched) = (Status::SignedOut, 0);
                for mini in [false, true] {
                    let st = Settings { mini, ..st.clone() };
                    for _ in 0..200 { h.tick(&st, 0.05); }
                    let _ = a.frame(Default::default(), &g, pal, st.glow, (0, 0), px(h.width, h.height), k, 1.0, None, &[], |c| h.draw(c, &st, 6.0, 6.0));
                    a.dump(&format!("{dir}/out-{mini}"));
                }
            }
        }
    }
}
