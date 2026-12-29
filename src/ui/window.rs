//! The window itself: takes input, runs the pages, and hands Windows a finished picture the way
//! ordinary desktop programs do. OpenGL and other graphics card windows flickered on real PCs.
use super::raster::{Area, Painter, changed, within};
use egui::{Context, RawInput, TexturesDelta, Ui, ViewportBuilder, ViewportCommand, ViewportEvent, ViewportId, ViewportInfo, epaint::ClippedShape};
use egui_winit::{ActionRequested, State};
use std::{ptr::null_mut, time::{Duration, Instant}};
use windows_sys::Win32::{Foundation::HWND, Graphics::{Dwm::DwmFlush, Gdi::*}};
use winit::{application::ApplicationHandler, event::WindowEvent, event_loop::{ActiveEventLoop, ControlFlow, EventLoop}, raw_window_handle::{HasWindowHandle, RawWindowHandle}, window::{Window, WindowId}};

pub trait Pages { fn ui(&mut self, ui: &mut Ui); }

/// A picture in memory that Windows can copy to the screen.
struct Canvas { dc: HDC, bmp: HBITMAP, old: HGDIOBJ, bits: *mut u32, w: i32, h: i32 }
impl Canvas {
    fn new(w: i32, h: i32) -> Option<Self> {
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            let mut bi: BITMAPINFO = std::mem::zeroed();
            bi.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..std::mem::zeroed() };
            let mut bits = null_mut();
            let bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if bmp.is_null() { DeleteDC(dc); return None; }
            Some(Self { old: SelectObject(dc, bmp), dc, bmp, bits: bits as *mut u32, w, h })
        }
    }
    fn pixels(&mut self) -> &mut [u32] { unsafe { GdiFlush(); std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize) } }
    fn show(&self, h: HWND, a: Area) { unsafe { let dc = GetDC(h); BitBlt(dc, a.l, a.t, a.r - a.l, a.b - a.t, self.dc, a.l, a.t, SRCCOPY); ReleaseDC(h, dc); } }
}
impl Drop for Canvas { fn drop(&mut self) { unsafe { SelectObject(self.dc, self.old); DeleteObject(self.bmp); DeleteDC(self.dc); } } }

struct Open { window: Window, hwnd: HWND, state: State, info: ViewportInfo, canvas: Option<Canvas>, shown: Option<(Vec<ClippedShape>, f32)>, actions: Vec<ActionRequested>, visible: bool }
type Start<P> = Box<dyn FnOnce(&Context) -> P>;
struct Runner<P> { ctx: Context, builder: ViewportBuilder, start: Option<Start<P>>, pages: Option<P>, open: Option<Open>, painter: Painter, deltas: TexturesDelta, next: Option<Instant>, last: Instant, gap: Duration, /// Time between two refreshes of the screen.
    tick: Duration, /// For tests: the window stays hidden and its picture goes to this file.
    snap: Option<std::ffi::OsString>, unsaved: bool, saved: Instant, /// For tests: what each picture cost.
    cost: Vec<[f32; 3]> }

/// Opens the window and returns when it is closed.
pub fn run<P: Pages>(builder: ViewportBuilder, start: impl FnOnce(&Context) -> P + 'static) {
    let Ok(el) = EventLoop::<Instant>::with_user_event().build() else { return };
    let ctx = Context::default();
    let proxy = el.create_proxy();
    ctx.set_request_repaint_callback(move |i| if let Some(t) = Instant::now().checked_add(i.delay) { let _ = proxy.send_event(t); });
    let _ = el.run_app(&mut Runner { ctx, builder, start: Some(Box::new(start)), pages: None, open: None, painter: Painter::default(), deltas: TexturesDelta::default(), next: None, last: Instant::now(), gap: Duration::from_millis(8), tick: Duration::from_millis(16), snap: std::env::var_os("VANTA_SNAP"), unsaved: false, saved: Instant::now(), cost: vec![] });
}

