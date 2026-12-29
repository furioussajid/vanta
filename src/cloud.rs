//! Vanta accounts. Google Firebase checks the e-mail and password and keeps one record per computer:
//! its play times and a copy of its settings. A computer only ever writes its own record, so two
//! computers cannot overwrite each other. The rules in `cloud/firestore.rules` keep users apart.
use crate::{assistant::agent, config::{self, Config, OwnTime}, core::encode, history::{History, Played, log, now}, library::Game, win};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::hash_map::DefaultHasher, fs, hash::{Hash, Hasher}, sync::Mutex};

const ACCOUNT: &str = "account.json";
pub const CACHE: &str = "account_data.json";
const ME: &str = "computer.json";
/// The database takes records up to 1 MB.
const MOST: usize = 850_000;

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Account { pub user: String, pub email: String, pub name: String, /// Encrypted for this Windows user.
    renew: String, pub synced: i64, /// The password was changed elsewhere, or the account is gone.
    pub expired: bool, /// What was sent last.
    sent: u64 }
/// What one computer knows about one game. Minutes from a store cover all computers; sessions are kept apart.
#[derive(Clone, Default, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry { pub id: String, pub name: String, pub store: u32, pub galaxy: u32, pub last: i64, pub typed: Option<OwnTime>, pub cover: String, pub wide: String, pub steam: String }
#[derive(Clone, Default, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Record { pub games: Vec<Entry>, pub sessions: Vec<Played> }
#[derive(Clone, Default, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Computer { pub id: String, pub name: String, pub at: i64, pub record: Record, pub settings: Value }

struct Place { project: String, key: String, auth: String, token: String, db: String }
fn place() -> Option<Place> {
    let v: Value = serde_json::from_str(include_str!("../cloud/project.json")).ok()?;
    let mut p = Place { project: v["project"].as_str()?.into(), key: v["key"].as_str()?.into(), auth: "https://identitytoolkit.googleapis.com".into(), token: "https://securetoken.googleapis.com".into(), db: "https://firestore.googleapis.com".into() };
    // Tests talk to Firebase's own test server on this PC, never to another address.
    if let Ok(t) = std::env::var("VANTA_CLOUD_TEST") && let Some((a, d)) = t.split_once(',').and_then(|(a, d)| Some((a.parse::<u16>().ok()?, d.parse::<u16>().ok()?))) {
        p = Place { project: "demo-vanta".into(), key: "test".into(), auth: format!("http://127.0.0.1:{a}/identitytoolkit.googleapis.com"), token: format!("http://127.0.0.1:{a}/securetoken.googleapis.com"), db: format!("http://127.0.0.1:{d}") };
    }
    (!p.project.is_empty() && !p.key.is_empty()).then_some(p)
}
/// Whether this copy of Vanta has a place to keep accounts.
pub fn ready() -> bool { place().is_some() }
pub fn account() -> Option<Account> { config::load(ACCOUNT) }
pub fn computers() -> Vec<Computer> { config::load(CACHE).unwrap_or_default() }
/// Known only to this Vanta. It stays the same after signing out and in again.
pub fn this_computer() -> String {
    if let Some(s) = config::load::<String>(ME).filter(|s| s.len() >= 16) { return s; }
    let s = win::random_token();
    let _ = config::save(ME, &s);
    s
}
pub fn sign_out() { for f in [ACCOUNT, CACHE] { let _ = fs::remove_file(config::data_dir().join(f)); } }

