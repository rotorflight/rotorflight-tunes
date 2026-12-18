//! /admin: reported and new tunes, to hide, approve or delete them. Behind
//! HTTP Basic authentication with TUNES_ADMIN_PASSWORD; without one it
//! doesn't exist.

use axum::extract::{Form, Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use serde::Deserialize;

use crate::html::{self, error_page, escape, icon, time};
use crate::spam::{Action, sha256_hex};
use crate::tune::Tune;
use crate::{App, AppState, Sender, db, same_origin};

const SHOWN: i64 = 300;

fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut buffer, mut bits) = (0u32, 0);
    for c in text.trim_end_matches('=').bytes() {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        buffer = ((buffer << 6) | u32::from(value)) & 0xFF_FFFF;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
        }
    }
    Some(out)
}

/// Whether the request carries the admin password.
fn has_password(app: &App, headers: &HeaderMap) -> bool {
    let given = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Basic "))
        .and_then(base64_decode)
        .and_then(|v| String::from_utf8(v).ok());
    match (&app.config.admin_password, given) {
        (Some(password), Some(given)) => {
            let given = given.split_once(':').map_or("", |(_, password)| password);
            // Comparing hashes tells nothing about the password by its timing.
            sha256_hex(given.as_bytes()) == sha256_hex(password.as_bytes())
        }
        _ => false,
    }
}

/// Err is the response for someone who isn't an admin.
#[allow(clippy::result_large_err)]
pub fn authorize(app: &App, sender: &Sender, headers: &HeaderMap) -> Result<(), Response> {
    if app.config.admin_password.is_none() {
        return Err(error_page(StatusCode::NOT_FOUND, "This page doesn't exist."));
    }
    if !app.guard.allowed(Action::AdminFailure, &sender.0) {
        return Err(error_page(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many wrong passwords. Please try again in an hour.",
        ));
    }
    if has_password(app, headers) {
        return Ok(());
    }
    if headers.contains_key(header::AUTHORIZATION) {
        app.guard.count(Action::AdminFailure, &sender.0);
    }
    let mut response = error_page(StatusCode::UNAUTHORIZED, "This page is for admins.");
    response.headers_mut().insert(
        header::WWW_AUTHENTICATE,
        HeaderValue::from_static("Basic realm=\"Rotorflight Tunes admin\", charset=\"UTF-8\""),
    );
    Err(response)
}

fn button(action: &str, label: &str, name: &str, value: &str, class: &str) -> String {
    format!(
        r#"<form method="post" action="/admin/{action}"><input type="hidden" name="{name}" value="{}"><button class="button button-small {class}">{label}</button></form>"#,
        escape(value)
    )
}

pub async fn page(State(app): State<AppState>, sender: Sender, headers: HeaderMap) -> Response {
    if let Err(response) = authorize(&app, &sender, &headers) {
        return response;
    }
    let (totals, tunes) = {
        let conn = app.db.lock().unwrap();
        match (db::totals(&conn), db::list(&conn, SHOWN)) {
            (Ok(totals), Ok(tunes)) => (totals, tunes),
            _ => return error_page(StatusCode::INTERNAL_SERVER_ERROR, "The database can't be read."),
        }
    };
    let mut rows = String::new();
    for shared in &tunes {
        let (model, texts) = match serde_json::from_str::<Tune>(&shared.tune) {
            Ok(tune) => {
                let mut texts = vec![tune.pilot.clone()];
                texts.extend(tune.equipment.parts().iter().map(|(_, v)| v.to_string()));
                texts.push(tune.notes.clone());
                texts.retain(|t| !t.is_empty());
                (tune.model, texts.join(" · "))
            }
            Err(_) => ("(unreadable)".into(), String::new()),
        };
        let state = match (shared.hidden, shared.reviewed) {
            (true, _) => r#"<span class="tag tag-danger">Hidden</span>"#,
            (_, true) => r#"<span class="tag">Approved</span>"#,
            _ => "",
        };
        let reports = if shared.reports > 0 {
            format!(
                r#"<span class="tag tag-danger">{} × {}</span>"#,
                shared.reports,
                escape(&shared.reasons)
            )
        } else {
            String::new()
        };
        let mut actions = String::new();
        if shared.hidden || (shared.reports > 0 && !shared.reviewed) {
            actions += &button("approve", "Approve", "id", &shared.id, "button-secondary");
        }
        if !shared.hidden {
            actions += &button("hide", "Hide", "id", &shared.id, "button-secondary");
        }
        actions += &button("delete", "Delete", "id", &shared.id, "button-danger");
        if let Some(sender) = &shared.sender {
            let same = tunes.iter().filter(|t| t.sender.as_ref() == Some(sender)).count();
            if same > 1 {
                let label = format!("Delete all {same} from this sender");
                actions += &button("delete-sender", &label, "sender", sender, "button-danger");
            }
        }
        rows += &format!(
            r#"<li><div class="admin-tune"><a href="/t/{id}"><strong>{model}</strong></a> {state} {reports}
<span class="muted">{created}</span><p class="muted">{texts}</p></div><div class="admin-actions">{actions}</div></li>"#,
            id = escape(&shared.id),
            model = escape(&model),
            created = time(shared.created_at),
            texts = escape(&texts),
        );
    }
    if rows.is_empty() {
        rows = r#"<li class="muted">Nothing shared yet.</li>"#.into();
    }
    let body = format!(
        r#"<section class="card"><h1 class="card-header">{shield} Admin</h1><div class="card-body">
<p>{total} tunes, {last_day} in the last 24 hours, {reported} reported and undecided, {hidden} hidden.</p>
<p class="muted">Undecided reports come first, then the newest {SHOWN}. An approved tune is not hidden by further reports.
Hidden tunes are deleted after {days} days.</p></div>
<ul class="admin-list">{rows}</ul></section>"#,
        shield = icon("shield"),
        total = totals.tunes,
        last_day = totals.last_day,
        reported = totals.reported,
        hidden = totals.hidden,
        days = db::HIDDEN_DAYS,
    );
    (
        [(header::CACHE_CONTROL, "no-store")],
        Html(html::page(&html::Head::titled("Admin"), &body)),
    )
        .into_response()
}

#[derive(Deserialize)]
pub struct ActForm {
    #[serde(default)]
    id: String,
    #[serde(default)]
    sender: String,
}

pub async fn act(
    State(app): State<AppState>,
    sender: Sender,
    headers: HeaderMap,
    Path(action): Path<String>,
    Form(form): Form<ActForm>,
) -> Response {
    if let Err(response) = authorize(&app, &sender, &headers) {
        return response;
    }
    // The browser sends the password along with requests from other sites, too.
    if !same_origin(&app, &headers) {
        return error_page(StatusCode::FORBIDDEN, "Please use the buttons on the admin page.");
    }
    let conn = app.db.lock().unwrap();
    let result = match action.as_str() {
        "approve" => db::set_hidden(&conn, &form.id, false).map(usize::from),
        "hide" => db::set_hidden(&conn, &form.id, true).map(usize::from),
        "delete" => db::delete(&conn, &form.id).map(usize::from),
        "delete-sender" => db::delete_from_sender(&conn, &form.sender),
        _ => return error_page(StatusCode::NOT_FOUND, "This page doesn't exist."),
    };
    match result {
        Ok(n) => {
            println!("admin: {action} {} ({n} tunes)", form.id.escape_debug());
            Redirect::to("/admin").into_response()
        }
        Err(e) => {
            eprintln!("database error: {e}");
            error_page(StatusCode::INTERNAL_SERVER_ERROR, "The database can't be written.")
        }
    }
}
