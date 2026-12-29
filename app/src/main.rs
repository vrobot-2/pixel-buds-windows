//! Pixel Buds settings for Windows. Idle means blocked: no timers, no polling.
#![windows_subsystem = "windows"]

mod system;
mod view;

use std::cell::RefCell;
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use pixel_buds::{Control, Cycle, Event, Session};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, InvalidateRect, MonitorFromWindow, ValidateRect, MONITORINFO, MONITOR_DEFAULTTOPRIMARY};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::ProcessStatus::EmptyWorkingSet;
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcess};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::WindowsAndMessaging::*;

const TRAY: u32 = WM_APP + 1;
/// A message from the connection thread; `lparam` owns a boxed `Update`.
const UPDATE: u32 = WM_APP + 2;
const FRAME: u32 = WM_APP + 3;
const TIMER_HIDE: usize = 1;
const CLASS: PCWSTR = w!("PixelBudsSettings");

/// Bumped on every new connection, so messages from an old one are ignored.
static GENERATION: AtomicU32 = AtomicU32::new(0);

enum Update {
    Connected(Control),
    Event(Event),
    Gone,
}

#[derive(Default)]
struct App {
    state: view::State,
    canvas: Option<view::Canvas>,
    control: Option<Control>,
    address: u64,
    visible: bool,
    /// Shown by itself on connect, so it leaves by itself too.
    passive: bool,
    announce: bool,
    hovering: bool,
    open: view::Spring,
    last_frame: Option<Instant>,
    taskbar_created: u32,
    icon: HICON,
    /// The content moved last frame, so it needs one more paint to land.
    settling: bool,
}

thread_local! {
    static APP: RefCell<App> = RefCell::default();
}

fn post(window: isize, generation: u32, update: Update) {
    let boxed = Box::into_raw(Box::new(update));
    // SAFETY: the receiver takes ownership of the box; if posting fails we take it back.
    unsafe {
        if PostMessageW(Some(HWND(window as _)), UPDATE, WPARAM(generation as usize), LPARAM(boxed as isize)).is_err() {
            drop(Box::from_raw(boxed));
        }
    }
}

/// One thread per connection; it sleeps in `recv` for the whole of it.
fn connect(app: &mut App, window: HWND, device: system::Device, announce: bool) {
    disconnect(app);
    app.address = device.address;
    app.state.name = device.name;
    app.announce = announce;
    let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    let window = window.0 as isize;
    let address = device.address;
    thread::Builder::new()
        .stack_size(128 * 1024)
        .spawn(move || {
            // Right after the radio link comes up the service may not be listening yet.
            for wait in [1, 2, 4, 8] {
                if GENERATION.load(Ordering::SeqCst) != generation {
                    return;
                }
                if let Ok(mut session) = Session::open(address) {
                    post(window, generation, Update::Connected(session.control()));
                    while let Ok(event) = session.next_event() {
                        post(window, generation, Update::Event(event));
                    }
                    break;
                }
                thread::sleep(Duration::from_secs(wait));
            }
            post(window, generation, Update::Gone);
        })
        .ok();
}

fn disconnect(app: &mut App) {
    GENERATION.fetch_add(1, Ordering::SeqCst);
    if let Some(control) = app.control.take() {
        control.close();
    }
    app.address = 0;
    app.state.reset();
}

fn tip(app: &App) -> String {
    if !app.state.connected {
        return "Pixel Buds: not connected".into();
    }
    let part = |name: &str, c: Option<pixel_buds::Cell>| c.map(|c| format!("  {name} {}%", c.percent)).unwrap_or_default();
    let b = app.state.battery;
    format!("{}\n{}{}{}", app.state.name, part("L", b.left), part("R", b.right), part("Case", b.case))
}

fn scale(window: HWND) -> f32 {
    // SAFETY: a live window of ours.
    unsafe { GetDpiForWindow(window) as f32 / 96.0 }
}

/// Where the flyout rests: the bottom right of the primary work area.
fn home(window: HWND) -> (i32, i32, i32, i32) {
    let k = scale(window);
    let (w, h) = ((view::WIDTH * k) as i32, (view::HEIGHT * k) as i32);
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: `info` is sized.
    unsafe {
        let _ = GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTOPRIMARY), &mut info);
    }
    let gap = (12.0 * k) as i32;
    (info.rcWork.right - w - gap, info.rcWork.bottom - h - gap, w, h)
}

/// Fade and rise, both from one spring.
fn place(app: &App, window: HWND) {
    let (x, y, w, h) = home(window);
    let t = app.open.value.clamp(0.0, 1.0);
    let lift = ((1.0 - t) * 28.0 * scale(window)) as i32;
    // SAFETY: a live window of ours.
    unsafe {
        let _ = SetLayeredWindowAttributes(window, COLORREF(0), (t * 255.0) as u8, LWA_ALPHA);
        let _ = SetWindowPos(window, Some(HWND_TOPMOST), x, y + lift, w, h, SWP_NOACTIVATE);
    }
}

