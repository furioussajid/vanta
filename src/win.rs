//! Thin safe wrappers around the Win32 calls the rest of the app needs.
use std::{collections::HashMap, ffi::c_void, os::windows::process::CommandExt, path::Path, process::Command, ptr::{null, null_mut}};
use windows_sys::{Win32::{Foundation::*, Security::Cryptography::*, Storage::Packaging::Appx::GetApplicationUserModelId,
    System::{Diagnostics::ToolHelp::*, Memory::*, Power::*, ProcessStatus::*, Registry::*, Threading::*},
    UI::{Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*}}, core::GUID};

pub const NO_WINDOW: u32 = 0x0800_0000;
pub fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain([0]).collect() }
pub fn from_wide(b: &[u16]) -> String { String::from_utf16_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())]) }

/// Runs a console tool without flashing a window.
pub fn quiet(program: impl AsRef<std::ffi::OsStr>) -> Command { let mut c = Command::new(program); c.creation_flags(NO_WINDOW); c }

pub struct Handle(pub HANDLE);
impl Drop for Handle { fn drop(&mut self) { if !self.0.is_null() { unsafe { CloseHandle(self.0) }; } } }

pub fn open(pid: u32, access: u32) -> Option<Handle> {
    let h = unsafe { OpenProcess(access, 0, pid) };
    (!h.is_null()).then_some(Handle(h))
}

#[derive(Clone, Debug)]
pub struct Proc { pub pid: u32, pub parent: u32, pub exe: String }

pub fn processes() -> Vec<Proc> {
    let mut out = vec![];
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE { return out; }
        let snap = Handle(snap);
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snap.0, &mut e);
        while ok != 0 {
            out.push(Proc { pid: e.th32ProcessID, parent: e.th32ParentProcessID, exe: from_wide(&e.szExeFile) });
            ok = Process32NextW(snap.0, &mut e);
        }
    }
    out
}

pub fn process_path(pid: u32) -> Option<String> {
    let h = open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
    let mut buf = [0u16; 1024];
    let mut n = buf.len() as u32;
    (unsafe { QueryFullProcessImageNameW(h.0, 0, buf.as_mut_ptr(), &mut n) } != 0).then(|| String::from_utf16_lossy(&buf[..n as usize]))
}

pub fn process_memory(pid: u32) -> u64 {
    let Some(h) = open(pid, PROCESS_QUERY_LIMITED_INFORMATION) else { return 0 };
    unsafe {
        let mut c: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
        if K32GetProcessMemoryInfo(h.0, &mut c, size_of::<PROCESS_MEMORY_COUNTERS>() as u32) != 0 { c.WorkingSetSize as u64 } else { 0 }
    }
}

pub fn is_running(pid: u32) -> bool {
    let Some(h) = open(pid, PROCESS_QUERY_LIMITED_INFORMATION) else { return false };
    let mut code = 0;
    unsafe { GetExitCodeProcess(h.0, &mut code) != 0 && code == STILL_ACTIVE as u32 }
}

/// Store apps cannot be started by path, only by this ID.
pub fn app_id(pid: u32) -> Option<String> {
    let h = open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
    let mut buf = [0u16; 512];
    let mut n = buf.len() as u32;
    (unsafe { GetApplicationUserModelId(h.0, &mut n, buf.as_mut_ptr()) } == 0).then(|| from_wide(&buf))
}

pub fn terminate(pid: u32) -> bool { open(pid, PROCESS_TERMINATE).is_some_and(|h| unsafe { TerminateProcess(h.0, 0) != 0 }) }

