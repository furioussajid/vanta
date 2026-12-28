//! The help panel: a slim always-on-top window with AI, ChatGPT and YouTube tabs.
use crate::{config, core::encode, win};
use tao::{dpi::{LogicalSize, PhysicalPosition}, event::{Event, WindowEvent}, event_loop::{ControlFlow, EventLoopBuilder}, platform::run_return::EventLoopExtRunReturn, window::WindowBuilder};
use base64::prelude::*;
use wry::{PageLoadEvent, Rect, WebContext, WebViewBuilder, dpi as wdpi};

const BAR: f64 = 52.0;
/// Esc closes the panel from inside a web page too, unless the page itself used the key.
const ESC: &str = "addEventListener('keydown',e=>{if(e.key==='Escape'&&!e.defaultPrevented&&!document.fullscreenElement)window.ipc.postMessage('close')})";
const ATTACH: &str = include_str!("../web/attach.js");

fn is_chatgpt(url: &str) -> bool { url.starts_with("https://chatgpt.com/") || url == "https://chatgpt.com" }

pub fn run(tune: bool) {
    let title = "Vanta Help";
    unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        // Pressing the hotkey again closes an open panel.
        if let Some(h) = win::own_window(title) { PostMessageW(h, WM_CLOSE, 0, 0); if !tune { return; } for _ in 0..30 { if win::own_window(title).is_none() { break; } std::thread::sleep(std::time::Duration::from_millis(100)); } }
    }
    let Some(rt) = config::load::<serde_json::Value>("runtime.json") else { return };
    let home = format!("http://127.0.0.1:{}/panel", rt["port"]);
    let start = format!("{home}#{}{}", rt["token"].as_str().unwrap_or_default(), if tune { "&tune" } else { "" });
    let answer_url = format!("http://127.0.0.1:{}/api/cmd", rt["port"]);
    let answer_token = rt["token"].as_str().unwrap_or_default().to_string();

    let shot_url = format!("http://127.0.0.1:{}/api/shot", rt["port"]);
    let token = rt["token"].as_str().unwrap_or_default().to_string();
    let question = tune.then(|| crate::assistant::agent(5).get(format!("http://127.0.0.1:{}/api/tune-question", rt["port"])).header("X-Vanta", &token).call().ok()?.body_mut().read_to_string().ok()).flatten().filter(|q| !q.is_empty());
    let shot = move || -> Option<Vec<u8>> { let b = crate::assistant::agent(5).get(&shot_url).header("X-Vanta", &token).call().ok()?.body_mut().read_to_vec().ok()?; (!b.is_empty()).then_some(b) };

    // The hidden test mode shows no windows.
    let hidden = std::env::var_os("VANTA_SNAP").is_some();
    let mut el = EventLoopBuilder::<String>::with_user_event().build();
    let Ok(window) = WindowBuilder::new().with_title(title).with_inner_size(LogicalSize::new(460.0, 700.0)).with_min_inner_size(LogicalSize::new(340.0, 320.0)).with_decorations(false).with_always_on_top(true).with_visible(!hidden).build(&el) else { return };
    if let Some(m) = window.current_monitor() {
        let (s, w) = (m.size(), window.outer_size());
        window.set_outer_position(PhysicalPosition::new(m.position().x + s.width as i32 - w.width as i32 - 24, m.position().y + (s.height as i32 - w.height as i32) / 2));
    }
    if !hidden { window.set_focus(); }
    let mut ctx = WebContext::new(Some(config::data_dir().join("webview")));
    let area = |window: &tao::window::Window, web: bool, bar: bool| {
        let s = window.inner_size().to_logical::<f64>(window.scale_factor());
        let (y, h) = if bar { (0.0, if web { BAR } else { s.height }) } else { (BAR, (s.height - BAR).max(1.0)) };
        Rect { position: wdpi::LogicalPosition::new(0.0, y).into(), size: wdpi::LogicalSize::new(s.width, h).into() }
    };
    let (proxy, page) = (el.create_proxy(), el.create_proxy());
    // Question and screenshot waiting for the ChatGPT page. Kept through signing in.
    let mut waiting: Option<(String, Option<Vec<u8>>)> = None;
    let mut added = false;
    let mut asked = String::new();
    let main = WebViewBuilder::new_with_web_context(&mut ctx).with_url(&start).with_bounds(area(&window, false, true))
        // Only our own page may run in the part that can send commands.
        .with_navigation_handler(move |u| u.starts_with(&home))
        .with_ipc_handler(move |r| { let _ = proxy.send_event(r.into_body()); })
        .build_as_child(&window);
    let Ok(main) = main else { return };
    let mut web: Option<wry::WebView> = None;
    if tune {
        // The copied answer is taken over by itself. Any other text is looked at here and forgotten.
        let (found, mut seen) = (el.create_proxy(), win::clipboard_count());
        std::thread::spawn(move || loop {
            std::thread::sleep(std::time::Duration::from_millis(400));
            let now = win::clipboard_count();
            if now == seen { continue; }
            // Another program may still hold the clipboard, so a failed look is tried again.
            let Some(text) = win::clipboard_text() else { std::thread::sleep(std::time::Duration::from_millis(400)); if win::clipboard_text().is_none() { seen = now; } continue };
            seen = now;
            if crate::tuner::Advice::read(&text).is_ok() && found.send_event(format!("answer {text}")).is_err() { return; }
        });
    }
    if let Some(q) = question { let _ = el.create_proxy().send_event(format!("chatgpt {q}")); }
    let mut showing = false;
    el.run_return(|e, _, flow| {
        *flow = ControlFlow::Wait;
        match e {
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => *flow = ControlFlow::Exit,
            Event::WindowEvent { event: WindowEvent::Resized(_), .. } => {
                let _ = main.set_bounds(area(&window, showing, true));
                if let Some(w) = &web { let _ = w.set_bounds(area(&window, true, false)); }
            }
            // Same question again: go back to the open chat instead of starting over.
            Event::UserEvent(m) if m.starts_with("chatgpt") && m == asked && web.as_ref().is_some_and(|w| w.url().is_ok_and(|u| is_chatgpt(&u))) => {
                showing = true;
                if let Some(w) = &web { let _ = w.set_visible(true); }
                let _ = main.evaluate_script("note('')");
                let _ = main.set_bounds(area(&window, true, true));
            }
            Event::UserEvent(m) if m.starts_with("answer ") => {
                let sent = crate::assistant::agent(5).post(&answer_url).header("X-Vanta", &answer_token).send_json(serde_json::json!({ "cmd": "tune_answer", "text": &m[7..] })).is_ok_and(|r| r.status() == 200);
                if sent { *flow = ControlFlow::Exit; } else { let _ = main.evaluate_script("note('Vanta did not take the answer. Paste it on the Tune page.')"); }
            }
            Event::UserEvent(m) => {
                if m.starts_with("chatgpt") { asked = m.clone(); added = false; }
                let url = match m.split_once(' ') {
                    Some(("youtube", q)) if q.trim().is_empty() => Some("https://www.youtube.com/".into()),
                    Some(("youtube", q)) => Some(format!("https://www.youtube.com/results?search_query={}", encode(q))),
                    Some(("chatgpt", q)) => { waiting = (!q.trim().is_empty()).then(|| (q.trim().to_string(), None)); Some("https://chatgpt.com/".into()) }
                    Some(("chatgpt+shot", q)) => { waiting = Some((q.trim().to_string(), shot())); Some("https://chatgpt.com/".into()) }
                    _ => None,
                };
                match (url, m.as_str()) {
                    (Some(u), _) => {
                        showing = true;
                        match &web {
                            Some(w) => { let _ = w.load_url(&u); let _ = w.set_visible(true); }
                            None => {
                                let (loaded, said) = (page.clone(), page.clone());
                                web = WebViewBuilder::new_with_web_context(&mut ctx).with_url(&u).with_bounds(area(&window, true, false)).with_initialization_script(ESC)
                                    .with_on_page_load_handler(move |e, url| if matches!(e, PageLoadEvent::Finished) { let _ = loaded.send_event(if is_chatgpt(&url) { "loaded" } else { "away" }.into()); })
                                    // Web pages may only close the panel or report how attaching went.
                                    .with_ipc_handler(move |r| if r.body() == "close" || is_chatgpt(&r.uri().to_string()) && matches!(r.body().as_str(), "attach done" | "attach failed") { let _ = said.send_event(r.into_body()); })
                                    .build_as_child(&window).ok();
                            }
                        }
                    }
                    // Signing in leaves chatgpt.com and comes back to an empty box, so add everything again.
                    (_, "away") => added = false,
                    (_, "loaded") => if let (false, Some(w), Some((q, s))) = (added, &web, &waiting) {
                        let s = s.as_ref().map(|b| BASE64_STANDARD.encode(b));
                        let _ = w.evaluate_script(&format!("{}({}, {})", ATTACH.trim_end(), serde_json::json!(q), serde_json::json!(s)));
                    },
                    (_, "attach done") => { added = true; let _ = main.evaluate_script("note('')"); }
                    (_, "attach failed") => if let Some((_, Some(s))) = &waiting {
                        // The page changed or nobody is signed in: leave it one key press away.
                        let ok = win::copy_picture(s);
                        let _ = main.evaluate_script(if ok { "note('Press Ctrl+V to add the screenshot')" } else { "note('Could not add the screenshot')" });
                    },
                    (_, "ask") => { showing = false; if let Some(w) = &web { let _ = w.set_visible(false); } }
                    (_, "close") => *flow = ControlFlow::Exit,
                    (_, "drag") => { let _ = window.drag_window(); }
                    _ => {}
                }
                let _ = main.set_bounds(area(&window, showing, true));
            }
            _ => {}
        }
        // Gone at once, even while the web page still shuts down.
        if *flow == ControlFlow::Exit { window.set_visible(false); }
    });
}