fn animate(app: &mut App, window: HWND) {
    if app.visible && app.last_frame.is_none() {
        app.last_frame = Some(Instant::now());
        // SAFETY: posting to our own window.
        unsafe {
            let _ = PostMessageW(Some(window), FRAME, WPARAM(0), LPARAM(0));
        }
    }
}

fn paint(app: &mut App, window: HWND) {
    if !app.visible {
        return;
    }
    if app.canvas.is_none() {
        let (_, _, w, h) = home(window);
        app.canvas = view::Canvas::new(window, (w as u32, h as u32), 96.0 * scale(window)).ok();
    }
    if let Some(canvas) = &app.canvas {
        if canvas.draw(&app.state, system::light_apps()).is_err() {
            app.canvas = None;
        }
    }
}

/// One frame per compositor refresh, only while something is moving.
fn frame(app: &mut App, window: HWND) {
    let Some(last) = app.last_frame else { return };
    let now = Instant::now();
    let seconds = now.duration_since(last).as_secs_f32().max(0.001);
    let opening = app.open.step(seconds);
    let content = app.state.step(seconds);
    let moving = content | opening;
    place(app, window);
    // The compositor fades and slides what is already drawn; redraw only when the content changes.
    if content || app.settling || app.canvas.is_none() {
        paint(app, window);
    }
    app.settling = content;
    if app.open.target == 0.0 && !opening {
        close_now(app, window);
    } else if moving {
        app.last_frame = Some(now);
        // SAFETY: waits for the compositor, then asks for the next frame.
        unsafe {
            let _ = DwmFlush();
            let _ = PostMessageW(Some(window), FRAME, WPARAM(0), LPARAM(0));
        }
    } else {
        app.last_frame = None;
    }
}

fn show(app: &mut App, window: HWND, passive: bool) {
    app.passive = passive;
    app.open.target = 1.0;
    // SAFETY: a live window of ours.
    unsafe {
        let _ = KillTimer(Some(window), TIMER_HIDE);
        if !app.visible {
            app.visible = true;
            app.open = view::Spring::at(0.0);
            app.open.target = 1.0;
            place(app, window);
            let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
        }
        if passive {
            SetTimer(Some(window), TIMER_HIDE, 6000, None);
        } else {
            let _ = SetForegroundWindow(window);
        }
    }
    animate(app, window);
}

fn hide(app: &mut App, window: HWND) {
    if app.visible {
        app.open.target = 0.0;
        animate(app, window);
    }
}

/// Frees the drawing resources and gives the pages back, so idle costs almost nothing.
fn close_now(app: &mut App, window: HWND) {
    app.visible = false;
    app.hovering = false;
    app.last_frame = None;
    app.canvas = None;
    app.state.dragging = None;
    app.state.hover = None;
    // SAFETY: a live window of ours and our own process.
    unsafe {
        let _ = KillTimer(Some(window), TIMER_HIDE);
        let _ = ShowWindow(window, SW_HIDE);
        let _ = EmptyWorkingSet(GetCurrentProcess());
    }
}

fn new_icon(app: &mut App) {
    // SAFETY: the old icon is ours; the shell keeps its own copy.
    unsafe {
        if !app.icon.is_invalid() {
            let _ = DestroyIcon(app.icon);
        }
    }
    app.icon = system::tray_icon(system::light_taskbar());
}

fn refresh(app: &mut App, window: HWND) {
    system::tray(window, TRAY, app.icon, &tip(app), false);
    animate(app, window);
    // SAFETY: a live window of ours.
    unsafe {
        let _ = InvalidateRect(Some(window), None, false);
    }
}

fn update(app: &mut App, window: HWND, change: Update) {
    match change {
        Update::Connected(control) => {
            app.control = Some(control);
            app.state.connected = true;
            // Pop up as a Pixel does; the battery rings fill in as they are reported.
            if std::mem::take(&mut app.announce) && !app.visible {
                show(app, window, true);
            }
        }
        Update::Event(Event::Noise(mode)) => app.state.set_noise(mode),
        Update::Event(Event::Equalizer(eq)) => app.state.set_equalizer(eq),
        Update::Event(Event::Battery(battery)) => app.state.set_battery(battery),
        Update::Event(Event::Toggle(toggle, on)) => app.state.set_toggle(toggle, on),
        Update::Event(Event::Balance(balance)) => app.state.set_balance(balance),
        Update::Event(Event::Hold { left, right }) => app.state.hold = Some([left, right]),
        Update::Event(Event::Cycle(cycle)) => app.state.set_cycle(cycle),
        Update::Gone => disconnect(app),
    }
    refresh(app, window);
}