/// Hidden test mode only: a file names the program that counts as being in front, and its frame time.
pub fn rehearsal() -> Option<(u32, f32)> {
    static FILE: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
    let f = FILE.get_or_init(|| std::env::var_os("VANTA_SNAP").and(std::env::var_os("VANTA_DATA")).and(std::env::var_os("VANTA_FRONT")).map(Into::into)).as_ref()?;
    let t = std::fs::read_to_string(f).ok()?;
    let mut v = t.split_whitespace();
    Some((v.next()?.parse().ok()?, v.next()?.parse().ok()?))
}
/// How busy the graphics card is said to be in that mode: the third number in the file.
pub fn rehearsal_card() -> Option<f32> {
    rehearsal()?;
    std::fs::read_to_string(std::env::var_os("VANTA_FRONT")?).ok()?.split_whitespace().nth(2)?.parse().ok()
}
pub fn foreground_pid() -> u32 {
    if let Some((pid, _)) = rehearsal() { return pid; }
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut pid) };
    pid
}

/// Every top-level window, grouped by process. The bool is "visible".
pub fn windows_by_pid() -> HashMap<u32, Vec<(isize, bool)>> {
    unsafe extern "system" fn cb(h: HWND, l: LPARAM) -> i32 {
        let map = unsafe { &mut *(l as *mut HashMap<u32, Vec<(isize, bool)>>) };
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(h, &mut pid) };
        map.entry(pid).or_default().push((h as isize, unsafe { IsWindowVisible(h) } != 0));
        1
    }
    let mut map = HashMap::new();
    unsafe { EnumWindows(Some(cb), &mut map as *mut _ as LPARAM) };
    map
}

/// How a window was left: minimized, maximized and its normal rectangle.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Place { pub min: bool, pub max: bool, pub rect: [i32; 4] }

/// Windows a person would recognise as the app: on the taskbar, not a helper or tool window.
pub fn app_windows(pids: &std::collections::HashSet<u32>) -> Vec<(isize, Place)> {
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
    windows_by_pid().into_iter().flat_map(|(pid, w)| w.into_iter().filter(|w| w.1).map(move |w| (pid, w.0))).filter_map(|(pid, h)| unsafe {
        let w = h as HWND;
        if !GetWindow(w, GW_OWNER).is_null() || GetWindowLongW(w, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW != 0 { return None; }
        let mine = pids.contains(&pid) || {
            // Store apps live inside a frame that belongs to Windows; the child tells whose it is.
            let (mut b, mut p) = ([0u16; 64], 0);
            GetClassNameW(w, b.as_mut_ptr(), 64);
            let child = if from_wide(&b) == "ApplicationFrameWindow" { FindWindowExW(w, null_mut(), wide("Windows.UI.Core.CoreWindow").as_ptr(), null()) } else { null_mut() };
            !child.is_null() && { GetWindowThreadProcessId(child, &mut p); pids.contains(&p) }
        };
        if !mine { return None; }
        let mut cloaked = 0u32;
        DwmGetWindowAttribute(w, DWMWA_CLOAKED as u32, &mut cloaked as *mut _ as _, 4);
        let mut p: WINDOWPLACEMENT = std::mem::zeroed();
        p.length = size_of::<WINDOWPLACEMENT>() as u32;
        if cloaked != 0 || GetWindowPlacement(w, &mut p) == 0 { return None; }
        let r = p.rcNormalPosition;
        if r.right - r.left < 60 || r.bottom - r.top < 40 { return None; }
        let min = IsIconic(w) != 0;
        Some((h, Place { min, max: IsZoomed(w) != 0 || min && p.flags & WPF_RESTORETOMAXIMIZED != 0, rect: [r.left, r.top, r.right, r.bottom] }))
    }).collect()
}
pub fn minimize(h: isize) { unsafe { ShowWindowAsync(h as HWND, SW_SHOWMINNOACTIVE) }; }
/// Same as clicking the window's close button.
pub fn ask_close(h: isize) { unsafe { PostMessageW(h as HWND, WM_CLOSE, 0, 0) }; }
pub fn in_front(h: isize) -> bool { unsafe { GetForegroundWindow() == h as HWND } }
/// True if a mouse button or a key used to switch windows was pressed since the last call.
pub fn user_acted() -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
    [VK_LBUTTON, VK_RBUTTON, VK_RETURN, VK_TAB, VK_LWIN, VK_RWIN].into_iter().fold(false, |a, k| (unsafe { GetAsyncKeyState(k as i32) } != 0) | a)
}
/// Puts a window back where it was, without taking the keyboard.
pub fn put_back(h: isize, p: Place) {
    unsafe {
        let mut w: WINDOWPLACEMENT = std::mem::zeroed();
        w.length = size_of::<WINDOWPLACEMENT>() as u32;
        w.showCmd = if p.max { SW_SHOWMAXIMIZED } else { SW_SHOWNOACTIVATE } as u32;
        w.rcNormalPosition = RECT { left: p.rect[0], top: p.rect[1], right: p.rect[2], bottom: p.rect[3] };
        w.flags = WPF_ASYNCWINDOWPLACEMENT;
        SetWindowPlacement(h as HWND, &w);
    }
}

