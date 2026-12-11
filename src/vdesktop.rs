//! Debug: `ROWJOIN_DESKTOP=N` opens the window on the Nth virtual Windows desktop
//! (Win+Ctrl+→), not the current one. UI checks run in the background and do not get in the way of using the computer:
//! the window is drawn there as usual, and `PrintWindow(hwnd, hdc, 2)` captures it.
//!
//! Explorer ignores a hidden window: moving it before it is shown does not stick, and the window would open
//! on the current desktop. So the window is shown cloaked (`DWMWA_CLOAK`: DWM
//! draws it but does not display it), the already-shown window is moved, and only on its own desktop
//! is the cloak removed. If anything goes wrong, the program exits without ever becoming visible.
//!
//! The window must never gain focus: an active window on another desktop makes Windows
//! "catch up" and switch the user there. But winit activates the window itself: on any change
//! to its flags it calls `ShowWindow(SW_SHOW)`, and `SW_MAXIMIZE` for a maximized window. Therefore:
//! - eframe storage is an empty temporary folder: saved geometry (including
//!   "maximized") is not applied, and the real `app.ron` is untouched by the check;
//! - the window is shown without activation (`with_active(false)`), and its window procedure
//!   is replaced: `SWP_NOACTIVATE` is added to every `SetWindowPos`, and a click does not activate it;
//! - if the window still has focus, there will be no move; the program exits.
//!
//! A window on another desktop can only be looked at: keyboard and clicks do not reach it.
//!
//! The standard `IVirtualDesktopManager` only moves windows of its own process, so this
//! is done by the program itself, not an external script.

use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::{Duration, Instant};

use raw_window_handle::{HasWindowHandle, RawWindowHandle};

/// If a desktop is given: a window without activation and with empty eframe storage (see above).
pub fn adjust(mut options: eframe::NativeOptions) -> eframe::NativeOptions {
    if std::env::var_os("ROWJOIN_DESKTOP").is_some() {
        options.viewport = options.viewport.with_active(false);
        options.persist_window = false;
        // persist_window only disables writing: eframe still applies what it read from app.ron
        options.persistence_path = Some(std::env::temp_dir().join(format!("rowjoin-desktop-{}", std::process::id())));
    }
    options
}

/// Prepares moving the main window to the desktop from `ROWJOIN_DESKTOP`; without the variable, does nothing.
/// Called while the window is still hidden (eframe shows it after the first frame).
pub fn apply(cc: &eframe::CreationContext<'_>) {
    let Ok(spec) = std::env::var("ROWJOIN_DESKTOP") else { return };
    let target = target(&spec);
    let fail = move |error: String| -> ! {
        eprintln!("ROWJOIN_DESKTOP={spec}: {error}");
        std::process::exit(3);
    };
    let hwnd = match cc.window_handle().map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => h.hwnd.get() as *mut c_void,
        _ => fail("no HWND of the main window".into()),
    };
    let target = target.unwrap_or_else(|e| fail(e));
    // we are on the window thread (eframe creates the app in the event loop): replacing the procedure is safe
    let proc: WndProc = no_activate_proc;
    let old = unsafe { SetWindowLongPtrW(hwnd, GWLP_WNDPROC, proc as usize as isize) };
    if old == 0 {
        fail("window procedure was not replaced".into());
    }
    OLD_PROC.store(old, Ordering::SeqCst);
    let hr = cloak(hwnd, true);
    if hr < 0 {
        fail(format!("window was not cloaked: 0x{:08X}", hr as u32));
    }
    // *mut c_void is not Send: pass the address as a number
    let hwnd = hwnd as usize;
    std::thread::spawn(move || {
        let hwnd = hwnd as *mut c_void;
        match move_when_shown(hwnd, &target) {
            Ok(()) => {
                cloak(hwnd, false);
            }
            Err(e) => fail(e),
        }
    });
}

#[repr(C)]
#[derive(Clone, Copy, PartialEq)]
struct Guid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

