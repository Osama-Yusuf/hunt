//! One message to one channel. A channel's address and token are secrets: they're never logged or
//! put in an error, and the page only ever gets the host. reqwest's own errors carry the address,
//! so they're turned into our words here and go no further.
use super::engine::Event;
use crate::util::secs;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::net::{IpAddr, SocketAddr};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Service { Ntfy, Discord, Slack, Webhook, Kuma }

pub struct Message { pub title: String, pub body: String, pub events: Vec<Event>, pub at: i64 }

/// What went wrong, in words for the page, whether trying again later may work, and whether the
/// message may have arrived all the same
#[derive(Debug, PartialEq)]
pub struct Fail { pub msg: String, pub again: bool, pub maybe: bool }
fn fail(msg: impl Into<String>, again: bool) -> Fail { Fail { msg: msg.into(), again, maybe: false } }

const LAN_ONLY: &str = "http only works for addresses on your own network. Use https for this one";
/// Lines in one message; Discord takes 2000 characters
const LINES: usize = 10;

/// Several things in the same minute are one message
pub fn compose(events: Vec<Event>, at: i64) -> Message {
    if let [e] = &events[..] { return Message { title: e.title.clone(), body: e.body.clone(), events, at }; }
    let mut lines: Vec<String> = events.iter().take(LINES).map(|e| e.title.clone()).collect();
    if events.len() > LINES { lines.push(format!("and {} more", events.len() - LINES)); }
    Message { title: format!("{} alerts from Hunt", events.len()), body: lines.join("\n"), events, at }
}

pub fn test_message(at: i64) -> Message { Message { title: "Test from Hunt".into(), body: "Alerts will look like this.".into(), events: vec![], at } }

/// A name from a process, a container or another machine: one short line, nothing invisible
pub fn plain(s: &str, max: usize) -> String {
    let hidden = |c: char| matches!(c, '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{FEFF}' | '\u{E0000}'..='\u{E007F}');
    let line: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).filter(|c| !hidden(*c)).collect();
    let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= max { line } else { line.chars().take(max - 1).collect::<String>() + "…" }
}

/// Discord: no Markdown, no links, and no mention even if allowed_mentions were ignored
fn discord(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_punctuation() && !matches!(c, '.' | ',' | '\'' | '%' | '/' | '@') { out.push('\\'); }
        out.push(c);
        if c == '@' { out.push('\u{200B}'); }
    }
    out.replace("://", ":\u{200B}//")
}
/// Slack's three special characters, as its docs say; <!channel> and <@U1> need the first one
fn slack(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('@', "@\u{200B}") }

/// The body each service takes. Kuma has none: it's all in the address
fn payload(s: Service, topic: &str, m: &Message) -> Value {
    let text = |f: fn(&str) -> String| if m.body.is_empty() { String::new() } else { format!("\n{}", f(&m.body)) };
    let bad = m.events.iter().any(|e| !e.cleared);
    match s {
        Service::Ntfy => {
            let mut v = json!({ "topic": topic, "title": m.title, "message": if m.body.is_empty() { &m.title } else { &m.body }, "priority": if bad { 4 } else { 3 } });
            if m.body.is_empty() { v.as_object_mut().unwrap().remove("title"); } // not the same line twice
            if !m.events.is_empty() { v["tags"] = json!([if bad { "warning" } else { "white_check_mark" }]); }
            v
        }
        // flags 4: no preview of an address that turns up in a name
        Service::Discord => json!({ "username": "Hunt", "content": format!("**{}**{}", discord(&m.title), text(discord)).chars().take(2000).collect::<String>(), "allowed_mentions": { "parse": [] }, "flags": 4 }),
        Service::Slack => json!({ "text": format!("{}{}", slack(&m.title), text(slack)), "mrkdwn": false, "link_names": false, "unfurl_links": false, "unfurl_media": false }),
        Service::Webhook | Service::Kuma => json!({ "source": "Hunt", "title": m.title, "message": m.body, "at": crate::ports::iso(m.at),
            "events": m.events.iter().map(|e| json!({ "event": e.key.0, "state": if e.cleared { "cleared" } else { "problem" }, "title": e.title, "message": e.body, "at": crate::ports::iso(e.at) })).collect::<Vec<_>>() }),
    }
}

