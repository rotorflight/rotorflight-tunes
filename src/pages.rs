//! The start page, the tune sheet and reporting a tune.

use axum::extract::{Form, Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use serde::Deserialize;

use crate::db::{self, Shared};
use crate::html::{self, Head, error_page, escape, icon, time};
use crate::spam::Action;
use crate::tune::{AxisGains, AxisRates, PidProfile, RateProfile, Servo, Tune, rates_labels};
use crate::{AppState, Sender, admin, auth, cli, same_origin};

const REPORT_REASONS: [(&str, &str); 4] = [
    ("spam", "Spam or advertising"),
    ("offensive", "Offensive"),
    ("personal", "Shows someone's personal data"),
    ("nonsense", "Not a real tune"),
];

#[derive(Deserialize)]
pub struct Search {
    #[serde(default)]
    q: String,
}

const MAX_RESULTS: i64 = 60;
const MAX_FEATURED: i64 = 60;

/// A tune in a list.
fn row(shared: &Shared) -> String {
    let Ok(tune) = serde_json::from_str::<Tune>(&shared.tune) else {
        eprintln!("unreadable tune {}", shared.id);
        return String::new();
    };
    let pro = if shared.featured {
        format!(r#"<span class="badge">{}Pro pilot</span>"#, icon("award"))
    } else {
        String::new()
    };
    let pilot = if tune.pilot.is_empty() {
        String::new()
    } else {
        format!("{} · ", escape(&tune.pilot))
    };
    format!(
        r#"<li><a class="tune-row" href="/t/{id}"><span class="tune-row-icon">{icon}</span>
<span class="tune-row-text"><span class="tune-title">{model}</span><span class="tune-meta">{pilot}{facts} · {date}</span></span>{pro}</a></li>"#,
        icon = icon("file"),
        id = escape(&shared.id),
        model = escape(&tune.model),
        facts = escape(&describe(&tune)),
        date = time(shared.created_at),
    )
}

fn list(heading: &str, icon_name: &str, tunes: &[Shared], empty: &str) -> String {
    let rows: String = tunes.iter().map(row).collect();
    let content = if rows.is_empty() {
        format!(r#"<p class="card-body empty muted">{empty}</p>"#)
    } else {
        format!(r#"<ul class="tune-list">{rows}</ul>"#)
    };
    format!(
        r#"<section class="card"><h2 class="card-header">{} {heading}</h2>{content}</section>"#,
        icon(icon_name)
    )
}

/// The start page: the search, and the pro pilot tunes or what was found.
pub async fn home(State(app): State<AppState>, headers: HeaderMap, Query(search): Query<Search>) -> Response {
    let base = &app.config.base_url;
    let query = db::search_query(&search.q);
    let tunes = {
        let conn = app.db.lock().unwrap();
        match &query {
            Some(query) => db::search(&conn, query, MAX_RESULTS),
            None => db::featured(&conn, MAX_FEATURED),
        }
    };
    let tunes = match tunes {
        Ok(tunes) => tunes,
        Err(e) => {
            eprintln!("database error: {e}");
            return error_page(StatusCode::INTERNAL_SERVER_ERROR, "The database can't be read.");
        }
    };
    let head = Head {
        title: if query.is_some() {
            "Search".into()
        } else {
            String::new()
        },
        description: "Rotorflight tunes of pro pilots and the community, and a link for your own.".into(),
        url: base.clone(),
        image: format!("{base}/assets/favicon.png"),
        admin: auth::current_admin(&app, &headers).map(|user| user.login),
    };
    let hero = format!(
        r#"<section class="hero"><div class="hero-body"><span class="eyebrow">Rotorflight Tunes</span>
<h1>Find a tune for your helicopter</h1>
<p class="lead">PID profiles, rates, governor and setup on one sheet, shared straight from the flight controller.</p>
{}
<p class="hero-note">A tune fits one helicopter. Check every value before you fly someone else's.</p></div></section>"#,
        html::search_form("/", &search.q)
    );
    if query.is_some() {
        let heading = match tunes.len() as i64 {
            1 => "1 tune found".to_string(),
            MAX_RESULTS => format!("The best {MAX_RESULTS} matches"),
            n => format!("{n} tunes found"),
        };
        let empty =
            r#"Try fewer or shorter words, such as only the model. Or look at the <a href="/">pro pilot tunes</a>."#;
        let body = hero + &list(&heading, "search", &tunes, empty);
        return ([("x-robots-tag", "noindex")], Html(html::page(&head, &body))).into_response();
    }
    let pro = list(
        "Pro pilot tunes, chosen by the Rotorflight team",
        "award",
        &tunes,
        "The Rotorflight team hasn't chosen any yet.",
    );
    let body = format!(
        r#"{hero}{pro}<section class="features">
<div class="feature"><div class="feature-icon">{share}</div><h2>Share yours</h2>
<p>Connect your helicopter in the Rotorflight Configurator, open the <strong>Profiles</strong> tab and press <strong>Share tune</strong>. You don't need an account.</p></div>
<div class="feature"><div class="feature-icon">{terminal}</div><h2>Copy the settings</h2>
<p>Every sheet also has its settings as commands for the Configurator's CLI, to copy and paste.</p></div>
<div class="feature"><div class="feature-icon">{shield}</div><h2>You decide</h2>
<p>Let the search find your tune, or only people with the link. The Configurator you shared from can delete it again.</p></div>
</section>
<p class="muted small privacy">A tune that nobody opens for a year is deleted. Search engines are told not to list any. Your IP address is not stored; for {sender_days} days the server keeps a coded mark of who sent a tune, to clean up after spammers.</p>"#,
        share = icon("share"),
        terminal = icon("terminal"),
        shield = icon("shield"),
        sender_days = db::SENDER_DAYS,
    );
    Html(html::page(&head, &body)).into_response()
}

const GONE: &str = "This tune doesn't exist (any more). Whoever shared it may have deleted it.";

pub async fn view(State(app): State<AppState>, Path(id): Path<String>, headers: HeaderMap) -> Response {
    let admin = auth::current_admin(&app, &headers);
    let is_admin = admin.is_some();
    let found = {
        let conn = app.db.lock().unwrap();
        let found = db::get(&conn, &id);
        // A hidden tune's time keeps running, and admins who look through the
        // tunes don't make them last longer.
        if !is_admin
            && matches!(&found, Ok(Some(shared)) if !shared.hidden)
            && let Err(e) = db::touch(&conn, &id)
        {
            eprintln!("database error: {e}");
        }
        found
    };
    let shared = match found {
        // Admins can look at a hidden tune before they decide.
        Ok(Some(shared)) if !shared.hidden || is_admin => shared,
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
        admin: admin.map(|user| user.login),
    };
    let admin_bar = if is_admin {
        format!(
            r#"<section class="admin-bar"><div>{}</div><div class="admin-actions">{}</div></section>"#,
            admin::tags(&shared),
            admin::actions(&shared)
        )
    } else {
        String::new()
    };
    let visibility = match (shared.featured, shared.listed) {
        (true, _) => format!(
            r#"<span class="tag tag-pro">{} Pro pilot</span> Chosen by the Rotorflight team."#,
            icon("award")
        ),
        (_, true) => "Everyone can see this tune and find it in the search.".to_string(),
        (_, false) => "Anyone with the link can see this tune.".to_string(),
    };
    let reasons: String = REPORT_REASONS
        .iter()
        .map(|(value, label)| format!(r#"<option value="{value}">{label}</option>"#))
        .collect();
    let body = format!(
        r#"{admin_bar}<div class="actions"><p class="muted">{visibility}</p>
<button class="button" type="button" data-copy="{url}" hidden>{copy}<span>Copy link</span></button>
<button class="button button-secondary" type="button" data-save-image hidden>{image}<span>Save as image</span></button></div>
<div class="sheet-frame">{sheet}</div>
<p class="muted note">This tune was made for one helicopter. Check every value before you fly it on another.</p>
{cli}
<details class="report"><summary>{flag} Report this tune</summary>
<form method="post" action="/t/{id}/report"><label for="reason">What's wrong with it?</label>
<select id="reason" name="reason">{reasons}</select><button class="button button-secondary">Send report</button></form></details>"#,
        url = escape(&head.url),
        copy = icon("copy"),
        image = icon("image"),
        flag = icon("flag"),
        id = escape(&shared.id),
        sheet = sheet(&tune, &shared),
        cli = cli_section(&tune, &head.url),
    );
    (
        [("x-robots-tag", "noindex, nofollow"), ("cache-control", "no-cache")],
        Html(html::page(&head, &body)),
    )
        .into_response()
}

/// The tune as CLI commands, to copy.
fn cli_section(tune: &Tune, url: &str) -> String {
    let numbers = |list: Vec<u8>| {
        let list: Vec<String> = list.iter().map(u8::to_string).collect();
        let plural = if list.len() > 1 { "s" } else { "" };
        format!("{plural} {}", list.join(", "))
    };
    let firmware = if tune.firmware.is_empty() {
        String::new()
    } else {
        format!(
            "<li>They come from firmware {}. Other versions may not know every setting.</li>",
            escape(&tune.firmware_build())
        )
    };
    format!(
        r#"<section class="cli card"><h2 class="card-header">{icon} Settings for the CLI
<button class="button button-small" type="button" data-copy-from="cli" hidden>{copy}<span>Copy commands</span></button></h2>
<div class="card-body"><ul class="facts">
<li>Back up your own settings first, with <code>diff all</code> in the Configurator's CLI tab.</li>
<li>Paste these commands there. They overwrite PID profile{pids} and rate profile{rates}.</li>
<li>If there is no error, type <code>save</code>. Otherwise type <code>exit</code>, and nothing is saved.</li>
<li>They only set the gains, bandwidths, governor and rates on the sheet. Everything else stays as it is on your helicopter, such as the other settings of these profiles, servos, gearing and receiver.</li>{firmware}</ul>
<pre id="cli" tabindex="0">{commands}</pre></div></section>"#,
        icon = icon("terminal"),
        copy = icon("copy"),
        pids = numbers(tune.pid_profiles.iter().map(|p| p.index).collect()),
        rates = numbers(tune.rate_profiles.iter().map(|r| r.index).collect()),
        commands = escape(&cli::commands(tune, url)),
    )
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
                "The Rotorflight team will see your report. Until they have decided, the search doesn't show this tune.",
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
    let flight_controller = tune.flight_controller();
    if !flight_controller.is_empty() {
        chips += &chip("chip", escape(&flight_controller.replace('_', " ")));
    }
    if !tune.firmware.is_empty() {
        chips += &chip("file", format!("Firmware {}", escape(&tune.firmware_build())));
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