impl<P: Pages> Runner<P> {
    fn frame(&mut self, el: &ActiveEventLoop) {
        let (Some(o), Some(pages)) = (&mut self.open, &mut self.pages) else { return };
        self.next = None;
        let begun = Instant::now();
        let mut waited = Duration::ZERO;
        egui_winit::update_viewport_info(&mut o.info, &self.ctx, &o.window, false);
        let mut input: RawInput = o.state.take_egui_input(&o.window);
        // A hidden window gets no keys from Windows, so tests leave their text in a file.
        if let Some(mut f) = self.snap.clone() { f.push(".type"); if let Ok(t) = std::fs::read_to_string(&f) { let _ = std::fs::remove_file(&f); input.events.push(egui::Event::Text(t)); } }
        if self.snap.is_some() { input.focused = true; }
        input.viewports.insert(ViewportId::ROOT, o.info.clone());
        let closing = o.info.events.contains(&ViewportEvent::Close);
        o.info.events.clear();
        let mut out = self.ctx.run_ui(input, |ui| pages.ui(ui));
        o.state.handle_platform_output_with_event_loop(&o.window, el, out.platform_output);
        let commands = out.viewport_output.remove(&ViewportId::ROOT).map(|v| v.commands).unwrap_or_default();
        let stay = commands.contains(&ViewportCommand::CancelClose);
        egui_winit::process_viewport_commands(&self.ctx, &mut o.info, commands, &o.window, &mut o.actions);
        for a in o.actions.drain(..) {
            use egui::Event::*;
            let e = match a {
                ActionRequested::Copy => Copy,
                ActionRequested::Cut => Cut,
                ActionRequested::Paste => match o.state.clipboard_text().map(|t| t.replace("\r\n", "\n")).filter(|t| !t.is_empty()) { Some(t) => Paste(t), None => continue },
                _ => continue,
            };
            o.state.egui_input_mut().events.push(e);
            self.ctx.request_repaint();
        }
        self.deltas.append(std::mem::take(&mut out.textures_delta));

        let laid = begun.elapsed();
        let mut drawn = 0.0;
        let size = o.window.inner_size();
        let (w, h) = (size.width as i32, size.height as i32);
        if w > 0 && h > 0 && o.window.is_minimized() != Some(true) {
            let pics = self.painter.update(&self.deltas);
            // Letters live in the first picture, and they are everywhere.
            let mut all = pics.contains(&egui::TextureId::default());
            if o.canvas.as_ref().is_none_or(|c| (c.w, c.h) != (w, h)) { o.canvas = Canvas::new(w, h); all = true; }
            let scale = out.pixels_per_point;
            let whole = Area { l: 0, t: 0, r: w, b: h };
            let dirty = match &o.shown { Some((s, k)) if !all && *k == scale => changed(s, &out.shapes, &pics, scale, w, h), _ => Some(whole) };
            if let (Some(c), Some(a)) = (&mut o.canvas, dirty) {
                drawn = ((a.r - a.l) * (a.b - a.t)) as f32 / (w * h) as f32;
                o.shown = Some((out.shapes.clone(), scale));
                let list = self.ctx.tessellate(if a == whole { out.shapes } else { within(out.shapes, a, scale) }, scale);
                self.painter.paint(c.pixels(), w as usize, scale, &list, a);
                // Right after the screen was refreshed, so a half-copied picture is never seen.
                if o.visible { let t = Instant::now(); unsafe { DwmFlush() }; waited = t.elapsed(); }
                c.show(o.hwnd, a);
                self.unsaved = self.snap.is_some();
            }
            if let Some(f) = &self.snap {
                self.cost.push([laid.as_secs_f32() * 1e3, begun.elapsed().as_secs_f32() * 1e3, drawn]);
                if self.cost.len() >= 5 { let mut f = f.clone(); f.push(".cost"); if let Ok(mut f) = std::fs::OpenOptions::new().append(true).open(f) { use std::io::Write; for c in &self.cost { let _ = writeln!(f, "{:.2} {:.2} {:.3}", c[0], c[1], c[2]); } } self.cost.clear(); }
            }
            // Four times a second at most, so saving does not count as work of the window.
            if self.unsaved && let (Some(f), Some(c)) = (&self.snap, &mut o.canvas) {
                if self.saved.elapsed() > Duration::from_millis(250) {
                    let mut b = [w as u32, h as u32].map(u32::to_le_bytes).concat();
                    b.extend(c.pixels().iter().flat_map(|p| p.to_le_bytes()));
                    let _ = std::fs::write(f, b);
                    (self.unsaved, self.saved) = (false, Instant::now());
                } else { self.ctx.request_repaint_after(Duration::from_millis(100)); }
            }
            self.painter.free(&self.deltas);
            self.deltas.clear();
            // Shown only once it has something to show.
            if !o.visible && self.snap.is_none() { o.visible = true; o.window.set_visible(true); if let Some(c) = &o.canvas { c.show(o.hwnd, whole); } o.window.focus_window(); }
        }
        self.last = Instant::now();
        // A large window or a busy processor gets fewer pictures instead of more load.
        // Nor are there more of them than the screen can show. One that waited for the screen ends right at a refresh,
        // so the next begins early enough to be ready for the one after.
        let work = begun.elapsed().saturating_sub(waited);
        let next = self.tick.saturating_sub(work + if waited.is_zero() { Duration::ZERO } else { Duration::from_millis(3) });
        self.gap = next.max(work * 2).clamp(Duration::from_millis(3), Duration::from_millis(33));
        if closing && !stay { el.exit(); } else if o.info.events.contains(&ViewportEvent::Close) { self.next = Some(self.last); } // Windows never repaints a minimized window, so no redraw is asked for.
    }
}