/// An address on this Mac or its own networks, Tailscale's range included
fn private(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(a) => a.is_private() || a.is_loopback() || a.is_link_local() || (a.octets()[0] == 100 && a.octets()[1] & 0xc0 == 64),
        IpAddr::V6(a) => a.is_loopback() || a.segments()[0] & 0xfe00 == 0xfc00 || a.segments()[0] & 0xffc0 == 0xfe80,
    }
}

/// A pasted address, checked against what its service gives out
pub fn address(s: Service, raw: &str) -> Result<Url, String> {
    let raw = raw.trim();
    let not_one = "Paste the whole address, starting with https://";
    if raw.len() > 2000 { return Err("That address is too long".into()); }
    let mut u = Url::parse(raw).map_err(|_| not_one)?;
    if !matches!(u.scheme(), "http" | "https") || u.host_str().is_none_or(str::is_empty) { return Err(not_one.into()); }
    u.set_fragment(None);
    let path: Vec<&str> = u.path().split('/').filter(|p| !p.is_empty()).collect();
    let word = |p: &str| p.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b));
    let official = |hosts: &[&str]| u.scheme() == "https" && u.port().is_none() && u.username().is_empty() && u.password().is_none() && hosts.contains(&u.host_str().unwrap_or(""));
    match s {
        Service::Discord => {
            let hook = path.iter().position(|p| *p == "webhooks").map(|i| &path[i + 1..]);
            let ok = path.first() == Some(&"api") && matches!(hook, Some([id, token]) if id.bytes().all(|b| b.is_ascii_digit()) && word(token));
            if !ok || !official(&["discord.com", "discordapp.com", "ptb.discord.com", "canary.discord.com"]) { return Err("A Discord webhook starts with https://discord.com/api/webhooks/".into()); }
        }
        Service::Slack => if !(matches!(path[..], ["services", _, _, _]) && official(&["hooks.slack.com", "hooks.slack-gov.com"])) {
            return Err("A Slack webhook starts with https://hooks.slack.com/services/".into());
        },
        Service::Ntfy => {
            if !path.last().is_some_and(|t| t.len() <= 64 && word(t)) { return Err("Add your topic to the address, like https://ntfy.sh/your-topic".into()); }
            u.set_query(None);
        }
        Service::Kuma => {
            if !matches!(path[..], [.., "api", "push", t] if word(t)) { return Err("Paste the Push URL of a Push monitor. It has /api/push/ in it".into()); }
            u.set_query(None); // it comes with ?status=up&msg=OK&ping=, which Hunt fills in
        }
        Service::Webhook => {}
    }
    if u.scheme() == "http" { if let Some(ip) = literal(&u) { if !private(ip) { return Err(LAN_ONLY.into()); } } }
    Ok(u)
}

fn literal(u: &Url) -> Option<IpAddr> { u.host_str()?.trim_matches(['[', ']']).parse().ok() }

/// The host alone: the rest of the address is as good as a password
pub fn host(u: &Url) -> String {
    format!("{}{}", u.host_str().unwrap_or(""), u.port().map(|p| format!(":{p}")).unwrap_or_default())
}
/// What the page shows of an address
pub fn masked(u: &Url) -> String { format!("{}{}/••••••", if u.scheme() == "http" { "http://" } else { "" }, host(u)) }

/// Where plain http may go: this address's private ones, looked up now and used as they are, so a
/// name can't lead a message out of your network
pub async fn on_lan(u: &Url) -> Result<Vec<SocketAddr>, Fail> {
    let port = u.port_or_known_default().unwrap_or(80);
    let all: Vec<SocketAddr> = match literal(u) {
        Some(ip) => vec![(ip, port).into()],
        None => tokio::time::timeout(secs(4), tokio::net::lookup_host((u.host_str().unwrap_or(""), port))).await.ok().and_then(Result::ok)
            .map(Iterator::collect).unwrap_or_default(),
    };
    near(all).ok_or_else(|| fail(format!("Couldn't find {}", host(u)), true))?
}

/// None when there's no address at all
fn near(all: Vec<SocketAddr>) -> Option<Result<Vec<SocketAddr>, Fail>> {
    if all.is_empty() { return None; }
    let near: Vec<SocketAddr> = all.into_iter().filter(|a| private(a.ip())).collect();
    Some(if near.is_empty() { Err(fail(LAN_ONLY, false)) } else { Ok(near) })
}

