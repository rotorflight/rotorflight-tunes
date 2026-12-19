//! What a shared tune is. The Configurator sends it as JSON, and only what is
//! described here is accepted: numbers in plausible ranges and a few short
//! text fields without links. There is nothing in it a spammer could use,
//! which is the first line of defence (see spam.rs for the others).

use serde::{Deserialize, Serialize};

use crate::cli::firmware_rates;

pub const MAX_PROFILES: usize = 6;
pub const MAX_MODEL: usize = 60;
pub const MAX_PILOT: usize = 40;
pub const MAX_PART: usize = 60;
pub const MAX_NOTES: usize = 600;
const MAX_NOTE_LINES: usize = 12;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tune {
    /// The format's version, 1.
    pub version: u8,
    pub model: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pilot: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub notes: String,
    #[serde(default)]
    pub equipment: Equipment,
    /// Firmware release, e.g. "4.6.0" or "4.6.0-RC1".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub firmware: String,
    /// The commit the firmware was built from, e.g. "7cd3d21".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub commit: String,
    /// Who makes the flight controller, e.g. "RadioMaster".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub manufacturer: String,
    /// Board name, e.g. "NEXUS_XR".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub board: String,
    pub pid_profiles: Vec<PidProfile>,
    pub rate_profiles: Vec<RateProfile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub servos: Option<Servos>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gearing: Option<Gearing>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receiver: Option<Receiver>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Equipment {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub servos: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub blades: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub tail_blades: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub motor: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub esc: String,
}

impl Equipment {
    pub fn parts(&self) -> [(&'static str, &str); 5] {
        [
            ("Servos", &self.servos),
            ("Blades", &self.blades),
            ("Tail blades", &self.tail_blades),
            ("Motor", &self.motor),
            ("ESC", &self.esc),
        ]
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PidProfile {
    /// The profile's number as the Configurator shows it, 1 to 6.
    pub index: u8,
    pub roll: AxisGains,
    pub pitch: AxisGains,
    pub yaw: AxisGains,
    pub tail: Tail,
    /// Master gains in percent, on firmware that has them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub master: Option<MasterGains>,
    /// None when the governor is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub governor: Option<Governor>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AxisGains {
    pub p: u16,
    pub i: u16,
    pub d: u16,
    pub f: u16,
    pub b: u16,
    /// HSI offset gain; yaw has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub o: Option<u16>,
    /// Bandwidths in Hz.
    pub gyro_hz: u16,
    pub d_hz: u16,
    pub b_hz: u16,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tail {
    pub stop_cw: u16,
    pub stop_ccw: u16,
    pub cyclic_ff: u16,
    pub collective_ff: u16,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MasterGains {
    pub cyclic: u16,
    pub yaw: u16,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Governor {
    pub headspeed: u16,
    pub gain: u16,
    pub p: u16,
    pub i: u16,
    pub d: u16,
    pub f: u16,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RateProfile {
    pub index: u8,
    /// The firmware's rates_type.
    pub rates_type: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cyclic_ring: Option<u16>,
    pub roll: AxisRates,
    pub pitch: AxisRates,
    pub yaw: AxisRates,
    pub collective: AxisRates,
}

/// In the units the Configurator shows for the rates type.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AxisRates {
    pub rc_rate: f64,
    pub rate: f64,
    pub expo: f64,
    /// Setpoint boost gain, on firmware that has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boost: Option<u16>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Servos {
    pub cyclic: Servo,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tail: Option<Servo>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Servo {
    pub center_us: u16,
    pub rate_hz: u16,
}

/// Pinion and main gear, front and rear tail pulley.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Gearing {
    pub main: [u16; 2],
    pub tail: [u16; 2],
}

/// The CRSF link as set on the FC.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receiver {
    pub packet_rate_hz: u16,
    pub telemetry_ratio: u16,
}

/// Names of the rates types and their three columns, as in the Configurator.
pub fn rates_labels(rates_type: u8) -> (&'static str, [&'static str; 3]) {
    match rates_type {
        1 => ("Betaflight", ["RC rate", "Rate", "Expo"]),
        2 => ("Raceflight", ["Rate", "Acro+", "Expo"]),
        3 => ("KISS", ["RC rate", "Rate", "RC curve"]),
        4 => ("Actual", ["Center", "Max rate", "Expo"]),
        5 => ("QuickRates", ["RC rate", "Max rate", "Expo"]),
        6 => ("Rotorflight", ["Rate", "Shape", "Expo"]),
        _ => ("None", ["RC rate", "Rate", "Expo"]),
    }
}

impl Tune {
    /// "RadioMaster NEXUS_XR", or empty if unknown.
    pub fn flight_controller(&self) -> String {
        format!("{} {}", self.manufacturer, self.board).trim().to_string()
    }

    /// "4.6.0-RC1 (commit 7cd3d21)", or empty if unknown.
    pub fn firmware_build(&self) -> String {
        if self.firmware.is_empty() || self.commit.is_empty() {
            return self.firmware.clone();
        }
        format!("{} (commit {})", self.firmware, self.commit)
    }

    /// Parses, cleans and checks a tune. The error is shown to the pilot.
    pub fn parse(json: &serde_json::Value) -> Result<Tune, String> {
        let mut tune =
            Tune::deserialize(json).map_err(|e| format!("This isn't a tune this server understands ({e})."))?;
        tune.clean_and_check()?;
        Ok(tune)
    }

    fn clean_and_check(&mut self) -> Result<(), String> {
        if self.version != 1 {
            return Err("This tune's format is newer than this server.".into());
        }
        text(&mut self.model, "The model name", MAX_MODEL)?;
        if self.model.is_empty() {
            return Err("The model name is missing.".into());
        }
        text(&mut self.pilot, "The pilot name", MAX_PILOT)?;
        text(&mut self.equipment.servos, "The servos field", MAX_PART)?;
        text(&mut self.equipment.blades, "The blades field", MAX_PART)?;
        text(&mut self.equipment.tail_blades, "The tail blades field", MAX_PART)?;
        text(&mut self.equipment.motor, "The motor field", MAX_PART)?;
        text(&mut self.equipment.esc, "The ESC field", MAX_PART)?;
        notes(&mut self.notes)?;
        identifier(&self.firmware, "firmware version")?;
        if !self.commit.is_empty()
            && !((7..=40).contains(&self.commit.len()) && self.commit.bytes().all(|c| c.is_ascii_hexdigit()))
        {
            return Err("The firmware commit is not valid.".into());
        }
        identifier(&self.manufacturer, "manufacturer")?;
        identifier(&self.board, "board name")?;

        let indexes = |list: Vec<u8>, what: &str| {
            let valid = (1..=MAX_PROFILES).contains(&list.len())
                && list.iter().all(|i| (1..=MAX_PROFILES as u8).contains(i))
                && list.windows(2).all(|w| w[0] < w[1]);
            if valid {
                Ok(())
            } else {
                Err(format!("The tune needs 1 to {MAX_PROFILES} {what}, in order."))
            }
        };
        indexes(self.pid_profiles.iter().map(|p| p.index).collect(), "PID profiles")?;
        indexes(self.rate_profiles.iter().map(|p| p.index).collect(), "rate profiles")?;

        for p in &self.pid_profiles {
            for axis in [&p.roll, &p.pitch, &p.yaw] {
                for gain in [axis.p, axis.i, axis.d, axis.f, axis.b, axis.o.unwrap_or(0)] {
                    range(gain, 1000, "A PID gain")?;
                }
                for hz in [axis.gyro_hz, axis.d_hz, axis.b_hz] {
                    range(hz, 250, "A bandwidth")?;
                }
            }
            for gain in [p.tail.stop_cw, p.tail.stop_ccw, p.tail.cyclic_ff, p.tail.collective_ff] {
                range(gain, 250, "A tail gain")?;
            }
            if let Some(m) = &p.master {
                range(m.cyclic.max(m.yaw), 255, "A master gain")?;
            }
            if let Some(g) = &p.governor {
                range(g.headspeed, 50_000, "The headspeed")?;
                for gain in [g.gain, g.p, g.i, g.d, g.f] {
                    range(gain, 250, "A governor gain")?;
                }
            }
        }
        for r in &mut self.rate_profiles {
            range(u16::from(r.rates_type), 6, "The rates type")?;
            range(r.cyclic_ring.unwrap_or(0), 255, "The cyclic ring")?;
            for axis in [&mut r.roll, &mut r.pitch, &mut r.yaw, &mut r.collective] {
                for value in [&mut axis.rc_rate, &mut axis.rate, &mut axis.expo] {
                    if !(0.0..=3000.0).contains(value) {
                        return Err("A rate is out of range.".into());
                    }
                    // 1.2000000000000002 and 1.2 are the same setting.
                    *value = (*value * 100.0).round() / 100.0;
                }
                range(axis.boost.unwrap_or(0), 255, "A setpoint boost")?;
            }
            for (collective, axis) in [
                (false, &r.roll),
                (false, &r.pitch),
                (false, &r.yaw),
                (true, &r.collective),
            ] {
                if firmware_rates(r.rates_type, collective, axis).iter().any(|v| *v > 255) {
                    return Err("A rate is out of range.".into());
                }
            }
        }
        if let Some(s) = &self.servos {
            for servo in std::iter::once(&s.cyclic).chain(&s.tail) {
                range(servo.center_us, 2500, "A servo centre")?;
                range(servo.rate_hz, 5000, "A servo rate")?;
            }
        }
        if let Some(g) = &self.gearing {
            for teeth in g.main.iter().chain(&g.tail) {
                if *teeth == 0 {
                    return Err("A gear ratio can't contain 0.".into());
                }
                range(*teeth, 50_000, "A gear ratio")?;
            }
        }
        if let Some(r) = &self.receiver {
            range(r.packet_rate_hz, 2000, "The packet rate")?;
            range(r.telemetry_ratio, 2000, "The telemetry ratio")?;
        }
        Ok(())
    }
}

fn range(value: u16, max: u16, what: &str) -> Result<(), String> {
    if value > max {
        return Err(format!("{what} is out of range (0 to {max})."));
    }
    Ok(())
}

/// Characters that are invisible or reorder the text around them.
fn is_hidden(c: char) -> bool {
    matches!(c,
        '\u{00AD}' | '\u{061C}' | '\u{115F}' | '\u{1160}' | '\u{180E}' | '\u{200B}'..='\u{200F}'
        | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{3164}' | '\u{FE00}'..='\u{FE0F}'
        | '\u{FEFF}' | '\u{FFA0}' | '\u{E0000}'..='\u{E0FFF}')
}

/// One line: whitespace collapsed, hidden characters removed.
fn one_line(s: &str) -> String {
    let visible: String = s
        .chars()
        .filter(|c| !is_hidden(*c))
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    visible.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn text(value: &mut String, what: &str, max: usize) -> Result<(), String> {
    *value = one_line(value);
    check_text(value, what, max)
}

fn notes(value: &mut String) -> Result<(), String> {
    let lines: Vec<String> = value.lines().map(one_line).filter(|l| !l.is_empty()).collect();
    if lines.len() > MAX_NOTE_LINES {
        return Err(format!("The notes can have at most {MAX_NOTE_LINES} lines."));
    }
    *value = lines.join("\n");
    check_text(value, "The notes", MAX_NOTES)
}

fn check_text(value: &str, what: &str, max: usize) -> Result<(), String> {
    if value.chars().count() > max {
        return Err(format!("{what} can be at most {max} characters long."));
    }
    if has_link(value) {
        return Err(format!(
            "{what} can't contain links or e-mail addresses. Shared tunes don't show any, to keep spam out."
        ));
    }
    Ok(())
}

fn identifier(value: &str, what: &str) -> Result<(), String> {
    let ok = value.len() <= 40
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '+' | ' '));
    if ok {
        Ok(())
    } else {
        Err(format!("The {what} is not valid."))
    }
}

/// Anything that reads as a web or e-mail address. "8.4v", "v2.1", "No.2" and
/// "JR S89 @ 8.4v" are fine: the part after the dot must be a known ending.
pub fn has_link(text: &str) -> bool {
    // Without the ones that are also common words: "Great setup.It flies" is
    // no link. Those still count when a path follows ("spam.it/x").
    const ENDINGS: &[&str] = &[
        "com", "net", "org", "info", "biz", "xyz", "site", "online", "shop", "club", "click", "app", "dev", "io", "co",
        "me", "tv", "cc", "gg", "ly", "ru", "cn", "su", "tk", "ml", "ga", "cf", "gq", "pw", "ws", "uk", "eu", "fr",
        "nl", "pl", "ch", "br", "jp", "bet", "casino", "icu", "sbs", "cfd", "bond", "buzz", "website", "vip", "vn",
    ];
    // Fullwidth and ideographic dots work in browsers' address bars, too.
    let lower: String = text
        .to_lowercase()
        .chars()
        .map(|c| match c {
            '\u{3002}' | '\u{FF0E}' | '\u{FF61}' => '.',
            '\u{FF0F}' => '/',
            '\u{FF1A}' => ':',
            c => c,
        })
        .collect();
    if lower.contains("://") || lower.contains("www.") || lower.contains("[.]") || lower.contains("(dot)") {
        return true;
    }
    let host_char = |c: char| c.is_alphanumeric() || matches!(c, '.' | '-' | '_');
    let mut rest = lower.as_str();
    while let Some(start) = rest.find(host_char) {
        rest = &rest[start..];
        let end = rest.find(|c| !host_char(c)).unwrap_or(rest.len());
        let (word, after) = rest.split_at(end);
        let labels: Vec<&str> = word.split('.').collect();
        // The label before the dot needs a letter, so "8.4" and "1.co" aren't hosts.
        let is_host = labels.windows(2).any(|w| {
            w[0].chars().any(char::is_alphabetic)
                && (ENDINGS.contains(&w[1])
                    || w[1].starts_with("xn--")
                    || (after.starts_with('/') && w[1].len() >= 2 && w[1].chars().all(char::is_alphabetic)))
        });
        if is_host {
            return true;
        }
        rest = after;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_links_but_not_part_numbers() {
        for spam in [
            "https://spam.example",
            "buy at cheap-pills.com now",
            "Cheap-Pills.COM/offer",
            "www.spam.example",
            "t.me/something",
            "mail me@spam.ru",
            "spam\u{3002}com",
            "spam[.]com",
            "x.co.uk",
            "spam.it/offer",
        ] {
            assert!(has_link(spam), "{spam}");
        }
        for fine in [
            "JR S89 @ 8.4v",
            "Xnova Lightning 4530-565",
            "HobbyWing 260A V5",
            "Azure 715 Xtreme",
            "Xpert adjustable horns @ the second furthest out hole",
            "Soft dampers.Hard spindle",
            "FBL v2.1, 12.5 deg",
            "Great setup.It flies well",
            "Geht so, z.B. Rolle",
            "T-Rex 700 / 6s",
        ] {
            assert!(!has_link(fine), "{fine}");
        }
    }

    #[test]
    fn cleans_text() {
        assert_eq!(one_line("  OXY\t5 \u{202E}x\u{200B}y\n"), "OXY 5 xy");
    }
}
