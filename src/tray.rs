//! Main thread of the background process: tray icon, hotkeys and overlay timer.
use crate::{config::Config, core::{Cmd, Core, MSG_CONFIG, MSG_FLASH, MSG_QUIT, spawn_self}, overlay::Overlay, server, win};
use std::{cell::RefCell, ptr::null_mut, sync::Arc};
use windows_sys::Win32::{Foundation::*, Graphics::Gdi::{CreateBitmap, DeleteObject}, System::{LibraryLoader::GetModuleHandleW, Threading::{CreateMutexW, GetCurrentThreadId, OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE}},
    UI::{HiDpi::*, Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey}, Shell::*, WindowsAndMessaging::*}};

const TRAY: u32 = WM_APP + 10;
thread_local! { static CORE: RefCell<Option<Arc<Core>>> = const { RefCell::new(None) }; }

/// The app mark: a ring with a bolt. Also used as the window icon.
pub fn icon_rgba(size: u32) -> Vec<u8> {
    use tiny_skia::*;
    let mut px = Pixmap::new(size, size).unwrap();
    let t = Transform::from_scale(size as f32 / 32.0, size as f32 / 32.0);
    let mut p = Paint { anti_alias: true, ..Default::default() };
    p.set_color_rgba8(12, 14, 28, 255);
    px.fill_path(&PathBuilder::from_circle(16.0, 16.0, 15.5).unwrap(), &p, FillRule::Winding, t, None);
    p.set_color_rgba8(0, 229, 255, 255);
    px.stroke_path(&PathBuilder::from_circle(16.0, 16.0, 13.6).unwrap(), &p, &Stroke { width: 2.6, ..Default::default() }, t, None);
    let mut b = PathBuilder::new();
    for (i, (x, y)) in [(18.0, 5.5), (9.5, 17.5), (15.0, 17.5), (13.5, 26.5), (22.5, 13.5), (17.0, 13.5)].into_iter().enumerate() { if i == 0 { b.move_to(x, y) } else { b.line_to(x, y) } }
    b.close();
    px.fill_path(&b.finish().unwrap(), &p, FillRule::Winding, t, None);
    px.pixels().iter().flat_map(|c| { let c = c.demultiply(); [c.red(), c.green(), c.blue(), c.alpha()] }).collect()
}

unsafe fn icon() -> HICON {
    let bgra: Vec<u8> = icon_rgba(32).chunks_exact(4).flat_map(|c| [c[2], c[1], c[0], c[3]]).collect();
    unsafe {
        let (color, mask) = (CreateBitmap(32, 32, 1, 32, bgra.as_ptr() as *const _), CreateBitmap(32, 32, 1, 1, [0u8; 128].as_ptr() as *const _));
        let i = CreateIconIndirect(&ICONINFO { fIcon: 1, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color });
        DeleteObject(color);
        DeleteObject(mask);
        i
    }
}

unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let core = CORE.with(|c| c.try_borrow().ok().and_then(|c| c.clone()));
    if let Some(core) = core {
        match m {
            TRAY if l as u32 == WM_LBUTTONUP => { core.run(Cmd::ShowUi); return 0; }
            TRAY if l as u32 == WM_RBUTTONUP => { unsafe { menu(h, &core) }; return 0; }
            WM_ENDSESSION if w != 0 => { core.leave_for_shutdown(); return 0; }
            _ => {}
        }
    }
    unsafe { DefWindowProcW(h, m, w, l) }
}

