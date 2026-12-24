//! A dev server on your phone: this Mac's address on the network, a QR code of it, and when
//! the server only listens on localhost, the flag that opens it up.
use serde_json::{json, Value};

#[cfg(not(target_os = "macos"))]
pub use crate::sys::lan_ip;

/// This Mac's private IPv4 address on Wi-Fi or Ethernet (en0 first)
#[cfg(target_os = "macos")]
pub fn lan_ip() -> Option<String> {
    let mut found: Vec<(String, std::net::Ipv4Addr)> = vec![];
    let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
    if unsafe { libc::getifaddrs(&mut head) } != 0 { return None; }
    let mut cur = head;
    while !cur.is_null() {
        let i = unsafe { &*cur };
        cur = i.ifa_next;
        if i.ifa_addr.is_null() || unsafe { (*i.ifa_addr).sa_family } as i32 != libc::AF_INET { continue; }
        let up = i.ifa_flags & libc::IFF_UP as u32 != 0 && i.ifa_flags & libc::IFF_LOOPBACK as u32 == 0;
        let name = unsafe { std::ffi::CStr::from_ptr(i.ifa_name) }.to_string_lossy().into_owned();
        let a = unsafe { &*(i.ifa_addr as *const libc::sockaddr_in) };
        let ip = std::net::Ipv4Addr::from(u32::from_be(a.sin_addr.s_addr));
        if up && name.starts_with("en") && ip.is_private() { found.push((name, ip)); }
    }
    unsafe { libc::freeifaddrs(head) };
    found.sort_by(|a, b| (a.0 != "en0", &a.0).cmp(&(b.0 != "en0", &b.0)));
    found.first().map(|(_, ip)| ip.to_string())
}

/// What to start it with so the network can reach it, from what it was started with
pub fn fix(argv: &[String], port: u16) -> (String, String) {
    let has = |w: &str| argv.iter().any(|a| a == w || a.ends_with(&format!("/{w}")) || a.ends_with(&format!("/{w}.js")) || a.ends_with(&format!("/bin/{w}")));
    let any = |ws: &[&str]| ws.iter().any(|w| has(w));
    let (tool, how) = if any(&["vite", "astro", "nuxt", "nuxi", "svelte-kit"]) { ("Vite", "--host".to_string()) }
        else if has("next") || argv.first().is_some_and(|a| a.starts_with("next-server")) { ("Next.js", "-H 0.0.0.0".into()) }
        else if has("react-scripts") { ("Create React App", "HOST=0.0.0.0 in front of the command".into()) }
        else if has("ng") { ("Angular", "--host 0.0.0.0".into()) }
        else if any(&["webpack", "webpack-dev-server"]) { ("webpack", "--host 0.0.0.0".into()) }
        else if argv.iter().any(|a| a == "http.server") { ("python http.server", "--bind 0.0.0.0".into()) }
        else if argv.iter().any(|a| a == "runserver") { ("Django", format!("runserver 0.0.0.0:{port}")) }
        else if any(&["flask"]) { ("Flask", "--host=0.0.0.0".into()) }
        else if any(&["uvicorn", "hypercorn", "fastapi"]) { ("uvicorn", "--host 0.0.0.0".into()) }
        else if has("gunicorn") { ("gunicorn", format!("-b 0.0.0.0:{port}")) }
        else if has("rails") { ("Rails", "-b 0.0.0.0".into()) }
        else if has("puma") { ("Puma", format!("-b tcp://0.0.0.0:{port}")) }
        else if argv.first().is_some_and(|a| a.ends_with("php")) && argv.iter().any(|a| a == "-S") { ("PHP", format!("-S 0.0.0.0:{port}")) }
        else if has("hugo") { ("Hugo", "--bind 0.0.0.0".into()) }
        else if has("jekyll") { ("Jekyll", "--host 0.0.0.0".into()) }
        else { ("", "listen on 0.0.0.0 instead of localhost".into()) };
    (tool.to_string(), how)
}

/// The page's phone sheet for one port; `lan` is this Mac's address, asked for only when it's needed
pub fn info(port: &Value, lan: impl FnOnce() -> Option<String>) -> Value {
    let n = port["port"].as_u64().unwrap_or(0) as u16;
    // bound to one address: that's the only one that answers
    let only = port["boundIp"].as_str().map(String::from);
    let ip = only.clone().or_else(lan);
    let url = ip.as_ref().map(|ip| if ip.contains(':') { format!("http://[{ip}]:{n}") } else { format!("http://{ip}:{n}") });
    let local = port["localOnly"] == true;
    let fix = local.then(|| {
        let argv = port["pid"].as_str().and_then(|p| p.parse().ok()).and_then(crate::procs::argv).unwrap_or_default();
        let (tool, how) = fix(&argv, n);
        json!({ "tool": tool, "how": how })
    });
    let qr = url.as_ref().filter(|_| !local).and_then(|u| qrcode::QrCode::new(u.as_bytes()).ok())
        .map(|q| q.render::<qrcode::render::svg::Color>().min_dimensions(200, 200).quiet_zone(true).build());
    json!({ "url": url, "localOnly": local, "only": only, "fix": fix, "qr": qr })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn a(s: &str) -> Vec<String> { s.split(' ').map(String::from).collect() }

    #[test]
    fn names_the_flag_for_the_tool_that_started_it() {
        assert_eq!(fix(&a("node /p/node_modules/.bin/vite"), 5173).1, "--host");
        assert_eq!(fix(&a("node /p/node_modules/next/dist/bin/next dev"), 3000).0, "Next.js");
        assert_eq!(fix(&a("python3 manage.py runserver"), 8000).1, "runserver 0.0.0.0:8000");
        assert_eq!(fix(&a("python3 -m http.server 8080"), 8080).1, "--bind 0.0.0.0");
        assert_eq!(fix(&a("/opt/homebrew/bin/php -S localhost:9000"), 9000).1, "-S 0.0.0.0:9000");
        assert_eq!(fix(&a("./server"), 1).0, "");
        assert_eq!(fix(&a("ruby /gems/bin/puma"), 9292).1, "-b tcp://0.0.0.0:9292");
        assert_eq!(fix(&a("node /p/node_modules/.bin/ng serve"), 4200).0, "Angular");
        assert_eq!(fix(&a("next-server (v15.1.0)"), 3000).0, "Next.js");
    }

    #[test]
    fn qr_only_when_the_network_can_reach_it() {
        let i = info(&json!({ "port": 5173, "localOnly": true, "pid": "1" }), lan_ip);
        assert!(i["qr"].is_null() && i["fix"].is_object());
        let i = info(&json!({ "port": 5173, "localOnly": false }), lan_ip);
        assert!(i["fix"].is_null());
        if i["url"].is_string() { assert!(i["qr"].as_str().unwrap().starts_with("<?xml")); }
    }

    #[test]
    fn our_own_arguments_read_back() {
        let me = crate::procs::argv(std::process::id() as i32).unwrap();
        assert_eq!(me, std::env::args().collect::<Vec<_>>());
    }
}