/// Sends the change, and shows it at once; the Buds' own answer follows and wins.
fn click(app: &mut App, window: HWND, hit: view::Hit, x: f32, y: f32) {
    if let view::Hit::Tab(tab) = hit {
        app.state.set_tab(tab);
        return;
    }
    let Some(control) = app.control.clone() else { return };
    let state = &mut app.state;
    match hit {
        view::Hit::Tab(_) => {}
        view::Hit::Mode(mode) => {
            if control.set_noise(mode).is_ok() {
                state.set_noise(mode);
            }
        }
        view::Hit::Preset(i) => {
            if control.set_equalizer(view::PRESETS[i].1).is_ok() {
                state.set_equalizer(view::PRESETS[i].1);
            }
        }
        view::Hit::Toggle(toggle) => {
            if let Some(on) = state.toggle(toggle) {
                if control.set_toggle(toggle, !on).is_ok() {
                    state.set_toggle(toggle, !on);
                }
            }
        }
        view::Hit::Hold(side, value) => {
            if let Some(mut hold) = state.hold {
                hold[side] = value;
                if control.set_hold(hold[0], hold[1]).is_ok() {
                    state.hold = Some(hold);
                }
            }
        }
        view::Hit::Cycle(i) => {
            if let Some(cycle) = state.cycle {
                let mut next = Cycle { ..cycle };
                next.on[i] = !next.on[i];
                if next.on.iter().filter(|on| **on).count() >= 2 && control.set_cycle(next).is_ok() {
                    state.set_cycle(next);
                }
            }
        }
        view::Hit::Band(band) => {
            state.dragging = Some(view::Drag::Band(band));
            // SAFETY: a live window of ours.
            unsafe { SetCapture(window) };
            drag(app, x, y);
        }
        view::Hit::Balance => {
            state.dragging = Some(view::Drag::Balance);
            // SAFETY: a live window of ours.
            unsafe { SetCapture(window) };
            drag(app, x, y);
        }
    }
}

/// The knob follows the pointer exactly; springs are for everything else.
fn drag(app: &mut App, x: f32, y: f32) {
    match app.state.dragging {
        Some(view::Drag::Band(band)) => app.state.bands[band] = view::Spring::at(view::gain_at(y)),
        Some(view::Drag::Balance) => app.state.lean = view::Spring::at(view::balance_at(x) as f32 / 100.0),
        None => {}
    }
}

fn release(app: &mut App) {
    let Some(held) = app.state.dragging.take() else { return };
    if let Some(control) = &app.control {
        let _ = match held {
            view::Drag::Band(_) => control.set_equalizer(app.state.equalizer()),
            view::Drag::Balance => control.set_balance((app.state.lean.target * 100.0).round() as i32),
        };
    }
}

fn menu(window: HWND) {
    // The menu runs its own message loop, so no borrow of APP may be held here.
    // SAFETY: a menu we create and destroy, shown for our own window.
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let checked = if system::autostart() { MF_CHECKED } else { MF_UNCHECKED };
        let _ = AppendMenuW(menu, MF_STRING, 1, w!("Open"));
        let _ = AppendMenuW(menu, MF_STRING | checked, 2, w!("Start with Windows"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(menu, MF_STRING, 3, w!("Quit"));
        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        let _ = SetForegroundWindow(window);
        let choice = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, at.x, at.y, None, window, None);
        let _ = DestroyMenu(menu);
        match choice.0 {
            1 => APP.with_borrow_mut(|app| show(app, window, false)),
            2 => system::set_autostart(!system::autostart()),
            3 => {
                let _ = DestroyWindow(window);
            }
            _ => {}
        }
    }
}

