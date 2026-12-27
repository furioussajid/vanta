//! Play time from an Epic account. The user signs in on Epic's own page; Vanta never sees the password.
//! It keeps one renewable pass, encrypted for this Windows user, and only asks for play times with it.
use crate::{assistant::agent, config, history::now, win};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::HashMap, fs, sync::Mutex};

/// The public name and code of Epic's own launcher, the same ones Playnite and Heroic use.
const CLIENT: &str = "34a02cf8f4414e29b15921876da36f9a";
const BASIC: &str = "basic MzRhMDJjZjhmNDQxNGUyOWIxNTkyMTg3NmRhMzZmOWE6ZGFhZmJjY2M3Mzc3NDUwMzlkZmZlNTNkOTRmYzc2Y2Y=";
const TOKEN: &str = "https://account-public-service-prod03.ol.epicgames.com/account/api/oauth/token";
const PASS: &str = "epic.json";
pub const TIMES: &str = "epic_times.json";

#[derive(Serialize, Deserialize)]
struct Pass { account: String, renew: String }
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Times { pub at: i64, /// Seconds played by Epic's name for the game.
    pub all: HashMap<String, u64>, /// Epic wants a new sign-in.
    pub expired: bool }

pub fn signed_in() -> bool { config::data_dir().join(PASS).is_file() }
pub fn sign_out() { for f in [PASS, TIMES] { let _ = fs::remove_file(config::data_dir().join(f)); } }
pub fn times() -> Times { config::load(TIMES).unwrap_or_default() }

enum Fail { /// Epic said no.
    Refused, /// Not reachable: try later.
    Away }
fn token(form: &str) -> Result<Value, Fail> {
    let mut r = agent(20).post(TOKEN).header("Authorization", BASIC).header("Content-Type", "application/x-www-form-urlencoded").send(form).map_err(|_| Fail::Away)?;
    match r.status().as_u16() { 200 => r.body_mut().read_json().map_err(|_| Fail::Away), 400..=403 => Err(Fail::Refused), _ => Err(Fail::Away) }
}
/// Saves the new pass and fetches the play times with it.
fn use_token(v: &Value) -> Result<(), Fail> {
    let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
    let (access, account, renew) = (s("access_token"), s("account_id"), s("refresh_token"));
    if access.is_empty() || renew.is_empty() || !account.chars().all(|c| c.is_ascii_alphanumeric()) { return Err(Fail::Refused); }
    config::save(PASS, &Pass { account: account.clone(), renew: win::encrypt(&renew) }).map_err(|_| Fail::Away)?;
    let url = format!("https://library-service.live.use1a.on.epicgames.com/library/api/public/playtime/account/{account}/all");
    let mut r = agent(20).get(&url).header("Authorization", &format!("bearer {access}")).call().map_err(|_| Fail::Away)?;
    if r.status() != 200 { return Err(Fail::Away); }
    let _ = config::save(TIMES, &Times { at: now(), all: read(&r.body_mut().read_json().map_err(|_| Fail::Away)?), expired: false });
    Ok(())
}
fn read(v: &Value) -> HashMap<String, u64> { v.as_array().into_iter().flatten().filter_map(|x| Some((x["artifactId"].as_str()?.to_string(), x["totalTime"].as_u64()?))).collect() }

/// Asks Epic again when the last answer is older than 15 minutes.
pub fn update() {
    static ONE: Mutex<()> = Mutex::new(());
    let Ok(_one) = ONE.try_lock() else { return };
    let mut t = times();
    if t.expired || now() - t.at < 900 { return; }
    let Some(p) = config::load::<Pass>(PASS) else { return };
    let r = match win::decrypt(&p.renew) { Some(k) => token(&format!("grant_type=refresh_token&refresh_token={k}&token_type=eg1")).and_then(|v| use_token(&v)), None => Err(Fail::Refused) };
    // The times known so far stay in both cases.
    if let Err(Fail::Refused) = r { t.expired = true; let _ = config::save(TIMES, &t); }
}

/// The page Epic shows after signing in is a small piece of data with a one-time code.
fn code(text: &str) -> Option<String> {
    let v: Value = serde_json::from_str(text.trim()).ok()?;
    v["authorizationCode"].as_str().filter(|c| c.len() >= 16 && c.chars().all(|c| c.is_ascii_alphanumeric())).map(String::from)
}

/// Its own small window, in its own process.
pub fn sign_in() {
    use tao::{dpi::LogicalSize, event::{Event, WindowEvent}, event_loop::{ControlFlow, EventLoopBuilder}, platform::run_return::EventLoopExtRunReturn, window::WindowBuilder};
    let title = "Sign in to Epic Games";
    if let Some(h) = win::own_window(title) { unsafe { windows_sys::Win32::UI::WindowsAndMessaging::SetForegroundWindow(h); } return; }
    let done = format!("https://www.epicgames.com/id/api/redirect?clientId={CLIENT}&responseType=code");
    let start = format!("https://www.epicgames.com/id/login?redirectUrl={}", crate::core::encode(&done));
    let mut el = EventLoopBuilder::<String>::with_user_event().build();
    let Ok(window) = WindowBuilder::new().with_title(title).with_visible(std::env::var_os("VANTA_SNAP").is_none()).with_inner_size(LogicalSize::new(580.0, 760.0)).build(&el) else { return };
    let mut ctx = wry::WebContext::new(Some(config::data_dir().join("webview")));
    let proxy = el.create_proxy();
    let ours = |u: &str| u.starts_with("https://www.epicgames.com/id/api/redirect");
    let view = wry::WebViewBuilder::new_with_web_context(&mut ctx).with_url(&start)
        .with_user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) EpicGamesLauncher")
        .with_initialization_script("if (location.host === 'www.epicgames.com' && location.pathname === '/id/api/redirect') addEventListener('DOMContentLoaded', () => window.ipc.postMessage(document.body.innerText));")
        .with_ipc_handler(move |r| if ours(&r.uri().to_string()) { let _ = proxy.send_event(r.into_body()); })
        .build(&window);
    let Ok(_view) = view else { return };
    el.run_return(|e, _, flow| {
        *flow = ControlFlow::Wait;
        match e {
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => *flow = ControlFlow::Exit,
            Event::UserEvent(m) => if let Some(c) = code(&m) {
                window.set_visible(false);
                let _ = fs::remove_file(config::data_dir().join(TIMES));
                let _ = token(&format!("grant_type=authorization_code&code={c}&token_type=eg1")).and_then(|v| use_token(&v));
                *flow = ControlFlow::Exit;
            },
            _ => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_epics_answers() {
        assert_eq!(code(r#"{"redirectUrl":"https://localhost/launcher/authorized?code=0123456789abcdef0123","authorizationCode":"0123456789abcdef0123","sid":null}"#).as_deref(), Some("0123456789abcdef0123"));
        assert_eq!(code(r#"{"authorizationCode":null}"#), None);
        assert_eq!(code(r#"{"authorizationCode":"a&b=0123456789abcdef"}"#), None);
        let v = serde_json::json!([{ "accountId": "x", "artifactId": "Fortnite", "totalTime": 108_000 }, { "artifactId": "y" }]);
        assert_eq!(read(&v), HashMap::from([("Fortnite".to_string(), 108_000)]));
    }
    /// Needs internet: Epic must know the address and refuse a made-up pass.
    #[test]
    #[ignore]
    fn epic_refuses_a_wrong_pass() { assert!(matches!(token("grant_type=refresh_token&refresh_token=wrong&token_type=eg1"), Err(Fail::Refused))); }
}