/// A visible window of this same program with this title. Titles alone are not
/// enough: File Explorer showing a folder named "Vanta" has the same one.
pub fn own_window(title: &str) -> Option<HWND> {
    let me = std::env::current_exe().ok()?.to_string_lossy().to_lowercase();
    windows_by_pid().into_iter().filter(|(pid, _)| process_path(*pid).is_some_and(|p| p.to_lowercase() == me)).flat_map(|(_, w)| w)
        .filter(|w| w.1).map(|w| w.0 as HWND).find(|&h| {
            let mut b = [0u16; 128];
            unsafe { GetWindowTextW(h, b.as_mut_ptr(), 128) };
            from_wide(&b) == title
        })
}

/// Opens a path, URI or Store app the way the Start menu would.
pub fn shell_open(target: &str, args: &str, minimized: bool) -> Result<(), String> {
    let (t, a) = (wide(target), wide(args));
    let dir = Path::new(target).is_absolute().then(|| Path::new(target).parent().map(|p| wide(&p.to_string_lossy()))).flatten();
    let r = unsafe {
        ShellExecuteW(null_mut(), null(), t.as_ptr(), if args.is_empty() { null() } else { a.as_ptr() },
            dir.as_ref().map_or(null(), |d| d.as_ptr()), if minimized { SW_SHOWMINNOACTIVE } else { SW_SHOWNORMAL })
    } as isize;
    if r > 32 { Ok(()) } else { Err(format!("Windows could not open {target} (code {r})")) }
}

pub fn recycle(path: &Path) -> bool {
    // The path list must end with two nulls.
    let mut from = wide(&path.to_string_lossy());
    from.push(0);
    unsafe {
        let mut op: SHFILEOPSTRUCTW = std::mem::zeroed();
        op.wFunc = FO_DELETE;
        op.pFrom = from.as_ptr();
        op.fFlags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI) as u16;
        SHFileOperationW(&mut op) == 0 && op.fAnyOperationsAborted == 0
    }
}

