//! Ping, jitter and loss, with a plain-language cause.
use crate::win;
use serde::{Deserialize, Serialize};
use std::{collections::VecDeque, net::Ipv4Addr, ptr::{null, null_mut}};
use windows_sys::Win32::{Foundation::INVALID_HANDLE_VALUE, NetworkManagement::IpHelper::*};

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub struct Net {
    pub ping: Option<f32>, pub jitter: f32, pub loss: f32,
    pub router_ping: Option<f32>, pub router_loss: f32,
    pub wifi: Option<String>, pub signal: Option<u32>, pub vpn: bool,
    pub verdict: String, pub history: Vec<Option<f32>>,
}

/// Round trip in ms, or `None` when there is no answer.
pub fn ping(ip: Ipv4Addr) -> Option<f32> {
    unsafe {
        let h = IcmpCreateFile();
        if h == INVALID_HANDLE_VALUE { return None; }
        let mut buf = [0u64; 32];
        let data = [0u8; 16];
        let start = std::time::Instant::now();
        let n = IcmpSendEcho(h, u32::from_ne_bytes(ip.octets()), data.as_ptr() as *const _, 16, null(), buf.as_mut_ptr() as *mut _, 256, 900);
        let ms = start.elapsed().as_secs_f32() * 1000.0;
        IcmpCloseHandle(h);
        // Status 0 is success. Our own clock is finer than the whole-ms reply field.
        (n > 0 && (*(buf.as_ptr() as *const ICMP_ECHO_REPLY)).Status == 0).then_some(ms)
    }
}

/// The physical router, plus whether internet traffic leaves by another adapter (a VPN).
pub fn router() -> (Option<Ipv4Addr>, bool) {
    unsafe {
        let mut size = 0;
        GetIpForwardTable(null_mut(), &mut size, 0);
        let mut buf = vec![0u64; size as usize / 8 + 64];
        let mut size = (buf.len() * 8) as u32;
        let t = buf.as_mut_ptr() as *mut MIB_IPFORWARDTABLE;
        if GetIpForwardTable(t, &mut size, 0) != 0 { return (None, false); }
        let rows = std::slice::from_raw_parts((*t).table.as_ptr(), (*t).dwNumEntries as usize);
        let gw = rows.iter().filter(|r| r.dwForwardDest == 0 && r.dwForwardNextHop != 0 && Ipv4Addr::from(r.dwForwardNextHop.to_ne_bytes()).is_private()).min_by_key(|r| r.dwForwardMetric1);
        let mut best = 0;
        GetBestInterface(u32::from_ne_bytes([1, 1, 1, 1]), &mut best);
        (gw.map(|g| Ipv4Addr::from(g.dwForwardNextHop.to_ne_bytes())), gw.is_some_and(|g| best != 0 && g.dwForwardIfIndex != best))
    }
}

