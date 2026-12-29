//! The flyout: layout, drawing and springs. Coordinates are in device independent pixels.

use pixel_buds::{Battery, Cell, Cycle, Eq, Noise, Toggle, HOLD_ASSISTANT, HOLD_NOISE};
use windows::core::{w, Result, HSTRING};
use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_UNKNOWN;
use windows_numerics::{Matrix3x2, Vector2};

pub const WIDTH: f32 = 360.0;
pub const HEIGHT: f32 = 600.0;

pub const MODES: [(Noise, &str); 4] = [(Noise::Cancel, "Noise cancel"), (Noise::Off, "Off"), (Noise::Transparency, "Transparency"), (Noise::Adaptive, "Adaptive")];
const BANDS: [&str; 5] = ["Low bass", "Bass", "Mid", "Treble", "Upper"];
const SEGMENT: (f32, f32, f32, f32) = (24.0, 214.0, 336.0, 262.0);
const SLIDER_TOP: f32 = 424.0;
const SLIDER_BOTTOM: f32 = 516.0;
const BALANCE_Y: f32 = 576.0;
const BALANCE: (f32, f32) = (56.0, 304.0);

/// The official app's presets and their gains, low bass to upper treble.
pub const PRESETS: [(&str, Eq); 6] = [
    ("Default", [0.0, 0.0, 0.0, 0.0, 0.0]),
    ("Heavy bass", [5.0, 3.0, 0.0, 0.0, 0.0]),
    ("Light bass", [-5.0, -1.5, 0.0, 0.0, 0.0]),
    ("Balanced", [-3.5, 0.5, 1.0, -1.0, 2.5]),
    ("Vocal boost", [-1.0, 0.0, 4.0, 2.0, 0.0]),
    ("Clarity", [-2.0, 0.0, 2.0, 3.0, 5.0]),
];

const TABS: [&str; 3] = ["Sound", "Controls", "More"];
const CONTROL_ROWS: [(Toggle, &str); 2] = [(Toggle::Touch, "Touch controls"), (Toggle::TapToMute, "Tap to mute calls")];
const MORE_ROWS: [(Toggle, &str); 6] = [
    (Toggle::InEar, "In-ear detection"),
    (Toggle::Conversation, "Conversation detection"),
    (Toggle::Multipoint, "Multipoint"),
    (Toggle::VolumeEq, "Volume EQ"),
    (Toggle::Mono, "Mono audio"),
    (Toggle::VolumeAlerts, "Loud volume alerts"),
];
const HOLDS: [(u8, &str); 2] = [(HOLD_NOISE, "Noise control"), (HOLD_ASSISTANT, "Assistant")];

type Area = (f32, f32, f32, f32);

fn tab(i: usize) -> Area {
    let w = 328.0 / 3.0;
    (16.0 + i as f32 * w, 278.0, 16.0 + (i + 1) as f32 * w, 310.0)
}

fn chip(i: usize) -> Area {
    let x = 16.0 + (i % 3) as f32 * 112.0;
    let y = 324.0 + (i / 3) as f32 * 34.0;
    (x, y, x + 104.0, y + 28.0)
}

fn row(i: usize) -> Area {
    let y = 324.0 + i as f32 * 44.0;
    (16.0, y, 344.0, y + 38.0)
}

fn hold_chip(side: usize, i: usize) -> Area {
    let x = 92.0 + i as f32 * 128.0;
    let y = 442.0 + side as f32 * 36.0;
    (x, y, x + 124.0, y + 30.0)
}

fn cycle_chip(i: usize, count: usize) -> Area {
    let w = (328.0 - (count - 1) as f32 * 8.0) / count as f32;
    let x = 16.0 + i as f32 * (w + 8.0);
    (x, 540.0, x + w, 570.0)
}

/// A critically damped spring: smooth, interruptible, never overshoots far.
#[derive(Clone, Copy, Default)]
pub struct Spring {
    pub value: f32,
    pub target: f32,
    velocity: f32,
}