unsafe fn menu(h: HWND, core: &Arc<Core>) {
    let on = core.live.read().unwrap().gaming;
    unsafe {
        let m = CreatePopupMenu();
        for (i, t) in [(1, "Open Vanta"), (2, if on { "Turn gaming mode off" } else { "Turn gaming mode on" }), (3, "Save replay"), (4, "Quit")] { AppendMenuW(m, MF_STRING, i, win::wide(t).as_ptr()); }
        let mut p = POINT { x: 0, y: 0 };
        GetCursorPos(&mut p);
        SetForegroundWindow(h);
        let r = TrackPopupMenu(m, TPM_RETURNCMD | TPM_NONOTIFY, p.x, p.y, 0, h, std::ptr::null());
        DestroyMenu(m);
        match r { 1 => core.run(Cmd::ShowUi), 2 => core.run(Cmd::Gaming { on: !on }), 3 => core.run(Cmd::SaveReplay), 4 => core.run(Cmd::Quit), _ => {} }
    }
}

/// Registers the hotkeys if they changed since `last`. A default key that another program
/// holds moves to a free one. A key the user chose stays, and Settings shows the clash.
fn hotkeys(core: &Core, last: &mut Option<[String; 6]>) {
    let mut c = core.config();
    let keys = |c: &Config| [c.key_overlay.clone(), c.key_replay.clone(), c.key_help.clone(), c.key_bench.clone(), c.key_tune.clone(), c.key_learn.clone()];
    let mut now = keys(&c);
    if last.as_ref() == Some(&now) { return; }
    let set = |i: usize, k: &str| win::parse_hotkey(k).is_none_or(|(m, v)| unsafe { RegisterHotKey(null_mut(), i as i32 + 1, m, v) != 0 });
    for i in 0..6 { unsafe { UnregisterHotKey(null_mut(), i + 1) }; }
    let mut taken = vec![];
    let mut moved = false;
    for (i, d) in keys(&Config::default()).iter().enumerate() {
        if set(i, &now[i]) { continue; }
        let free = (now[i] == *d).then(|| ["Ctrl+Alt", "Ctrl+Shift", "Alt+Shift"].iter().map(|m| format!("{m}+{}", d.rsplit('+').next().unwrap_or_default())).find(|k| !now.contains(k) && set(i, k))).flatten();
        match free { Some(k) => { now[i] = k; moved = true; } None => taken.push(now[i].clone()) }
    }
    core.live.write().unwrap().taken = taken;
    *last = Some(now.clone());
    if moved { [c.key_overlay, c.key_replay, c.key_help, c.key_bench, c.key_tune, c.key_learn] = now; core.set_config(c); }
}

/// The data folder is part of the name so that a test copy can run beside the real one.
fn name() -> Vec<u16> { win::wide(&format!("Local\\Vanta:{}", crate::config::data_dir().to_string_lossy().replace('\\', "/"))) }
/// A background part is running for this profile.
pub fn running() -> bool {
    unsafe { let h = OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, name().as_ptr()); if h.is_null() { false } else { CloseHandle(h); true } }
}

