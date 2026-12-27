//! The customization panel that opens from the tray icon.
use crate::gfx::*;
use crate::hud::PAD;
use crate::settings::*;
use crate::update;

/// A switch at the right end of the row `q`.
pub fn toggle(c: &Canvas, q: R, val: f32, hover: f32) {
    let p = c.pal;
    let mid = q.y + q.h / 2.0;
    let k = r(q.x + q.w - 36.0, mid - 9.0, 36.0, 18.0);
    c.cut(k, 5.0, Some((mix(p.line, p.accent, val), 0.05 + 0.2 * val)), Some((mix(p.line, p.accent, val), 0.28 + 0.12 * hover + 0.6 * val)));
    let t = r(k.x + 3.0 + 16.0 * val, k.y + 3.0, 14.0, 12.0);
    c.halo(t.x + 7.0, mid, 13.0, p.accent, 0.45 * val);
    c.cut(t, 3.5, Some((mix(p.dim, p.accent, val), 0.75 + 0.25 * val)), None);
}
/// An icon and a word in the shared cut-corner shape; `main` marks the one that matters most.
pub fn button(c: &Canvas, q: R, icon: &str, name: &str, tint: Rgb, hover: f32, held: bool, main: bool) {
    let p = c.pal;
    let on = if main { hover.max(0.6) } else { hover };
    c.cut(q, 7.0, Some((mix(p.line, tint, on), 0.05 + if held { 0.3 } else { 0.15 * on + if main { 0.1 + 0.1 * hover } else { 0.0 } })), Some((mix(p.line, tint, on), 0.2 + 0.8 * on)));
    let w = c.measure(name, Font::Small);
    let x = q.x + (q.w - w - 22.0) / 2.0;
    c.text(icon, Font::Icon, r(x - 2.0, q.y, 20.0, q.h), Align::C, mix(p.dim, tint, on), 1.0);
    c.text(name, Font::Small, r(x + 22.0, q.y - 0.5, w + 4.0, q.h), Align::L, p.text, 1.0);
}

pub const W: f32 = 380.0;
const IN: f32 = 20.0;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Id { Tab, Preset, Width, Menu, Left, Round, ResetAt, Warn, Crit, Notify, Period, Line, Range, Breakdown, Models, Sort, Active, Theme, Gauges, Motion, Corner, Size, Glass, Glow, Gap, Rows, Name, Clock, Seconds, H24, Flow, Sessions, Topmost, Through, Cached, Startup, Full, Accent(usize), Close, Refresh, Hide, Reset, ResetSize, Update, Auto, Style, Sweep, Activity, Connect, Quit }
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Act { None, Changed, Close, Refresh, Hide, Update, Connect, Quit }

