//! A tune as commands for the Rotorflight CLI, to copy from its page.
//!
//! Only the profiles: servo centres, gear ratios and the receiver belong to
//! one helicopter, and could damage another. And only numbers: nothing the
//! pilot typed in gets into what someone pastes into their flight controller.
//! The names are in src/main/cli/settings.c in rotorflight-firmware and have
//! been the same since 4.4.

use std::fmt::Display;

use crate::tune::{AxisRates, PidProfile, RateProfile, Tune};

/// lookupTableRatesType.
const RATES_TYPES: [&str; 7] = [
    "NONE",
    "BETAFLIGHT",
    "RACEFLIGHT",
    "KISS",
    "ACTUAL",
    "QUICK",
    "ROTORFLIGHT",
];

/// What to multiply the displayed values with for the firmware's: rc_rate,
/// rate and expo. The Configurator's scales() in rateTypes.js, reversed.
fn factors(rates_type: u8, collective: bool) -> [f64; 3] {
    match (rates_type, collective) {
        (2, false) => [0.1, 1.0, 1.0],
        (2, true) => [4.0, 1.0, 1.0],
        (4, false) => [0.1, 0.1, 100.0],
        (4, true) => [4.0, 4.0, 100.0],
        (5, false) => [100.0, 0.1, 100.0],
        (5, true) => [100.0, 100.0 / 480.0, 100.0],
        (6, false) => [0.2, 1.0, 1.0],
        (6, true) => [8.0, 1.0, 1.0],
        _ => [100.0, 100.0, 100.0],
    }
}

/// rc_rate, srate and expo as the firmware stores them.
pub fn firmware_rates(rates_type: u8, collective: bool, rates: &AxisRates) -> [u32; 3] {
    let [rc_rate, rate, expo] = factors(rates_type, collective);
    [rates.rc_rate * rc_rate, rates.rate * rate, rates.expo * expo].map(|v| v.round() as u32)
}

fn set(lines: &mut Vec<String>, name: &str, value: impl Display) {
    lines.push(format!("set {name} = {value}"));
}

fn pid_profile(lines: &mut Vec<String>, p: &PidProfile) {
    for (axis, a) in [("roll", &p.roll), ("pitch", &p.pitch), ("yaw", &p.yaw)] {
        let gains = [("p", a.p), ("i", a.i), ("d", a.d), ("f", a.f), ("b", a.b)];
        for (term, gain) in gains.into_iter().chain(a.o.map(|o| ("o", o))) {
            set(lines, &format!("{axis}_{term}_gain"), gain);
        }
        for (filter, hz) in [("gyro", a.gyro_hz), ("d", a.d_hz), ("b", a.b_hz)] {
            set(lines, &format!("{axis}_{filter}_cutoff"), hz);
        }
    }
    set(lines, "yaw_cw_stop_gain", p.tail.stop_cw);
    set(lines, "yaw_ccw_stop_gain", p.tail.stop_ccw);
    set(lines, "yaw_cyclic_ff_gain", p.tail.cyclic_ff);
    set(lines, "yaw_collective_ff_gain", p.tail.collective_ff);
    if let Some(m) = &p.master {
        set(lines, "cyclic_master_gain", m.cyclic);
        set(lines, "yaw_master_gain", m.yaw);
    }
    if let Some(g) = &p.governor {
        set(lines, "gov_headspeed", g.headspeed);
        for (term, gain) in [("", g.gain), ("p_", g.p), ("i_", g.i), ("d_", g.d), ("f_", g.f)] {
            set(lines, &format!("gov_{term}gain"), gain);
        }
    }
}

fn rate_profile(lines: &mut Vec<String>, r: &RateProfile) {
    set(lines, "rates_type", RATES_TYPES[usize::from(r.rates_type.min(6))]);
    let axes = [
        ("roll", &r.roll),
        ("pitch", &r.pitch),
        ("yaw", &r.yaw),
        ("collective", &r.collective),
    ];
    for (axis, rates) in axes {
        let [rc_rate, rate, expo] = firmware_rates(r.rates_type, axis == "collective", rates);
        // The CLI doesn't take an rc_rate of 0, which the Configurator allows.
        set(lines, &format!("{axis}_rc_rate"), rc_rate.max(1));
        set(lines, &format!("{axis}_srate"), rate);
        set(lines, &format!("{axis}_expo"), expo);
    }
    if let Some(ring) = r.cyclic_ring {
        set(lines, "cyclic_ring", ring);
    }
    if let [Some(roll), Some(pitch), Some(yaw), Some(collective)] = axes.map(|(_, a)| a.boost) {
        set(
            lines,
            "setpoint_boost_gain",
            format!("{roll},{pitch},{yaw},{collective}"),
        );
    }
}

/// The commands, without the final `save`.
pub fn commands(tune: &Tune, url: &str) -> String {
    let mut lines = vec![format!("# Rotorflight tune {url}")];
    if !tune.firmware.is_empty() {
        lines.push(format!("# from firmware {}", tune.firmware_build()));
    }
    let flight_controller = tune.flight_controller();
    if !flight_controller.is_empty() {
        lines.push(format!("# on {flight_controller}"));
    }
    // A batch tells at its end if there was an error in it.
    lines.push("batch start".into());
    for p in &tune.pid_profiles {
        lines.push(String::new());
        lines.push(format!("profile {}", p.index - 1));
        pid_profile(&mut lines, p);
    }
    for r in &tune.rate_profiles {
        lines.push(String::new());
        lines.push(format!("rateprofile {}", r.index - 1));
        rate_profile(&mut lines, r);
    }
    // Select the first ones rather than the last.
    lines.push(String::new());
    lines.push(format!("profile {}", tune.pid_profiles[0].index - 1));
    lines.push(format!("rateprofile {}", tune.rate_profiles[0].index - 1));
    lines.push("batch end".into());
    lines.join("\n") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_are_the_firmwares() {
        let raw = |rates_type, collective, [rc_rate, rate, expo]: [f64; 3]| {
            let rates = AxisRates {
                rc_rate,
                rate,
                expo,
                boost: None,
            };
            firmware_rates(rates_type, collective, &rates)
        };
        // What the Configurator's toDisplay() makes of these raw values.
        assert_eq!(raw(1, false, [1.2, 0.01, 0.4]), [120, 1, 40]);
        assert_eq!(raw(2, false, [240.0, 80.0, 50.0]), [24, 80, 50]);
        assert_eq!(raw(2, true, [12.5, 80.0, 50.0]), [50, 80, 50]);
        assert_eq!(raw(4, false, [180.0, 240.0, 0.54]), [18, 24, 54]);
        assert_eq!(raw(4, true, [12.5, 12.25, 0.0]), [50, 49, 0]);
        assert_eq!(raw(5, false, [1.2, 240.0, 0.2]), [120, 24, 20]);
        assert_eq!(raw(5, true, [2.5, 499.2, 0.0]), [250, 104, 0]);
        assert_eq!(raw(6, false, [330.0, 10.0, 20.0]), [66, 10, 20]);
        assert_eq!(raw(6, true, [13.5, 24.0, 0.0]), [108, 24, 0]);
        assert_eq!(raw(6, true, [0.13, 127.0, 100.0]), [1, 127, 100]);
    }
}
