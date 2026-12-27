//! Direct2D drawing into a per-pixel transparent window. Rendering stays on the CPU on purpose:
//! a GPU device would load the graphics driver and cost far more memory than the whole app.
use crate::settings::Settings;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_numerics::{Matrix3x2, Vector2};

pub type Rgb = u32;

/// The always-moving effects. They are blended straight into the finished pixels, because even the
/// smallest Direct2D redraw costs over a millisecond and these run on every frame.
#[derive(Clone, Copy)]
pub enum Fx {
    /// The sweeping line with its fading trail.
    Beam { x: f32, y: f32, w: f32, alpha: f32 },
    /// A live session's dot; `beat` runs 0..1.
    Pulse { x: f32, y: f32, beat: f32, alpha: f32 },
}
/// The sweeping line of a `w` by `h` panel at time `t`.
pub fn beam(x: f32, y: f32, w: f32, h: f32, t: f32) -> Fx {
    let f = (t / 9.0).fract();
    Fx::Beam { x: x + 6.0, y: y + 8.0 + (h - 16.0) * f, w: w - 12.0, alpha: (f * std::f32::consts::PI).sin() }
}

fn blend(px: &mut u32, c: Rgb, a: f32) {
    let a = (a * 256.0 + 0.5) as u32;
    if a == 0 { return }
    let ia = 256 - a.min(256);
    // Two channels at a time; the target is premultiplied, and the source is opaque colour times `a`.
    let c = c | 0xFF00_0000;
    let rb = ((*px & 0x00FF_00FF) * ia + (c & 0x00FF_00FF) * (256 - ia)) >> 8 & 0x00FF_00FF;
    let ag = ((*px >> 8 & 0x00FF_00FF) * ia + (c >> 8 & 0x00FF_00FF) * (256 - ia)) & 0xFF00_FF00;
    *px = rb | ag;
}

/// Name, main colour, lighter partner.
pub const ACCENTS: [(&str, Rgb, Rgb); 7] = [
    ("Clay", 0xD97757, 0xF2B79F), ("Ember", 0xF0603A, 0xFFB06B), ("Honey", 0xE0A83E, 0xF6DB9A), ("Sage", 0x8FAE74, 0xCFE0B8),
    ("Sky", 0x6A9BCC, 0xB9D9F2), ("Iris", 0x9A86D8, 0xD3C6F7), ("Rose", 0xD4688A, 0xF5B8CB),
];

/// Outline of the Claude logo, centred, with a radius of 1.
#[rustfmt::skip]
const LOGO: [(f32, f32); 159] = [(-0.6076, 0.3296), (-0.2143, 0.1090), (-0.2076, 0.0898), (-0.2143, 0.0792), (-0.2333, 0.0792), (-0.2992, 0.0752), (-0.5240, 0.0691), (-0.7189, 0.0610), (-0.9078, 0.0508), (-0.9553, 0.0407), (-1.0000, -0.0180), (-0.9954, -0.0473), (-0.9554, -0.0741), (-0.8982, -0.0691), (-0.7716, -0.0605), (-0.5817, -0.0473), (-0.4441, -0.0393), (-0.2400, -0.0180), (-0.2076, -0.0180), (-0.2030, -0.0311), (-0.2142, -0.0393), (-0.2228, -0.0473), (-0.4193, -0.1803), (-0.6319, -0.3210), (-0.7433, -0.4020), (-0.8036, -0.4429), (-0.8339, -0.4814), (-0.8471, -0.5654), (-0.7924, -0.6256), (-0.7190, -0.6206), (-0.7003, -0.6155), (-0.6258, -0.5583), (-0.4668, -0.4353), (-0.2593, -0.2826), (-0.2288, -0.2572), (-0.2168, -0.2658), (-0.2152, -0.2719), (-0.2288, -0.2947), (-0.3418, -0.4986), (-0.4623, -0.7061), (-0.5159, -0.7921), (-0.5301, -0.8437), (-0.5388, -0.9044), (-0.4764, -0.9888), (-0.4420, -1.0000), (-0.3590, -0.9888), (-0.3240, -0.9585), (-0.2723, -0.8407), (-0.1888, -0.6549), (-0.0593, -0.4024), (-0.0213, -0.3276), (-0.0010, -0.2583), (0.0066, -0.2370), (0.0197, -0.2370), (0.0197, -0.2492), (0.0304, -0.3913), (0.0502, -0.5659), (0.0693, -0.7905), (0.0760, -0.8538), (0.1073, -0.9297), (0.1696, -0.9707), (0.2182, -0.9473), (0.2582, -0.8902), (0.2527, -0.8533), (0.2288, -0.6990), (0.1822, -0.4571), (0.1519, -0.2953), (0.1696, -0.2953), (0.1898, -0.3154), (0.2719, -0.4243), (0.4096, -0.5963), (0.4704, -0.6646), (0.5413, -0.7399), (0.5868, -0.7758), (0.6729, -0.7758), (0.7363, -0.6818), (0.7079, -0.5846), (0.6193, -0.4723), (0.5458, -0.3772), (0.4405, -0.2355), (0.3747, -0.1222), (0.3808, -0.1130), (0.3964, -0.1147), (0.6344, -0.1652), (0.7630, -0.1885), (0.9164, -0.2148), (0.9858, -0.1824), (0.9934, -0.1495), (0.9661, -0.0823), (0.8020, -0.0418), (0.6096, -0.0033), (0.3230, 0.0645), (0.3195, 0.0670), (0.3236, 0.0721), (0.4527, 0.0842), (0.5078, 0.0872), (0.6430, 0.0872), (0.8947, 0.1060), (0.9605, 0.1495), (1.0000, 0.2027), (0.9934, 0.2431), (0.8922, 0.2947), (0.7555, 0.2623), (0.4364, 0.1865), (0.3271, 0.1591), (0.3119, 0.1591), (0.3119, 0.1682), (0.4030, 0.2572), (0.5702, 0.4081), (0.7793, 0.6022), (0.7898, 0.6504), (0.7630, 0.6883), (0.7347, 0.6842), (0.5509, 0.5462), (0.4800, 0.4839), (0.3195, 0.3489), (0.3088, 0.3489), (0.3088, 0.3631), (0.3458, 0.4172), (0.5413, 0.7106), (0.5514, 0.8006), (0.5373, 0.8300), (0.4866, 0.8478), (0.4309, 0.8376), (0.3164, 0.6772), (0.1985, 0.4966), (0.1033, 0.3347), (0.0916, 0.3413), (0.0354, 0.9458), (0.0091, 0.9767), (-0.0517, 1.0000), (-0.1022, 0.9616), (-0.1291, 0.8993), (-0.1022, 0.7763), (-0.0698, 0.6160), (-0.0436, 0.4885), (-0.0198, 0.3302), (-0.0056, 0.2775), (-0.0066, 0.2740), (-0.0183, 0.2755), (-0.1378, 0.4394), (-0.3194, 0.6848), (-0.4632, 0.8386), (-0.4977, 0.8523), (-0.5575, 0.8214), (-0.5519, 0.7663), (-0.5185, 0.7172), (-0.3195, 0.4642), (-0.1995, 0.3073), (-0.1220, 0.2168), (-0.1225, 0.2037), (-0.1271, 0.2037), (-0.6557, 0.5467), (-0.7498, 0.5588), (-0.7904, 0.5208), (-0.7853, 0.4587), (-0.7661, 0.4384), (-0.6071, 0.3291), (-0.6076, 0.3296)];