impl Guid {
    /// A GUID in binary form, as Windows stores it in the registry.
    fn from_bytes(b: &[u8; 16]) -> Self {
        Guid {
            data1: u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            data2: u16::from_le_bytes([b[4], b[5]]),
            data3: u16::from_le_bytes([b[6], b[7]]),
            data4: [b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]],
        }
    }
}

const CLSID_VIRTUAL_DESKTOP_MANAGER: Guid =
    Guid { data1: 0xaa50_9086, data2: 0x5ca9, data3: 0x4c25, data4: [0x8f, 0x95, 0x58, 0x9d, 0x3c, 0x07, 0xb4, 0x8a] };
const IID_IVIRTUAL_DESKTOP_MANAGER: Guid =
    Guid { data1: 0xa5cd_92ff, data2: 0x29be, data3: 0x454c, data4: [0x8d, 0x04, 0xd8, 0x28, 0x79, 0xfb, 0x3f, 0x1b] };
const COINIT_MULTITHREADED: u32 = 0x0;
const CLSCTX_ALL: u32 = 0x17;
const HKEY_CURRENT_USER: isize = 0x8000_0001_u32 as i32 as isize;
const RRF_RT_REG_BINARY: u32 = 0x8;
const DWMWA_CLOAK: u32 = 13;

/// The method table of IVirtualDesktopManager (shobjidl_core.h): IUnknown and three of its own.
/// IsWindowOnCurrentVirtualDesktop is not needed: for a hidden window it always answers "yes".
#[repr(C)]
struct ManagerVtbl {
    _query_interface: usize,
    _add_ref: usize,
    release: unsafe extern "system" fn(*mut Manager) -> u32,
    _is_window_on_current_virtual_desktop: usize,
    get_window_desktop_id: unsafe extern "system" fn(*mut Manager, *mut c_void, *mut Guid) -> i32,
    move_window_to_desktop: unsafe extern "system" fn(*mut Manager, *mut c_void, *const Guid) -> i32,
}

#[repr(C)]
struct Manager {
    vtbl: *const ManagerVtbl,
}

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoInitializeEx(reserved: *mut c_void, coinit: u32) -> i32;
    fn CoCreateInstance(clsid: *const Guid, outer: *mut c_void, context: u32, iid: *const Guid, out: *mut *mut c_void) -> i32;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegGetValueW(key: isize, subkey: *const u16, value: *const u16, flags: u32, kind: *mut u32, data: *mut c_void, len: *mut u32) -> i32;
}