impl Spring {
    pub fn at(value: f32) -> Self {
        Self { value, target: value, velocity: 0.0 }
    }

    /// Returns true while still moving.
    pub fn step(&mut self, seconds: f32) -> bool {
        const STIFFNESS: f32 = 420.0;
        let damping = 2.0 * STIFFNESS.sqrt() * 0.92;
        let mut left = seconds.min(0.05);
        while left > 0.0 {
            let dt = left.min(0.004);
            self.velocity += (STIFFNESS * (self.target - self.value) - damping * self.velocity) * dt;
            self.value += self.velocity * dt;
            left -= dt;
        }
        let moving = (self.target - self.value).abs() > 0.002 || self.velocity.abs() > 0.02;
        if !moving {
            self.value = self.target;
            self.velocity = 0.0;
        }
        moving
    }
}

pub struct State {
    pub name: String,
    pub connected: bool,
    pub battery: Battery,
    pub noise: Option<Noise>,
    /// Segment the highlight sits on.
    pub slide: Spring,
    /// Adaptive is offered only by Buds that have reported it.
    pub adaptive: bool,
    pub has_equalizer: bool,
    pub bands: [Spring; 5],
    pub fill: [Spring; 3],
    /// In the order of `Toggle::ALL`; `None` until the Buds report it.
    pub toggles: [Option<bool>; 8],
    pub knobs: [Spring; 8],
    pub balance: Option<i32>,
    pub lean: Spring,
    pub hold: Option<[u8; 2]>,
    pub cycle: Option<Cycle>,
    pub tab: usize,
    tab_slide: Spring,
    /// Fades and lifts the page in after a tab change.
    page: Spring,
    pub dragging: Option<Drag>,
    pub hover: Option<Hit>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Drag {
    Band(usize),
    Balance,
}

impl Default for State {
    fn default() -> Self {
        Self {
            name: "Pixel Buds".into(),
            connected: false,
            battery: Battery::default(),
            noise: None,
            slide: Spring::at(1.0),
            adaptive: false,
            has_equalizer: false,
            bands: Default::default(),
            fill: Default::default(),
            toggles: [None; 8],
            knobs: Default::default(),
            balance: None,
            lean: Spring::default(),
            hold: None,
            cycle: None,
            tab: 0,
            tab_slide: Spring::default(),
            page: Spring::at(1.0),
            dragging: None,
            hover: None,
        }
    }
}

fn slot(toggle: Toggle) -> usize {
    Toggle::ALL.iter().position(|&t| t == toggle).unwrap_or(0)
}

impl State {
    /// Forgets everything the Buds said, keeping which tab is open.
    pub fn reset(&mut self) {
        let (name, tab) = (std::mem::take(&mut self.name), self.tab);
        *self = Self { name, tab, tab_slide: Spring::at(tab as f32), ..Self::default() };
    }

    pub fn modes(&self) -> usize {
        if self.adaptive { 4 } else { 3 }
    }

    pub fn set_noise(&mut self, mode: Noise) {
        self.noise = Some(mode);
        self.adaptive |= mode == Noise::Adaptive;
        if let Some(i) = MODES.iter().position(|m| m.0 == mode) {
            self.slide.target = i as f32;
        }
    }

    pub fn set_equalizer(&mut self, eq: Eq) {
        self.has_equalizer = true;
        for (i, (spring, gain)) in self.bands.iter_mut().zip(eq).enumerate() {
            if self.dragging != Some(Drag::Band(i)) {
                spring.target = gain;
            }
        }
    }

    pub fn toggle(&self, toggle: Toggle) -> Option<bool> {
        self.toggles[slot(toggle)]
    }

    pub fn set_toggle(&mut self, toggle: Toggle, on: bool) {
        let i = slot(toggle);
        self.toggles[i] = Some(on);
        self.knobs[i].target = f32::from(u8::from(on));
    }