fn unreachable(e: &reqwest::Error, host: &str) -> Fail {
    let mut why: Option<&dyn std::error::Error> = std::error::Error::source(e);
    let mut cert = false;
    while let Some(s) = why { cert |= s.to_string().to_lowercase().contains("certificate"); why = s.source(); }
    let f = fail(if e.is_timeout() && !e.is_connect() { format!("{host} didn't answer in time") } else if cert { format!("{host}'s certificate isn't trusted by this Mac") } else { format!("Couldn't reach {host}") }, true);
    Fail { maybe: !e.is_connect(), ..f } // once connected, the message was on its way
}

fn refused(s: Service, status: u16, host: &str) -> Fail {
    let hook = matches!(s, Service::Discord | Service::Slack);
    match status {
        300..=399 => Fail { maybe: true, ..fail(format!("{host} sends messages on to another address. Use that address here"), false) },
        504 => Fail { maybe: true, ..fail(format!("{host} had a problem (504)"), true) }, // what's behind it was slow, and may have it
        401 | 403 if !hook => fail(format!("{host} didn't let Hunt in. Check the access token"), false),
        400 | 401 | 403 | 404 | 410 if hook => fail(format!("{host} didn't accept it. The webhook may have been deleted"), false),
        404 | 410 => fail(if s == Service::Kuma { "No active Push monitor has this address".into() } else { format!("{host} has nothing at this address") }, false),
        429 => fail(format!("{host} says there were too many messages. Wait a few minutes"), true),
        408 | 500..=599 => fail(format!("{host} had a problem ({status})"), true),
        _ => fail(format!("{host} answered {status}"), false),
    }
}

async fn post(http: &reqwest::Client, s: Service, target: Url, host: &str, host_header: Option<String>, token: &str, body: Option<&Value>) -> Result<(), Fail> {
    let mut r = if body.is_some() { http.post(target) } else { http.get(target) }.timeout(secs(10)).header("User-Agent", "Hunt");
    if let Some(h) = host_header { r = r.header("Host", h); }
    if !token.is_empty() { r = r.bearer_auth(token); }
    if let Some(b) = body { r = r.json(b); }
    let mut res = r.send().await.map_err(|e| unreachable(&e, host))?;
    let status = res.status().as_u16();
    if !(200..300).contains(&status) { return Err(refused(s, status, host)); }
    if s == Service::Kuma {
        // anything else that answers 200 here isn't Kuma, and its monitor would never see this
        let first = res.chunk().await.map_err(|e| unreachable(&e, host))?.unwrap_or_default();
        if serde_json::from_slice::<Value>(&first).ok().is_none_or(|v| v["ok"] != json!(true)) { return Err(fail(format!("{host} didn't answer like Uptime Kuma"), false)); }
    }
    Ok(())
}

/// `http` must not follow redirects: a message goes to the host you gave, or nowhere
async fn deliver(http: &reqwest::Client, s: Service, u: Url, token: &str, body: Option<&Value>) -> Result<(), Fail> {
    let name = host(&u);
    if u.scheme() == "https" { return post(http, s, u, &name, None, token, body).await; }
    let mut last = Err(fail(format!("Couldn't reach {name}"), true));
    // localhost is ::1 and 127.0.0.1, and a server may listen on one of them; a name may keep a dead address too
    for a in on_lan(&u).await?.into_iter().take(3) {
        let mut target = u.clone();
        let _ = target.set_ip_host(a.ip());
        last = post(http, s, target, &name, Some(name.clone()), token, body).await;
        if !matches!(&last, Err(f) if !f.maybe && f.msg.starts_with("Couldn't reach")) { break; }
    }
    last
}

pub async fn message(http: &reqwest::Client, s: Service, url: &str, token: &str, m: &Message) -> Result<(), Fail> {
    let mut u = address(s, url).map_err(|e| fail(e, false))?;
    let mut topic = String::new();
    if s == Service::Ntfy {
        // the JSON form takes any language in the title, and is posted to the server, not the topic
        topic = u.path().trim_end_matches('/').rsplit('/').next().unwrap_or("").to_string();
        let root = u.path().trim_end_matches('/').strip_suffix(&topic).unwrap_or("/").to_string();
        u.set_path(&root);
    }
    deliver(http, s, u, token, Some(&payload(s, &topic, m))).await
}

