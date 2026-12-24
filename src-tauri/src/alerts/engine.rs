//! When a reading becomes an alert: twice bad in a row, told once, and once more when it clears.
//! Nothing here reads the Mac or sends anything, so every rule can be tested with made-up minutes.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

/// Ends the name of a machine's key as something to watch, next to whether it answers
pub const CHANGED: &str = "/key";

/// What a channel can ask for
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind { Offline, Ports, Machines, Cpu, Disk, Limits }

pub type Key = (Kind, String);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Problem { pub title: String, pub body: String, pub cleared: String, #[serde(default)] pub at: i64 }

#[derive(Clone, Debug, PartialEq)]
pub enum Now {
    Bad(Problem),
    Good,
    /// couldn't tell this time: neither starts nor clears an alert
    Unknown,
    /// unpaired, unpinned or turned off: forgotten without a word
    Gone,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Event { pub key: Key, pub cleared: bool, pub title: String, pub body: String, pub at: i64 }

/// Readings come a minute apart; a longer hole means the Mac slept or Hunt was busy
const GAP: i64 = 150_000;
const BAD: u32 = 2;

impl Kind {
    /// Machines and ports go down and come back: only one seen up can go down. The rest are
    /// conditions, whose readings waver more, so they clear more slowly.
    fn up_down(self) -> bool { matches!(self, Kind::Offline | Kind::Ports) }
    fn good_needed(self) -> u32 { if self.up_down() { 2 } else { 5 } }
}

#[derive(Default)]
struct Watch { seen_up: bool, bad: u32, good: u32 }

#[derive(Default)]
pub struct Engine {
    watches: HashMap<Key, Watch>,
    /// problems told and not cleared yet
    pub told: BTreeMap<Key, Problem>,
    last: Option<i64>,
}

impl Engine {
    pub fn new(told: BTreeMap<Key, Problem>) -> Self { Engine { told, ..Default::default() } }

    /// It was up since Hunt started, or its going down was told: worth looking for
    pub fn known(&self, k: &Key) -> bool { self.told.contains_key(k) || self.watches.get(k).is_some_and(|w| w.seen_up) }

    /// One minute's readings; `absent` says what it means that a problem isn't among them
    pub fn step(&mut self, now: i64, mut readings: BTreeMap<Key, Now>, absent: impl Fn(&Key) -> Now) -> Vec<Event> {
        for k in self.told.keys().chain(self.watches.keys()) {
            if !readings.contains_key(k) { readings.insert(k.clone(), absent(k)); }
        }
        // just started, or just woke: Wi-Fi and VPNs need a moment, so what looks down doesn't count yet
        let settling = self.last.is_none_or(|l| !(0..=GAP).contains(&(now - l)));
        self.last = Some(now);
        if settling { for w in self.watches.values_mut() { (w.bad, w.good) = (0, 0); } }

        let mut out = vec![];
        for (k, r) in readings {
            let kind = k.0;
            // a changed key is news even when the machine was never seen up
            let must_be_seen = kind.up_down() && !k.1.ends_with(CHANGED);
            let w = self.watches.entry(k.clone()).or_default();
            match r {
                Now::Gone => { self.watches.remove(&k); self.told.remove(&k); }
                Now::Unknown => (w.bad, w.good) = (0, 0),
                Now::Good => {
                    (w.bad, w.good, w.seen_up) = (0, w.good + 1, true);
                    if w.good < kind.good_needed() { continue; }
                    if let Some(p) = self.told.remove(&k) { out.push(Event { key: k.clone(), cleared: true, title: p.cleared, body: String::new(), at: now }); }
                    if !kind.up_down() { self.watches.remove(&k); }
                }
                Now::Bad(_) if settling => {}
                Now::Bad(mut p) => {
                    (w.bad, w.good) = (w.bad + 1, 0);
                    if w.bad < BAD || self.told.contains_key(&k) || must_be_seen && !w.seen_up { continue; }
                    p.at = now;
                    out.push(Event { key: k.clone(), cleared: false, title: p.title.clone(), body: p.body.clone(), at: now });
                    self.told.insert(k, p);
                }
            }
        }
        out
    }

    /// Several machines gone in the same minute with none left answering is most likely this Mac's
    /// own connection: one problem, not one each. `online` is whether the Mac has a network at all.
    pub fn machines(&self, list: Vec<(String, Now)>, online: bool) -> BTreeMap<Key, Now> {
        let key = |id: &str| (Kind::Offline, id.to_string());
        let any_up = list.iter().any(|(_, n)| *n == Now::Good);
        let newly = list.iter().filter(|(id, n)| matches!(n, Now::Bad(_)) && self.known(&key(id)) && !self.told.contains_key(&key(id))).count();
        let together = online && !any_up && newly >= 2;
        let all = if together {
            Now::Bad(Problem {
                title: "None of your machines answer".into(),
                body: "They all stopped at once, so this Mac may have lost its way to them: check its Wi-Fi or VPN.".into(),
                cleared: "Your machines answer again".into(),
                at: 0,
            })
        } else if any_up { Now::Good } else { Now::Unknown };
        let mut out: BTreeMap<Key, Now> = list.into_iter()
            .map(|(id, n)| (key(&id), if matches!(n, Now::Bad(_)) && (!online || together) { Now::Unknown } else { n })).collect();
        out.insert(key(""), all);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const MIN: i64 = 60_000;

    fn bad(t: &str) -> Now { Now::Bad(Problem { title: format!("{t} is down"), body: String::new(), cleared: format!("{t} is back"), at: 0 }) }
    /// One thing read once a minute: u(p), d(own), ? unknown, z an hour's sleep first. What was told, by minute
    fn run(kind: Kind, minutes: &str) -> Vec<(usize, &'static str)> {
        let (mut e, mut now, mut out, mut i) = (Engine::default(), 0, vec![], 0);
        for ch in minutes.chars() {
            if ch == 'z' { now += 60 * MIN; continue; }
            now += MIN;
            let r = match ch { 'u' => Now::Good, 'd' => bad("x"), _ => Now::Unknown };
            for ev in e.step(now, BTreeMap::from([((kind, "x".into()), r)]), |_| Now::Gone) { out.push((i, if ev.cleared { "back" } else { "down" })); }
            i += 1;
        }
        out
    }

    #[test]
    fn down_is_told_once_and_so_is_back() {
        assert_eq!(run(Kind::Offline, "uuddddduuuu"), [(3, "down"), (8, "back")]);
        assert_eq!(run(Kind::Ports, "uudduudduu"), [(3, "down"), (5, "back"), (7, "down"), (9, "back")], "a second outage is a new problem");
    }

    #[test]
    fn flapping_says_nothing_new() {
        assert_eq!(run(Kind::Offline, "uudududududu"), []);
        assert_eq!(run(Kind::Offline, "uuddududdudduu"), [(3, "down"), (13, "back")]);
        assert_eq!(run(Kind::Machines, "uddudduuuudduuuuu"), [(2, "down"), (16, "back")], "a container restarting in a loop is up now and then");
    }

    #[test]
    fn launch_is_quiet_about_what_was_never_up() {
        assert_eq!(run(Kind::Offline, "dddddd"), []);
        assert_eq!(run(Kind::Ports, "ddduudd"), [(6, "down")]);
        assert_eq!(run(Kind::Disk, "dddd"), [(2, "down")], "a full disk is news whenever it's found");
    }

    #[test]
    fn what_was_told_before_a_restart_is_not_told_again() {
        let key = (Kind::Disk, String::new());
        let Now::Bad(p) = bad("disk") else { unreachable!() };
        let mut e = Engine::new(BTreeMap::from([(key.clone(), p)]));
        let mut step = |n: i64, r: Now| e.step(n * MIN, BTreeMap::from([(key.clone(), r)]), |_| Now::Gone).into_iter().map(|e| e.title).collect::<Vec<_>>();
        for n in 1..6 { assert!(step(n, bad("disk")).is_empty()); }
        let cleared: Vec<_> = (6..12).flat_map(|n| step(n, Now::Good)).collect();
        assert_eq!(cleared, ["disk is back"]);
    }

    #[test]
    fn waking_up_does_not_count_as_down() {
        assert_eq!(run(Kind::Offline, "uuzduuuzduu"), []);
        assert_eq!(run(Kind::Offline, "uudzduu"), [], "one bad reading on each side of a sleep isn't two in a row");
        assert_eq!(run(Kind::Offline, "uuzddd"), [(4, "down")], "still down once it has settled");
    }

    #[test]
    fn unknown_neither_starts_nor_clears() {
        assert_eq!(run(Kind::Offline, "uud?d?d"), []);
        assert_eq!(run(Kind::Offline, "uudd????uu"), [(3, "down"), (9, "back")]);
    }

    /// Two machines and, last, whether the Mac has a network: "ud+" is a up, b down, network there
    fn pair(minutes: &[&str]) -> Vec<String> {
        let mut e = Engine::default();
        let mut out = vec![];
        for (i, m) in minutes.iter().enumerate() {
            let m: Vec<char> = m.chars().collect();
            let one = |id: &str, c| (id.to_string(), if c == 'u' { Now::Good } else { bad(id) });
            let r = e.machines(vec![one("a", m[0]), one("b", m[1])], m[2] == '+');
            out.extend(e.step(i as i64 * MIN, r, |_| Now::Gone).into_iter().map(|e| e.title));
        }
        out
    }

    #[test]
    fn all_machines_at_once_is_one_message_about_this_mac() {
        assert_eq!(pair(&["uu+", "uu+", "dd+", "dd+", "dd+", "uu+", "uu+"]), ["None of your machines answer", "Your machines answer again"]);
        assert_eq!(pair(&["uu+", "uu+", "dd-", "dd-", "dd-", "uu+", "uu+"]), Vec::<String>::new(), "no network here: nothing to say about them");
    }

    #[test]
    fn one_machine_stays_its_own_problem() {
        assert_eq!(pair(&["uu+", "ud+", "ud+", "uu+", "uu+"]), ["b is down", "b is back"]);
        assert_eq!(pair(&["uu+", "ud+", "ud+", "dd+", "dd+"]), ["b is down", "a is down"], "one after the other isn't at once");
        assert_eq!(pair(&["uu+", "dd+", "dd+", "ud+", "ud+", "uu+", "uu+"]),
            ["None of your machines answer", "Your machines answer again", "b is down", "b is back"], "one of them really was down");
    }

    #[test]
    fn unpaired_or_unpinned_is_forgotten_quietly() {
        let mut e = Engine::default();
        let k: Key = (Kind::Ports, "3000".into());
        for n in 1..5 { e.step(n * MIN, BTreeMap::from([(k.clone(), if n < 3 { Now::Good } else { bad("3000") })]), |_| Now::Gone); }
        assert!(e.told.contains_key(&k));
        assert!(e.step(5 * MIN, BTreeMap::new(), |_| Now::Gone).is_empty());
        assert!(e.told.is_empty() && !e.known(&k));
    }
}
