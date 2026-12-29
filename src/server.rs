//! Two small web servers. The local one gives our own windows full control.
//! The phone one is off by default and accepts only a short list of commands.
use crate::{analysis, assistant, core::{Cmd, Core}, gaming, network, replay};
use serde_json::{Value, json};
use std::{net::{IpAddr, UdpSocket}, sync::Arc, thread};
use tiny_http::{Header, Method, Request, Response, Server};

const PHONE: &str = include_str!("../web/phone.html");
const PANEL: &str = include_str!("../web/panel.html");

fn head(k: &str, v: &str) -> Header { Header::from_bytes(k, v).unwrap() }
fn reply(r: Request, code: u16, kind: &str, body: Vec<u8>) {
    let _ = r.respond(Response::from_data(body).with_status_code(code).with_header(head("Content-Type", kind)).with_header(head("Cache-Control", "no-store"))
        .with_header(head("X-Content-Type-Options", "nosniff")).with_header(head("X-Frame-Options", "DENY")).with_header(head("Referrer-Policy", "no-referrer")));
}
fn send(r: Request, v: &impl serde::Serialize) { reply(r, 200, "application/json", serde_json::to_vec(v).unwrap_or_default()) }

fn authorized(r: &Request, token: &str) -> bool {
    let given = r.headers().iter().find(|h| h.field.equiv("X-Vanta")).map(|h| h.value.as_str()).unwrap_or("");
    // Compare every byte so timing reveals nothing.
    token.len() >= 32 && given.len() == token.len() && given.bytes().zip(token.bytes()).fold(0, |a, (x, y)| a | (x ^ y)) == 0
}
fn body(r: &mut Request) -> Value {
    let mut b = vec![];
    let _ = std::io::Read::read_to_end(&mut std::io::Read::take(r.as_reader(), 256 * 1024), &mut b);
    serde_json::from_slice(&b).unwrap_or(Value::Null)
}

fn ask(core: Arc<Core>, r: Request, b: Value) {
    thread::spawn(move || {
        let game = core.live.read().unwrap().game.clone().or_else(|| b["game"].as_str().map(|g| g.chars().take(100).collect()));
        let shot = if b["screenshot"] == true { core.shot.lock().unwrap().clone() } else { None };
        let q: String = b["question"].as_str().unwrap_or_default().chars().take(2000).collect();
        let v = match assistant::ask(&core.config(), game.as_deref(), &q, shot.as_deref()) { Ok(a) => json!({ "answer": a }), Err(e) => json!({ "error": e }) };
        send(r, &v);
    });
}

pub fn local(core: Arc<Core>) -> std::io::Result<()> {
    let s = Server::http("127.0.0.1:0").map_err(std::io::Error::other)?;
    let port = s.server_addr().to_ip().map_or(0, |a| a.port());
    core.port.store(port as u32, std::sync::atomic::Ordering::Relaxed);
    crate::config::save("runtime.json", &json!({ "port": port, "token": core.token }))?;
    thread::spawn(move || for mut r in s.incoming_requests() {
        let url = r.url().split('?').next().unwrap_or("").to_string();
        if url == "/panel" { reply(r, 200, "text/html; charset=utf-8", PANEL.into()); continue; }
        if !authorized(&r, &core.token) { reply(r, 401, "text/plain", b"no".to_vec()); continue; }
        match (r.method().clone(), url.as_str()) {
            (Method::Get, "/api/state") => { if !r.url().ends_with("?minimized") { core.touch(); } let l = core.live.read().unwrap().clone(); send(r, &l); }
            (Method::Get, "/api/config") => send(r, &core.config()),
            (Method::Get, "/api/games") => { let g = core.games.read().unwrap().clone(); send(r, &g); }
            (Method::Get, "/api/reports") => send(r, &analysis::load_reports()),
            (Method::Get, "/api/clips") => send(r, &replay::clips(&core.config().clips_dir)),
            (Method::Get, "/api/apps") => send(r, &gaming::running_apps()),
            (Method::Get, "/api/services") => send(r, &crate::helper::services()),
            (Method::Get, "/api/shot") => { let s = core.shot.lock().unwrap().clone().unwrap_or_default(); reply(r, 200, "image/jpeg", s); }
            (Method::Get, "/api/help") => { let c = core.config(); let g = core.live.read().unwrap().game.clone();
                send(r, &json!({ "game": g, "accent": c.accent, "theme": c.theme, "key": !c.gemini_key.is_empty(), "shot": core.shot.lock().unwrap().is_some(), "hints": c.hints_only })); }
            (Method::Get, "/api/tune-question") => reply(r, 200, "text/plain; charset=utf-8", core.tune_question().unwrap_or_default().into()),
            (Method::Get, "/api/phone") => { let c = core.config(); send(r, &json!({ "url": lan_ip().map(|ip| format!("http://{ip}:{}/#{}", c.phone_port, c.phone_token)) })); }
            (Method::Post, "/api/config") => match serde_json::from_value(body(&mut r)) { Ok(c) => { core.set_config(c); send(r, &json!({})); } Err(_) => reply(r, 400, "text/plain", b"bad config".to_vec()) },
            (Method::Post, "/api/cmd") => match serde_json::from_value::<Cmd>(body(&mut r)) { Ok(c) => { core.run(c); send(r, &json!({})); } Err(_) => reply(r, 400, "text/plain", b"bad command".to_vec()) },
            (Method::Post, "/api/ask") => { let b = body(&mut r); ask(core.clone(), r, b); }
            _ => reply(r, 404, "text/plain", b"not found".to_vec()),
        }
    });
    Ok(())
}