// ---- registry -------------------------------------------------------------
pub fn reg_dword(path: &str, name: &str) -> Option<u32> {
    let (mut v, mut n) = (0u32, 4u32);
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, wide(path).as_ptr(), wide(name).as_ptr(), RRF_RT_REG_DWORD, null_mut(), &mut v as *mut _ as *mut c_void, &mut n) };
    (r == 0).then_some(v)
}
/// `None` removes the value, which is how a missing setting is restored.
pub fn set_reg_dword(path: &str, name: &str, v: Option<u32>) -> bool {
    let (p, n) = (wide(path), wide(name));
    unsafe {
        match v {
            Some(v) => RegSetKeyValueW(HKEY_CURRENT_USER, p.as_ptr(), n.as_ptr(), REG_DWORD, &v as *const _ as *const c_void, 4) == 0,
            None => matches!(RegDeleteKeyValueW(HKEY_CURRENT_USER, p.as_ptr(), n.as_ptr()), 0 | ERROR_FILE_NOT_FOUND),
        }
    }
}
pub fn reg_string(machine: bool, path: &str, name: &str) -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut n = 2048u32;
    let root = if machine { HKEY_LOCAL_MACHINE } else { HKEY_CURRENT_USER };
    let r = unsafe { RegGetValueW(root, wide(path).as_ptr(), wide(name).as_ptr(), RRF_RT_REG_SZ, null_mut(), buf.as_mut_ptr() as *mut c_void, &mut n) };
    (r == 0).then(|| from_wide(&buf))
}
/// A 64-bit number of the machine, stored as a number or as eight bytes.
pub fn reg_qword(path: &str, name: &str) -> Option<u64> {
    let (mut v, mut n) = (0u64, 8u32);
    let r = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, wide(path).as_ptr(), wide(name).as_ptr(), RRF_RT_REG_QWORD | RRF_RT_REG_BINARY, null_mut(), &mut v as *mut _ as *mut c_void, &mut n) };
    (r == 0 && n == 8).then_some(v)
}

/// The real rate of a screen, rounded down: 74.97 Hz shows 74 whole pictures a second, while the usual question answers 75.
fn exact_hz(name: &[u16; 32]) -> Option<f32> {
    use windows_sys::Win32::Devices::Display::*;
    unsafe {
        let (mut np, mut nm) = (0, 0);
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm) != 0 { return None; }
        let (mut p, mut m) = (vec![std::mem::zeroed::<DISPLAYCONFIG_PATH_INFO>(); np as usize], vec![std::mem::zeroed::<DISPLAYCONFIG_MODE_INFO>(); nm as usize]);
        if QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut np, p.as_mut_ptr(), &mut nm, m.as_mut_ptr(), null_mut()) != 0 { return None; }
        p.iter().take(np as usize).find_map(|x| {
            let mut n: DISPLAYCONFIG_SOURCE_DEVICE_NAME = std::mem::zeroed();
            n.header = DISPLAYCONFIG_DEVICE_INFO_HEADER { r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32, adapterId: x.sourceInfo.adapterId, id: x.sourceInfo.id };
            let r = x.targetInfo.refreshRate;
            (DisplayConfigGetDeviceInfo(&mut n.header) == 0 && n.viewGdiDeviceName == *name && r.Denominator > 0).then(|| (r.Numerator as f32 / r.Denominator as f32 + 0.005).floor())
        }).filter(|h| *h >= 20.0)
    }
}
/// How often the screen showing this program's window is redrawn, per second. 0 if unknown.
pub fn screen_hz(pid: u32) -> f32 {
    use windows_sys::Win32::Graphics::Gdi::*;
    unsafe {
        let h = app_windows(&[pid].into()).first().map_or(null_mut(), |w| w.0 as HWND);
        let mut m: MONITORINFOEXW = std::mem::zeroed();
        m.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        let mut d: DEVMODEW = std::mem::zeroed();
        d.dmSize = size_of::<DEVMODEW>() as u16;
        if GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTOPRIMARY), &mut m as *mut _ as *mut MONITORINFO) == 0 || EnumDisplaySettingsW(m.szDevice.as_ptr(), ENUM_CURRENT_SETTINGS, &mut d) == 0 { return 0.0; }
        if let Some(hz) = exact_hz(&m.szDevice) { return hz; }
        // 1 stands for "the screen's own speed".
        if d.dmDisplayFrequency > 1 { d.dmDisplayFrequency as f32 } else { 0.0 }
    }
}
/// Width and height of the main screen in real pixels.
pub fn screen_size() -> Option<(u32, u32)> {
    use windows_sys::Win32::Graphics::Gdi::*;
    unsafe { let mut d: DEVMODEW = std::mem::zeroed(); d.dmSize = size_of::<DEVMODEW>() as u16; (EnumDisplaySettingsW(null(), ENUM_CURRENT_SETTINGS, &mut d) != 0).then_some((d.dmPelsWidth, d.dmPelsHeight)) }
}

