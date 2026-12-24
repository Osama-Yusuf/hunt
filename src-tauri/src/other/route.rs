//! The usage history's network total: a minute is only measured on one interface.
use std::sync::Mutex;

type Bytes = (u64, u64);

/// The default route's byte counters. None right after the route moved: another interface has its
/// own counters, and the traffic of its whole life isn't this minute's.
pub fn bytes() -> Option<Bytes> {
    static LAST: Mutex<Option<String>> = Mutex::new(None);
    steady(&mut LAST.lock().unwrap(), crate::sys::default_iface(), crate::sys::iface_bytes)
}

fn steady(last: &mut Option<String>, now: Option<String>, read: impl Fn(&str) -> Option<Bytes>) -> Option<Bytes> {
    let moved = last.is_some() && *last != now;
    *last = now;
    if moved { None } else { read(last.as_deref()?) }
}

#[cfg(test)]
#[test]
fn a_minute_never_spans_two_interfaces() {
    let read = |i: &str| Some(if i == "eth0" { (1000, 10) } else { (900_000_000, 10) });
    let mut last = None;
    let mut at = |i: Option<&str>| steady(&mut last, i.map(String::from), read);
    assert_eq!(at(Some("eth0")), Some((1000, 10)));
    assert_eq!(at(Some("wlan0")), None, "its counter isn't measured against eth0's");
    assert_eq!(at(Some("wlan0")), Some((900_000_000, 10)));
    assert_eq!((at(None), at(Some("eth0"))), (None, Some((1000, 10))), "offline gave no reading to measure from");
}