#[derive(Clone, Copy, PartialEq)]
pub struct Palette { pub top: Rgb, pub bottom: Rgb, pub text: Rgb, pub dim: Rgb, pub line: Rgb, pub accent: Rgb, pub soft: Rgb, pub warn: Rgb, pub crit: Rgb, pub ivory: bool, warn_at: f32, crit_at: f32 }

impl Palette {
    pub fn of(s: &Settings) -> Self {
        let (_, a, b) = ACCENTS[s.accent];
        if s.ivory {
            Palette { top: 0xFAF9F5, bottom: 0xF0EBE1, text: 0x1F1E1D, dim: 0x6B675F, line: 0x3D3929, accent: mix(a, 0x000000, 0.1), soft: a, warn: 0xB97A10, crit: 0xC2362F, ivory: true, warn_at: s.warn, crit_at: s.crit }
        } else {
            Palette { top: 0x2B2926, bottom: 0x191816, text: 0xFAF9F5, dim: 0xB0AB9F, line: 0xF5E9DC, accent: a, soft: b, warn: 0xEDB44C, crit: 0xF0504A, ivory: false, warn_at: s.warn, crit_at: s.crit }
        }
    }
    pub fn level(&self, pct: f32) -> Rgb { if pct >= self.crit_at { self.crit } else if pct >= self.warn_at { self.warn } else { self.accent } }
}

pub fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let c = |s: u32| { let (x, y) = ((a >> s & 255) as f32, (b >> s & 255) as f32); ((x + (y - x) * t) as u32) << s };
    c(16) | c(8) | c(0)
}
fn color(c: Rgb, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: (c >> 16 & 255) as f32 / 255.0, g: (c >> 8 & 255) as f32 / 255.0, b: (c & 255) as f32 / 255.0, a }
}

/// Moves `v` smoothly toward `to`; returns true while still moving.
pub fn ease(v: &mut f32, to: f32, rate: f32, dt: f32, eps: f32) -> bool {
    if *v == to { return false }
    *v += (to - *v) * (1.0 - (-rate * dt).exp());
    if (*v - to).abs() < eps { *v = to }
    true
}