#[link(name = "dwmapi")]
unsafe extern "system" {
    fn DwmSetWindowAttribute(hwnd: *mut c_void, attribute: u32, value: *const c_void, size: u32) -> i32;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn IsWindowVisible(hwnd: *mut c_void) -> i32;
    fn GetForegroundWindow() -> *mut c_void;
    fn SetWindowLongPtrW(hwnd: *mut c_void, index: i32, value: isize) -> isize;
    fn CallWindowProcW(proc: isize, hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> isize;
}

const GWLP_WNDPROC: i32 = -4;
const WM_MOUSEACTIVATE: u32 = 0x0021;
const WM_WINDOWPOSCHANGING: u32 = 0x0046;
const MA_NOACTIVATE: isize = 3;
const SWP_NOACTIVATE: u32 = 0x0010;

/// WINDOWPOS from winuser.h.
#[repr(C)]
struct WindowPos {
    hwnd: *mut c_void,
    insert_after: *mut c_void,
    x: i32,
    y: i32,
    cx: i32,
    cy: i32,
    flags: u32,
}

type WndProc = unsafe extern "system" fn(*mut c_void, u32, usize, isize) -> isize;

/// The winit window procedure that we replaced.
static OLD_PROC: AtomicIsize = AtomicIsize::new(0);

/// Everything is passed to winit, but the window is not activated: not via ShowWindow/SetWindowPos, and not by a click.
unsafe extern "system" fn no_activate_proc(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> isize {
    if msg == WM_MOUSEACTIVATE {
        return MA_NOACTIVATE;
    }
    let result = unsafe { CallWindowProcW(OLD_PROC.load(Ordering::SeqCst), hwnd, msg, wparam, lparam) };
    if msg == WM_WINDOWPOSCHANGING && lparam != 0 {
        // the system reads the flags after returning: add SWP_NOACTIVATE after winit handling too
        unsafe { (*(lparam as *mut WindowPos)).flags |= SWP_NOACTIVATE };
    }
    result
}

fn cloak(hwnd: *mut c_void, on: bool) -> i32 {
    let value = i32::from(on);
    unsafe { DwmSetWindowAttribute(hwnd, DWMWA_CLOAK, (&raw const value).cast(), 4) }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// Explorer keeps desktops in the registry while there is more than one: `VirtualDesktopIDs` lists them all in
/// Task View order (Win+Tab), `CurrentVirtualDesktop` is the one open now.
fn desktops(value: &str) -> Result<Vec<Guid>, String> {
    let key = wide(r"Software\Microsoft\Windows\CurrentVersion\Explorer\VirtualDesktops");
    let name = wide(value);
    let mut buf = vec![0u8; 16 * 256];
    let mut len = buf.len() as u32;
    let rc =
        unsafe { RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), RRF_RT_REG_BINARY, null_mut(), buf.as_mut_ptr().cast(), &mut len) };
    if rc != 0 {
        return Err(format!("{value} was not read (code {rc}): create a second desktop, Win+Ctrl+D"));
    }
    Ok(buf[..len as usize].as_chunks::<16>().0.iter().map(Guid::from_bytes).collect())
}

/// Desktop number `spec` (starting at 1), if it exists and is not currently open.
fn target(spec: &str) -> Result<Guid, String> {
    let n: usize = spec.trim().parse().map_err(|_| "a desktop number is required: 1, 2, …".to_string())?;
    let all = desktops("VirtualDesktopIDs")?;
    let target = *n.checked_sub(1).and_then(|i| all.get(i)).ok_or(format!("desktop {n} does not exist, there are only {} of them", all.len()))?;
    if desktops("CurrentVirtualDesktop")?.first() == Some(&target) {
        return Err(format!("desktop {n} is currently open, the window would appear on it"));
    }
    Ok(target)
}

/// Waits until eframe shows the window, then moves it until explorer confirms the right desktop.
fn move_when_shown(hwnd: *mut c_void, target: &Guid) -> Result<(), String> {
    let start = Instant::now();
    while unsafe { IsWindowVisible(hwnd) } == 0 {
        if start.elapsed() > Duration::from_secs(10) {
            return Err("the window did not appear within 10 s".into());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    unsafe {
        CoInitializeEx(null_mut(), COINIT_MULTITHREADED);
        let mut ptr = null_mut();
        let hr = CoCreateInstance(&CLSID_VIRTUAL_DESKTOP_MANAGER, null_mut(), CLSCTX_ALL, &IID_IVIRTUAL_DESKTOP_MANAGER, &mut ptr);
        if hr < 0 || ptr.is_null() {
            return Err(format!("IVirtualDesktopManager unavailable: 0x{:08X}", hr as u32));
        }
        let manager = ptr.cast::<Manager>();
        let vtbl = &*(*manager).vtbl;
        // explorer may not recognise a just-shown window right away, so retry for up to 2 s
        let mut last = 0;
        let mut done = false;
        for _ in 0..100 {
            if GetForegroundWindow() == hwnd {
                (vtbl.release)(manager);
                return Err("the window gained focus: moving it would take the user to that desktop".into());
            }
            last = (vtbl.move_window_to_desktop)(manager, hwnd, target);
            let mut actual = Guid::from_bytes(&[0; 16]);
            if last >= 0 {
                last = (vtbl.get_window_desktop_id)(manager, hwnd, &mut actual);
            }
            if last >= 0 && actual == *target {
                done = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        (vtbl.release)(manager);
        if done { Ok(()) } else { Err(format!("the window was not moved: 0x{:08X}", last as u32)) }
    }
}