#[derive(Debug, PartialEq)]
enum Fail { Said(String), Away }
impl Fail {
    fn text(self) -> String {
        let Fail::Said(s) = self else { return "The account service could not be reached. Check your internet and try again.".into() };
        let word = s.split([' ', ':']).next().unwrap_or("");
        match word {
            "EMAIL_EXISTS" => "There already is an account with this e-mail. Sign in instead.",
            "EMAIL_NOT_FOUND" | "INVALID_PASSWORD" | "INVALID_LOGIN_CREDENTIALS" => "The e-mail or password is wrong.",
            "INVALID_EMAIL" | "MISSING_EMAIL" => "This is not a valid e-mail address.",
            "WEAK_PASSWORD" | "PASSWORD_DOES_NOT_MEET_REQUIREMENTS" => "The password is too easy to guess. Use a longer one.",
            "TOO_MANY_ATTEMPTS_TRY_LATER" => "Too many tries. Wait a few minutes.",
            "USER_DISABLED" => "This account was blocked.",
            _ => return format!("The account service refused: {word}"),
        }.into()
    }
}
fn answer(r: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<Value, Fail> {
    let mut r = r.map_err(|_| Fail::Away)?;
    let ok = r.status().is_success();
    let v: Value = r.body_mut().with_config().limit(64 << 20).read_json().unwrap_or(Value::Null);
    if ok { return Ok(v); }
    if r.status().is_server_error() || r.status() == 429 { return Err(Fail::Away); }
    Err(Fail::Said(v["error"]["message"].as_str().or(v["error"]["status"].as_str()).unwrap_or("UNKNOWN").into()))
}
fn auth(p: &Place, what: &str, body: Value) -> Result<Value, Fail> { answer(agent(20).post(format!("{}/v1/accounts:{what}?key={}", p.auth, p.key)).send_json(&body)) }
fn s(v: &Value, k: &str) -> String { v[k].as_str().unwrap_or_default().to_string() }

fn keep(v: &Value, name: String, email: &str) -> Result<(), Fail> {
    let a = Account { user: s(v, "localId"), email: email.into(), name, renew: win::encrypt(&s(v, "refreshToken")), ..Default::default() };
    if a.user.is_empty() || a.renew.is_empty() { return Err(Fail::Away); }
    let _ = fs::remove_file(config::data_dir().join(CACHE));
    config::save(ACCOUNT, &a).map_err(|_| Fail::Away)
}
const OFF: &str = "Accounts are not switched on in this copy of Vanta.";
pub fn sign_up(name: &str, email: &str, password: &str) -> Result<String, String> {
    let p = place().ok_or(OFF)?;
    let (name, email) = (name.trim(), email.trim());
    if name.is_empty() { return Err("Choose a username.".into()); }
    if name.chars().count() > 40 { return Err("The username is too long.".into()); }
    if password.chars().count() < 8 { return Err("Use at least 8 characters for the password.".into()); }
    let v = auth(&p, "signUp", json!({ "email": email, "password": password, "returnSecureToken": true })).map_err(Fail::text)?;
    keep(&v, name.into(), email).map_err(Fail::text)?;
    let _ = auth(&p, "update", json!({ "idToken": v["idToken"], "displayName": name, "returnSecureToken": false }));
    let sent = auth(&p, "sendOobCode", json!({ "requestType": "VERIFY_EMAIL", "idToken": v["idToken"] })).is_ok();
    Ok(if sent { "Your account is ready. Please confirm your address with the link we sent by e-mail." } else { "Your account is ready." }.into())
}
pub fn sign_in(email: &str, password: &str) -> Result<String, String> {
    let p = place().ok_or(OFF)?;
    let v = auth(&p, "signInWithPassword", json!({ "email": email.trim(), "password": password, "returnSecureToken": true })).map_err(Fail::text)?;
    // The answer to a sign-in does not always have the name in it.
    let name = auth(&p, "lookup", json!({ "idToken": v["idToken"] })).map(|u| s(&u["users"][0], "displayName")).unwrap_or_default();
    keep(&v, name, email.trim()).map_err(Fail::text)?;
    Ok("Signed in. Your play times are on their way.".into())
}
pub fn forgot(email: &str) -> Result<String, String> {
    let p = place().ok_or(OFF)?;
    match auth(&p, "sendOobCode", json!({ "requestType": "PASSWORD_RESET", "email": email.trim() })) {
        // Whether an address has an account is nobody else's business.
        Ok(_) => {} Err(Fail::Said(m)) if m.starts_with("EMAIL_NOT_FOUND") => {} Err(e) => return Err(e.text()),
    }
    Ok("If there is an account with this e-mail, a link to choose a new password is on its way.".into())
}

/// A pass for the database, good for an hour.
fn pass(p: &Place, a: &mut Account) -> Result<String, Fail> {
    let key = win::decrypt(&a.renew).ok_or(Fail::Said("TOKEN_EXPIRED".into()))?;
    let v = answer(agent(20).post(format!("{}/v1/token?key={}", p.token, p.key)).header("Content-Type", "application/x-www-form-urlencoded").send(format!("grant_type=refresh_token&refresh_token={}", encode(&key))))?;
    let new = s(&v, "refresh_token");
    if !new.is_empty() && new != key { a.renew = win::encrypt(&new); }
    Some(s(&v, "id_token")).filter(|t| !t.is_empty()).ok_or(Fail::Away)
}
fn folder(p: &Place, a: &Account) -> String { format!("{}/v1/projects/{}/databases/(default)/documents/users/{}/computers", p.db, p.project, encode(&a.user)) }
fn send(p: &Place, a: &Account, pass: &str, name: &str, record: &str, settings: &str) -> Result<(), Fail> {
    let body = json!({ "fields": { "name": { "stringValue": name }, "at": { "integerValue": now().to_string() }, "games": { "stringValue": record }, "settings": { "stringValue": settings } } });
    answer(agent(40).patch(format!("{}/{}", folder(p, a), this_computer())).header("Authorization", format!("Bearer {pass}")).send_json(&body)).map(|_| ())
}
fn list(p: &Place, a: &Account, pass: &str) -> Result<Vec<Computer>, Fail> {
    let (mut out, mut page) = (vec![], String::new());
    loop {
        let v = answer(agent(40).get(format!("{}?pageSize=20&pageToken={}", folder(p, a), encode(&page))).header("Authorization", format!("Bearer {pass}")).call())?;
        for d in v["documents"].as_array().into_iter().flatten() {
            let f = |k: &str| d["fields"][k]["stringValue"].as_str().unwrap_or_default();
            out.push(Computer { id: d["name"].as_str().unwrap_or_default().rsplit('/').next().unwrap_or_default().into(), name: f("name").into(), at: d["fields"]["at"]["integerValue"].as_str().and_then(|t| t.parse().ok()).unwrap_or(0),
                record: serde_json::from_str(f("games")).unwrap_or_default(), settings: serde_json::from_str(f("settings")).unwrap_or_default() });
        }
        page = s(&v, "nextPageToken");
        if page.is_empty() { return Ok(out); }
    }
}

/// The real name and the nickname in what a computer sent.
pub fn split_name(s: &str) -> (&str, &str) { s.strip_suffix(')').and_then(|x| x.split_once(" (")).unwrap_or((s, "")) }
pub fn windows_name() -> String { std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Computer".into()) }
/// What this computer itself knows. Nothing that came from the account goes back into it.
fn mine(games: &[Game], cfg: &Config) -> String {
    let h = History::here();
    let mut r = Record { games: h.entries(games, &cfg.own_times), sessions: log() };
    r.sessions.sort_by_key(|p| p.start);
    loop {
        let t = serde_json::to_string(&r).unwrap_or_default();
        if t.len() < MOST || r.sessions.is_empty() { return t; }
        let n = r.sessions.len();
        r.sessions.drain(..n.div_ceil(5));
    }
}
/// Sends what changed here and fetches what the other computers sent.
pub fn sync(games: &[Game], cfg: &Config) {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let (Some(p), Some(mut a)) = (place(), account()) else { return };
    if a.expired { return; }
    let user = a.user.clone();
    let r = exchange(&p, &mut a, games, cfg);
    // Signed out, or someone else signed in, while this was running.
    if account().is_none_or(|n| n.user != user) { return; }
    match r {
        Ok(all) => { if all != computers() { let _ = config::save(CACHE, &all); } a.synced = now(); }
        Err(Fail::Said(m)) if ["TOKEN_EXPIRED", "USER_DISABLED", "USER_NOT_FOUND", "INVALID_REFRESH_TOKEN"].iter().any(|w| m.starts_with(w)) => a.expired = true,
        Err(_) => {}
    }
    let _ = config::save(ACCOUNT, &a);
}
fn exchange(p: &Place, a: &mut Account, games: &[Game], cfg: &Config) -> Result<Vec<Computer>, Fail> {
    let key = pass(p, a)?;
    // The nickname goes along behind the real name, so the other computers show both.
    let real: String = windows_name().chars().take(40).collect();
    let name = match cfg.computer_names.get(&this_computer()) { Some(n) => format!("{real} ({})", n.chars().take(40).collect::<String>()), None => real };
    let (record, settings) = (mine(games, cfg), cfg.portable().to_string());
    let mut h = DefaultHasher::new();
    (&name, &record, &settings).hash(&mut h);
    let print = h.finish();
    if print != a.sent { send(p, a, &key, &name, &record, &settings)?; a.sent = print; }
    let mut all = list(p, a, &key)?;
    // Taken off the account elsewhere: it is still in use, so it comes back.
    if !all.iter().any(|c| c.id == this_computer()) { send(p, a, &key, &name, &record, &settings)?; all = list(p, a, &key)?; }
    all.sort_by_key(|c| -c.at);
    Ok(all)
}
/// Takes another computer and its play time off the account.
pub fn forget(id: &str) -> Result<String, String> {
    let (p, mut a) = (place().ok_or(OFF)?, account().ok_or(OFF)?);
    let key = pass(&p, &mut a).map_err(Fail::text)?;
    answer(agent(20).delete(format!("{}/{}", folder(&p, &a), encode(id))).header("Authorization", format!("Bearer {key}")).call()).map_err(Fail::text)?;
    let _ = config::save(CACHE, &computers().into_iter().filter(|c| c.id != id).collect::<Vec<_>>());
    Ok("Taken off your account.".into())
}
/// Everything in the account first, then the account itself.
pub fn delete(password: &str) -> Result<String, String> {
    let (p, a) = (place().ok_or(OFF)?, account().ok_or(OFF)?);
    let v = auth(&p, "signInWithPassword", json!({ "email": a.email, "password": password, "returnSecureToken": true })).map_err(Fail::text)?;
    let key = s(&v, "idToken");
    for c in list(&p, &a, &key).map_err(Fail::text)? { answer(agent(20).delete(format!("{}/{}", folder(&p, &a), encode(&c.id))).header("Authorization", format!("Bearer {key}")).call()).map_err(Fail::text)?; }
    auth(&p, "delete", json!({ "idToken": key })).map_err(Fail::text)?;
    sign_out();
    Ok("Your account and everything in it is gone. What is on this PC stays.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_nickname_travels_with_the_name() {
        assert_eq!(split_name("DESKTOP-1 (Living room (TV))"), ("DESKTOP-1", "Living room (TV)"));
        assert_eq!(split_name("DESKTOP-1"), ("DESKTOP-1", ""));
    }
    #[test]
    fn says_what_went_wrong() {
        assert!(Fail::Said("EMAIL_EXISTS".into()).text().contains("already"));
        assert!(Fail::Said("WEAK_PASSWORD : Password should be at least 6 characters".into()).text().contains("longer"));
        assert!(Fail::Away.text().contains("internet"));
    }
    /// Needs Firebase's test server, see README: two computers with one account, and a stranger.
    #[test]
    #[ignore]
    fn two_computers_share_play_time() {
        let base = std::env::temp_dir().join(format!("vanta-cloud-{}", now()));
        let on = |pc: &str| { let d = base.join(pc); let _ = fs::create_dir_all(&d); unsafe { std::env::set_var("VANTA_DATA", d) }; };
        let played = |id: &str, name: &str, start| crate::history::note(&Played { id: id.into(), name: name.into(), start, secs: 3600, counted: false });
        let mail = format!("a{}@example.com", now());
        let game = Game { id: "Manual:b".into(), name: "Zzz Test Game".into(), store: "Manual".into(), dir: String::new(), launch: String::new(), exe: String::new(), anti_cheat: false };
        on("a");
        assert!(sign_up("Ann", &mail, "short").is_err());
        sign_up("Ann", &mail, "correct horse").unwrap();
        assert!(sign_up("Ann", &mail, "correct horse").unwrap_err().contains("already"));
        played("Manual:a", "Zzz Test Game", 1000);
        let (mut ca, a_id) = (Config { ui_scale: 1.25, gemini_key: "secret-key".into(), phone_token: "secret-token".into(), ..Default::default() }, this_computer());
        ca.own_times.insert("Epic:Zfort".into(), OwnTime { minutes: 1800, at: 50 });
        sync(&[Game { id: "Epic:Zfort".into(), name: "Zfort".into(), ..game.clone() }], &ca);
        assert!(account().unwrap().synced > 0);
        assert!(!serde_json::to_string(&computers()).unwrap().contains("secret-"));
        assert!(!fs::read_to_string(base.join("a").join(ACCOUNT)).unwrap().contains("correct horse"));

        on("b");
        assert!(sign_in(&mail, "wrong password").unwrap_err().contains("wrong"));
        sign_in(&mail, "correct horse").unwrap();
        assert_eq!(account().unwrap().name, "Ann");
        played("Manual:b", "Zzz Test Game", 9000);
        for _ in 0..2 { sync(std::slice::from_ref(&game), &Config::default()); }
        assert_eq!(computers().len(), 2);
        let h = History::load();
        assert_eq!(h.stats(&game, None).minutes, 120);
        let fort = h.all(std::slice::from_ref(&game)).into_iter().find(|g| g.name == "Zfort").unwrap();
        assert_eq!(h.stats(&fort, None).minutes, 1800);
        let other = computers().into_iter().find(|c| c.id == a_id).unwrap();
        let mine = Config { clips_dir: "D:/mine".into(), ..Default::default() }.adopt(&other.settings).unwrap();
        assert_eq!((mine.ui_scale, mine.clips_dir.as_str()), (1.25, "D:/mine"));

        // Back on the first one: still two hours, not three.
        on("a");
        for _ in 0..2 { sync(&[], &ca); }
        assert_eq!(History::load().stats(&game, None).minutes, 120);

        // Somebody else cannot read, change or list it.
        let owner = account().unwrap();
        on("c");
        sign_up("Eve", &format!("e{mail}"), "another password").unwrap();
        let (p, mut eve) = (place().unwrap(), account().unwrap());
        let key = pass(&p, &mut eve).unwrap();
        assert!(matches!(list(&p, &owner, &key), Err(Fail::Said(_))));
        assert!(matches!(send(&p, &owner, &key, "x", "{}", "{}"), Err(Fail::Said(_))));
        assert!(matches!(list(&p, &owner, "nothing"), Err(Fail::Said(_)) ));
        assert!(send(&p, &eve, &key, &"x".repeat(200), "{}", "{}").is_err());

        on("b");
        forget(&a_id).unwrap();
        assert_eq!(History::load().stats(&game, None).minutes, 60);
        assert!(delete("wrong password").is_err());
        delete("correct horse").unwrap();
        assert!(account().is_none() && sign_in(&mail, "correct horse").is_err());
        // The first computer notices and asks to sign in again.
        on("a");
        sync(&[], &ca);
        assert!(account().unwrap().expired);
        let _ = fs::remove_dir_all(base);
    }
}