#[derive(Clone, Copy, PartialEq)]
pub struct R { pub x: f32, pub y: f32, pub w: f32, pub h: f32 }
pub fn r(x: f32, y: f32, w: f32, h: f32) -> R { R { x, y, w, h } }
impl R {
    fn d2d(self) -> D2D_RECT_F { D2D_RECT_F { left: self.x, top: self.y, right: self.x + self.w, bottom: self.y + self.h } }
    pub fn has(self, x: f32, y: f32) -> bool { x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h }
    pub fn grow(self, d: f32) -> R { r(self.x - d, self.y - d, self.w + 2.0 * d, self.h + 2.0 * d) }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Align { L, C, R }
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Font { Title, Head, Clock, Big, Dial, Value, Body, Small, Icon }

pub struct Gfx { dw: IDWriteFactory, d2d: ID2D1Factory, round: ID2D1StrokeStyle, fonts: HashMap<Font, IDWriteTextFormat>, lining: IDWriteTypography }

impl Gfx {
    pub fn new() -> Result<Self> {
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let round = d2d.CreateStrokeStyle(&D2D1_STROKE_STYLE_PROPERTIES { startCap: D2D1_CAP_STYLE_ROUND, endCap: D2D1_CAP_STYLE_ROUND, dashCap: D2D1_CAP_STYLE_ROUND, lineJoin: D2D1_LINE_JOIN_ROUND, miterLimit: 1.0, ..Default::default() }, None)?;
            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let mut fonts = HashMap::new();
            let serif = w!("Sitka Display");
            // Windows 10 lacks the newer Segoe fonts; its older ones have the same letters and icons.
            let mut all = None;
            dw.GetSystemFontCollection(&mut all, false)?;
            let or = |new: PCWSTR, old: PCWSTR| {
                let (mut i, mut found) = (0, false.into());
                if let Some(a) = &all { let _ = a.FindFamilyName(new, &mut i, &mut found); }
                if found.as_bool() { new } else { old }
            };
            let sans = or(w!("Segoe UI Variable Text"), w!("Segoe UI"));
            let big = or(w!("Segoe UI Variable Display"), w!("Segoe UI"));
            let icons = or(w!("Segoe Fluent Icons"), w!("Segoe MDL2 Assets"));
            for (k, face, size, weight) in [
                (Font::Title, serif, 19.0, 600), (Font::Head, serif, 28.0, 600), (Font::Clock, serif, 44.0, 400), (Font::Big, big, 25.0, 600), (Font::Dial, big, 20.0, 600),
                (Font::Value, sans, 14.0, 600), (Font::Body, sans, 13.0, 400), (Font::Small, sans, 11.5, 400), (Font::Icon, icons, 16.0, 400),
            ] {
                let f = dw.CreateTextFormat(face, None, DWRITE_FONT_WEIGHT(weight), DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("en-us"))?;
                f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                let dots = dw.CreateEllipsisTrimmingSign(&f)?;
                f.SetTrimming(&DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 }, &dots)?;
                fonts.insert(k, f);
            }
            // Full-height digits for the clock; the serif's default ones dip below the line.
            let lining = dw.CreateTypography()?;
            lining.AddFontFeature(DWRITE_FONT_FEATURE { nameTag: DWRITE_FONT_FEATURE_TAG_LINING_FIGURES, parameter: 1 })?;
            Ok(Gfx { dw, d2d, round, fonts, lining })
        }
    }
}

fn join(a: RECT, b: RECT) -> RECT { RECT { left: a.left.min(b.left), top: a.top.min(b.top), right: a.right.max(b.right), bottom: a.bottom.max(b.bottom) } }

/// A window-sized pixel buffer plus the Direct2D target that draws into it.
pub struct Surface { dc: HDC, bmp: HBITMAP, old: HGDIOBJ, cap: (i32, i32), last: (i32, i32, f32), bits: *mut u32, under: Vec<(RECT, Vec<u32>)>, rt: ID2D1DCRenderTarget, brush: ID2D1SolidColorBrush, glows: RefCell<HashMap<Rgb, ID2D1RadialGradientBrush>>, bg: RefCell<Option<(Palette, ID2D1LinearGradientBrush, ID2D1LinearGradientBrush, ID2D1LinearGradientBrush, ID2D1LinearGradientBrush)>> }