/// Uptime Kuma keeps its own state: it hears from Hunt every minute, and alerts when it's told
/// "down" or hears nothing
pub async fn heartbeat(http: &reqwest::Client, url: &str, problems: &[String]) -> Result<(), Fail> {
    let mut u = address(Service::Kuma, url).map_err(|e| fail(e, false))?;
    let msg = if problems.is_empty() { "OK".into() } else { plain(&problems.join(", "), 200) };
    u.query_pairs_mut().append_pair("status", if problems.is_empty() { "up" } else { "down" }).append_pair("msg", &msg).append_pair("ping", "");
    deliver(http, Service::Kuma, u, "", None).await
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::engine::Kind;
    use super::*;
    use std::sync::{atomic::{AtomicU16, Ordering}, Arc, Mutex};

    fn event(title: &str, cleared: bool) -> Event { Event { key: (Kind::Offline, String::new()), cleared, title: title.into(), body: if cleared { String::new() } else { "No answer".into() }, at: 0 } }
    const DISCORD: &str = "https://discord.com/api/webhooks/123/made-up_token";
    const SLACK: &str = "https://hooks.slack.com/services/T0/B0/madeup";

    #[test]
    fn addresses_each_service_takes() {
        for (s, ok) in [(Service::Discord, DISCORD), (Service::Discord, "https://discord.com/api/v10/webhooks/123/abc?thread_id=9"), (Service::Slack, SLACK),
            (Service::Ntfy, "https://ntfy.sh/made-up"), (Service::Ntfy, "http://192.168.1.4:8080/made-up"), (Service::Ntfy, " http://nas.local/made-up "),
            (Service::Kuma, "http://10.0.0.2:3001/api/push/abc?status=up&msg=OK&ping="), (Service::Webhook, "https://example.com/in?key=1"),
            (Service::Webhook, "http://localhost:9000/"), (Service::Webhook, "http://[fd00::1]/x"), (Service::Webhook, "http://100.101.2.3/x")] {
            assert!(address(s, ok).is_ok(), "{ok}: {:?}", address(s, ok).err());
        }
        assert_eq!(address(Service::Kuma, "https://k.example.com/api/push/abc?status=up&msg=OK#x").unwrap().as_str(), "https://k.example.com/api/push/abc");
        for (s, bad) in [(Service::Discord, "https://discord.com.evil.example/api/webhooks/1/a"), (Service::Discord, "http://discord.com/api/webhooks/1/a"),
            (Service::Discord, "https://discord.com/api/webhooks/1"), (Service::Discord, "https://x@discord.com/api/webhooks/1/a"), (Service::Slack, "https://hooks.slack.com/x"),
            (Service::Slack, "https://hooks.slack.com:8443/services/a/b/c"), (Service::Ntfy, "https://ntfy.sh/"), (Service::Ntfy, "https://ntfy.sh/a%20b"), (Service::Kuma, "https://k.example.com/dashboard"),
            (Service::Webhook, "http://8.8.8.8/x"), (Service::Webhook, "http://[::ffff:8.8.8.8]/x"), (Service::Webhook, "http://0x08080808/x"), (Service::Webhook, "http://100.128.0.1/"),
            (Service::Webhook, "file:///etc/passwd"), (Service::Webhook, "ftp://10.0.0.1/"), (Service::Webhook, "example.com/x"), (Service::Webhook, "")] {
            assert!(address(s, bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn only_the_host_is_shown() {
        for (url, shown) in [(DISCORD, "discord.com/••••••"), ("http://me:pass@nas.local:8080/made-up?auth=x", "http://nas.local:8080/••••••")] {
            assert_eq!(masked(&Url::parse(url).unwrap()), shown);
        }
    }

    #[test]
    fn names_cannot_ping_format_or_link() {
        let name = "<!channel> <@U1> @everyone **x** [a](https://evil.example) `b` _c_";
        let m = compose(vec![event(name, false)], 0);
        let d = payload(Service::Discord, "", &m);
        assert_eq!(d["allowed_mentions"], json!({ "parse": [] }));
        let text = d["content"].as_str().unwrap();
        assert!(!text.contains("@everyone") && !text.contains(" <") && !text.contains("://") && text.contains(r"\*\*x\*\*") && text.contains(r"\`b\`"), "{text}");
        let s = payload(Service::Slack, "", &m);
        let text = s["text"].as_str().unwrap();
        assert!(!text.contains('<') && !text.contains('>') && !text.contains("@everyone") && s["mrkdwn"] == false, "{text}");
        assert_eq!(payload(Service::Webhook, "", &m)["title"], name, "JSON carries it as it is");
        assert_eq!(plain("a\nb\t\u{202E}c\u{200B}  d\u{0}", 60), "a b c d");
        assert_eq!(plain(&"é".repeat(80), 60).chars().count(), 60);
    }

    #[test]
    fn a_busy_minute_is_one_message() {
        let m = compose((0..14).map(|i| event(&format!("m{i} is offline"), false)).collect(), 0);
        assert_eq!(m.title, "14 alerts from Hunt");
        assert_eq!(m.body.lines().count(), 11);
        assert!(m.body.ends_with("and 4 more"));
        let longest = compose((0..14).map(|_| event(&"_".repeat(160), false)).collect(), 0);
        assert!(payload(Service::Discord, "", &longest)["content"].as_str().unwrap().chars().count() <= 2000);
        assert_eq!(payload(Service::Webhook, "", &m)["events"].as_array().unwrap().len(), 14);
        let n = payload(Service::Ntfy, "made-up", &compose(vec![event("nas is back", true)], 0));
        assert_eq!(n, json!({ "topic": "made-up", "message": "nas is back", "priority": 3, "tags": ["white_check_mark"] }));
    }

    pub(in super::super) type Seen = Arc<Mutex<Vec<(String, Value)>>>;
    /// A server on this Mac standing in for the services: answers `status`, remembers what came
    pub(in super::super) async fn fake(status: u16, answer: &'static str) -> (String, Seen) { moody(Arc::new(AtomicU16::new(status)), answer).await }
    /// The same, with a status that can change meanwhile; 0 takes the message and never answers
    pub(in super::super) async fn moody(status: Arc<AtomicU16>, answer: &'static str) -> (String, Seen) {
        let seen: Seen = Default::default();
        let s = seen.clone();
        let app = axum::Router::new().fallback(move |req: axum::extract::Request| { let (s, status) = (s.clone(), status.load(Ordering::Relaxed)); async move {
            let head = format!("{} {} host={} auth={}", req.method(), req.uri(), req.headers()["host"].to_str().unwrap(), req.headers().get("authorization").map_or("", |v| v.to_str().unwrap()));
            let body = axum::body::to_bytes(req.into_body(), 1 << 20).await.unwrap();
            s.lock().unwrap().push((head, serde_json::from_slice(&body).unwrap_or(Value::Null)));
            if status == 0 { std::future::pending::<()>().await; }
            (axum::http::StatusCode::from_u16(status).unwrap(), [("location", "/elsewhere")], answer)
        } });
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = format!("http://localhost:{}", l.local_addr().unwrap().port());
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        (at, seen)
    }
    fn http() -> reqwest::Client {
        let _ = rustls::crypto::ring::default_provider().install_default();
        crate::state::test_ctx(tempfile::tempdir().unwrap().path()).local_http.clone() // the app's own, with its rules on redirects
    }

    #[test]
    fn a_name_leads_only_to_your_own_network() {
        let at = |ips: &[&str]| near(ips.iter().map(|i| SocketAddr::new(i.parse().unwrap(), 80)).collect());
        assert_eq!(at(&["8.8.8.8", "2001:4860:4860::8888"]), Some(Err(fail(LAN_ONLY, false))));
        assert_eq!(at(&["8.8.8.8", "10.0.0.2"]).unwrap().unwrap(), ["10.0.0.2:80".parse().unwrap()], "only the private one is used");
        assert_eq!(at(&[]), None);
    }

    #[tokio::test]
    async fn messages_reach_a_server_on_this_mac() {
        let (at, seen) = fake(200, r#"{"ok":true}"#).await;
        let (h, m) = (http(), compose(vec![event("nas is offline", false)], 0));
        message(&h, Service::Ntfy, &format!("{at}/made-up"), "tk_x", &m).await.unwrap();
        message(&h, Service::Webhook, &format!("{at}/in?key=1"), "", &m).await.unwrap();
        heartbeat(&h, &format!("{at}/api/push/abc?status=up"), &[]).await.unwrap();
        heartbeat(&h, &format!("{at}/api/push/abc"), &["a & b is offline".into(), "c".into()]).await.unwrap();
        let s = seen.lock().unwrap();
        let host = at.trim_start_matches("http://");
        assert_eq!(s[0].0, format!("POST / host={host} auth=Bearer tk_x"));
        assert_eq!((s[0].1["topic"].clone(), s[0].1["title"].clone()), (json!("made-up"), json!("nas is offline")));
        assert_eq!(s[1].0, format!("POST /in?key=1 host={host} auth="));
        assert_eq!(s[1].1["events"][0], json!({ "event": "offline", "state": "problem", "title": "nas is offline", "message": "No answer", "at": "1970-01-01T00:00:00.000Z" }));
        assert!(s[2].0.starts_with("GET /api/push/abc?status=up&msg=OK&ping= "), "{}", s[2].0);
        assert!(s[3].0.starts_with("GET /api/push/abc?status=down&msg=a+%26+b+is+offline%2C+c&ping= "), "{}", s[3].0);
    }

    /// A server that takes a connection and does `then` with it, and how a message to it failed
    async fn cut(scheme: &str, then: impl AsyncFn(tokio::net::TcpStream) + 'static) -> Fail {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("{scheme}://127.0.0.1:{}/in", l.local_addr().unwrap().port());
        let (h, m) = (http(), test_message(0));
        let serve = async { loop { then(l.accept().await.unwrap().0).await } };
        tokio::select! { r = message(&h, Service::Webhook, &url, "", &m) => r.unwrap_err(), _ = serve => unreachable!() }
    }
    async fn read(s: &mut tokio::net::TcpStream) { tokio::io::AsyncReadExt::read(s, &mut [0; 4096]).await.unwrap(); }

    #[tokio::test]
    async fn only_a_message_that_was_sent_may_have_arrived() {
        let hung_up = cut("http", async |mut s| read(&mut s).await).await;
        assert!(hung_up.maybe && hung_up.again, "{hung_up:?}");
        // the clock jumps to the timeout once the message is there
        let slow = cut("http", async |mut s| { read(&mut s).await; tokio::time::pause(); std::future::pending::<()>().await }).await;
        assert!(slow.maybe && slow.again && slow.msg.contains("in time"), "{slow:?}");
        tokio::time::resume();
        let never_open = cut("https", async |mut s| { read(&mut s).await; tokio::time::pause(); std::future::pending::<()>().await }).await;
        assert!(!never_open.maybe && never_open.again && never_open.msg.contains("Couldn't reach"), "deliver tries a name's next address on this: {never_open:?}");
        tokio::time::resume();
        assert!(!message(&http(), Service::Webhook, "http://127.0.0.1:1/x", "", &test_message(0)).await.unwrap_err().maybe);
        for (status, maybe) in [(302, true), (504, true), (403, false), (429, false), (503, false)] { assert_eq!(refused(Service::Webhook, status, "h").maybe, maybe, "{status}"); }
    }

    #[tokio::test]
    async fn failures_say_what_to_do_and_never_the_address() {
        let (h, m) = (http(), test_message(0));
        for (status, again, words) in [(302, false, "another address"), (403, false, "access token"), (404, false, "nothing at"), (429, true, "too many"), (503, true, "(503)")] {
            let (at, seen) = fake(status, "secret-topic").await;
            let f = message(&h, Service::Ntfy, &format!("{at}/secret-topic"), "tk_secret", &m).await.unwrap_err();
            assert!(f.again == again && f.msg.contains(words) && !f.msg.contains("secret"), "{f:?}");
            assert_eq!(seen.lock().unwrap().len(), 1, "a redirect isn't followed");
        }
        let (at, _) = fake(200, "<html>").await;
        assert!(heartbeat(&h, &format!("{at}/api/push/abc"), &[]).await.unwrap_err().msg.contains("Uptime Kuma"));
        let f = message(&h, Service::Webhook, "http://127.0.0.1:1/secret", "", &m).await.unwrap_err();
        assert_eq!(f, fail("Couldn't reach 127.0.0.1:1", true));
    }
}