pub fn run(background: bool) {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let only = CreateMutexW(null_mut(), 1, name().as_ptr());
        if GetLastError() == ERROR_ALREADY_EXISTS { if !background { spawn_self("--ui"); } return; }

        let core = Core::new(GetCurrentThreadId());
        if server::local(core.clone()).is_err() { return; }
        CORE.with(|c| *c.borrow_mut() = Some(core.clone()));
        core.start_threads();

        let class = win::wide("VantaTray");
        let mut wc: WNDCLASSW = std::mem::zeroed();
        wc.lpfnWndProc = Some(proc);
        wc.hInstance = GetModuleHandleW(std::ptr::null());
        wc.lpszClassName = class.as_ptr();
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(0, class.as_ptr(), class.as_ptr(), 0, 0, 0, 0, 0, null_mut(), null_mut(), wc.hInstance, null_mut());
        let mut n: NOTIFYICONDATAW = std::mem::zeroed();
        n.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        n.hWnd = hwnd;
        n.uID = 1;
        n.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        n.uCallbackMessage = TRAY;
        n.hIcon = icon();
        for (d, s) in n.szTip.iter_mut().zip(win::wide("Vanta")) { *d = s; }
        Shell_NotifyIconW(NIM_ADD, &n);
        let restarted = RegisterWindowMessageW(win::wide("TaskbarCreated").as_ptr());

        let mut keys = None;
        hotkeys(&core, &mut keys);
        let mut overlay = Overlay::new();
        let (mut own, mut wanted): (Vec<&'static str>, Vec<&'static str>) = (vec![], vec![]);
        let mut phone = None;
        let sync_phone = |core: &Arc<Core>, phone: &mut Option<(u16, Arc<tiny_http::Server>)>| {
            let c = core.config();
            let want = c.phone.then_some(c.phone_port);
            if phone.as_ref().map(|p| p.0) == want { return; }
            if let Some((_, s)) = phone.take() { s.unblock(); s.unblock(); }
            if let Some(p) = want { match server::phone(core.clone(), p) { Ok(s) => *phone = Some((p, s)), Err(e) => core.notify(e) } }
        };
        sync_phone(&core, &mut phone);
        SetTimer(null_mut(), 0, 500, None);
        if !background { spawn_self("--ui"); }

        let mut m: MSG = std::mem::zeroed();
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            match m.message {
                WM_TIMER | MSG_FLASH if m.hwnd.is_null() => if let Some(o) = &mut overlay {
                    let (v, note) = (core.overlay_visible(), core.flash());
                    // The keys on the card belong to Vanta only while the card is there.
                    let mut card = core.card(&own);
                    let now: Vec<_> = card.iter().flat_map(|c| c.more.iter().map(|k| k.0)).collect();
                    let set = core.config();
                    if now != wanted {
                        use crate::tuner::{BACK, HIDE, LEARN, key_of};
                        let id = |k: &str| match k { HIDE => 16, BACK => 18, _ => 17 };
                        for k in own.drain(..).filter(|k| *k != LEARN) { UnregisterHotKey(null_mut(), id(k)); }
                        own = now.iter().copied().filter(|k| win::parse_hotkey(key_of(&set, k)).is_some_and(|(m, v)| if *k == LEARN { !core.live.read().unwrap().taken.contains(&set.key_learn) } else { RegisterHotKey(null_mut(), id(k), m, v) != 0 })).collect();
                        wanted = now;
                        card = core.card(&own);
                    }
                    if !v && note.is_none() && card.is_none() && !o.busy() { continue; }
                    let (c, l) = (core.cfg.read().unwrap().clone(), core.live.read().unwrap().clone());
                    o.update(&c, &l, v, note, card);
                },
                WM_HOTKEY => core.run(match m.wParam { 1 => Cmd::Overlay, 2 => Cmd::SaveReplay, 3 => Cmd::Help, 4 => Cmd::Bench, 6 => Cmd::TuneLearn, 16 => Cmd::TuneHide, 17 => Cmd::TuneSwap, 18 => Cmd::TuneOld, _ => Cmd::TuneKey }),
                MSG_CONFIG if m.hwnd.is_null() => {
                    // The keys on the card may have changed as well.
                    for i in 16..19 { UnregisterHotKey(null_mut(), i); }
                    own.clear();
                    wanted.clear();
                    hotkeys(&core, &mut keys); sync_phone(&core, &mut phone); }
                MSG_QUIT if m.hwnd.is_null() => break,
                x => { if x == restarted { Shell_NotifyIconW(NIM_ADD, &n); } TranslateMessage(&m); DispatchMessageW(&m); }
            }
        }
        Shell_NotifyIconW(NIM_DELETE, &n);
        drop(overlay);
        let _ = std::fs::remove_file(crate::config::data_dir().join("runtime.json"));
        // Reopened apps are still being put away. Let go of what a new Vanta needs, then finish that.
        if let Some((_, s)) = phone.take() { s.unblock(); s.unblock(); }
        for i in 1..=8 { UnregisterHotKey(null_mut(), i); }
        CloseHandle(only);
        let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while crate::gaming::settling() && std::time::Instant::now() < end { std::thread::sleep(std::time::Duration::from_millis(200)); }
        // Worker threads never end by themselves.
        std::process::exit(0);
    }
}