impl Surface {
    pub fn new(g: &Gfx) -> Result<Self> {
        unsafe {
            let rt = g.d2d.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96.0, dpiY: 96.0, ..Default::default()
            })?;
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let brush = rt.CreateSolidColorBrush(&color(0, 1.0), None)?;
            Ok(Surface { dc: CreateCompatibleDC(None), bmp: HBITMAP::default(), old: HGDIOBJ::default(), cap: (0, 0), last: (0, 0, 0.0), bits: std::ptr::null_mut(), under: vec![], rt, brush, glows: Default::default(), bg: Default::default() })
        }
    }

    fn reserve(&mut self, w: i32, h: i32) -> Result<()> {
        let (cw, ch) = self.cap;
        if w <= cw && h <= ch && (cw * ch) as i64 <= (w * h) as i64 * 2 { return Ok(()) }
        self.release();
        unsafe {
            let h = h + 48;
            let bi = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
            let mut bits = std::ptr::null_mut();
            self.bmp = CreateDIBSection(None, &bi, DIB_RGB_COLORS, &mut bits, None, 0)?;
            self.old = SelectObject(self.dc, self.bmp.into());
            self.cap = (w, h);
            self.bits = bits as *mut u32;
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn dump(&self, file: &str) {
        let px = unsafe { std::slice::from_raw_parts(self.bits, (self.cap.0 * self.cap.1) as usize) };
        std::fs::write(format!("{file}.{}.raw", self.cap.0), px.iter().flat_map(|p| p.to_le_bytes()).collect::<Vec<_>>()).unwrap();
    }

    /// Frees the pixels; the next draw brings them back.
    pub fn release(&mut self) {
        if !self.bmp.is_invalid() {
            unsafe { SelectObject(self.dc, self.old); let _ = DeleteObject(self.bmp.into()); }
            self.bmp = HBITMAP::default();
            self.cap = (0, 0);
            self.last = (0, 0, 0.0);
            self.bits = std::ptr::null_mut();
            self.under.clear();
        }
    }

    /// Draws a frame and presents it at `pos` in one step, so moving and resizing never tear.
    /// With `parts`, only those areas are redrawn; an empty list just moves the window.
    pub fn frame(&mut self, hwnd: HWND, g: &Gfx, pal: Palette, glow: f32, pos: (i32, i32), size: (i32, i32), scale: f32, alpha: f32, parts: Option<&[R]>, fx: &[Fx], draw: impl Fn(&Canvas)) -> Result<()> {
        let (w, h) = (size.0.max(1), size.1.max(1));
        self.reserve(w, h)?;
        let parts = if self.last == (w, h, scale) { parts } else { None };
        self.last = (0, 0, 0.0); // stays invalid if drawing fails, so the next frame is a full one
        let all = [r(0.0, 0.0, w as f32 / scale, h as f32 / scale)];
        let mut dirty = RECT { left: w, top: h, right: 0, bottom: 0 };
        self.lift(&mut dirty);
        unsafe {
            for q in parts.unwrap_or(&all) {
                let b = RECT { left: ((q.x * scale) as i32).max(0), top: ((q.y * scale) as i32).max(0), right: (((q.x + q.w) * scale).ceil() as i32).min(w), bottom: (((q.y + q.h) * scale).ceil() as i32).min(h) };
                if b.left >= b.right || b.top >= b.bottom { continue }
                dirty = join(dirty, b);
                self.rt.BindDC(self.dc, &b)?;
                self.rt.BeginDraw();
                self.rt.Clear(None);
                let view = r(b.left as f32 / scale, b.top as f32 / scale, (b.right - b.left) as f32 / scale, (b.bottom - b.top) as f32 / scale);
                let c = Canvas { s: self, g, pal, glow, scale, view, alpha: Cell::new(1.0), shift: Cell::new((0.0, 0.0)) };
                c.apply();
                draw(&c);
                self.rt.EndDraw(None, None)?;
            }
            self.last = (w, h, scale);
            let _ = GdiFlush();
            for f in fx { self.effect(*f, pal, glow, scale, (w, h), &mut dirty) }
            let bf = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, SourceConstantAlpha: (alpha.clamp(0.0, 1.0) * 255.0) as u8, AlphaFormat: AC_SRC_ALPHA as u8, ..Default::default() };
            let (dst, sz, src) = (POINT { x: pos.0, y: pos.1 }, SIZE { cx: w, cy: h }, POINT::default());
            if dirty.right <= dirty.left { dirty = RECT { left: 0, top: 0, right: 1, bottom: 1 } }
            UpdateLayeredWindowIndirect(hwnd, &UPDATELAYEREDWINDOWINFO { cbSize: size_of::<UPDATELAYEREDWINDOWINFO>() as u32, pptDst: &dst, psize: &sz, hdcSrc: self.dc, pptSrc: &src, pblend: &bf, dwFlags: ULW_ALPHA, prcDirty: if parts.is_some() { &dirty } else { std::ptr::null() }, ..Default::default() }).ok()
        }
    }

    /// Puts back the pixels the last frame's effects covered.
    fn lift(&mut self, dirty: &mut RECT) {
        for (b, old) in self.under.drain(..).rev() {
            let n = (b.right - b.left) as usize;
            for (i, row) in old.chunks_exact(n).enumerate() {
                // In bounds: `b` was clamped to this same buffer, and `release` clears the list.
                unsafe { std::slice::from_raw_parts_mut(self.bits.add((b.top as usize + i) * self.cap.0 as usize + b.left as usize), n) }.copy_from_slice(row);
            }
            *dirty = join(*dirty, b);
        }
    }

    fn effect(&mut self, f: Fx, pal: Palette, glow: f32, k: f32, size: (i32, i32), dirty: &mut RECT) {
        const TRAIL: f32 = 32.0;
        let q = match f { Fx::Beam { x, y, w, .. } => r(x, y - TRAIL, w, TRAIL + 1.0), Fx::Pulse { x, y, .. } => r(x - 12.0, y - 12.0, 24.0, 24.0) };
        let mut b = RECT { left: (q.x * k) as i32, top: (q.y * k) as i32, right: ((q.x + q.w) * k).ceil() as i32, bottom: ((q.y + q.h) * k).ceil() as i32 };
        if let Fx::Beam { .. } = f { b.top = b.top.max((14.0 * k) as i32) }
        b = RECT { left: b.left.max(0), top: b.top.max(0), right: b.right.min(size.0), bottom: b.bottom.min(size.1) };
        if b.left >= b.right || b.top >= b.bottom || self.bits.is_null() { return }
        let n = (b.right - b.left) as usize;
        let mut old = Vec::with_capacity(n * (b.bottom - b.top) as usize);
        for y in b.top..b.bottom {
            // In bounds: `b` is clamped to `size`, which `reserve` made fit.
            let row = unsafe { std::slice::from_raw_parts_mut(self.bits.add(y as usize * self.cap.0 as usize + b.left as usize), n) };
            old.extend_from_slice(row);
            let py = y as f32 + 0.5;
            match f {
                Fx::Beam { y: at, alpha, .. } => {
                    let d = at * k - py;
                    let line = (0.5 * k + 0.5 - d.abs()).clamp(0.0, 1.0) * 0.55;
                    let trail = if d > 0.0 { 0.13 * (0.4 + 0.6 * glow) * (1.0 - d / (TRAIL * k)).max(0.0).powi(2) } else { 0.0 };
                    let a = (line + trail) * alpha;
                    if a < 0.002 { continue }
                    let c = if line > 0.0 { pal.soft } else { pal.accent };
                    for (i, p) in row.iter_mut().enumerate() { let u = i as f32 / n as f32; blend(p, c, a * 4.0 * u * (1.0 - u)) }
                }
                Fx::Pulse { x, y: at, beat, alpha } => for (i, p) in row.iter_mut().enumerate() {
                    let (dx, dy) = (b.left as f32 + i as f32 + 0.5 - x * k, py - at * k);
                    let d = (dx * dx + dy * dy).sqrt() / k;
                    let cover = |edge: f32| ((edge - d) * k + 0.5).clamp(0.0, 1.0);
                    let halo = (1.0 - d / 12.0).max(0.0).powi(2) * (0.45 + 0.4 * beat) * glow;
                    let ring = 3.4 + 4.0 * beat;
                    let ring = (cover(ring + 0.5) - cover(ring - 0.5)).max(0.0) * 0.75 * (1.0 - beat);
                    blend(p, pal.accent, halo.max(ring).max(cover(3.1)) * alpha);
                },
            }
        }
        *dirty = join(*dirty, b);
        self.under.push((b, old));
    }

    /// The tray icon: the spark, drawn with the current accent.
    pub fn icon(&mut self, g: &Gfx, pal: Palette, size: i32) -> Result<HICON> {
        self.release();
        self.reserve(size, size)?;
        unsafe {
            self.rt.BindDC(self.dc, &RECT { left: 0, top: 0, right: size, bottom: size })?;
            self.rt.BeginDraw();
            self.rt.Clear(None);
            let c = Canvas { s: self, g, pal, glow: 0.0, scale: size as f32 / 32.0, view: r(0.0, 0.0, 32.0, 32.0), alpha: Cell::new(1.0), shift: Cell::new((0.0, 0.0)) };
            c.apply();
            c.logo(16.0, 16.0, 16.0, 1.0);
            self.rt.EndDraw(None, None)?;
            let _ = GdiFlush();
            let bi = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: size, biHeight: -size, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
            let mut bits = std::ptr::null_mut();
            let out = CreateDIBSection(None, &bi, DIB_RGB_COLORS, &mut bits, None, 0)?;
            // The buffer is exactly `size` wide and at least as tall, so the icon is its first rows.
            std::ptr::copy_nonoverlapping(self.bits, bits as *mut u32, (size * size) as usize);
            let clear = vec![0u8; ((size as usize + 15) / 16 * 2) * size as usize];
            let mask = CreateBitmap(size, size, 1, 1, Some(clear.as_ptr() as _));
            let icon = CreateIconIndirect(&ICONINFO { fIcon: true.into(), hbmMask: mask, hbmColor: out, ..Default::default() });
            for o in [out, mask] { let _ = DeleteObject(o.into()); }
            self.release();
            icon
        }
    }
}