impl<P: Pages> ApplicationHandler<Instant> for Runner<P> {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.open.is_some() { return; }
        let Ok(window) = egui_winit::create_window(&self.ctx, el, &self.builder.clone().with_visible(false)) else { return el.exit() };
        let Ok(RawWindowHandle::Win32(raw)) = window.window_handle().map(|h| h.as_raw()) else { return el.exit() };
        // In the middle, so no part of it opens below the screen.
        if let Some(m) = window.current_monitor() {
            let (s, w, p) = (m.size(), window.outer_size(), m.position());
            window.set_outer_position(winit::dpi::PhysicalPosition::new(p.x + (s.width as i32 - w.width as i32).max(0) / 2, p.y + (s.height as i32 - w.height as i32).max(0) / 2));
        }
        let state = State::new(self.ctx.clone(), ViewportId::ROOT, el, Some(window.scale_factor() as f32), window.theme(), Some(8192));
        let mut info = ViewportInfo::default();
        egui_winit::update_viewport_info(&mut info, &self.ctx, &window, true);
        self.tick = Duration::from_secs_f32(1.0 / Some(crate::win::screen_hz(0)).filter(|h| *h >= 30.0).unwrap_or(60.0).min(240.0));
        self.open = Some(Open { hwnd: raw.hwnd.get() as HWND, window, state, info, canvas: None, shown: None, actions: vec![], visible: false });
        self.pages = self.start.take().map(|f| f(&self.ctx));
        self.frame(el);
    }
    fn user_event(&mut self, _: &ActiveEventLoop, at: Instant) { self.next = Some(self.next.map_or(at, |n| n.min(at))); }
    fn window_event(&mut self, el: &ActiveEventLoop, _: WindowId, e: WindowEvent) {
        let Some(o) = &mut self.open else { return };
        // The real pointer is never over a hidden window.
        if self.snap.is_some() && matches!(e, WindowEvent::CursorLeft { .. }) { return; }
        match &e {
            WindowEvent::RedrawRequested => {
                // Windows may have lost a part of the picture, so the whole of it goes back first.
                if let Some(c) = o.canvas.as_ref().filter(|_| o.visible) { c.show(o.hwnd, Area { l: 0, t: 0, r: c.w, b: c.h }); }
                return self.frame(el);
            }
            WindowEvent::CloseRequested => o.info.events.push(ViewportEvent::Close),
            _ => {}
        }
        let r = o.state.on_window_event(&o.window, &e);
        match e {
            // Drawn at once, or the new part of the window stays empty while it is dragged.
            WindowEvent::Resized(_) => self.frame(el),
            WindowEvent::CloseRequested => self.frame(el),
            _ => if r.repaint { self.next = Some(Instant::now()); },
        }
    }
    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        let Some(at) = self.next else { return el.set_control_flow(ControlFlow::Wait) };
        // Never faster than the screen, also when a frame changes nothing.
        let at = at.max(self.last + self.gap);
        if at <= Instant::now() { self.frame(el); }
        el.set_control_flow(self.next.map_or(ControlFlow::Wait, |n| ControlFlow::WaitUntil(n.max(self.last + self.gap))));
    }
}