/// What a paired phone may do. Settings, deletion and arbitrary programs are not on it.
fn phone_allows(c: &Cmd) -> bool {
    matches!(c, Cmd::Gaming { .. } | Cmd::Launch { .. } | Cmd::SaveReplay | Cmd::Bench | Cmd::Overlay | Cmd::Pinned { .. } | Cmd::OpenUrl { .. } | Cmd::Search { .. }
        | Cmd::Media { .. } | Cmd::Mouse { .. } | Cmd::Click { .. } | Cmd::Scroll { .. } | Cmd::Type { .. } | Cmd::Key { .. })
}

pub fn phone(core: Arc<Core>, port: u16) -> Result<Arc<Server>, String> {
    let s = Arc::new(Server::http((std::env::var("VANTA_PHONE_BIND").unwrap_or("0.0.0.0".into()).as_str(), port)).map_err(|e| format!("Phone control could not use port {port}: {e}"))?);
    for _ in 0..2 {
        let (s, core) = (s.clone(), core.clone());
        thread::spawn(move || for mut r in s.incoming_requests() {
            let near = r.remote_addr().is_some_and(|a| match a.ip() { IpAddr::V4(i) => i.is_private() || i.is_loopback() || i.is_link_local(), IpAddr::V6(_) => false });
            if !near { reply(r, 403, "text/plain", b"home network only".to_vec()); continue; }
            let url = r.url().split('?').next().unwrap_or("").to_string();
            if url == "/" { reply(r, 200, "text/html; charset=utf-8", PHONE.into()); continue; }
            if !authorized(&r, &core.config().phone_token) { reply(r, 401, "text/plain", b"scan the code again".to_vec()); continue; }
            match (r.method().clone(), url.as_str()) {
                (Method::Get, "/api/state") => { core.touch(); let l = core.live.read().unwrap().clone(); send(r, &l); }
                (Method::Get, "/api/setup") => {
                    let c = core.config();
                    let games: Vec<_> = core.games.read().unwrap().iter().map(|g| json!({ "id": g.id, "name": g.name })).collect();
                    send(r, &json!({ "games": games, "pinned": c.pinned.iter().map(|p| &p.name).collect::<Vec<_>>(), "accent": c.accent, "theme": c.theme, "ai": !c.gemini_key.is_empty() }));
                }
                (Method::Post, "/api/cmd") => match serde_json::from_value::<Cmd>(body(&mut r)) {
                    Ok(c) if phone_allows(&c) => { core.run(c); send(r, &json!({})); }
                    _ => reply(r, 403, "text/plain", b"not allowed".to_vec()),
                },
                (Method::Post, "/api/ask") => { let b = body(&mut r); ask(core.clone(), r, json!({ "question": b["question"] })); }
                _ => reply(r, 404, "text/plain", b"not found".to_vec()),
            }
        });
    }
    Ok(s)
}

/// This PC's address on the home network, even while a VPN is on.
pub fn lan_ip() -> Option<IpAddr> {
    let s = UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect((network::router().0?, 9)).ok()?;
    s.local_addr().ok().map(|a| a.ip())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn phone_cannot_change_settings_or_delete() {
        for c in [Cmd::DeleteClip { path: "x".into() }, Cmd::SetKey { key: "x".into() }, Cmd::Quit, Cmd::Update, Cmd::UpdateCheck, Cmd::Setup, Cmd::NewPhoneCode, Cmd::DeleteReport { id: "1".into() }, Cmd::Tune { ai: false }, Cmd::TuneApply, Cmd::TuneBack, Cmd::TuneRestart, Cmd::TuneSwap, Cmd::TuneLearn, Cmd::TuneOld, Cmd::TuneKey, Cmd::TuneUndo { id: "1".into() }, Cmd::TuneAnswer { text: "{}".into() }, Cmd::SetupSave { id: "1".into(), name: "x".into() }, Cmd::SetupUse { id: "1".into(), name: "x".into() }, Cmd::SetupDelete { id: "1".into(), name: "x".into() }, Cmd::SetupFill { id: "1".into() }, Cmd::SetupAsk { id: "1".into(), goal: None, fps: 60.0, wish: "x".into() }, Cmd::SetupApply { id: "1".into(), name: "x".into(), values: vec![], fps: 60.0 }, Cmd::SetupKeep { id: "1".into(), name: "x".into(), values: vec![], fps: 60.0 }, Cmd::SavesCopy { id: "1".into() }, Cmd::SavesBack { id: "1".into(), stamp: "x".into() }] { assert!(!phone_allows(&c), "{c:?}"); }
        assert!(phone_allows(&Cmd::SaveReplay));
    }
}