pub fn reg_subkeys(path: &str) -> Vec<String> {
    let mut out = vec![];
    unsafe {
        let mut k = null_mut();
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, wide(path).as_ptr(), 0, KEY_READ, &mut k) != 0 { return out; }
        for i in 0.. {
            let mut b = [0u16; 256];
            let mut n = 256;
            if RegEnumKeyExW(k, i, b.as_mut_ptr(), &mut n, null(), null_mut(), null_mut(), null_mut()) != 0 { break; }
            out.push(from_wide(&b));
        }
        RegCloseKey(k);
    }
    out
}

/// Commands that Windows runs when the user signs in.
pub fn run_entries() -> Vec<String> {
    let mut out = vec![];
    for (root, path) in [(HKEY_CURRENT_USER, r"Software\Microsoft\Windows\CurrentVersion\Run"), (HKEY_LOCAL_MACHINE, r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run"), (HKEY_LOCAL_MACHINE, r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Run")] {
        unsafe {
            let mut k = null_mut();
            if RegOpenKeyExW(root, wide(path).as_ptr(), 0, KEY_READ, &mut k) != 0 { continue; }
            for i in 0.. {
                let (mut name, mut n, mut buf, mut size) = ([0u16; 256], 256u32, [0u16; 1024], 2046u32);
                match RegEnumValueW(k, i, name.as_mut_ptr(), &mut n, null_mut(), null_mut(), buf.as_mut_ptr() as *mut u8, &mut size) { 0 => out.push(from_wide(&buf)), ERROR_MORE_DATA => {} _ => break }
            }
            RegCloseKey(k);
        }
    }
    out
}

// ---- power plan -----------------------------------------------------------
pub const HIGH_PERFORMANCE: u128 = 0x8c5e7fda_e8bf_4a96_9a85_a6e23a8c635c;
const WIFI_SUB: u128 = 0x19cbb8fa_5279_450e_9fac_8a3d5fedd0c1;
const WIFI_SAVE: u128 = 0x12bbebe6_58d6_4636_95bb_3217ef867c1a;

pub fn power_plan() -> Option<u128> {
    unsafe {
        let mut g: *mut GUID = null_mut();
        if PowerGetActiveScheme(null_mut(), &mut g) != 0 || g.is_null() { return None; }
        let v = *g;
        LocalFree(g as *mut c_void);
        Some(((v.data1 as u128) << 96) | ((v.data2 as u128) << 80) | ((v.data3 as u128) << 64) | u64::from_be_bytes(v.data4) as u128)
    }
}
pub fn set_power_plan(g: u128) -> bool { unsafe { PowerSetActiveScheme(null_mut(), &GUID::from_u128(g)) == 0 } }
/// 0 is maximum performance, 3 is maximum power saving.
pub fn wifi_saving(plan: u128) -> Option<u32> {
    let mut v = 0;
    let r = unsafe { PowerReadACValueIndex(null_mut(), &GUID::from_u128(plan), &GUID::from_u128(WIFI_SUB), &GUID::from_u128(WIFI_SAVE), &mut v) };
    (r == 0).then_some(v)
}
pub fn set_wifi_saving(plan: u128, v: u32) -> bool {
    unsafe { PowerWriteACValueIndex(null_mut(), &GUID::from_u128(plan), &GUID::from_u128(WIFI_SUB), &GUID::from_u128(WIFI_SAVE), v) == 0 }
}

