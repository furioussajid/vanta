//! Game help through the user's own free Gemini key.
use crate::{config::Config, win};
use base64::prelude::*;
use serde_json::{Value, json};
use std::time::Duration;

pub fn agent(secs: u64) -> ureq::Agent {
    ureq::Agent::config_builder().http_status_as_error(false).timeout_global(Some(Duration::from_secs(secs)))
        .tls_config(ureq::tls::TlsConfig::builder().provider(ureq::tls::TlsProvider::NativeTls).root_certs(ureq::tls::RootCerts::PlatformVerifier).build()).build().into()
}

fn key(cfg: &Config) -> Result<String, String> {
    let key = win::decrypt(&cfg.gemini_key).filter(|k| !k.is_empty()).ok_or("Add your free Gemini key on the AI help page first. The ChatGPT and YouTube tabs work without one.")?;
    if !cfg.gemini_model.chars().all(|c| c.is_ascii_alphanumeric() || "-._".contains(c)) { return Err("The Gemini model name is not valid.".into()); }
    Ok(key)
}
fn address(model: &str) -> String { format!("https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent") }

pub fn ask(cfg: &Config, game: Option<&str>, question: &str, shot: Option<&[u8]>) -> Result<String, String> {
    let style = if cfg.hints_only { "Give only a gentle hint that does not spoil the solution or story." } else { "Give the solution directly, without story spoilers beyond this point." };
    let system = format!("You help someone who is playing a video game right now{}. {style} Use at most 6 short numbered steps in plain text without Markdown. If a screenshot is attached, use it to work out where they are. If you are not sure, say so.",
        game.map(|g| format!(" ({g})")).unwrap_or_default());
    let mut parts = vec![json!({ "text": question })];
    if let Some(s) = shot { parts.push(json!({ "inlineData": { "mimeType": "image/jpeg", "data": BASE64_STANDARD.encode(s) } })); }
    let body = json!({ "systemInstruction": { "parts": [{ "text": system }] }, "contents": [{ "role": "user", "parts": parts }] });
    talk(cfg, &body, 22)
}

/// Asks for graphics settings. Returns the answer and the pages it came from.
/// `secs` is how long each model may think.
pub fn research(cfg: &Config, question: &str, secs: u64) -> Result<(String, Vec<(String, String)>), String> {
    let mut body = json!({ "contents": [{ "role": "user", "parts": [{ "text": question }] }], "tools": [{ "google_search": {} }] });
    // Google lets only keys with billing search the web. Others are turned away at once, and the guides Vanta read stand in.
    if let Ok(mut r) = agent(45).post(address(&cfg.gemini_model)).header("x-goog-api-key", &key(cfg)?).send_json(&body) && r.status() == 200 {
        let v: Value = r.body_mut().read_json().unwrap_or_default();
        if let Ok(t) = parse(200, &v) {
            let web = v["candidates"][0]["groundingMetadata"]["groundingChunks"].as_array().into_iter().flatten().filter_map(|c| Some((c["web"]["title"].as_str()?.to_string(), c["web"]["uri"].as_str().filter(|u| u.starts_with("https://"))?.to_string()))).take(5).collect();
            return Ok((t, web));
        }
    }
    body.as_object_mut().unwrap().remove("tools");
    body["generationConfig"] = json!({ "responseMimeType": "application/json" });
    // An overloaded model may not answer at all. The next one usually does within seconds.
    talk(cfg, &body, secs).map(|t| (t, vec![]))
}

fn talk(cfg: &Config, body: &Value, secs: u64) -> Result<String, String> {
    let key = key(cfg)?;
    let mut last = Err(BUSY.to_string());
    for (i, model) in std::iter::once(cfg.gemini_model.as_str()).chain(BACKUPS.iter().copied().filter(|m| *m != cfg.gemini_model)).enumerate() {
        let sent = agent(secs).post(address(model)).header("x-goog-api-key", &key).send_json(body);
        let mut r = match sent { Ok(r) => r, Err(ureq::Error::Timeout(_)) => { if i == 0 { last = Err("Gemini took too long to answer. Try again, or choose a faster model on the AI help page.".into()); } continue; } Err(e) => { if i == 0 { last = Err(format!("Could not reach Gemini: {e}")); } continue; } };
        let status = r.status().as_u16();
        let v: Value = r.body_mut().read_json().unwrap_or_default();
        // A busy or used-up model says nothing about the others. A retired backup is skipped.
        if matches!(status, 429 | 500..=599) || status == 404 && i > 0 { if i == 0 || status != 404 { last = parse(status, &v); } continue; }
        return parse(status, &v);
    }
    last
}

