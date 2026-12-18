//! Keeping spam out without accounts. Sharing a tune takes no sign-in, so
//! these layers do the work instead:
//!
//! 1. **Nothing to gain** (tune.rs, pages.rs): a tune is numbers plus a few
//!    short texts that can't contain links. Pages tell search engines not to
//!    index them. Our own search only shows what someone looks for: there is
//!    no list of new tunes to get onto, and only admins choose what the start
//!    page shows.
//! 2. **Proof of work** (here): every share costs the sender's computer some
//!    work, about a second for a pilot. It gets harder for a sender who
//!    shares a lot, and for everyone while the whole site is being flooded.
//! 3. **Limits** (here): per sender and for the whole site, so a flood stays
//!    small whatever it costs.
//! 4. **Duplicates** (api.rs): the same tune again gives the existing link.
//! 5. **Reports** (pages.rs, db.rs): one report takes a tune out of the
//!    search, and one that several visitors report is hidden, until an admin
//!    has looked at it.
//! 6. **Admins** (admin.rs) can hide and delete, also everything from one
//!    sender at once.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;

use ring::{digest, hmac};

use crate::db::{now, random_token};

const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;

/// How long a challenge can be used.
pub const CHALLENGE_SECONDS: i64 = 600;

/// Leading zero bits: 2^18 hashes on average, about a second in a browser.
pub const BASE_DIFFICULTY: u32 = 18;
/// 2^23 hashes, half a minute. More would lock out phones.
pub const MAX_DIFFICULTY: u32 = 23;

pub struct Limits {
    pub shares_per_hour: usize,
    pub shares_per_day: usize,
    /// Everyone together.
    pub site_shares_per_hour: usize,
    pub site_shares_per_day: usize,
    pub reports_per_day: usize,
}

pub const LIMITS: Limits = Limits {
    shares_per_hour: 6,
    shares_per_day: 20,
    site_shares_per_hour: 120,
    site_shares_per_day: 600,
    reports_per_day: 10,
};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    Share,
    Report,
}

#[derive(Default)]
struct State {
    /// When each sender did something, within the last day.
    senders: HashMap<(Action, String), Vec<i64>>,
    site_shares: Vec<i64>,
    /// Challenges that were used, with when they expire anyway.
    used: HashMap<String, i64>,
}

pub struct Guard {
    key: hmac::Key,
    state: Mutex<State>,
    base_difficulty: u32,
}

pub enum Refused {
    Sender,
    Site,
}

fn since(times: &[i64], start: i64) -> usize {
    times.iter().filter(|t| **t > start).count()
}

impl Guard {
    pub fn new(secret: &str, base_difficulty: u32) -> Guard {
        Guard {
            key: hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes()),
            state: Mutex::new(State::default()),
            base_difficulty,
        }
    }

    /// A keyed hash, hex, 128 bits.
    pub fn keyed_hash(&self, purpose: &str, value: &str) -> String {
        let tag = hmac::sign(&self.key, format!("{purpose}\n{value}").as_bytes());
        hex(&tag.as_ref()[..16])
    }

    /// Stands for a sender without storing their IP address.
    pub fn sender(&self, ip: IpAddr) -> String {
        self.keyed_hash("sender", &network(ip))
    }

    /// The work asked of a sender right now.
    fn difficulty(&self, sender: &str) -> u32 {
        let state = self.state.lock().unwrap();
        let now = now();
        let mine = state
            .senders
            .get(&(Action::Share, sender.to_string()))
            .map_or(0, |t| since(t, now - DAY));
        let site = since(&state.site_shares, now - HOUR);
        // Twice the work for every share after the third in a day, and
        // whenever the site's hourly shares double beyond 15.
        let extra_mine = mine.saturating_sub(2) as u32;
        let extra_site = (site / 15 + 1).ilog2();
        (self.base_difficulty + extra_mine + extra_site).min(MAX_DIFFICULTY.max(self.base_difficulty))
    }

    /// A challenge and its difficulty. Nothing is stored for it: the
    /// signature says it is ours.
    pub fn challenge(&self, sender: &str) -> (String, u32) {
        let difficulty = self.difficulty(sender);
        let body = format!("1.{}.{difficulty}.{}", now() + CHALLENGE_SECONDS, random_token(16));
        (format!("{body}.{}", self.keyed_hash("challenge", &body)), difficulty)
    }

    /// Checks a solved challenge and uses it up.
    pub fn redeem(&self, challenge: &str, nonce: &str) -> Result<(), &'static str> {
        const INVALID: &str = "The proof of work is not valid. Please try again.";
        if challenge.len() > 200 || nonce.is_empty() || nonce.len() > 32 {
            return Err(INVALID);
        }
        let (body, signature) = challenge.rsplit_once('.').ok_or(INVALID)?;
        // Comparing hashes tells nothing about the signature by its timing.
        let expected = self.keyed_hash("challenge", body);
        if sha256_hex(expected.as_bytes()) != sha256_hex(signature.as_bytes()) {
            return Err(INVALID);
        }
        let mut parts = body.split('.').skip(1);
        let mut number = || parts.next().and_then(|p| p.parse::<i64>().ok()).ok_or(INVALID);
        let (expires, difficulty) = (number()?, number()?);
        if expires <= now() {
            return Err("That took too long. Please try again.");
        }
        if i64::from(work(challenge, nonce)) < difficulty {
            return Err(INVALID);
        }
        let mut state = self.state.lock().unwrap();
        if state.used.insert(challenge.to_string(), expires).is_some() {
            return Err(INVALID);
        }
        Ok(())
    }

    /// Counts a share, unless the sender or the whole site is over its limit.
    pub fn count_share(&self, sender: &str) -> Result<(), Refused> {
        let now = now();
        let mut state = self.state.lock().unwrap();
        let mine = state.senders.entry((Action::Share, sender.to_string())).or_default();
        if since(mine, now - HOUR) >= LIMITS.shares_per_hour || since(mine, now - DAY) >= LIMITS.shares_per_day {
            return Err(Refused::Sender);
        }
        if since(&state.site_shares, now - HOUR) >= LIMITS.site_shares_per_hour
            || since(&state.site_shares, now - DAY) >= LIMITS.site_shares_per_day
        {
            return Err(Refused::Site);
        }
        state
            .senders
            .entry((Action::Share, sender.to_string()))
            .or_default()
            .push(now);
        state.site_shares.push(now);
        Ok(())
    }

    /// Whether a sender may still do something that is only limited per sender.
    pub fn allowed(&self, action: Action, sender: &str) -> bool {
        let (max, window) = match action {
            Action::Share => (LIMITS.shares_per_day, DAY),
            Action::Report => (LIMITS.reports_per_day, DAY),
        };
        let state = self.state.lock().unwrap();
        state
            .senders
            .get(&(action, sender.to_string()))
            .is_none_or(|t| since(t, now() - window) < max)
    }

    pub fn count(&self, action: Action, sender: &str) {
        let mut state = self.state.lock().unwrap();
        let times = state.senders.entry((action, sender.to_string())).or_default();
        // Enough to be over every limit; keeps a flood from using up memory.
        if times.len() < 100 {
            times.push(now());
        }
    }

    /// Forgets what no longer counts.
    pub fn cleanup(&self) {
        let now = now();
        let mut state = self.state.lock().unwrap();
        state.used.retain(|_, expires| *expires > now);
        state.site_shares.retain(|t| *t > now - DAY);
        state.senders.retain(|_, times| {
            times.retain(|t| *t > now - DAY);
            !times.is_empty()
        });
    }
}