// ---- shared memory --------------------------------------------------------
/// A view of another program's shared memory. All reads are bounds checked.
pub struct Shared { ptr: *mut u8, len: usize, map: HANDLE }
unsafe impl Send for Shared {}
unsafe impl Sync for Shared {}
impl Shared {
    pub fn create(name: &str, size: usize) -> Option<Self> {
        unsafe {
            let map = CreateFileMappingW(INVALID_HANDLE_VALUE, null(), PAGE_READWRITE, 0, size as u32, wide(name).as_ptr());
            if map.is_null() { return None; }
            // The second handle inside `open` keeps the section alive.
            let s = Self::open(name, true);
            CloseHandle(map);
            s
        }
    }
    pub fn open(name: &str, write: bool) -> Option<Self> {
        unsafe {
            let access = if write { FILE_MAP_READ | FILE_MAP_WRITE } else { FILE_MAP_READ };
            let map = OpenFileMappingW(access, 0, wide(name).as_ptr());
            if map.is_null() { return None; }
            let view = MapViewOfFile(map, access, 0, 0, 0);
            if view.Value.is_null() { CloseHandle(map); return None; }
            let mut info: MEMORY_BASIC_INFORMATION = std::mem::zeroed();
            VirtualQuery(view.Value, &mut info, size_of::<MEMORY_BASIC_INFORMATION>());
            Some(Self { ptr: view.Value as *mut u8, len: info.RegionSize, map })
        }
    }
    pub fn u32(&self, off: usize) -> u32 {
        if off + 4 > self.len { return 0; }
        unsafe { (self.ptr.add(off) as *const u32).read_volatile() }
    }
    pub fn f32(&self, off: usize) -> f32 { f32::from_bits(self.u32(off)) }
    pub fn text(&self, off: usize, max: usize) -> String {
        if off + max > self.len { return String::new(); }
        let b = unsafe { std::slice::from_raw_parts(self.ptr.add(off), max) };
        String::from_utf8_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(max)]).into_owned()
    }
    pub fn put_u32(&self, off: usize, v: u32) { if off + 4 <= self.len { unsafe { (self.ptr.add(off) as *mut u32).write_volatile(v) } } }
    pub fn put_text(&self, off: usize, max: usize, s: &str) {
        if off + max > self.len || max == 0 { return; }
        let n = s.len().min(max - 1);
        unsafe { std::ptr::copy_nonoverlapping(s.as_ptr(), self.ptr.add(off), n); *self.ptr.add(off + n) = 0; }
    }
    /// Sets bit 0 and says whether we were the one to set it.
    pub fn try_lock(&self, off: usize) -> bool {
        if off + 4 > self.len { return false; }
        let a = unsafe { std::sync::atomic::AtomicU32::from_ptr(self.ptr.add(off) as *mut u32) };
        a.fetch_or(1, std::sync::atomic::Ordering::AcqRel) & 1 == 0
    }
    pub fn unlock(&self, off: usize) {
        if off + 4 <= self.len {
            unsafe { std::sync::atomic::AtomicU32::from_ptr(self.ptr.add(off) as *mut u32) }.fetch_and(!1, std::sync::atomic::Ordering::AcqRel);
        }
    }
}
impl Drop for Shared {
    fn drop(&mut self) { unsafe { UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: self.ptr as *mut c_void }); CloseHandle(self.map); } }
}