/// Shown until Google's own list is there.
pub const COMMON: &[(&str, &str)] = &[("gemini-flash-latest", "Gemini Flash Latest"), ("gemini-flash-lite-latest", "Gemini Flash-Lite Latest"), ("gemini-pro-latest", "Gemini Pro Latest")];
/// The models this key may use for answers in text, as name and title, the ones that stay up to date first.
pub fn models(cfg: &Config) -> Result<Vec<(String, String)>, String> {
    let mut r = agent(15).get("https://generativelanguage.googleapis.com/v1beta/models?pageSize=1000").header("x-goog-api-key", &key(cfg)?).call().map_err(|e| format!("Could not reach Gemini: {e}"))?;
    let status = r.status().as_u16();
    let v: Value = r.body_mut().read_json().unwrap_or_default();
    if status != 200 { return Err(parse(status, &v).err().unwrap_or_default()); }
    Ok(listed(&v))
}
fn listed(v: &Value) -> Vec<(String, String)> {
    let mut l: Vec<(String, String)> = v["models"].as_array().into_iter().flatten().filter_map(|m| {
        let id = m["name"].as_str()?.strip_prefix("models/")?;
        let text = m["supportedGenerationMethods"].as_array()?.iter().any(|x| x == "generateContent");
        // Models for pictures, speech and robots do not answer questions like these.
        let other = ["image", "tts", "audio", "live", "embedding", "robotics", "computer-use", "customtools", "transcribe", "banana", "omni"].iter().any(|w| id.contains(w));
        (text && !other && id.starts_with("gemini-") && (id.contains("flash") || id.contains("pro"))).then(|| (id.to_string(), m["displayName"].as_str().unwrap_or(id).to_string()))
    }).collect();
    l.sort_by(|a, b| b.0.ends_with("-latest").cmp(&a.0.ends_with("-latest")).then(b.0.cmp(&a.0)));
    l.dedup_by(|a, b| a.0 == b.0);
    l
}

/// Tried in order when the chosen model is overloaded or its free limit is used up.
const BACKUPS: &[&str] = &["gemini-3.5-flash-lite", "gemini-3.6-flash"];
const BUSY: &str = "Gemini is overloaded right now. That is on Google's side, not your key. Try again in a minute, or use ChatGPT.";

fn parse(status: u16, v: &Value) -> Result<String, String> {
    if status == 429 { return Err("The free Gemini limit is used up for now. Wait a little, or use ChatGPT.".into()); }
    if status >= 500 { return Err(BUSY.into()); }
    if status != 200 { return Err(format!("Gemini: {}", v["error"]["message"].as_str().unwrap_or("unknown error"))); }
    let t: String = v["candidates"][0]["content"]["parts"].as_array().into_iter().flatten().filter(|p| p["thought"] != true).filter_map(|p| p["text"].as_str()).collect();
    if t.trim().is_empty() { Err("Gemini gave no answer. Try different wording.".into()) } else { Ok(t.trim().into()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_answers_and_errors() {
        let ok = json!({"candidates":[{"content":{"parts":[{"text":"hidden","thought":true},{"text":"1. Jump"}]}}]});
        assert_eq!(parse(200, &ok), Ok("1. Jump".into()));
        assert!(parse(400, &json!({"error":{"message":"API key not valid."}})).unwrap_err().contains("not valid"));
        assert!(parse(429, &json!({})).unwrap_err().contains("limit"));
        assert!(parse(503, &json!({})).unwrap_err().contains("overloaded"));
    }
    #[test]
    fn lists_only_models_that_answer() {
        let m = |n: &str, how: &str| json!({ "name": format!("models/{n}"), "displayName": n.to_uppercase(), "supportedGenerationMethods": [how] });
        let v = json!({ "models": [m("gemini-9-flash", "generateContent"), m("gemini-9-flash-image", "generateContent"), m("gemini-embedding-1", "embedContent"), m("gemma-9", "generateContent"), m("gemini-flash-latest", "generateContent")] });
        assert_eq!(listed(&v).iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), ["gemini-flash-latest", "gemini-9-flash"]);
    }
    /// Only lists names: cargo test real_models -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_models_are_listed() { for m in models(&crate::config::load("config.json").unwrap()).unwrap() { println!("{:<44} {}", m.0, m.1); } }
    /// Uses the key saved in Vanta: cargo test real_gemini -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_gemini_answers_on_each_model() {
        let base: Config = crate::config::load("config.json").unwrap();
        for m in std::iter::once(base.gemini_model.as_str()).chain(BACKUPS.iter().copied()) {
            let t = std::time::Instant::now();
            let r = ask(&Config { gemini_model: m.into(), ..base.clone() }, Some("Hollow Knight"), "Where do I get the dash? One short sentence.", None);
            println!("{m}: {:.1} s {r:?}", t.elapsed().as_secs_f32());
        }
    }
}
