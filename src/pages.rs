//! The start page, the tune sheet and reporting a tune.

use axum::extract::{Form, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use serde::Deserialize;

use crate::db::{self, Shared};
use crate::html::{self, Head, error_page, escape, icon, time};
use crate::spam::Action;
use crate::tune::{AxisGains, AxisRates, PidProfile, RateProfile, Servo, Tune, rates_labels};
use crate::{AppState, Sender, admin, same_origin};

const REPORT_REASONS: [(&str, &str); 4] = [
    ("spam", "Spam or advertising"),
    ("offensive", "Offensive"),
    ("personal", "Shows someone's personal data"),
    ("nonsense", "Not a real tune"),
];

pub async fn home(State(app): State<AppState>) -> Response {
    let base = &app.config.base_url;
    let head = Head {
        description: "Share your helicopter's Rotorflight tune with a link.".into(),
        url: base.clone(),
        image: format!("{base}/assets/favicon.png"),
        ..Head::default()
    };
    let body = format!(
        r#"<section class="hero"><p class="eyebrow">Rotorflight Tunes</p>
<h1>Share your tune with a link</h1>
<p class="lead">PID profiles, rates, governor and setup of your helicopter on one sheet, straight from the flight controller.</p></section>
<section class="card"><h2 class="card-header">{share} How to share</h2><ol class="card-body steps">
<li>Connect your helicopter in the Rotorflight Configurator.</li>
<li>Open the <strong>Profiles</strong> tab and press <strong>Share tune</strong>.</li>
<li>Choose the profiles, add your setup, and send the link to whoever should see it.</li></ol></section>
<section class="card"><h2 class="card-header">{link} Good to know</h2><ul class="card-body facts">
<li>There is no list of tunes. Only people with the link can find yours, and search engines are told not to list it.</li>
<li>You don't need an account. The Configurator you shared from can delete the tune again.</li>
<li>A tune that nobody opens for a year is deleted.</li>
<li>Your IP address is not stored. For {sender_days} days the server keeps a coded mark of who sent a tune, to clean up after spammers.</li>
<li>A tune fits one helicopter. Check every value before you fly someone else's.</li></ul></section>"#,
        share = icon("share"),
        link = icon("link"),
        sender_days = db::SENDER_DAYS,
    );
    Html(html::page(&head, &body)).into_response()
}

const GONE: &str = "This tune doesn't exist (any more). Whoever shared it may have deleted it.";

pub async fn view(State(app): State<AppState>, sender: Sender, Path(id): Path<String>, headers: HeaderMap) -> Response {
    let found = {
        let conn = app.db.lock().unwrap();
        let found = db::get(&conn, &id);
        // A hidden tune's time keeps running.
        if matches!(&found, Ok(Some(shared)) if !shared.hidden)
            && let Err(e) = db::touch(&conn, &id)
        {
            eprintln!("database error: {e}");
        }
        found
    };
    let shared = match found {
        // Admins can look at a hidden tune before they decide.
        Ok(Some(shared)) if !shared.hidden || admin::authorize(&app, &sender, &headers).is_ok() => shared,
        Ok(_) => return error_page(StatusCode::NOT_FOUND, GONE),
        Err(e) => {
            eprintln!("database error: {e}");
            return error_page(StatusCode::INTERNAL_SERVER_ERROR, "The database can't be read.");
        }
    };
    let Ok(tune) = serde_json::from_str::<Tune>(&shared.tune) else {
        eprintln!("unreadable tune {}", shared.id);
        return error_page(StatusCode::INTERNAL_SERVER_ERROR, "This tune can't be shown.");
    };

    let base = &app.config.base_url;
    let head = Head {
        title: if tune.pilot.is_empty() {
            format!("{} tune", tune.model)
        } else {
            format!("{} tune by {}", tune.model, tune.pilot)
        },
        description: describe(&tune),
        url: format!("{base}/t/{}", shared.id),
        image: format!("{base}/assets/favicon.png"),
    };
    let reasons: String = REPORT_REASONS
        .iter()
        .map(|(value, label)| format!(r#"<option value="{value}">{label}</option>"#))
        .collect();
    let body = format!(
        r#"<div class="actions"><p class="muted">Anyone with the link can see this tune.</p>
<button class="button" type="button" data-copy="{url}" hidden>{copy}<span>Copy link</span></button>
<button class="button button-secondary" type="button" data-save-image hidden>{image}<span>Save as image</span></button></div>
<div class="sheet-frame">{sheet}</div>
<p class="muted note">This tune was made for one helicopter. Check every value before you fly it on another.</p>
<details class="report"><summary>{flag} Report this tune</summary>
<form method="post" action="/t/{id}/report"><label for="reason">What's wrong with it?</label>
<select id="reason" name="reason">{reasons}</select><button class="button button-secondary">Send report</button></form></details>"#,
        url = escape(&head.url),
        copy = icon("copy"),
        image = icon("image"),
        flag = icon("flag"),
        id = escape(&shared.id),
        sheet = sheet(&tune, &shared),
    );
    (
        [("x-robots-tag", "noindex, nofollow"), ("cache-control", "no-cache")],
        Html(html::page(&head, &body)),
    )
        .into_response()
}

#[derive(Deserialize)]
pub struct ReportForm {
    reason: String,
}

pub async fn report(
    State(app): State<AppState>,
    sender: Sender,
    Path(id): Path<String>,
    headers: HeaderMap,
    Form(form): Form<ReportForm>,
) -> Response {
    if !same_origin(&app, &headers) || !REPORT_REASONS.iter().any(|(value, _)| *value == form.reason) {
        return error_page(StatusCode::FORBIDDEN, "Please use the form on the tune's page.");
    }
    if !app.guard.allowed(Action::Report, &sender.0) {
        return error_page(
            StatusCode::TOO_MANY_REQUESTS,
            "You have reported a lot today. Please try again tomorrow.",
        );
    }
    let conn = app.db.lock().unwrap();
    if !matches!(db::get(&conn, &id), Ok(Some(shared)) if !shared.hidden) {
        return error_page(StatusCode::NOT_FOUND, GONE);
    }
    app.guard.count(Action::Report, &sender.0);
    // Different for every tune, so reports can't be linked to a person.
    let reporter = app.guard.keyed_hash("reporter", &format!("{id}\n{}", sender.0));
    match db::report(&conn, &id, &reporter, &form.reason, app.config.hide_at_reports) {
        Ok(hidden) => {
            println!(
                "reported {id}: {}{}",
                form.reason,
                if hidden { ", now hidden" } else { "" }
            );
            html::message_page(
                StatusCode::OK,
                "flag",
                "Thank you",
                "The admins will see your report. A tune that several visitors report is hidden right away.",
            )
        }
        Err(e) => {
            eprintln!("database error: {e}");
            error_page(StatusCode::INTERNAL_SERVER_ERROR, "The report couldn't be saved.")
        }
    }
}

/// For link previews: "1230 / 1800 / 2050 rpm · NEXUS_XR · Rotorflight 4.6.0".
fn describe(tune: &Tune) -> String {
    let speeds: Vec<String> = tune
        .pid_profiles
        .iter()
        .filter_map(|p| p.governor.as_ref())
        .map(|g| g.headspeed.to_string())
        .collect();
    let mut parts = Vec::new();
    if !speeds.is_empty() {
        parts.push(format!("{} rpm", speeds.join(" / ")));
    }
    if !tune.board.is_empty() {
        parts.push(tune.board.clone());
    }
    parts.push(format!("Rotorflight {}", tune.firmware).trim_end().to_string());
    parts.join(" · ")
}

// ---------------------------------------------------------------------------
// The sheet
// ---------------------------------------------------------------------------

/// "13.5", "330", "0.05": as short as possible.
fn number(value: f64) -> String {
    let s = format!("{value:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn panel(title: &str, extra: &str, content: &str) -> String {
    let extra = if extra.is_empty() {
        String::new()
    } else {
        format!(" <span>{extra}</span>")
    };
    format!(r#"<section class="panel"><h3>{title}{extra}</h3>{content}</section>"#)
}

/// A table with a named row per axis. Columns are (heading, what it means).
/// `None` cells show a dash.
fn table(columns: &[(&str, &str)], rows: &[(&str, Vec<Option<String>>)]) -> String {
    let head: String = columns
        .iter()
        .map(|(short, long)| format!(r#"<th scope="col"><abbr title="{long}">{short}</abbr></th>"#))
        .collect();
    let body: String = rows
        .iter()
        .map(|(name, cells)| {
            let cells: String = cells
                .iter()
                .map(|c| match c {
                    Some(value) => format!("<td>{value}</td>"),
                    None => r#"<td class="none">–</td>"#.to_string(),
                })
                .collect();
            format!(r#"<tr><th scope="row">{name}</th>{cells}</tr>"#)
        })
        .collect();
    format!("<table><thead><tr><td></td>{head}</tr></thead><tbody>{body}</tbody></table>")
}

fn definitions(class: &str, pairs: &[(&str, String)]) -> String {
    let rows: String = pairs
        .iter()
        .map(|(name, value)| format!("<div><dt>{name}</dt><dd>{value}</dd></div>"))
        .collect();
    format!(r#"<dl class="{class}">{rows}</dl>"#)
}

fn pid_section(p: &PidProfile) -> String {
    let some = |v: u16| Some(v.to_string());
    let gains = |a: &AxisGains| {
        vec![
            some(a.p),
            some(a.i),
            some(a.d),
            some(a.f),
            some(a.b),
            a.o.and_then(some),
        ]
    };
    let cutoffs = |a: &AxisGains| vec![some(a.gyro_hz), some(a.d_hz), some(a.b_hz)];
    let axes = [("Roll", &p.roll), ("Pitch", &p.pitch), ("Yaw", &p.yaw)];

    let pid = table(
        &[
            ("P", "Proportional"),
            ("I", "Integral"),
            ("D", "Derivative"),
            ("FF", "Feedforward"),
            ("B", "Boost"),
            ("O", "HSI offset"),
        ],
        &axes.map(|(name, a)| (name, gains(a))),
    );
    let bandwidth = table(
        &[("PID", "PID bandwidth"), ("D", "D-term cutoff"), ("B", "B-term cutoff")],
        &axes.map(|(name, a)| (name, cutoffs(a))),
    );
    let tail = definitions(
        "tail",
        &[
            (&format!("{} Stop CW", icon("cw")), p.tail.stop_cw.to_string()),
            (&format!("{} Stop CCW", icon("ccw")), p.tail.stop_ccw.to_string()),
            ("Cyclic FF", p.tail.cyclic_ff.to_string()),
            ("Collective FF", p.tail.collective_ff.to_string()),
        ],
    );
    let governor = match &p.governor {
        Some(g) => {
            let gains = [("Gain", g.gain), ("P", g.p), ("I", g.i), ("D", g.d), ("FF", g.f)];
            format!(
                r#"<p class="headspeed"><strong>{}</strong> rpm</p>{}"#,
                g.headspeed,
                definitions("tiles", &gains.map(|(name, v)| (name, v.to_string())))
            )
        }
        None => r#"<p class="off">Off</p>"#.into(),
    };
    let master = match &p.master {
        Some(m) if m.cyclic != 100 || m.yaw != 100 => format!(
            r#"<span class="heading-note">Master gain: cyclic {} %, yaw {} %</span>"#,
            m.cyclic, m.yaw
        ),
        _ => String::new(),
    };
    format!(
        r#"<section><h2>PID profile {index}{master}</h2><div class="row row-pid">{}{}{}{}</div></section>"#,
        panel("PID gains", "O = HSI offset", &pid),
        panel("Bandwidth", "Hz", &bandwidth),
        panel("Tail", "", &tail),
        panel("Governor", "", &governor),
        index = p.index,
    )
}

fn rates_section(profiles: &[RateProfile]) -> String {
    let same_type = profiles.windows(2).all(|w| w[0].rates_type == w[1].rates_type);
    let panels: String = profiles
        .iter()
        .map(|r| {
            let (type_name, labels) = rates_labels(r.rates_type);
            let axes = [
                ("Roll", &r.roll),
                ("Pitch", &r.pitch),
                ("Yaw", &r.yaw),
                ("Coll.", &r.collective),
            ];
            let boost = axes.iter().any(|(_, a)| a.boost.is_some_and(|b| b > 0));
            let mut columns: Vec<(&str, &str)> = labels.iter().map(|l| (*l, *l)).collect();
            if boost {
                columns.push(("SB", "Setpoint boost"));
            }
            let cells = |a: &AxisRates| {
                let mut cells = vec![Some(number(a.rc_rate)), Some(number(a.rate)), Some(number(a.expo))];
                if boost {
                    cells.push(a.boost.map(|b| b.to_string()));
                }
                cells
            };
            let mut notes = Vec::new();
            if !same_type {
                notes.push(type_name.to_string());
            }
            match r.cyclic_ring {
                Some(0) => notes.push("Cyclic ring off".into()),
                Some(ring) => notes.push(format!("Cyclic ring {ring}")),
                None => {}
            }
            if boost {
                notes.push("SB = Setpoint boost".into());
            }
            panel(
                &format!("Rates {}", r.index),
                &notes.join(" · "),
                &table(&columns, &axes.map(|(name, a)| (name, cells(a)))),
            )
        })
        .collect();
    let note = if same_type {
        let (type_name, _) = rates_labels(profiles[0].rates_type);
        format!(r#"<span class="heading-note">{type_name}</span>"#)
    } else {
        String::new()
    };
    format!(r#"<section><h2>Rates{note}</h2><div class="row row-thirds">{panels}</div></section>"#)
}

fn setup_section(tune: &Tune) -> String {
    let mut measured = String::new();
    if let Some(servos) = &tune.servos {
        let servo = |s: &Servo| format!("{} µs · {} Hz", s.center_us, s.rate_hz);
        let mut rows = vec![("Cyclic", servo(&servos.cyclic))];
        rows.extend(servos.tail.as_ref().map(|t| ("Tail", servo(t))));
        measured += &panel("Servos", "", &definitions("values", &rows));
    }
    if let Some(gearing) = &tune.gearing {
        let ratio = |[small, large]: [u16; 2]| {
            let ratio = f64::from(large) / f64::from(small);
            format!("{small}:{large} · {}:1", number(ratio))
        };
        let rows = [("Main", ratio(gearing.main)), ("Tail", ratio(gearing.tail))];
        measured += &panel("Gearing", "", &definitions("values", &rows));
    }
    if let Some(receiver) = &tune.receiver {
        let rows = [
            ("Packet rate", format!("{} Hz", receiver.packet_rate_hz)),
            ("Telemetry", format!("1:{}", receiver.telemetry_ratio)),
        ];
        measured += &panel("Receiver", "", &definitions("values", &rows));
    }

    let mut written = String::new();
    let equipment: Vec<(&str, String)> = tune
        .equipment
        .parts()
        .iter()
        .filter(|(_, value)| !value.is_empty())
        .map(|(name, value)| (*name, escape(value)))
        .collect();
    if !equipment.is_empty() {
        written += &panel("Equipment", "", &definitions("values", &equipment));
    }
    if !tune.notes.is_empty() {
        let notes: String = tune.notes.lines().map(|l| format!("<li>{}</li>", escape(l))).collect();
        written += &panel("Notes", "", &format!(r#"<ul class="notes">{notes}</ul>"#));
    }

    let rows: String = [("thirds", measured), ("auto", written)]
        .iter()
        .filter(|(_, panels)| !panels.is_empty())
        .map(|(layout, panels)| format!(r#"<div class="row row-{layout}">{panels}</div>"#))
        .collect();
    if rows.is_empty() {
        return String::new();
    }
    format!("<section><h2>Setup</h2>{rows}</section>")
}

fn sheet(tune: &Tune, shared: &Shared) -> String {
    let chip = |icon_name: &str, text: String| format!("<li>{}{text}</li>", icon(icon_name));
    let mut chips = String::new();
    if !tune.board.is_empty() {
        chips += &chip("chip", escape(&tune.board.replace('_', " ")));
    }
    if !tune.firmware.is_empty() {
        chips += &chip("file", format!("Firmware {}", escape(&tune.firmware)));
    }
    chips += &chip("calendar", time(shared.created_at));
    let pilot = if tune.pilot.is_empty() {
        String::new()
    } else {
        format!(r#"<p class="pilot">{}{}</p>"#, icon("user"), escape(&tune.pilot))
    };
    let pids: String = tune.pid_profiles.iter().map(pid_section).collect();
    format!(
        r#"<article class="sheet"><header><div><h1>{model}</h1>{pilot}<ul class="chips">{chips}</ul></div>
<div class="sheet-brand"><p>Tune sheet</p><img src="/assets/logo.svg" alt="Rotorflight"></div></header>
{pids}{rates}{setup}</article>"#,
        model = escape(&tune.model),
        rates = rates_section(&tune.rate_profiles),
        setup = setup_section(tune),
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn numbers() {
        assert_eq!(super::number(330.0), "330");
        assert_eq!(super::number(13.5), "13.5");
        assert_eq!(super::number(0.05), "0.05");
        assert_eq!(super::number(0.0), "0");
        assert_eq!(super::number(125.0 / 13.0), "9.62");
    }
}