// ---- secrets --------------------------------------------------------------
pub fn random_token() -> String {
    let mut b = [0u8; 20];
    let r = unsafe { BCryptGenRandom(null_mut(), b.as_mut_ptr(), b.len() as u32, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    assert_eq!(r, 0, "Windows random generator failed");
    b.iter().map(|x| format!("{x:02x}")).collect()
}
fn dpapi(data: &[u8], protect: bool) -> Option<Vec<u8>> {
    unsafe {
        let i = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
        let mut o: CRYPT_INTEGER_BLOB = std::mem::zeroed();
        let ok = if protect { CryptProtectData(&i, null(), null(), null(), null(), CRYPTPROTECT_UI_FORBIDDEN, &mut o) }
            else { CryptUnprotectData(&i, null_mut(), null(), null(), null(), CRYPTPROTECT_UI_FORBIDDEN, &mut o) };
        if ok == 0 { return None; }
        let v = std::slice::from_raw_parts(o.pbData, o.cbData as usize).to_vec();
        LocalFree(o.pbData as *mut c_void);
        Some(v)
    }
}
pub fn encrypt(s: &str) -> String {
    use base64::prelude::*;
    dpapi(s.as_bytes(), true).map(|b| BASE64_STANDARD.encode(b)).unwrap_or_default()
}
/// Goes up each time something is copied.
pub fn clipboard_count() -> u32 { unsafe { windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber() } }
/// Text on the clipboard, if it is text.
pub fn clipboard_text() -> Option<String> {
    use windows_sys::Win32::System::{DataExchange::*, Memory::*};
    const CF_UNICODETEXT: u32 = 13;
    unsafe {
        if OpenClipboard(null_mut()) == 0 { return None; }
        let m = GetClipboardData(CF_UNICODETEXT);
        let p = if m.is_null() { null() } else { GlobalLock(m) as *const u16 };
        let text = (!p.is_null()).then(|| {
            let s = std::slice::from_raw_parts(p, GlobalSize(m) / 2);
            let t = String::from_utf16_lossy(&s[..s.iter().position(|&c| c == 0).unwrap_or(s.len())]);
            GlobalUnlock(m);
            t
        });
        CloseClipboard();
        text
    }
}
/// Puts a JPEG or PNG on the clipboard as a picture.
pub fn copy_picture(file: &[u8]) -> bool {
    use windows_sys::Win32::{Graphics::Gdi::{BI_RGB, BITMAPINFOHEADER}, System::{DataExchange::*, Memory::*}};
    let Ok(img) = image::load_from_memory(file).map(|i| i.flipv().to_rgba8()) else { return false };
    let (w, h) = img.dimensions();
    let head = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w as i32, biHeight: h as i32, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB, ..unsafe { std::mem::zeroed() } };
    let px: Vec<u8> = img.pixels().flat_map(|p| [p[2], p[1], p[0], 255]).collect();
    const CF_DIB: u32 = 8;
    unsafe {
        let n = size_of::<BITMAPINFOHEADER>();
        let m = GlobalAlloc(GMEM_MOVEABLE, n + px.len());
        if m.is_null() { return false; }
        let p = GlobalLock(m) as *mut u8;
        std::ptr::copy_nonoverlapping(&head as *const _ as *const u8, p, n);
        std::ptr::copy_nonoverlapping(px.as_ptr(), p.add(n), px.len());
        GlobalUnlock(m);
        if OpenClipboard(null_mut()) == 0 { GlobalFree(m); return false; }
        EmptyClipboard();
        // Windows owns the memory once this succeeds.
        let ok = !SetClipboardData(CF_DIB, m).is_null();
        CloseClipboard();
        if !ok { GlobalFree(m); }
        ok
    }
}

pub fn decrypt(s: &str) -> Option<String> {
    use base64::prelude::*;
    String::from_utf8(dpapi(&BASE64_STANDARD.decode(s).ok()?, false)?).ok()
}

/// Free and total bytes of a drive such as "C:".
pub fn disk_space(drive: &str) -> Option<(u64, u64)> {
    let (mut free, mut all) = (0u64, 0u64);
    let ok = unsafe { windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(wide(&format!("{drive}\\")).as_ptr(), &mut free, &mut all, null_mut()) } != 0;
    (ok && all > 0).then_some((free, all))
}

// ---- input ----------------------------------------------------------------
fn send(inputs: &[INPUT]) { unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), size_of::<INPUT>() as i32) }; }
fn key_input(vk: u16, scan: u16, flags: u32) -> INPUT {
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 } } }
}
pub fn press(vk: u16) { send(&[key_input(vk, 0, 0), key_input(vk, 0, KEYEVENTF_KEYUP)]); }
pub fn type_text(s: &str) {
    for u in s.encode_utf16() { send(&[key_input(0, u, KEYEVENTF_UNICODE), key_input(0, u, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP)]); }
}
pub fn mouse(dx: i32, dy: i32, data: i32, flags: u32) {
    send(&[INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dx, dy, mouseData: data as u32, dwFlags: flags, time: 0, dwExtraInfo: 0 } } }]);
}
/// Parses `Ctrl+Alt+F10` into the values RegisterHotKey wants.
pub fn parse_hotkey(s: &str) -> Option<(u32, u32)> {
    let (mut mods, mut key) = (MOD_NOREPEAT, None);
    for p in s.split('+').map(|p| p.trim().to_ascii_uppercase()) {
        match p.as_str() {
            "CTRL" => mods |= MOD_CONTROL,
            "ALT" => mods |= MOD_ALT,
            "SHIFT" => mods |= MOD_SHIFT,
            "WIN" => mods |= MOD_WIN,
            k if k.len() == 1 && k.as_bytes()[0].is_ascii_alphanumeric() => key = Some(k.as_bytes()[0] as u32),
            k => key = Some(VK_F1 as u32 + k.strip_prefix('F')?.parse::<u32>().ok().filter(|n| (1..=24).contains(n))? - 1),
        }
    }
    Some((mods, key?))
}