/// Name and signal of the connected Wi-Fi, straight from Windows. Starting a program for it could disturb a running game.
fn wifi() -> (Option<String>, Option<u32>) { ask_wifi().unwrap_or_default() }
fn ask_wifi() -> Option<(Option<String>, Option<u32>)> {
    use std::ffi::c_void;
    use windows_sys::{Win32::NetworkManagement::WiFi::*, core::GUID};
    type Open = unsafe extern "system" fn(u32, *const c_void, *mut u32, *mut *mut c_void) -> u32;
    type List = unsafe extern "system" fn(*mut c_void, *const c_void, *mut *mut WLAN_INTERFACE_INFO_LIST) -> u32;
    type Query = unsafe extern "system" fn(*mut c_void, *const GUID, i32, *const c_void, *mut u32, *mut *mut c_void, *mut i32) -> u32;
    type Free = unsafe extern "system" fn(*const c_void);
    type Close = unsafe extern "system" fn(*mut c_void, *const c_void) -> u32;
    static LIB: std::sync::OnceLock<Option<libloading::Library>> = std::sync::OnceLock::new();
    // Some editions of Windows come without it.
    let lib = LIB.get_or_init(|| unsafe { libloading::Library::new("wlanapi.dll") }.ok()).as_ref()?;
    unsafe {
        let (open, list, query, free, close) = (lib.get::<Open>(b"WlanOpenHandle").ok()?, lib.get::<List>(b"WlanEnumInterfaces").ok()?, lib.get::<Query>(b"WlanQueryInterface").ok()?, lib.get::<Free>(b"WlanFreeMemory").ok()?, lib.get::<Close>(b"WlanCloseHandle").ok()?);
        let (mut version, mut h, mut all) = (0, null_mut(), null_mut());
        if open(2, null(), &mut version, &mut h) != 0 { return None; }
        let mut out = None;
        if list(h, null(), &mut all) == 0 {
            let n = (*all).dwNumberOfItems as usize;
            let first = &raw const (*all).InterfaceInfo as *const WLAN_INTERFACE_INFO;
            for i in 0..n {
                let (mut size, mut data) = (0, null_mut());
                if query(h, &raw const (*first.add(i)).InterfaceGuid, wlan_intf_opcode_current_connection, null(), &mut size, &mut data, null_mut()) != 0 { continue; }
                if size as usize >= size_of::<WLAN_CONNECTION_ATTRIBUTES>() {
                    let a = &(*(data as *const WLAN_CONNECTION_ATTRIBUTES)).wlanAssociationAttributes;
                    let name = String::from_utf8_lossy(&a.dot11Ssid.ucSSID[..(a.dot11Ssid.uSSIDLength as usize).min(32)]).into_owned();
                    out = Some((Some(name).filter(|n| !n.is_empty()), Some(a.wlanSignalQuality)));
                }
                free(data);
            }
            free(all as *const c_void);
        }
        close(h, null());
        out
    }
}
#[cfg(test)]
fn wifi_by_netsh() -> (Option<String>, Option<u32>) {
    let Ok(o) = win::quiet("netsh").args(["wlan", "show", "interfaces"]).output() else { return (None, None) };
    parse_wifi(&String::from_utf8_lossy(&o.stdout))
}
#[cfg(test)]
fn parse_wifi(t: &str) -> (Option<String>, Option<u32>) {
    let val = |l: &str| l.split_once(':').map(|(_, v)| v.trim().to_string());
    let ssid = t.lines().find(|l| l.trim_start().starts_with("SSID")).and_then(val).filter(|s| !s.is_empty());
    let signal = t.lines().filter_map(val).find_map(|v| v.strip_suffix('%')?.trim().parse().ok());
    (ssid, signal)
}

#[derive(Default)]
pub struct Monitor { net: VecDeque<Option<f32>>, gw: VecDeque<Option<f32>>, ticks: u32, router: Option<Ipv4Addr>, vpn: bool, wifi: (Option<String>, Option<u32>) }

fn summary(q: &VecDeque<Option<f32>>) -> (Option<f32>, f32, f32) {
    let ok: Vec<f32> = q.iter().flatten().copied().collect();
    let avg = (!ok.is_empty()).then(|| ok.iter().sum::<f32>() / ok.len() as f32);
    let jitter = if ok.len() > 1 { ok.windows(2).map(|w| (w[1] - w[0]).abs()).sum::<f32>() / (ok.len() - 1) as f32 } else { 0.0 };
    (avg, jitter, if q.is_empty() { 0.0 } else { 100.0 * (q.len() - ok.len()) as f32 / q.len() as f32 })
}

impl Monitor {
    pub fn tick(&mut self) -> Net {
        if self.ticks % 30 == 0 { (self.router, self.vpn) = router(); self.wifi = wifi(); }
        self.ticks += 1;
        if let Some(r) = self.router { self.gw.push_back(ping(r)); }
        self.net.push_back(ping(Ipv4Addr::new(1, 1, 1, 1)));
        for q in [&mut self.gw, &mut self.net] { while q.len() > 60 { q.pop_front(); } }
        let ((ping, jitter, loss), (rp, rj, rl)) = (summary(&self.net), summary(&self.gw));
        let verdict = if self.net.len() < 8 { "Measuring" } else { verdict(ping, jitter, loss, rp, rj, rl, self.wifi.1, self.vpn) };
        Net { verdict: verdict.into(), ping, jitter, loss, router_ping: rp, router_loss: rl,
            wifi: self.wifi.0.clone(), signal: self.wifi.1, vpn: self.vpn, history: self.net.iter().copied().collect() }
    }
}

