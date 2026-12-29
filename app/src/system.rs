//! Windows odds and ends: paired Buds, connect notifications, tray icon, settings.

use windows::core::{w, GUID, PCWSTR};
use windows::Win32::Devices::Bluetooth::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const HCI_EVENT: GUID = GUID::from_u128(0xfc240062_1541_49be_b463_84c4dcd7bf7f);

pub struct Device {
    pub address: u64,
    pub name: String,
    pub connected: bool,
}

/// Every paired device that offers the settings service: any supported model, under any name.
pub fn paired_buds() -> Vec<Device> {
    let mut found = Vec::new();
    let search = BLUETOOTH_DEVICE_SEARCH_PARAMS {
        dwSize: size_of::<BLUETOOTH_DEVICE_SEARCH_PARAMS>() as u32,
        fReturnAuthenticated: true.into(),
        fReturnRemembered: true.into(),
        fReturnConnected: true.into(),
        ..Default::default()
    };
    let mut info = BLUETOOTH_DEVICE_INFO { dwSize: size_of::<BLUETOOTH_DEVICE_INFO>() as u32, ..Default::default() };
    // SAFETY: both structures are sized and outlive the enumeration; no inquiry is started.
    unsafe {
        let Ok(handle) = BluetoothFindFirstDevice(&search, &mut info) else { return found };
        loop {
            let len = info.szName.iter().position(|&c| c == 0).unwrap_or(info.szName.len());
            let name = String::from_utf16_lossy(&info.szName[..len]);
            if has_service(&info) {
                found.push(Device { address: info.Address.Anonymous.ullLong, name, connected: info.fConnected.as_bool() });
            }
            if BluetoothFindNextDevice(handle, &mut info).is_err() {
                break;
            }
        }
        let _ = BluetoothFindDeviceClose(handle);
    }
    found
}

fn has_service(info: &BLUETOOTH_DEVICE_INFO) -> bool {
    let wanted = GUID::from_u128(pixel_buds::SERVICE_UUID);
    let mut services = [GUID::zeroed(); 32];
    let mut count = services.len() as u32;
    // SAFETY: `count` is the capacity of `services`; only the cached service list is read.
    let status = unsafe { BluetoothEnumerateInstalledServices(None, info, &mut count, Some(services.as_mut_ptr())) };
    // ERROR_MORE_DATA (234) still fills what fits.
    (status == 0 || status == 234) && services.iter().take(count as usize).any(|s| *s == wanted)
}

/// Asks the radio to post `WM_DEVICECHANGE` whenever a device connects or drops.
pub fn watch_connections(window: HWND) {
    let params = BLUETOOTH_FIND_RADIO_PARAMS { dwSize: size_of::<BLUETOOTH_FIND_RADIO_PARAMS>() as u32 };
    let mut radio = HANDLE::default();
    // SAFETY: the radio handle stays open for the life of the process, as the notification needs.
    unsafe {
        let Ok(_find) = BluetoothFindFirstRadio(&params, &mut radio) else { return };
        let filter = DEV_BROADCAST_HANDLE {
            dbch_size: size_of::<DEV_BROADCAST_HANDLE>() as u32,
            dbch_devicetype: DBT_DEVTYP_HANDLE.0,
            dbch_handle: radio,
            dbch_eventguid: HCI_EVENT,
            ..Default::default()
        };
        let _ = RegisterDeviceNotificationW(HANDLE(window.0), (&raw const filter).cast(), DEVICE_NOTIFY_WINDOW_HANDLE);
    }
}

/// Reads `(address, connected)` out of a radio notification.
///
/// # Safety
/// `lparam` must come from a `DBT_CUSTOMEVENT` `WM_DEVICECHANGE` message.
pub unsafe fn connection_change(lparam: LPARAM) -> Option<(u64, bool)> {
    let header = &*(lparam.0 as *const DEV_BROADCAST_HANDLE);
    if header.dbch_devicetype != DBT_DEVTYP_HANDLE.0 || header.dbch_eventguid != HCI_EVENT {
        return None;
    }
    let info = std::ptr::read_unaligned(header.dbch_data.as_ptr().cast::<BTH_HCI_EVENT_INFO>());
    Some((info.bthAddress, info.connected != 0))
}

pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Two earbuds drawn into a 32-pixel icon, in white or near black to suit the taskbar.
pub fn tray_icon(light_taskbar: bool) -> HICON {
    const N: i32 = 32;
    let ink: u32 = if light_taskbar { 0x1F1F1F } else { 0xFFFFFF };
    let mut pixels = vec![0u32; (N * N) as usize];
    for y in 0..N {
        for x in 0..N {
            // Coverage from 4x4 samples; each bud is a disc with a short stem.
            let mut hit = 0u32;
            for s in 0..16 {
                let px = x as f32 + (s % 4) as f32 / 4.0 + 0.125;
                let py = y as f32 + (s / 4) as f32 / 4.0 + 0.125;
                let px = if px > 16.0 { 32.0 - px } else { px };
                let disc = (px - 8.5).hypot(py - 12.0) <= 6.5;
                let stem = (px - 11.5).hypot(py - py.clamp(14.0, 25.0)) <= 2.8;
                hit += u32::from(disc || stem);
            }
            let alpha = hit * 255 / 16;
            pixels[(y * N + x) as usize] = alpha << 24 | ink;
        }
    }
    // SAFETY: the pixel buffer matches the 32x32x32bpp bitmap; GDI copies it before we return.
    unsafe {
        let colour = CreateBitmap(N, N, 1, 32, Some(pixels.as_ptr().cast()));
        let mask = CreateBitmap(N, N, 1, 1, Some([0u8; 128].as_ptr().cast()));
        let info = ICONINFO { fIcon: true.into(), hbmColor: colour, hbmMask: mask, ..Default::default() };
        let icon = CreateIconIndirect(&info).unwrap_or_default();
        let _ = DeleteObject(colour.into());
        let _ = DeleteObject(mask.into());
        icon
    }
}

pub fn tray(window: HWND, message: u32, icon: HICON, tip: &str, add: bool) {
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: 1,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
        uCallbackMessage: message,
        hIcon: icon,
        ..Default::default()
    };
    for (slot, c) in data.szTip.iter_mut().zip(tip.encode_utf16().take(126)) {
        *slot = c;
    }
    // SAFETY: `data` is a fully initialised structure of the declared size.
    unsafe {
        let _ = Shell_NotifyIconW(if add { NIM_ADD } else { NIM_MODIFY }, &data);
    }
}

pub fn remove_tray(window: HWND) {
    let data = NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: window, uID: 1, ..Default::default() };
    // SAFETY: identifies the icon added by `tray`.
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &data);
    }
}

fn theme_value(name: PCWSTR) -> bool {
    let mut value = 0u32;
    let mut size = 4u32;
    // SAFETY: reads one DWORD into a DWORD.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            name,
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut size),
        )
    };
    status == ERROR_SUCCESS && value != 0
}

pub fn light_apps() -> bool {
    theme_value(w!("AppsUseLightTheme"))
}

pub fn light_taskbar() -> bool {
    theme_value(w!("SystemUsesLightTheme"))
}

const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const NAME: PCWSTR = w!("PixelBudsSettings");

pub fn autostart() -> bool {
    // SAFETY: only asks whether the value exists.
    unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN, NAME, RRF_RT_REG_SZ, None, None, None) == ERROR_SUCCESS }
}

pub fn set_autostart(on: bool) {
    let Ok(exe) = std::env::current_exe() else { return };
    let command = wide(&format!("\"{}\"", exe.display()));
    // SAFETY: the string is nul terminated and its byte length is passed.
    unsafe {
        let _ = if on {
            RegSetKeyValueW(HKEY_CURRENT_USER, RUN, NAME, REG_SZ.0, Some(command.as_ptr().cast()), (command.len() * 2) as u32)
        } else {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, NAME)
        };
    }
}