/// Standard Windows "Open" window for a program file. Blocks, so call it on its own thread.
pub fn pick_exe() -> Option<String> {
    use windows_sys::Win32::UI::Controls::Dialogs::*;
    let mut file = [0u16; 1024];
    let filter: Vec<u16> = "Games and programs (*.exe)\0*.exe\0\0".encode_utf16().collect();
    let title = wide("Choose the game's .exe file");
    unsafe {
        let mut o: OPENFILENAMEW = std::mem::zeroed();
        o.lStructSize = size_of::<OPENFILENAMEW>() as u32;
        o.hwndOwner = own_window("Vanta").unwrap_or(null_mut());
        o.lpstrFilter = filter.as_ptr();
        o.lpstrFile = file.as_mut_ptr();
        o.nMaxFile = file.len() as u32;
        o.lpstrTitle = title.as_ptr();
        o.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR | OFN_HIDEREADONLY | OFN_EXPLORER;
        (GetOpenFileNameW(&mut o) != 0).then(|| from_wide(&file))
    }
}

/// The largest icon in a program file, as RGBA.
pub fn exe_icon(path: &str, size: i32) -> Option<Vec<u8>> {
    use windows_sys::Win32::Graphics::Gdi::*;
    unsafe {
        let mut icon = null_mut();
        if PrivateExtractIconsW(wide(path).as_ptr(), 0, size, size, &mut icon, null_mut(), 1, 0) != 1 || icon.is_null() { return None; }
        let dc = CreateCompatibleDC(null_mut());
        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: size, biHeight: -size, biPlanes: 1, biBitCount: 32, ..std::mem::zeroed() };
        let mut bits = null_mut();
        let bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        let mut out = None;
        if !bmp.is_null() {
            let old = SelectObject(dc, bmp);
            DrawIconEx(dc, 0, 0, icon, size, size, 0, null_mut(), DI_NORMAL);
            let b = std::slice::from_raw_parts(bits as *const u8, (size * size * 4) as usize);
            out = Some(b.chunks_exact(4).flat_map(|c| [c[2], c[1], c[0], c[3]]).collect());
            SelectObject(dc, old);
            DeleteObject(bmp);
        }
        DeleteDC(dc);
        DestroyIcon(icon);
        out
    }
}

#[cfg(test)]
mod tests {
    /// Replaces the clipboard: VANTA_PICTURE=file cargo test copies_a_picture -- --ignored
    #[test]
    #[ignore]
    fn copies_a_picture() { assert!(super::copy_picture(&std::fs::read(std::env::var("VANTA_PICTURE").unwrap()).unwrap())); }
}