enum Kind { Note, Tabs, Swatch, Choice(&'static [&'static str]), Slider(f32, f32), Toggle, Button, Close }
/// Which tab an item is on; `ALL` items are always there and `FOOT` ones sit at the bottom.
const ALL: usize = 9;
const FOOT: usize = 10;
/// Tab names with their glyphs from Windows' own line icon font.
const TABS: [(&str, &str); 5] = [("Look", "\u{E790}"), ("Layout", "\u{E740}"), ("Usage", "\u{EC4A}"), ("Tokens", "\u{E9D2}"), ("App", "\u{E713}")];
const TOP: f32 = 118.0;
const PRESETS: [f32; 4] = [0.75, 1.0, 1.35, 1.75];
struct Item { tab: usize, id: Id, label: &'static str, kind: Kind, q: R, hover: f32, val: f32 }

pub struct Panel { items: Vec<Item>, tab: usize, fade: f32, tall: [f32; TABS.len()], pub height: f32, pub open: f32, hot: Option<usize>, held: Option<usize>, focus: Option<usize>, startup: bool, pub hud_hidden: bool }

impl Panel {
    pub fn new() -> Self {
        let mut items = vec![];
        let mut tall = [0.0; TABS.len()];
        let full = W - 2.0 * IN;
        let half = (full - 24.0) / 2.0;
        let mut add = |tab, id, label, kind, q| items.push(Item { tab, id, label, kind, q, hover: 0.0, val: 0.0 });
        add(ALL, Id::Close, "", Kind::Close, r(W - 46.0, 14.0, 30.0, 30.0));
        add(ALL, Id::Tab, "", Kind::Tabs, r(IN, 52.0, full, 54.0));
        for (tab, end) in tall.iter_mut().enumerate() {
            let mut y = TOP;
            // A row of its own: a chooser or a slider.
            let mut row = |y: &mut f32, id, label, kind| { add(tab, id, label, kind, r(IN, *y, full, 32.0)); *y += 34.0 };
            let mut switches: &[(Id, &'static str)] = &[];
            match tab {
                0 => {
                    y += 56.0; // colours go here, added below
                    row(&mut y, Id::Style, "Style", Kind::Choice(&["Full", "Minimal"]));
                    row(&mut y, Id::Theme, "Theme", Kind::Choice(&["Dark", "Ivory"]));
                    row(&mut y, Id::Gauges, "Gauges", Kind::Choice(&["Rings", "Bars"]));
                    row(&mut y, Id::Motion, "Motion", Kind::Choice(&["Full", "Calm", "Off"]));
                    row(&mut y, Id::Glass, "Glass", Kind::Slider(0.2, 1.0));
                    row(&mut y, Id::Glow, "Glow", Kind::Slider(0.0, 1.0));
                    switches = &[(Id::Sweep, "Sliding line")];
                }
                1 => {
                    row(&mut y, Id::Preset, "Preset", Kind::Choice(&["Small", "Medium", "Large", "Huge"]));
                    row(&mut y, Id::Size, "Panel size", Kind::Slider(0.5, 2.5));
                    row(&mut y, Id::Width, "Panel width", Kind::Slider(280.0, 480.0));
                    row(&mut y, Id::Menu, "Menu size", Kind::Slider(0.7, 1.5));
                    row(&mut y, Id::Gap, "Edge gap", Kind::Slider(0.0, 80.0));
                    y += 4.0;
                    row(&mut y, Id::Corner, "", Kind::Choice(&["Top left", "Top right", "Bottom left", "Bottom right"]));
                    row(&mut y, Id::Close, "Or drag the panel's inner corner, or Ctrl+scroll over it", Kind::Note);
                }
                2 => {
                    row(&mut y, Id::Left, "Percentages", Kind::Choice(&["Used", "Left"]));
                    row(&mut y, Id::Round, "Numbers", Kind::Choice(&["Precise", "Rounded up"]));
                    row(&mut y, Id::ResetAt, "Reset shown as", Kind::Choice(&["Countdown", "Time"]));
                    row(&mut y, Id::Warn, "Amber from", Kind::Slider(10.0, 100.0));
                    row(&mut y, Id::Crit, "Red from", Kind::Slider(10.0, 100.0));
                    switches = &[(Id::Notify, "Limit alerts"), (Id::Name, "Account name")];
                }
                3 => {
                    row(&mut y, Id::Activity, "Activity from", Kind::Choice(&["Auto", "All devices", "This PC"]));
                    row(&mut y, Id::Period, "Count from", Kind::Choice(&["5-hour window", "Midnight"]));
                    row(&mut y, Id::Line, "Chart", Kind::Choice(&["Bars", "Line"]));
                    row(&mut y, Id::Range, "Chart covers", Kind::Choice(&["30 min", "1 hour", "5 hours"]));
                    row(&mut y, Id::Sort, "Session order", Kind::Choice(&["Recent", "Most tokens"]));
                    row(&mut y, Id::Rows, "Sessions listed", Kind::Slider(1.0, 12.0));
                    switches = &[(Id::Flow, "Activity"), (Id::Breakdown, "Breakdown"), (Id::Models, "Models"), (Id::Sessions, "Sessions"), (Id::Active, "Active only"), (Id::Cached, "Count cache")];
                }
                _ => switches = &[(Id::Clock, "Clock"), (Id::Topmost, "Always on top"), (Id::Seconds, "Seconds"), (Id::Through, "Click-through"), (Id::H24, "24-hour clock"), (Id::Startup, "Start with PC"), (Id::Full, "Hide in fullscreen"), (Id::Auto, "Auto-update")],
            }
            if y > TOP && !switches.is_empty() { y += 6.0 }
            for (i, (id, l)) in switches.iter().enumerate() { add(tab, *id, l, Kind::Toggle, r(IN + (i % 2) as f32 * (half + 24.0), y + (i / 2) as f32 * 31.0, half, 30.0)) }
            y += switches.len().div_ceil(2) as f32 * 31.0;
            let reset = match tab { 1 => Some((Id::ResetSize, "Reset size")), 2 => Some((Id::Connect, "Claude account")), 4 => Some((Id::Reset, "Reset all settings")), _ => None };
            if let Some((id, l)) = reset {
                let w = if tab == 4 { half + 7.0 } else { full };
                add(tab, id, l, Kind::Button, r(IN + full - w, y + 10.0, w, 34.0));
                if tab == 4 {
                    add(tab, Id::Update, "Check for updates", Kind::Button, r(IN, y + 10.0, w, 34.0));
                    add(tab, Id::Close, concat!("Version ", env!("CARGO_PKG_VERSION")), Kind::Note, r(IN, y + 48.0, full, 20.0));
                    y += 24.0;
                }
                y += 44.0
            }
            *end = y + 62.0;
        }
        for (i, a) in ACCENTS.iter().enumerate() { add(0, Id::Accent(i), a.0, Kind::Swatch, r(IN + i as f32 * full / 7.0, TOP, full / 7.0, 48.0)) }
        let bw = (full - 16.0) / 3.0;
        for (i, (id, l)) in [(Id::Refresh, "Refresh"), (Id::Hide, "Hide"), (Id::Quit, "Quit")].into_iter().enumerate() { add(FOOT, id, l, Kind::Button, r(IN + i as f32 * (bw + 8.0), 0.0, bw, 34.0)) }
        let mut p = Panel { items, tab: 0, fade: 1.0, tall, height: tall[0], open: 0.0, hot: None, held: None, focus: None, startup: autostart(), hud_hidden: false };
        p.place_footer();
        p
    }

    fn place_footer(&mut self) { for i in self.items.iter_mut().filter(|i| i.tab == FOOT) { i.q.y = self.height - 50.0 } }
    fn usable(&self, i: usize) -> bool { let t = &self.items[i]; (t.tab >= ALL || t.tab == self.tab) && !matches!(t.kind, Kind::Note) }
    pub fn tallest(&self) -> f32 { self.tall.iter().cloned().fold(0.0, f32::max) }

    fn get(&self, s: &Settings, id: Id) -> f32 {
        let b = |x: bool| x as u8 as f32;
        match id {
            Id::Theme => b(s.ivory), Id::Style => b(s.mini), Id::Sweep => b(s.sweep), Id::Auto => b(s.auto_update), Id::Gauges => b(s.bars), Id::Motion => s.motion as f32, Id::Corner => s.corner as f32,
            Id::Size => s.scale, Id::Glass => s.glass, Id::Glow => s.glow, Id::Gap => s.gap, Id::Rows => s.max_sessions,
            Id::Tab => self.tab as f32, Id::Width => s.width, Id::Menu => s.menu_scale, Id::Left => b(s.left), Id::Round => b(s.round_up), Id::ResetAt => b(s.reset_time),
            Id::Preset => (0..4).min_by(|a, b| (PRESETS[*a] - s.scale).abs().total_cmp(&(PRESETS[*b] - s.scale).abs())).unwrap() as f32,
            Id::Warn => s.warn, Id::Crit => s.crit, Id::Notify => b(s.notify), Id::Period => s.period as f32, Id::Line => b(s.line), Id::Range => s.range as f32, Id::Activity => s.activity as f32,
            Id::Breakdown => b(s.breakdown), Id::Models => b(s.models), Id::Sort => b(s.by_size), Id::Active => b(s.active_only),
            Id::Name => b(s.name), Id::Clock => b(s.clock), Id::Seconds => b(s.seconds), Id::H24 => b(s.h24), Id::Flow => b(s.flow), Id::Sessions => b(s.sessions),
            Id::Topmost => b(s.topmost), Id::Through => b(s.click_through), Id::Cached => b(s.cache_reads),
            Id::Startup => b(self.startup), Id::Full => b(s.hide_fullscreen), Id::Accent(i) => b(s.accent == i), _ => 0.0,
        }
    }
    fn set(&mut self, s: &mut Settings, id: Id, v: f32) {
        let on = v > 0.5;
        match id {
            Id::Theme => s.ivory = on, Id::Style => s.mini = on, Id::Sweep => s.sweep = on, Id::Auto => s.auto_update = on, Id::Gauges => s.bars = on, Id::Motion => s.motion = v as usize, Id::Corner => s.corner = v as usize,
            Id::Tab => if self.tab != v as usize { self.tab = v as usize; self.fade = 0.0 },
            Id::Preset => s.scale = PRESETS[v as usize], Id::Width => s.width = (v / 4.0).round() * 4.0, Id::Menu => s.menu_scale = (v * 20.0).round() / 20.0,
            Id::Left => s.left = on, Id::Round => s.round_up = on, Id::ResetAt => s.reset_time = on, Id::Notify => s.notify = on,
            Id::Warn => { s.warn = v.round(); s.crit = s.crit.max(s.warn) }
            Id::Crit => { s.crit = v.round(); s.warn = s.warn.min(s.crit) }
            Id::Period => s.period = v as usize, Id::Line => s.line = on, Id::Range => s.range = v as usize, Id::Activity => s.activity = v as usize, Id::Breakdown => s.breakdown = on,
            Id::Models => s.models = on, Id::Sort => s.by_size = on, Id::Active => s.active_only = on,
            Id::Size => s.scale = (v * 20.0).round() / 20.0, Id::Glass => s.glass = v, Id::Glow => s.glow = v, Id::Gap => s.gap = v.round(), Id::Rows => s.max_sessions = v.round(),
            Id::Name => s.name = on, Id::Clock => s.clock = on, Id::Seconds => s.seconds = on, Id::H24 => s.h24 = on, Id::Flow => s.flow = on, Id::Sessions => s.sessions = on,
            Id::Topmost => s.topmost = on, Id::Through => s.click_through = on, Id::Cached => s.cache_reads = on,
            Id::Full => s.hide_fullscreen = on, Id::Accent(i) => s.accent = i,
            Id::Startup => { set_autostart(on); self.startup = autostart() }
            _ => {}
        }
    }

    fn options(it: &Item) -> Option<f32> {
        match it.kind { Kind::Choice(o) => Some(o.len() as f32), Kind::Tabs => Some(TABS.len() as f32), _ => None }
    }
    #[cfg(test)]
    pub fn show_tab(&mut self, t: usize) { self.tab = t }

    /// The control part of a labelled row.
    fn field(it: &Item) -> R {
        let l = if it.label.is_empty() { 0.0 } else { 110.0 };
        r(it.q.x + l, it.q.y, it.q.w - l, it.q.h)
    }
    fn slider(it: &Item) -> R { let f = Self::field(it); r(f.x + 6.0, f.y, f.w - 60.0, f.h) }

    fn at(&self, x: f32, y: f32) -> Option<usize> {
        (0..self.items.len()).find(|&i| self.usable(i) && self.items[i].q.has(x, y))
    }

    pub fn moved(&mut self, s: &mut Settings, x: f32, y: f32) -> Act {
        self.hot = self.at(x, y);
        if let Some(h) = self.held {
            if let Kind::Slider(a, b) = self.items[h].kind {
                let q = Self::slider(&self.items[h]);
                let id = self.items[h].id;
                self.set(s, id, a + (b - a) * ((x - q.x) / q.w).clamp(0.0, 1.0));
                return Act::Changed;
            }
        }
        Act::None
    }
    pub fn leave(&mut self) { self.hot = None }
    pub fn down(&mut self, s: &mut Settings, x: f32, y: f32) -> Act {
        self.held = self.at(x, y);
        self.focus = None;
        self.moved(s, x, y)
    }
    pub fn up(&mut self, s: &mut Settings, x: f32, y: f32) -> Act {
        let Some(h) = self.held.take() else { return Act::None };
        if self.at(x, y) != Some(h) { return Act::None }
        if let Some(n) = Self::options(&self.items[h]) {
            let f = Self::field(&self.items[h]);
            if x < f.x { return Act::None }
            let i = ((x - f.x) / f.w * n).floor().clamp(0.0, n - 1.0);
            let id = self.items[h].id;
            self.set(s, id, i);
            return Act::Changed;
        }
        self.press(s, h)
    }
    fn press(&mut self, s: &mut Settings, i: usize) -> Act {
        let id = self.items[i].id;
        match id {
            Id::Close => return Act::Close, Id::Refresh => return Act::Refresh, Id::Hide => return Act::Hide, Id::Update => return Act::Update, Id::Connect => return Act::Connect, Id::Quit => return Act::Quit,
            // Back to how a new install looks, on whichever monitor it is on now.
            Id::Reset => *s = Settings { monitor: s.monitor, ..Default::default() },
            Id::ResetSize => { let d = Settings::default(); (s.scale, s.width, s.menu_scale) = (d.scale, d.width, d.menu_scale) }
            _ => match self.items[i].kind {
                Kind::Toggle => { let v = 1.0 - self.get(s, id); self.set(s, id, v) }
                Kind::Swatch => self.set(s, id, 1.0),
                _ => match Self::options(&self.items[i]) {
                    Some(n) => { let v = (self.get(s, id) + 1.0) % n; self.set(s, id, v) }
                    None => return Act::None,
                },
            },
        }
        Act::Changed
    }

    /// Tab moves, arrows adjust, Space or Enter presses, Escape closes.
    pub fn key(&mut self, s: &mut Settings, vk: u16, shift: bool) -> Act {
        let n = self.items.len();
        match vk {
            0x1B => return Act::Close,
            0x09 => {
                let mut i = self.focus.unwrap_or(if shift { 0 } else { n - 1 });
                loop { i = (i + if shift { n - 1 } else { 1 }) % n; if self.usable(i) { break } }
                self.focus = Some(i);
            }
            0x0D | 0x20 => if let Some(i) = self.focus { return self.press(s, i) },
            0x25..=0x28 => if let Some(i) = self.focus {
                let d = if vk == 0x25 || vk == 0x28 { -1.0 } else { 1.0 };
                let (id, v) = (self.items[i].id, self.get(s, self.items[i].id));
                match self.items[i].kind {
                    Kind::Slider(a, b) => { let st = match id { Id::Rows | Id::Warn | Id::Crit => 1.0, Id::Gap => 2.0, Id::Width => 4.0, _ => 0.05 }; self.set(s, id, (v + d * st).clamp(a, b)) }
                    _ => match Self::options(&self.items[i]) { Some(n) => self.set(s, id, (v + d).clamp(0.0, n - 1.0)), None => return Act::None },
                }
                return Act::Changed;
            },
            _ => {}
        }
        Act::None
    }

    pub fn tick(&mut self, s: &Settings, opening: bool, dt: f32) -> bool {
        let mut m = ease(&mut self.open, opening as u8 as f32, if opening { 13.0 } else { 20.0 }, dt, 0.004);
        m |= ease(&mut self.fade, 1.0, 14.0, dt, 0.01);
        if ease(&mut self.height, self.tall[self.tab], 16.0, dt, 0.3) { self.place_footer(); m = true }
        for i in 0..self.items.len() {
            let to = self.get(s, self.items[i].id);
            let it = &mut self.items[i];
            let rate = if self.held == Some(i) { 40.0 } else { 15.0 };
            m |= ease(&mut it.val, to, rate, dt, 0.002);
            m |= ease(&mut it.hover, (self.hot == Some(i) || self.held == Some(i)) as u8 as f32, 16.0, dt, 0.01);
        }
        m
    }

    pub fn draw(&self, c: &Canvas, s: &Settings, slow: f32) {
        let p = c.pal;
        c.with(PAD, PAD + (1.0 - self.open) * 16.0, 1.0, || {
            c.glass(r(0.0, 0.0, W, self.height), 0.97, slow);
            c.logo(32.0, 29.0, 11.0, 1.0);
            c.text("Customize", Font::Title, r(50.0, 16.0, 180.0, 26.0), Align::L, p.text, 1.0);
            for (i, it) in self.items.iter().enumerate() {
                let q = it.q;
                if it.tab < ALL && it.tab != self.tab { continue }
                let show = if it.tab < ALL { self.fade * self.fade } else { 1.0 };
                if c.skip(q.grow(14.0)) { continue }
                let mid = q.y + q.h / 2.0;
                let ring = self.focus == Some(i);
                let label = |a: f32| {
                    // Hovering a row marks it with a short accent edge.
                    c.fill(r(q.x - 9.0, mid - 7.0, 2.0, 14.0), 0.0, p.accent, it.hover);
                    c.text(it.label, Font::Body, r(q.x, q.y, 130.0, q.h), Align::L, p.text, a);
                };
                c.with(0.0, 0.0, show, || match it.kind {
                    Kind::Note => c.text(it.label, Font::Small, q, Align::L, p.dim, 1.0),
                    Kind::Close => {
                        c.cut(q, 6.0, Some((p.accent, 0.18 * it.hover)), Some((mix(p.line, p.accent, it.hover), 0.18 + 0.7 * it.hover)));
                        let (x, k) = (q.x + q.w / 2.0, 4.0);
                        c.line(x - k, mid - k, x + k, mid + k, 1.3, p.text, 0.75 + 0.25 * it.hover);
                        c.line(x + k, mid - k, x - k, mid + k, 1.3, p.text, 0.75 + 0.25 * it.hover);
                    }
                    Kind::Tabs => {
                        let w = q.w / TABS.len() as f32;
                        let base = q.y + q.h - 1.0;
                        c.line(q.x, base, q.x + q.w, base, 1.0, p.line, 0.14);
                        let x = q.x + it.val * w;
                        c.halo(x + w / 2.0, base, 26.0, p.accent, 0.35);
                        c.fill(r(x + 8.0, base - 1.5, w - 16.0, 2.0), 0.0, p.accent, 1.0);
                        for (n, (name, icon)) in TABS.iter().enumerate() {
                            let near = (1.0 - (it.val - n as f32).abs()).max(0.0);
                            let x = q.x + n as f32 * w;
                            c.text(icon, Font::Icon, r(x, q.y + 4.0, w, 22.0), Align::C, mix(p.dim, p.accent, near), 1.0);
                            c.text(name, Font::Small, r(x, q.y + 29.0, w, 16.0), Align::C, mix(p.dim, p.text, near), 1.0);
                        }
                    }
                    Kind::Swatch => {
                        let Id::Accent(n) = it.id else { return };
                        let (_, a, b) = ACCENTS[n];
                        let k = r(q.x + q.w / 2.0 - 11.0, q.y + 4.0, 22.0, 22.0);
                        c.halo(k.x + 11.0, k.y + 11.0, 24.0, a, 0.5 * it.val);
                        c.cut(k, 6.0, Some((a, 1.0)), None);
                        c.cut(r(k.x + 3.0, k.y + 3.0, 16.0, 16.0), 4.0, None, Some((b, 0.5)));
                        c.cut(k.grow(3.5), 7.5, None, Some((mix(p.line, a, it.val), (0.3 * it.hover).max(it.val))));
                        c.text(it.label, Font::Small, r(q.x - 4.0, q.y + 33.0, q.w + 8.0, 16.0), Align::C, mix(p.dim, p.text, it.val.max(it.hover)), 1.0);
                    }
                    Kind::Choice(o) => {
                        label(1.0);
                        let f = Self::field(it);
                        let f = r(f.x, f.y + 3.0, f.w, 26.0);
                        let w = f.w / o.len() as f32;
                        c.cut(f, 6.0, Some((p.line, 0.045)), Some((p.line, 0.16 + 0.1 * it.hover)));
                        let k = r(f.x + it.val * w, f.y, w, f.h);
                        c.cut(k, 6.0, Some((p.accent, 0.22)), Some((p.accent, 1.0)));
                        for (n, l) in o.iter().enumerate() {
                            let near = (1.0 - (it.val - n as f32).abs()).max(0.0);
                            c.text(l, Font::Small, r(f.x + n as f32 * w, f.y, w, f.h), Align::C, mix(p.dim, p.text, near), 1.0);
                        }
                    }
                    Kind::Slider(a, b) => {
                        label(1.0);
                        let l = Self::slider(it);
                        let x = l.x + l.w * ((it.val - a) / (b - a)).clamp(0.0, 1.0);
                        // A ruled scale with a blade-shaped handle.
                        for n in 0..=20 {
                            let tx = l.x + l.w * n as f32 / 20.0;
                            let h = if n % 5 == 0 { 5.0 } else { 3.0 };
                            c.line(tx, mid + 5.0, tx, mid + 5.0 + h, 1.0, if tx <= x { p.accent } else { p.line }, if tx <= x { 0.7 } else { 0.2 });
                        }
                        c.fill(r(l.x, mid - 1.0, l.w, 2.0), 0.0, p.line, 0.16);
                        c.fill(r(l.x, mid - 1.0, x - l.x, 2.0), 0.0, p.accent, 1.0);
                        c.halo(x, mid, 16.0, p.accent, 0.35 + 0.4 * it.hover);
                        let k = 1.0 + 0.12 * it.hover;
                        let (hw, hh) = (4.5 * k, 8.5 * k);
                        c.poly(&[(x - hw, mid - hh), (x + hw, mid - hh), (x + hw, mid + hh * 0.45), (x, mid + hh), (x - hw, mid + hh * 0.45)], if p.ivory { p.accent } else { p.text }, 1.0);
                        c.fill(r(x - 0.75, mid - hh + 3.0, 1.5, hh), 0.0, if p.ivory { p.top } else { p.accent }, 1.0);
                        let v = self.get(s, it.id);
                        let txt = match it.id { Id::Rows => format!("{v:.0}"), Id::Gap | Id::Width => format!("{v:.0} px"), Id::Warn | Id::Crit => format!("{v:.0}%"), _ => format!("{:.0}%", v * 100.0) };
                        c.text(&txt, Font::Small, r(q.x + q.w - 50.0, q.y, 50.0, q.h), Align::R, p.text, 1.0);
                    }
                    Kind::Toggle => {
                        label(0.85 + 0.15 * it.hover.max(it.val));
                        toggle(c, q, it.val, it.hover);
                    }
                    Kind::Button => {
                        let held = self.held == Some(i);
                        let tint = if it.id == Id::Quit { p.crit } else { p.accent };
                        let hidden = it.id == Id::Hide && self.hud_hidden;
                        let news = (it.id == Id::Update).then(update::state);
                        let get;
                        let (icon, name) = match it.id { Id::Refresh => ("\u{E72C}", it.label), Id::Connect => ("\u{E77B}", it.label), Id::Hide if hidden => ("\u{E7B3}", "Show"), Id::Hide => ("\u{ED1A}", it.label), Id::Reset | Id::ResetSize => ("\u{E7A7}", it.label),
                            Id::Update => match &news {
                                Some(update::State::Checking) => ("\u{E895}", "Checking"),
                                Some(update::State::Current) => ("\u{E73E}", "Up to date"),
                                Some(update::State::Ready(v, _)) => { get = format!("Update to {v}"); ("\u{E896}", get.as_str()) }
                                Some(update::State::Getting) => ("\u{E896}", "Updating"),
                                Some(update::State::Failed) => ("\u{E7BA}", "Failed, try again"),
                                _ => ("\u{E895}", it.label),
                            },
                            _ => ("\u{E7E8}", it.label) };
                        button(c, q, icon, name, tint, it.hover, held, matches!(news, Some(update::State::Ready(..))));
                    }
                });
                if ring { c.cut(q.grow(3.0), 8.0, None, Some((p.soft, 1.0))) }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn click(p: &mut Panel, s: &mut Settings, id: Id, fx: f32) -> Act {
        let q = p.items.iter().find(|i| i.id == id).unwrap().q;
        let (x, y) = (q.x + q.w * fx, q.y + 5.0);
        p.down(s, x, y);
        p.up(s, x, y)
    }
    #[test]
    fn controls_do_not_overlap_and_respond() {
        let mut p = Panel::new();
        let mut s = Settings::default();
        for tab in 0..TABS.len() {
            click(&mut p, &mut s, Id::Tab, (tab as f32 + 0.5) / TABS.len() as f32);
            assert_eq!(p.tab, tab);
            for _ in 0..200 { p.tick(&s, true, 0.05); }
            let v: Vec<R> = (0..p.items.len()).filter(|i| p.usable(*i)).map(|i| p.items[i].q).collect();
            for (i, a) in v.iter().enumerate() {
                assert!(a.x >= 0.0 && a.x + a.w <= W && a.y + a.h <= p.height);
                for b in &v[i + 1..] { assert!(a.x + a.w <= b.x + 0.01 || b.x + b.w <= a.x + 0.01 || a.y + a.h <= b.y || b.y + b.h <= a.y) }
            }
        }
        assert!(click(&mut p, &mut s, Id::Clock, 0.1) == Act::Changed && !s.clock);
        (s.corner, s.bars, s.breakdown, s.accent) = (2, false, true, 3);
        assert!(click(&mut p, &mut s, Id::Reset, 0.5) == Act::Changed && s == Settings::default());
        assert!(s.bars && s.clock && s.corner == 1 && !s.breakdown && !s.models && !s.round_up);
        p.tab = 1;
        (s.scale, s.width, s.menu_scale, s.gap) = (2.0, 400.0, 1.4, 30.0);
        assert!(click(&mut p, &mut s, Id::ResetSize, 0.5) == Act::Changed && (s.scale, s.width, s.menu_scale, s.gap) == (1.0, 316.0, 1.0, 30.0));
        s.gap = 14.0;
        // A control on another tab must not react.
        let before = s.clone();
        p.tab = 0;
        let q = p.items.iter().find(|i| i.id == Id::Rows).unwrap().q;
        assert!(p.at(q.x + 5.0, q.y + 5.0).is_none_or(|i| p.items[i].id != Id::Rows));
        p.tab = 0;
        let lines = |s: &Settings| { let mut h = crate::hud::Hud::new(); h.tick(s, 0.1); let mut v = vec![]; h.fx(s, 1.0, &mut v); v.len() };
        assert_eq!(lines(&s), 1);
        assert!(click(&mut p, &mut s, Id::Sweep, 0.9) == Act::Changed && !s.sweep && lines(&s) == 0);
        p.tab = 2;
        assert!(click(&mut p, &mut s, Id::Round, 0.9) == Act::Changed && s.round_up);
        p.tab = 3;
        p.down(&mut s, q.x + q.w - 60.0, q.y + 5.0);
        assert!(s.max_sessions > before.max_sessions);
        // The red level can never fall below the amber one.
        p.set(&mut s, Id::Crit, 40.0);
        assert!(s.warn <= s.crit);
    }
}