#[allow(clippy::too_many_arguments)]
fn verdict(ping: Option<f32>, jitter: f32, loss: f32, rp: Option<f32>, rj: f32, rl: f32, signal: Option<u32>, vpn: bool) -> &'static str {
    // Some routers ignore ping, so silence from the router alone proves nothing.
    // A slow router reply does not matter while the internet itself is quick.
    let bad = loss > 2.0 || jitter > 8.0 || ping.is_some_and(|p| p > 60.0);
    let local_bad = bad && rp.is_some_and(|p| p > 15.0 || rj > 8.0 || rl > 3.0);
    match ping {
        None if rp.is_some() => "Router answers but the internet does not. Restart the router or contact your provider.",
        None => "No connection.",
        Some(_) if local_bad && signal.is_some_and(|s| s < 60) => "Weak Wi-Fi signal. Move closer, use 5 GHz, or use a cable.",
        Some(_) if local_bad => "The link to your router is unstable. Wi-Fi interference or a busy network is likely.",
        Some(p) if vpn && p > 60.0 => "A VPN carries your traffic and may add delay. Pause it while gaming.",
        Some(_) if loss > 2.0 || jitter > 15.0 => "Home network is fine. The problem is at your provider or beyond.",
        Some(p) if p > 80.0 => "Connection is stable but far away. Pick a closer game server.",
        Some(_) => "Connection looks good.",
    }
}

#[link(name = "dnsapi")]
unsafe extern "system" { fn DnsFlushResolverCache() -> i32; }
pub fn flush_dns() -> bool { unsafe { DnsFlushResolverCache() != 0 } }

pub fn reconnect_wifi() -> Result<String, String> {
    let ssid = wifi().0.ok_or("You are not on Wi-Fi.")?;
    let run = |a: &[&str]| win::quiet("netsh").args(a).output().map(|o| o.status.success()).unwrap_or(false);
    run(&["wlan", "disconnect"]);
    std::thread::sleep(std::time::Duration::from_secs(2));
    if run(&["wlan", "connect", &format!("name={ssid}")]) { Ok(format!("Reconnected to {ssid}.")) } else { Err(format!("Could not rejoin {ssid}. Pick it from the Windows Wi-Fi menu.")) }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Compares with netsh: cargo test real_wifi -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_wifi_agrees() {
        let t = std::time::Instant::now();
        let (a, took) = (wifi(), t.elapsed());
        let t = std::time::Instant::now();
        let b = wifi_by_netsh();
        println!("same name {}, signal {:?} and {:?}, {took:?} instead of {:?}", a.0 == b.0 && a.0.is_some(), a.1, b.1, t.elapsed());
        assert!(a.0 == b.0 && a.1.unwrap_or(0).abs_diff(b.1.unwrap_or(0)) < 15);
    }
    #[test]
    fn blames_the_right_place() {
        assert!(verdict(Some(30.0), 2.0, 0.0, Some(2.0), 1.0, 0.0, Some(90), false).contains("good"));
        assert!(verdict(Some(60.0), 20.0, 5.0, Some(40.0), 20.0, 5.0, Some(40), false).contains("Weak Wi-Fi"));
        assert!(verdict(Some(60.0), 20.0, 5.0, Some(2.0), 1.0, 0.0, Some(90), false).contains("provider"));
        assert!(verdict(Some(8.0), 0.5, 0.0, Some(30.0), 12.0, 0.0, Some(90), false).contains("good"));
        assert!(verdict(None, 0.0, 100.0, Some(2.0), 1.0, 0.0, None, false).contains("Router answers"));
    }
    #[test]
    fn reads_netsh() {
        let t = "    Name                   : Wi-Fi\n    SSID                   : Home: 5G\n    BSSID                  : aa:bb\n    Signal                 : 87% \n";
        assert_eq!(parse_wifi(t), (Some("Home: 5G".into()), Some(87)));
    }
}