pub struct Canvas<'a> { s: &'a Surface, g: &'a Gfx, pub pal: Palette, pub glow: f32, scale: f32, view: R, alpha: Cell<f32>, shift: Cell<(f32, f32)> }

impl Canvas<'_> {
    fn apply(&self) {
        let (x, y) = self.shift.get();
        unsafe { self.s.rt.SetTransform(&Matrix3x2 { M11: self.scale, M12: 0.0, M21: 0.0, M22: self.scale, M31: (x - self.view.x) * self.scale, M32: (y - self.view.y) * self.scale }) }
    }
    /// True when nothing in `q` would land in the area being drawn.
    pub fn skip(&self, q: R) -> bool {
        let ((x, y), v) = (self.shift.get(), self.view);
        q.x + x > v.x + v.w || q.x + q.w + x < v.x || q.y + y > v.y + v.h || q.y + q.h + y < v.y
    }
    /// Runs `f` with everything moved by (x, y) and faded by `alpha`.
    pub fn with(&self, x: f32, y: f32, alpha: f32, f: impl FnOnce()) {
        if alpha <= 0.004 { return }
        let (a, s) = (self.alpha.get(), self.shift.get());
        self.alpha.set(a * alpha);
        self.shift.set((s.0 + x, s.1 + y));
        self.apply();
        f();
        self.alpha.set(a);
        self.shift.set(s);
        self.apply();
    }
    pub fn clip(&self, q: R, f: impl FnOnce()) {
        unsafe { self.s.rt.PushAxisAlignedClip(&q.d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE); f(); self.s.rt.PopAxisAlignedClip() }
    }
    fn ink(&self, c: Rgb, a: f32) -> &ID2D1SolidColorBrush {
        unsafe { self.s.brush.SetColor(&color(c, (a * self.alpha.get()).clamp(0.0, 1.0))) }
        &self.s.brush
    }
    pub fn fill(&self, q: R, rad: f32, c: Rgb, a: f32) {
        if self.skip(q) { return }
        unsafe { self.s.rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: q.d2d(), radiusX: rad, radiusY: rad }, self.ink(c, a)) }
    }
    pub fn line(&self, x0: f32, y0: f32, x1: f32, y1: f32, w: f32, c: Rgb, a: f32) {
        if self.skip(r(x0.min(x1), y0.min(y1), (x1 - x0).abs(), (y1 - y0).abs()).grow(w)) { return }
        unsafe { self.s.rt.DrawLine(Vector2 { X: x0, Y: y0 }, Vector2 { X: x1, Y: y1 }, self.ink(c, a), w, &self.g.round) }
    }
    pub fn dot(&self, x: f32, y: f32, rad: f32, c: Rgb, a: f32) {
        if self.skip(r(x, y, 0.0, 0.0).grow(rad)) { return }
        unsafe { self.s.rt.FillEllipse(&D2D1_ELLIPSE { point: Vector2 { X: x, Y: y }, radiusX: rad, radiusY: rad }, self.ink(c, a)) }
    }
    pub fn ring(&self, x: f32, y: f32, rad: f32, w: f32, c: Rgb, a: f32) {
        if self.skip(r(x, y, 0.0, 0.0).grow(rad + w)) { return }
        unsafe { self.s.rt.DrawEllipse(&D2D1_ELLIPSE { point: Vector2 { X: x, Y: y }, radiusX: rad, radiusY: rad }, self.ink(c, a), w, None) }
    }
    pub fn text(&self, t: &str, f: Font, q: R, al: Align, c: Rgb, a: f32) {
        if self.skip(q.grow(4.0)) || a <= 0.004 { return }
        let u: Vec<u16> = t.encode_utf16().collect();
        unsafe {
            let fmt = &self.g.fonts[&f];
            let _ = fmt.SetTextAlignment(match al { Align::L => DWRITE_TEXT_ALIGNMENT_LEADING, Align::C => DWRITE_TEXT_ALIGNMENT_CENTER, Align::R => DWRITE_TEXT_ALIGNMENT_TRAILING });
            if f == Font::Clock {
                if let Ok(l) = self.layout(&u, f, q.w, q.h) { self.s.rt.DrawTextLayout(Vector2 { X: q.x, Y: q.y }, &l, self.ink(c, a), D2D1_DRAW_TEXT_OPTIONS_NONE) }
                return;
            }
            self.s.rt.DrawText(&u, fmt, &q.d2d(), self.ink(c, a), D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL)
        }
    }
    fn layout(&self, u: &[u16], f: Font, w: f32, h: f32) -> Result<IDWriteTextLayout> {
        unsafe {
            let l = self.g.dw.CreateTextLayout(u, &self.g.fonts[&f], w, h)?;
            if f == Font::Clock { l.SetTypography(&self.g.lining, DWRITE_TEXT_RANGE { startPosition: 0, length: u.len() as u32 })? }
            Ok(l)
        }
    }
    pub fn measure(&self, t: &str, f: Font) -> f32 {
        let u: Vec<u16> = t.encode_utf16().collect();
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe {
            let fmt = &self.g.fonts[&f];
            let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            if let Ok(l) = self.layout(&u, f, 1000.0, 100.0) { let _ = l.GetMetrics(&mut m); }
        }
        m.widthIncludingTrailingWhitespace
    }
    /// Soft light: a radial falloff of one colour.
    pub fn halo(&self, x: f32, y: f32, rad: f32, c: Rgb, a: f32) {
        let a = a * self.glow;
        if a < 0.004 || self.skip(r(x, y, 0.0, 0.0).grow(rad)) { return }
        self.light(x, y, rad, c, a, |b| unsafe { self.s.rt.FillEllipse(&D2D1_ELLIPSE { point: Vector2 { X: x, Y: y }, radiusX: rad, radiusY: rad }, b) });
    }
    fn light(&self, x: f32, y: f32, rad: f32, c: Rgb, a: f32, fill: impl FnOnce(&ID2D1RadialGradientBrush)) {
        let mut m = self.s.glows.borrow_mut();
        if m.len() > 16 { m.clear() }
        let b = m.entry(c).or_insert_with(|| unsafe {
            let st = [(0.0, 1.0), (0.35, 0.45), (0.7, 0.1), (1.0, 0.0)].map(|(p, a)| D2D1_GRADIENT_STOP { position: p, color: color(c, a) });
            let col = self.s.rt.CreateGradientStopCollection(&st, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP).unwrap();
            self.s.rt.CreateRadialGradientBrush(&D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES::default(), None, &col).unwrap()
        });
        unsafe { b.SetCenter(Vector2 { X: x, Y: y }); b.SetRadiusX(rad); b.SetRadiusY(rad); b.SetOpacity((a * self.alpha.get()).min(1.0)) }
        fill(b);
    }
    /// Clockwise arc from the top; `from` and `to` are fractions of a turn.
    pub fn arc(&self, x: f32, y: f32, rad: f32, from: f32, to: f32, strokes: &[(f32, Rgb, f32)]) {
        let to = to.min(from + 0.9995);
        if to - from < 0.0005 || self.skip(r(x, y, 0.0, 0.0).grow(rad + 8.0)) { return }
        let p = |t: f32| { let (s, c) = (t * std::f32::consts::TAU).sin_cos(); Vector2 { X: x + rad * s, Y: y - rad * c } };
        let go = || unsafe {
            let geo = self.g.d2d.CreatePathGeometry()?;
            let k = geo.Open()?;
            k.BeginFigure(p(from), D2D1_FIGURE_BEGIN_HOLLOW);
            k.AddArc(&D2D1_ARC_SEGMENT { point: p(to), size: D2D_SIZE_F { width: rad, height: rad }, rotationAngle: 0.0, sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE, arcSize: if to - from > 0.5 { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL } });
            k.EndFigure(D2D1_FIGURE_END_OPEN);
            k.Close()?;
            for &(w, c, a) in strokes { self.s.rt.DrawGeometry(&geo, self.ink(c, a), w, &self.g.round) }
            Result::Ok(())
        };
        let _ = go();
    }
    fn shape(&self, pts: &[Vector2]) -> Result<ID2D1PathGeometry> {
        unsafe {
            let geo = self.g.d2d.CreatePathGeometry()?;
            let k = geo.Open()?;
            k.SetFillMode(D2D1_FILL_MODE_WINDING);
            k.BeginFigure(pts[0], D2D1_FIGURE_BEGIN_FILLED);
            k.AddLines(&pts[1..]);
            k.EndFigure(D2D1_FIGURE_END_CLOSED);
            k.Close()?;
            Ok(geo)
        }
    }
    pub fn poly(&self, pts: &[(f32, f32)], c: Rgb, a: f32) {
        let v: Vec<Vector2> = pts.iter().map(|&(x, y)| Vector2 { X: x, Y: y }).collect();
        if let Ok(geo) = self.shape(&v) { unsafe { self.s.rt.FillGeometry(&geo, self.ink(c, a), None) } }
    }
    /// A box with its top left and bottom right corners cut, the shape every control shares.
    pub fn cut(&self, q: R, cut: f32, fill: Option<(Rgb, f32)>, edge: Option<(Rgb, f32)>) {
        if self.skip(q.grow(1.0)) { return }
        let (x0, y0, x1, y1) = (q.x, q.y, q.x + q.w, q.y + q.h);
        let v = |x: f32, y: f32| Vector2 { X: x, Y: y };
        let Ok(geo) = self.shape(&[v(x0 + cut, y0), v(x1, y0), v(x1, y1 - cut), v(x1 - cut, y1), v(x0, y1), v(x0, y0 + cut)]) else { return };
        unsafe {
            if let Some((c, a)) = fill { self.s.rt.FillGeometry(&geo, self.ink(c, a), None) }
            if let Some((c, a)) = edge { self.s.rt.DrawGeometry(&geo, self.ink(c, a), 1.0, None) }
        }
    }
    /// A plain window: the glass panel's shape in one flat tone.
    pub fn sheet(&self, q: R, opacity: f32) {
        let p = self.pal;
        self.cut(q, 14.0, Some((mix(p.top, p.bottom, 0.4), opacity)), Some((mix(p.line, p.accent, 0.5), 0.4)));
    }
    /// The Claude logo in one flat colour. `size` is a gentle scale around 1.
    pub fn logo(&self, x: f32, y: f32, rad: f32, size: f32) {
        if self.skip(r(x, y, 0.0, 0.0).grow(rad + 2.0)) { return }
        let k = rad * size;
        let pts: Vec<Vector2> = LOGO.iter().map(|&(u, v)| Vector2 { X: x + u * k, Y: y + v * k }).collect();
        if let Ok(geo) = self.shape(&pts) { unsafe { self.s.rt.FillGeometry(&geo, self.ink(self.pal.accent, 1.0), None) } }
    }

    /// The holographic glass every window sits on. `t` is the ambient clock in seconds.
    /// Square corners with the top left and bottom right cut at an angle.
    pub fn glass(&self, q: R, opacity: f32, t: f32) {
        const CUT: f32 = 16.0;
        let p = self.pal;
        let mut bg = self.s.bg.borrow_mut();
        if bg.as_ref().is_none_or(|b| b.0 != p) {
            let mk = |st: &[(f32, Rgb, f32)], wrap| unsafe {
                let st: Vec<_> = st.iter().map(|&(p, c, a)| D2D1_GRADIENT_STOP { position: p, color: color(c, a) }).collect();
                let col = self.s.rt.CreateGradientStopCollection(&st, D2D1_GAMMA_2_2, if wrap { D2D1_EXTEND_MODE_WRAP } else { D2D1_EXTEND_MODE_CLAMP }).unwrap();
                self.s.rt.CreateLinearGradientBrush(&D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES::default(), None, &col).unwrap()
            };
            let (lilac, mint) = if p.ivory { (0x9A86D8, 0x5FA39A) } else { (0xC9B8F5, 0x9ADBD0) };
            *bg = Some((p,
                mk(&[(0.0, p.top, 1.0), (1.0, p.bottom, 1.0)], false),
                // Iridescent edge: accent through lilac and mint, back to accent.
                mk(&[(0.0, p.accent, 0.95), (0.3, p.soft, 0.55), (0.5, lilac, 0.6), (0.68, mint, 0.45), (1.0, p.accent, 0.85)], false),
                mk(&[(0.0, p.soft, 0.0), (0.35, p.accent, 0.13), (0.5, lilac, 0.12), (0.65, mint, 0.08), (1.0, mint, 0.0)], false),
                // Fine projector lines.
                mk(&[(0.0, p.line, 0.028), (0.33, p.line, 0.028), (0.34, p.line, 0.0), (1.0, p.line, 0.0)], true),
            ));
        }
        let (_, fill, edge, sheen, scan) = bg.as_ref().unwrap();
        let al = self.alpha.get();
        let v = |x: f32, y: f32| Vector2 { X: x, Y: y };
        let (x0, y0, x1, y1) = (q.x, q.y, q.x + q.w, q.y + q.h);
        let outline = |d: f32| {
            let c = CUT + d * 0.586; // keeps the angled sides parallel as the outline grows
            self.shape(&[v(x0 - d + c, y0 - d), v(x1 + d, y0 - d), v(x1 + d, y1 + d - c), v(x1 + d - c, y1 + d), v(x0 - d, y1 + d), v(x0 - d, y0 - d + c)])
        };
        let (Ok(body), Ok(rim)) = (outline(0.0), outline(-0.5)) else { return };
        unsafe {
            let rt = &self.s.rt;
            for i in 0..4 {
                let d = i as f32 * 2.2 + 1.2;
                if let Ok(o) = outline(d) { rt.DrawGeometry(&o, self.ink(p.accent, 0.06 * self.glow * (1.0 - i as f32 / 4.0)), 2.4, None) }
            }
            fill.SetStartPoint(v(x0, y0)); fill.SetEndPoint(v(x0, y1));
            fill.SetOpacity(opacity * al);
            rt.FillGeometry(&body, fill, None);
            let k = (t * 0.12).sin() * 0.5 + 0.5;
            let mid = q.x + q.w * (k * 1.3 - 0.15);
            sheen.SetStartPoint(v(mid - q.w * 0.6, y0)); sheen.SetEndPoint(v(mid + q.w * 0.6, y0 + q.h * 0.55));
            sheen.SetOpacity(al * (0.35 + 0.65 * self.glow));
            rt.FillGeometry(&body, sheen, None);
            scan.SetStartPoint(v(0.0, y0)); scan.SetEndPoint(v(0.0, y0 + 3.0));
            scan.SetOpacity(al * (0.3 + 0.7 * self.glow));
            rt.FillGeometry(&body, scan, None);
            let (s, c) = (t * 0.2).sin_cos();
            let (cx, cy) = (q.x + q.w / 2.0, q.y + q.h / 2.0);
            edge.SetStartPoint(v(cx + c * q.w * 0.6, cy + s * q.h * 0.6)); edge.SetEndPoint(v(cx - c * q.w * 0.6, cy - s * q.h * 0.6));
            edge.SetOpacity(al);
            rt.DrawGeometry(&rim, edge, 1.0, None);
            // Corner marks: along both cuts, and bracketing both square corners.
            let mark = |a: Vector2, b: Vector2| rt.DrawLine(a, b, self.ink(p.accent, 1.0), 1.8, None);
            let (n, e) = (18.0, 0.5);
            mark(v(x0 + e, y0 + CUT), v(x0 + CUT, y0 + e));
            mark(v(x1 - e, y1 - CUT), v(x1 - CUT, y1 - e));
            for (x, y, sx, sy) in [(x1 - e, y0 + e, -1.0, 1.0), (x0 + e, y1 - e, 1.0, -1.0)] {
                mark(v(x - sx, y), v(x + sx * n, y));
                mark(v(x, y - sy), v(x, y + sy * n));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Reads back the icon exactly as Windows received it.
    #[test]
    fn tray_icon_is_not_blank() {
        let g = Gfx::new().unwrap();
        let mut s = Surface::new(&g).unwrap();
        for size in [16, 20, 28, 32] {
            let icon = s.icon(&g, Palette::of(&Settings::default()), size).expect("icon");
            unsafe {
                let mut i = ICONINFO::default();
                GetIconInfo(icon, &mut i).unwrap();
                let mut bi = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: size, biHeight: -size, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
                let mut px = vec![0u32; (size * size) as usize];
                let dc = CreateCompatibleDC(None);
                GetDIBits(dc, i.hbmColor, 0, size as u32, Some(px.as_mut_ptr() as _), &mut bi, DIB_RGB_COLORS);
                let seen = px.iter().filter(|p| **p >> 24 > 128).count();
                println!("{size}: {seen} solid pixels of {}", px.len());
                if let Ok(d) = std::env::var("ICON_DUMP") { std::fs::write(format!("{d}/{size}.raw"), px.iter().flat_map(|p| p.to_le_bytes()).collect::<Vec<_>>()).unwrap() }
                assert!(seen * 6 > px.len(), "icon {size} is blank");
            }
        }
    }
    #[test]
    fn blending_and_undo() {
        let mut p = 0xFF102030;
        blend(&mut p, 0xFFFFFF, 0.0);
        assert_eq!(p, 0xFF102030);
        blend(&mut p, 0xD97757, 1.0);
        assert_eq!(p, 0xFFD97757);
        // An effect must leave no trace once lifted.
        let g = Gfx::new().unwrap();
        let mut s = Surface::new(&g).unwrap();
        let pal = Palette::of(&Settings::default());
        let mut go = |fx: &[Fx], parts: Option<&[R]>| {
            let _ = s.frame(HWND::default(), &g, pal, 1.0, (0, 0), (200, 200), 1.5, 1.0, parts, fx, |c| c.fill(r(0.0, 0.0, 140.0, 140.0), 0.0, 0x203040, 1.0));
            unsafe { std::slice::from_raw_parts(s.bits, 200 * 200) }.to_vec()
        };
        let clean = go(&[], None);
        let fx = [beam(0.0, 0.0, 130.0, 130.0, 4.0), Fx::Pulse { x: 60.0, y: 60.0, beat: 0.5, alpha: 1.0 }, Fx::Pulse { x: 1.0, y: 132.0, beat: 0.5, alpha: 1.0 }];
        assert!(go(&fx, Some(&[])) != clean);
        assert!(go(&[], Some(&[])) == clean);
    }
}