    pub fn set_balance(&mut self, balance: i32) {
        self.balance = Some(balance);
        if self.dragging != Some(Drag::Balance) {
            self.lean.target = balance as f32 / 100.0;
        }
    }

    pub fn set_cycle(&mut self, cycle: Cycle) {
        self.adaptive |= cycle.has_adaptive;
        self.cycle = Some(cycle);
    }

    pub fn set_tab(&mut self, tab: usize) {
        if tab != self.tab {
            self.tab = tab;
            self.tab_slide.target = tab as f32;
            self.page = Spring::at(0.0);
            self.page.target = 1.0;
        }
    }

    pub fn set_battery(&mut self, battery: Battery) {
        self.battery = battery;
        for (spring, cell) in self.fill.iter_mut().zip(parts(&battery)) {
            spring.target = cell.map_or(0.0, |c| f32::from(c.percent) / 100.0);
        }
    }

    pub fn equalizer(&self) -> Eq {
        std::array::from_fn(|i| self.bands[i].target)
    }

    pub fn step(&mut self, seconds: f32) -> bool {
        let mut moving = self.slide.step(seconds) | self.lean.step(seconds) | self.tab_slide.step(seconds) | self.page.step(seconds);
        for s in self.bands.iter_mut().chain(&mut self.fill).chain(&mut self.knobs) {
            moving |= s.step(seconds);
        }
        moving
    }
}

fn parts(b: &Battery) -> [Option<Cell>; 3] {
    [b.left, b.case, b.right]
}

#[derive(Clone, Copy, PartialEq)]
pub enum Hit {
    Mode(Noise),
    Tab(usize),
    Band(usize),
    Balance,
    Preset(usize),
    Toggle(Toggle),
    /// Which bud (0 left, 1 right) and what holding it should do.
    Hold(usize, u8),
    Cycle(usize),
}

fn inside(r: (f32, f32, f32, f32), x: f32, y: f32) -> bool {
    x >= r.0 && x <= r.2 && y >= r.1 && y <= r.3
}

fn band_x(i: usize) -> f32 {
    48.0 + i as f32 * 66.0
}

pub fn gain_at(y: f32) -> f32 {
    let gain = 6.0 - (y - SLIDER_TOP) / (SLIDER_BOTTOM - SLIDER_TOP) * 12.0;
    (gain.clamp(-6.0, 6.0) * 2.0).round() / 2.0
}

pub fn balance_at(x: f32) -> i32 {
    let v = ((x - BALANCE.0) / (BALANCE.1 - BALANCE.0) * 200.0 - 100.0).clamp(-100.0, 100.0).round() as i32;
    // The centre is easy to return to.
    if v.abs() < 7 { 0 } else { v }
}

/// The switches of a page that these Buds have, in order.
fn rows<'a>(state: &'a State, all: &'a [(Toggle, &'a str)]) -> impl Iterator<Item = (usize, Toggle, &'a str)> {
    all.iter().filter(|r| state.toggle(r.0).is_some()).enumerate().map(|(i, &(t, label))| (i, t, label))
}