/// Leading zero bits of SHA-256("<challenge>:<nonce>").
pub fn work(challenge: &str, nonce: &str) -> u32 {
    let hash = digest::digest(&digest::SHA256, format!("{challenge}:{nonce}").as_bytes());
    let mut bits = 0;
    for byte in hash.as_ref() {
        bits += byte.leading_zeros();
        if *byte != 0 {
            break;
        }
    }
    bits
}

/// What counts as one sender: an IPv4 address, or an IPv6 /64, which is what
/// one household gets (and where a single computer can pick any address).
fn network(ip: IpAddr) -> String {
    match ip.to_canonical() {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => {
            let s = v6.segments();
            format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
        }
    }
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex(digest::digest(&digest::SHA256, data).as_ref())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solve(challenge: &str, bits: u32) -> String {
        (0u64..)
            .map(|n| n.to_string())
            .find(|n| work(challenge, n) >= bits)
            .unwrap()
    }

    #[test]
    fn challenges_work_once_and_only_unchanged() {
        let guard = Guard::new("secret", 8);
        let (challenge, difficulty) = guard.challenge("a");
        assert_eq!(difficulty, 8);
        let nonce = solve(&challenge, difficulty);
        let wrong = (0u64..)
            .map(|n| n.to_string())
            .find(|n| work(&challenge, n) < difficulty)
            .unwrap();
        assert!(guard.redeem(&challenge, &wrong).is_err());
        assert!(guard.redeem(&challenge, &nonce).is_ok());
        assert!(guard.redeem(&challenge, &nonce).is_err(), "used twice");

        // An easier challenge of one's own making.
        let easy = challenge.replacen(".8.", ".0.", 1);
        assert!(guard.redeem(&easy, "1").is_err());
        // Another server's.
        let (foreign, _) = Guard::new("other", 0).challenge("a");
        assert!(guard.redeem(&foreign, "1").is_err());
        // Expired.
        let body = format!("1.{}.0.x", now() - 1);
        let expired = format!("{body}.{}", guard.keyed_hash("challenge", &body));
        assert!(guard.redeem(&expired, "1").is_err());
    }

    #[test]
    fn sharing_gets_harder_and_then_stops() {
        let guard = Guard::new("secret", 8);
        for n in 0..LIMITS.shares_per_hour {
            assert_eq!(guard.challenge("a").1, 8 + (n as u32).saturating_sub(2));
            assert!(guard.count_share("a").is_ok());
        }
        assert!(matches!(guard.count_share("a"), Err(Refused::Sender)));
        assert_eq!(guard.challenge("b").1, 8, "others aren't affected");

        // A flood from many addresses.
        let mut accepted = LIMITS.shares_per_hour;
        while guard.count_share(&format!("bot{accepted}")).is_ok() {
            accepted += 1;
        }
        assert_eq!(accepted, LIMITS.site_shares_per_hour);
        assert_eq!(guard.challenge("b").1, 11);
    }

    #[test]
    fn senders_are_networks() {
        let guard = Guard::new("secret", 8);
        let sender = |ip: &str| guard.sender(ip.parse().unwrap());
        assert_eq!(sender("2001:db8:1:2::1"), sender("2001:db8:1:2:ffff::9"));
        assert_ne!(sender("2001:db8:1:2::1"), sender("2001:db8:1:3::1"));
        assert_eq!(sender("::ffff:192.0.2.1"), sender("192.0.2.1"));
        assert_ne!(sender("192.0.2.1"), sender("192.0.2.2"));
    }
}