unsafe extern "system" fn procedure(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let pointer = || {
        let k = scale(window);
        (f32::from(lparam.0 as i16) / k, f32::from((lparam.0 >> 16) as i16) / k)
    };
    if message == TRAY {
        match (lparam.0 as u32) & 0xFFFF {
            WM_LBUTTONUP => APP.with_borrow_mut(|app| {
                if app.visible && !app.passive {
                    hide(app, window);
                } else {
                    show(app, window, false);
                }
            }),
            WM_RBUTTONUP => menu(window),
            _ => {}
        }
        return LRESULT(0);
    }
    // Some Win32 calls send messages back while APP is borrowed; let those fall through.
    let handled = APP.with(|cell| {
        let Ok(mut app) = cell.try_borrow_mut() else { return false };
        let app = &mut *app;
        match message {
            UPDATE => {
                let change = Box::from_raw(lparam.0 as *mut Update);
                if wparam.0 as u32 == GENERATION.load(Ordering::SeqCst) {
                    update(app, window, *change);
                } else if let Update::Connected(control) = *change {
                    control.close();
                }
            }
            FRAME => frame(app, window),
            WM_DEVICECHANGE if wparam.0 == DBT_CUSTOMEVENT as usize => {
                if let Some((address, connected)) = system::connection_change(lparam) {
                    if connected && address != app.address {
                        if let Some(device) = system::paired_buds().into_iter().find(|d| d.address == address) {
                            connect(app, window, device, true);
                        }
                    } else if !connected && address == app.address {
                        disconnect(app);
                        refresh(app, window);
                    }
                }
            }
            WM_PAINT => {
                let _ = ValidateRect(Some(window), None);
                paint(app, window);
            }
            WM_TIMER if wparam.0 == TIMER_HIDE => {
                if app.passive && !app.hovering {
                    hide(app, window);
                }
                let _ = KillTimer(Some(window), TIMER_HIDE);
            }
            WM_ACTIVATE if wparam.0 & 0xFFFF == WA_INACTIVE as usize => {
                if !app.passive {
                    hide(app, window);
                }
            }
            WM_KEYDOWN if wparam.0 == VK_ESCAPE.0 as usize => hide(app, window),
            WM_LBUTTONDOWN => {
                app.passive = false;
                let (x, y) = pointer();
                if let Some(hit) = view::hit(&app.state, x, y) {
                    click(app, window, hit, x, y);
                }
                refresh(app, window);
            }
            WM_MOUSEMOVE => {
                if !app.hovering {
                    app.hovering = true;
                    let mut track = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: window, dwHoverTime: 0 };
                    let _ = TrackMouseEvent(&mut track);
                }
                let (x, y) = pointer();
                let over = view::hit(&app.state, x, y);
                let cursor = if over.is_some() || app.state.dragging.is_some() { IDC_HAND } else { IDC_ARROW };
                SetCursor(LoadCursorW(None, cursor).ok());
                // Repaint only when something under the pointer changed.
                if app.state.dragging.is_some() || over != app.state.hover {
                    app.state.hover = over;
                    drag(app, x, y);
                    paint(app, window);
                }
            }
            WM_MOUSELEAVE => {
                app.hovering = false;
                app.state.hover = None;
                paint(app, window);
                if app.passive {
                    SetTimer(Some(window), TIMER_HIDE, 3000, None);
                }
            }
            WM_LBUTTONUP => {
                if app.state.dragging.is_some() {
                    release(app);
                    let _ = ReleaseCapture();
                    paint(app, window);
                }
            }
            WM_SETTINGCHANGE => {
                new_icon(app);
                refresh(app, window);
            }
            WM_DESTROY => {
                disconnect(app);
                system::remove_tray(window);
                PostQuitMessage(0);
            }
            m if m != 0 && m == app.taskbar_created => {
                system::tray(window, TRAY, app.icon, &tip(app), true);
            }
            _ => return false,
        }
        true
    });
    if handled {
        LRESULT(0)
    } else {
        DefWindowProcW(window, message, wparam, lparam)
    }
}

fn main() -> windows::core::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [flag, value] = args.as_slice() {
        if flag == "--autostart" {
            system::set_autostart(value == "on");
            return Ok(());
        }
    }
    // SAFETY: ordinary window setup and message loop on one thread.
    unsafe {
        // A second launch just opens the first one.
        let _mutex = CreateMutexW(None, false, w!("PixelBudsSettings.Single"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(other) = FindWindowW(CLASS, None) {
                PostMessageW(Some(other), TRAY, WPARAM(0), LPARAM(WM_LBUTTONUP as isize))?;
            }
            return Ok(());
        }
        // For the artwork decoder.
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let instance = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: instance.into(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassW(&class);
        let window = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED,
            CLASS,
            w!("Pixel Buds"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        let round = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(window, DWMWA_WINDOW_CORNER_PREFERENCE, (&raw const round).cast(), size_of_val(&round) as u32);

        let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
        system::watch_connections(window);
        APP.with_borrow_mut(|app| {
            app.taskbar_created = taskbar_created;
            new_icon(app);
            system::tray(window, TRAY, app.icon, &tip(app), true);
            if let Some(device) = system::paired_buds().into_iter().find(|d| d.connected) {
                connect(app, window, device, true);
            }
        });
        if args.iter().any(|a| a == "--show") {
            APP.with_borrow_mut(|app| {
                show(app, window, true);
                let _ = KillTimer(Some(window), TIMER_HIDE);
            });
        }
        let _ = EmptyWorkingSet(GetCurrentProcess());

        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    Ok(())
}