pub fn hit(state: &State, x: f32, y: f32) -> Option<Hit> {
    let on = |r: Area| inside(r, x, y);
    if on(SEGMENT) && state.noise.is_some() {
        let n = state.modes();
        let i = ((x - SEGMENT.0) / ((SEGMENT.2 - SEGMENT.0) / n as f32)) as usize;
        return Some(Hit::Mode(MODES[i.min(n - 1)].0));
    }
    if let Some(i) = (0..3).find(|&i| on(tab(i))) {
        return Some(Hit::Tab(i));
    }
    match state.tab {
        0 => {
            if state.balance.is_some() && on((BALANCE.0 - 12.0, BALANCE_Y - 14.0, BALANCE.1 + 12.0, BALANCE_Y + 14.0)) {
                return Some(Hit::Balance);
            }
            if !state.has_equalizer {
                return None;
            }
            if let Some(i) = (0..PRESETS.len()).find(|&i| on(chip(i))) {
                return Some(Hit::Preset(i));
            }
            (0..5).find(|&i| on((band_x(i) - 28.0, SLIDER_TOP - 12.0, band_x(i) + 28.0, SLIDER_BOTTOM + 12.0))).map(Hit::Band)
        }
        1 => {
            if let Some((_, t, _)) = rows(state, &CONTROL_ROWS).find(|r| on(row(r.0))) {
                return Some(Hit::Toggle(t));
            }
            if state.hold.is_some() {
                for side in 0..2 {
                    if let Some(i) = (0..2).find(|&i| on(hold_chip(side, i))) {
                        return Some(Hit::Hold(side, HOLDS[i].0));
                    }
                }
            }
            let count = if state.cycle?.has_adaptive { 4 } else { 3 };
            (0..count).find(|&i| on(cycle_chip(i, count))).map(Hit::Cycle)
        }
        _ => rows(state, &MORE_ROWS).find(|r| on(row(r.0))).map(|r| Hit::Toggle(r.1)),
    }
}

struct Palette {
    surface: u32,
    card: u32,
    text: u32,
    soft: u32,
    accent: u32,
    on_accent: u32,
    track: u32,
    hover: u32,
}

const LIGHT: Palette = Palette { surface: 0xF8F9FD, card: 0xEDF0F7, text: 0x1B1B1F, soft: 0x5C5F67, accent: 0x0B57D0, on_accent: 0xFFFFFF, track: 0xD3DBEC, hover: 0xDFE5F3 };
const DARK: Palette = Palette { surface: 0x131316, card: 0x1F2024, text: 0xE4E2E6, soft: 0x9A9CA5, accent: 0xA8C7FA, on_accent: 0x062E6F, track: 0x3A3D46, hover: 0x2C2E34 };

fn colour(rgb: u32) -> D2D1_COLOR_F {
    let c = |shift: u32| ((rgb >> shift) & 0xFF) as f32 / 255.0;
    D2D1_COLOR_F { r: c(16), g: c(8), b: c(0), a: 1.0 }
}

fn mix(a: u32, b: u32, t: f32) -> u32 {
    [16, 8, 0].into_iter().fold(0, |out, shift| {
        let (a, b) = (((a >> shift) & 0xFF) as f32, ((b >> shift) & 0xFF) as f32);
        out | (((a + (b - a) * t).round() as u32) << shift)
    })
}

fn rect(l: f32, t: f32, r: f32, b: f32) -> D2D_RECT_F {
    D2D_RECT_F { left: l, top: t, right: r, bottom: b }
}

fn point(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

/// Device resources. Built when the flyout opens and dropped when it closes.
pub struct Canvas {
    pub target: ID2D1HwndRenderTarget,
    /// Left, case, right pictures, if the user has supplied any.
    art: [Option<ID2D1Bitmap>; 3],
    brush: ID2D1SolidColorBrush,
    round: ID2D1StrokeStyle,
    factory: ID2D1Factory,
    title: IDWriteTextFormat,
    large: IDWriteTextFormat,
    body: IDWriteTextFormat,
    small: IDWriteTextFormat,
    /// Body text aligned left, for rows.
    label: IDWriteTextFormat,
}

/// Optional pictures in an `art` folder beside the program: `left.png`, `right.png`, `case.png`,
/// or `bud.png` for both sides. Nothing is bundled, so any model can have its own.
fn artwork(target: &ID2D1HwndRenderTarget) -> [Option<ID2D1Bitmap>; 3] {
    let folder = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.join("art")));
    let Some(folder) = folder.filter(|f| f.is_dir()) else { return [None, None, None] };
    let load = |name: &str, mirror: bool| -> Result<ID2D1Bitmap> {
        let path = HSTRING::from(folder.join(name).as_os_str());
        // SAFETY: a standard WIC decode, scale and convert chain; every object is owned here.
        unsafe {
            let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let frame = wic.CreateDecoderFromFilename(&path, None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?.GetFrame(0)?;
            // Scaled down on load, so a large picture costs no more than a small one.
            let scaler = wic.CreateBitmapScaler()?;
            scaler.Initialize(&frame, 128, 128, WICBitmapInterpolationModeFant)?;
            let turned = wic.CreateBitmapFlipRotator()?;
            turned.Initialize(&scaler, if mirror { WICBitmapTransformFlipHorizontal } else { WICBitmapTransformRotate0 })?;
            let converter = wic.CreateFormatConverter()?;
            converter.Initialize(&turned, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
            target.CreateBitmapFromWicBitmap(&converter, None)
        }
    };
    let bud = |name: &str, mirror: bool| load(name, false).or_else(|_| load("bud.png", mirror)).ok();
    [bud("left.png", false), load("case.png", false).ok(), bud("right.png", true)]
}

impl Canvas {
    pub fn new(window: HWND, pixels: (u32, u32), dpi: f32) -> Result<Self> {
        // SAFETY: all descriptors are complete and the window outlives the target.
        unsafe {
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            // Software rendering: a window this small needs no GPU device, which would cost tens of MB.
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_UNKNOWN, alphaMode: D2D1_ALPHA_MODE_UNKNOWN },
                dpiX: dpi,
                dpiY: dpi,
                ..Default::default()
            };
            let window_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd: window,
                pixelSize: D2D_SIZE_U { width: pixels.0, height: pixels.1 },
                presentOptions: D2D1_PRESENT_OPTIONS_IMMEDIATELY,
            };
            let target = factory.CreateHwndRenderTarget(&props, &window_props)?;
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let brush = target.CreateSolidColorBrush(&colour(0), None)?;
            let style = D2D1_STROKE_STYLE_PROPERTIES { startCap: D2D1_CAP_STYLE_ROUND, endCap: D2D1_CAP_STYLE_ROUND, ..Default::default() };
            let round = factory.CreateStrokeStyle(&style, None)?;
            let format = |size: f32, weight: DWRITE_FONT_WEIGHT| -> Result<IDWriteTextFormat> {
                let f = write.CreateTextFormat(w!("Segoe UI Variable Text"), None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("en-us"))?;
                f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
                f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                Ok(f)
            };
            let label = format(13.5, DWRITE_FONT_WEIGHT_MEDIUM)?;
            label.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)?;
            Ok(Self {
                label,
                art: artwork(&target),
                title: format(20.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
                large: format(17.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
                body: format(13.0, DWRITE_FONT_WEIGHT_MEDIUM)?,
                small: format(11.5, DWRITE_FONT_WEIGHT_NORMAL)?,
                target,
                brush,
                round,
                factory,
            })
        }
    }

    unsafe fn ink(&self, rgb: u32) -> &ID2D1SolidColorBrush {
        self.brush.SetColor(&colour(rgb));
        &self.brush
    }

    unsafe fn pill(&self, r: D2D_RECT_F, radius: f32, rgb: u32) {
        let rounded = D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius };
        self.target.FillRoundedRectangle(&rounded, self.ink(rgb));
    }

    unsafe fn disc(&self, x: f32, y: f32, radius: f32, rgb: u32) {
        self.target.FillEllipse(&D2D1_ELLIPSE { point: point(x, y), radiusX: radius, radiusY: radius }, self.ink(rgb));
    }

    unsafe fn line(&self, a: (f32, f32), b: (f32, f32), width: f32, rgb: u32) {
        self.target.DrawLine(point(a.0, a.1), point(b.0, b.1), self.ink(rgb), width, &self.round);
    }

    unsafe fn text(&self, text: &str, format: &IDWriteTextFormat, r: D2D_RECT_F, rgb: u32) {
        let wide: Vec<u16> = text.encode_utf16().collect();
        self.target.DrawText(&wide, format, &r, self.ink(rgb), D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
    }

    /// A progress arc clockwise from the top.
    unsafe fn arc(&self, x: f32, y: f32, radius: f32, part: f32, rgb: u32) -> Result<()> {
        if part >= 0.999 {
            self.target.DrawEllipse(&D2D1_ELLIPSE { point: point(x, y), radiusX: radius, radiusY: radius }, self.ink(rgb), 4.0, None);
        } else if part > 0.001 {
            let angle = part * std::f32::consts::TAU;
            let geometry = self.factory.CreatePathGeometry()?;
            let sink = geometry.Open()?;
            sink.BeginFigure(point(x, y - radius), D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: point(x + radius * angle.sin(), y - radius * angle.cos()),
                size: D2D_SIZE_F { width: radius, height: radius },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: if part > 0.5 { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
            });
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            sink.Close()?;
            self.target.DrawGeometry(&geometry, self.ink(rgb), 4.0, &self.round);
        }
        Ok(())
    }

    /// An earbud: a round body with a touch face; `side` mirrors it.
    unsafe fn bud(&self, x: f32, y: f32, side: f32, ink: u32, face: u32) {
        self.line((x + 3.0 * side, y + 3.0), (x + 8.0 * side, y + 11.0), 7.0, ink);
        self.disc(x, y - 2.0, 11.0, ink);
        self.disc(x - 2.0 * side, y - 3.0, 5.0, face);
    }

    /// A selectable pill: filled when chosen, lifted under the pointer.
    unsafe fn choice(&self, r: Area, label: &str, chosen: bool, hovered: bool, ready: bool, p: &Palette) {
        let fill = if chosen { p.accent } else if hovered { p.hover } else { p.card };
        self.pill(rect(r.0, r.1, r.2, r.3), (r.3 - r.1) / 2.0, fill);
        let ink = if chosen { p.on_accent } else if ready { p.text } else { p.soft };
        self.text(label, &self.body, rect(r.0, r.1, r.2, r.3), ink);
    }

    unsafe fn switches(&self, state: &State, all: &[(Toggle, &str)], p: &Palette) {
        for (i, toggle, label) in rows(state, all) {
            let r = row(i);
            let fill = if state.hover == Some(Hit::Toggle(toggle)) { p.hover } else { p.card };
            self.pill(rect(r.0, r.1, r.2, r.3), 16.0, fill);
            self.text(label, &self.label, rect(r.0 + 16.0, r.1, r.2 - 60.0, r.3), p.text);
            let k = state.knobs[slot(toggle)].value.clamp(0.0, 1.0);
            let y = (r.1 + r.3) / 2.0;
            self.pill(rect(292.0, y - 11.0, 332.0, y + 11.0), 11.0, mix(p.track, p.accent, k));
            self.disc(303.0 + 18.0 * k, y, 6.0 + 2.0 * k, mix(p.soft, p.on_accent, k));
        }
    }

    unsafe fn sound(&self, state: &State, p: &Palette) {
        let current = state.equalizer();
        for (i, (label, gains)) in PRESETS.iter().enumerate() {
            let chosen = state.has_equalizer && *gains == current;
            self.choice(chip(i), label, chosen, state.hover == Some(Hit::Preset(i)), state.has_equalizer, p);
        }
        let middle = (SLIDER_TOP + SLIDER_BOTTOM) / 2.0;
        for (i, label) in BANDS.iter().enumerate() {
            let x = band_x(i);
            let gain = state.bands[i].value.clamp(-6.0, 6.0);
            let y = middle - gain / 12.0 * (SLIDER_BOTTOM - SLIDER_TOP);
            self.line((x, SLIDER_TOP), (x, SLIDER_BOTTOM), 8.0, p.track);
            self.line((x, middle), (x, y), 8.0, p.accent);
            let held = state.dragging == Some(Drag::Band(i));
            let near = held || state.hover == Some(Hit::Band(i));
            self.disc(x, y, if near { 14.0 } else { 11.0 }, if near { p.hover } else { p.surface });
            self.disc(x, y, if held { 11.0 } else { 8.0 }, p.accent);
            if near {
                self.text(&format!("{:+.1}", state.bands[i].target), &self.small, rect(x - 30.0, SLIDER_TOP - 26.0, x + 30.0, SLIDER_TOP - 12.0), p.text);
            }
            self.text(label, &self.small, rect(x - 33.0, SLIDER_BOTTOM + 12.0, x + 33.0, SLIDER_BOTTOM + 30.0), p.soft);
        }
        if state.balance.is_some() {
            let centre = (BALANCE.0 + BALANCE.1) / 2.0;
            let x = centre + state.lean.value.clamp(-1.0, 1.0) * (BALANCE.1 - BALANCE.0) / 2.0;
            let near = state.dragging == Some(Drag::Balance) || state.hover == Some(Hit::Balance);
            self.line((BALANCE.0, BALANCE_Y), (BALANCE.1, BALANCE_Y), 6.0, p.track);
            self.line((centre, BALANCE_Y), (x, BALANCE_Y), 6.0, p.accent);
            self.disc(x, BALANCE_Y, if near { 12.0 } else { 9.0 }, if near { p.hover } else { p.surface });
            self.disc(x, BALANCE_Y, 7.0, p.accent);
            self.text("L", &self.small, rect(24.0, BALANCE_Y - 10.0, 44.0, BALANCE_Y + 10.0), p.soft);
            self.text("R", &self.small, rect(316.0, BALANCE_Y - 10.0, 336.0, BALANCE_Y + 10.0), p.soft);
            self.text("Balance", &self.small, rect(130.0, BALANCE_Y - 26.0, 230.0, BALANCE_Y - 10.0), p.soft);
        }
    }

    unsafe fn controls(&self, state: &State, p: &Palette) {
        self.switches(state, &CONTROL_ROWS, p);
        if let Some(hold) = state.hold {
            self.text("Press and hold", &self.label, rect(16.0, 416.0, 200.0, 436.0), p.text);
            for (side, name) in ["Left", "Right"].into_iter().enumerate() {
                let r = hold_chip(side, 0);
                self.text(name, &self.label, rect(30.0, r.1, 84.0, r.3), p.soft);
                for (i, (value, label)) in HOLDS.iter().enumerate() {
                    self.choice(hold_chip(side, i), label, hold[side] == *value, state.hover == Some(Hit::Hold(side, *value)), true, p);
                }
            }
        }
        if let Some(cycle) = state.cycle {
            self.text("Noise modes a hold cycles through", &self.label, rect(16.0, 514.0, 344.0, 534.0), p.text);
            let count = if cycle.has_adaptive { 4 } else { 3 };
            for i in 0..count {
                let label = ["Cancel", "Off", "Transparency", "Adaptive"][i];
                self.choice(cycle_chip(i, count), label, cycle.on[i], state.hover == Some(Hit::Cycle(i)), true, p);
            }
            self.text("At least two stay selected", &self.small, rect(16.0, 574.0, 344.0, 592.0), p.soft);
        }
    }

    pub fn draw(&self, state: &State, light: bool) -> Result<()> {
        let p = if light { &LIGHT } else { &DARK };
        // SAFETY: drawing happens between BeginDraw and EndDraw on the owning thread.
        unsafe {
            let t = &self.target;
            t.BeginDraw();
            t.Clear(Some(&colour(p.surface)));

            self.text(&state.name, &self.title, rect(16.0, 16.0, 344.0, 46.0), p.text);
            let status = if state.connected { "Connected" } else { "Not connected" };
            self.text(status, &self.small, rect(16.0, 44.0, 344.0, 62.0), p.soft);

            self.pill(rect(16.0, 72.0, 344.0, 194.0), 24.0, p.card);
            for (i, (cell, label)) in parts(&state.battery).into_iter().zip(["Left", "Case", "Right"]).enumerate() {
                let x = 72.0 + i as f32 * 108.0;
                let ink = if cell.is_some() { p.text } else { p.soft };
                self.target.DrawEllipse(&D2D1_ELLIPSE { point: point(x, 116.0), radiusX: 30.0, radiusY: 30.0 }, self.ink(p.track), 4.0, None);
                let level = if cell.is_some_and(|c| c.percent <= 15 && !c.charging) { 0xE46962 } else { p.accent };
                self.arc(x, 116.0, 30.0, state.fill[i].value.clamp(0.0, 1.0), level)?;
                let art = self.art[i].as_ref();
                if let Some(art) = art {
                    let strength = if cell.is_some() { 1.0 } else { 0.55 };
                    self.target.DrawBitmap(art, Some(&rect(x - 22.0, 94.0, x + 22.0, 138.0)), strength, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
                }
                match i {
                    _ if art.is_some() => {}
                    1 => {
                        self.pill(rect(x - 14.0, 105.0, x + 14.0, 127.0), 10.0, ink);
                        self.line((x - 13.0, 113.0), (x + 13.0, 113.0), 1.5, p.card);
                    }
                    _ => self.bud(x, 116.0, if i == 0 { 1.0 } else { -1.0 }, ink, p.card),
                }
                let value = cell.map_or("--".to_string(), |c| format!("{}%{}", c.percent, if c.charging { " \u{26A1}" } else { "" }));
                self.text(&value, &self.large, rect(x - 50.0, 150.0, x + 50.0, 172.0), ink);
                self.text(label, &self.small, rect(x - 50.0, 170.0, x + 50.0, 186.0), p.soft);
            }

            let (l, top, r, bottom) = SEGMENT;
            let each = (r - l) / state.modes() as f32;
            self.pill(rect(l - 8.0, top - 6.0, r + 8.0, bottom + 6.0), 30.0, p.card);
            if let Some(Hit::Mode(mode)) = state.hover {
                if let Some(i) = MODES.iter().position(|m| m.0 == mode) {
                    let x = l + i as f32 * each;
                    self.pill(rect(x, top, x + each, bottom), 24.0, p.hover);
                }
            }
            if state.noise.is_some() {
                let x = l + state.slide.value * each;
                self.pill(rect(x, top, x + each, bottom), 24.0, p.accent);
            }
            let font = if state.adaptive { &self.small } else { &self.body };
            for (i, (mode, label)) in MODES.iter().take(state.modes()).enumerate() {
                let x = l + i as f32 * each;
                let ink = if state.noise == Some(*mode) { p.on_accent } else { p.text };
                let ink = if state.noise.is_some() { ink } else { p.soft };
                self.text(label, font, rect(x, top, x + each, bottom), ink);
            }

            for (i, label) in TABS.iter().enumerate() {
                let r = tab(i);
                let ink = if state.tab == i { p.accent } else if state.hover == Some(Hit::Tab(i)) { p.text } else { p.soft };
                self.text(label, &self.large, rect(r.0, r.1, r.2, r.3), ink);
            }
            let x = tab(0).0 + state.tab_slide.value * (328.0 / 3.0) + 328.0 / 6.0;
            self.pill(rect(x - 18.0, 309.0, x + 18.0, 312.0), 1.5, p.accent);

            let shown = state.page.value.clamp(0.0, 1.0);
            self.brush.SetOpacity(shown);
            t.SetTransform(&Matrix3x2::translation(0.0, (1.0 - shown) * 10.0));
            match state.tab {
                0 => self.sound(state, p),
                1 => self.controls(state, p),
                _ => self.switches(state, &MORE_ROWS, p),
            }
            self.brush.SetOpacity(1.0);
            t.SetTransform(&Matrix3x2::identity());
            t.EndDraw(None, None)
        }
    }
}
