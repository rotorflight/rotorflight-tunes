//! /admin, for the Rotorflight team (see auth.rs): reported and new tunes, to
//! hide, approve or delete them, and choosing the pro pilot tunes for the
//! start page. A tune's own page has the same buttons.

use axum::extract::{Form, Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use serde::Deserialize;

use crate::auth::current_admin;
use crate::db::{self, Shared};
use crate::html::{self, error_page, escape, icon, time};
use crate::tune::Tune;
use crate::{AppState, same_origin};

const SHOWN: i64 = 300;

fn button(action: &str, label: &str, name: &str, value: &str, class: &str) -> String {
    format!(
        r#"<form method="post" action="/admin/{action}"><input type="hidden" name="{name}" value="{}"><button class="button button-small {class}">{label}</button></form>"#,
        escape(value)
    )
}

/// What an admin can do with a tune.
pub fn actions(shared: &Shared) -> String {
    let act = |action, label, class| button(action, label, "id", &shared.id, class);
    let mut actions = String::new();
    if shared.featured {
        actions += &act("unfeature", "Remove from pro tunes", "button-secondary");
    } else if shared.listed && !shared.hidden {
        actions += &act("feature", "Add to pro tunes", "button-secondary");
    }
    if shared.hidden || (shared.reports > 0 && !shared.reviewed) {
        actions += &act("approve", "Approve", "button-secondary");
    }
    if !shared.hidden {
        actions += &act("hide", "Hide", "button-secondary");
    }
    actions + &act("delete", "Delete", "button-danger")
}

/// Its state, as tags.
pub fn tags(shared: &Shared) -> String {
    let mut tags = String::new();
    if shared.featured {
        tags += r#"<span class="tag tag-pro">Pro tune</span> "#;
    }
    if !shared.listed {
        tags += r#"<span class="tag">Link only</span> "#;
    }
    if shared.hidden {
        tags += r#"<span class="tag tag-danger">Hidden</span> "#;
    } else if shared.reviewed {
        tags += r#"<span class="tag">Approved</span> "#;
    }
    if shared.reports > 0 {
        tags += &format!(
            r#"<span class="tag tag-danger">{} × {}</span>"#,
            shared.reports,
            escape(&shared.reasons)
        );
    }
    tags
}

#[derive(Deserialize)]
pub struct Search {
    #[serde(default)]
    q: String,
}

pub async fn page(State(app): State<AppState>, headers: HeaderMap, Query(search): Query<Search>) -> Response {
    let Some(admin) = current_admin(&app, &headers) else {
        return Redirect::to("/auth/login?next=/admin").into_response();
    };
    let (totals, tunes) = {
        let conn = app.db.lock().unwrap();
        let tunes = match db::search_query(&search.q) {
            Some(query) => db::search(&conn, &query, true, SHOWN),
            None => db::list(&conn, SHOWN),
        };
        match (db::totals(&conn), tunes) {
            (Ok(totals), Ok(tunes)) => (totals, tunes),
            (totals, tunes) => {
                eprintln!("database error: {:?} {:?}", totals.err(), tunes.err());
                return error_page(StatusCode::INTERNAL_SERVER_ERROR, "The database can't be read.");
            }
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
        let mut actions = actions(shared);
        if let Some(sender) = &shared.sender {
            let same = tunes.iter().filter(|t| t.sender.as_ref() == Some(sender)).count();
            if same > 1 {
                actions += &button(
                    "delete-sender",
                    "Delete all from this sender",
                    "sender",
                    sender,
                    "button-danger",
                );
            }
        }
        rows += &format!(
            r#"<li><div class="admin-tune"><a href="/t/{id}"><strong>{model}</strong></a> {tags}
<span class="muted">{created}</span><p class="muted">{texts}</p></div><div class="admin-actions">{actions}</div></li>"#,
            id = escape(&shared.id),
            model = escape(&model),
            tags = tags(shared),
            created = time(shared.created_at),
            texts = escape(&texts),
        );
    }
    if rows.is_empty() {
        rows = r#"<li class="muted">No tunes found.</li>"#.into();
    }
    let body = format!(
        r#"<section class="card"><h1 class="card-header">{shield} Admin
<form method="post" action="/auth/logout" class="sign-out"><span class="muted">{login}</span><button class="button button-small button-secondary">Sign out</button></form></h1>
<div class="card-body admin-intro">
<p>{total} tunes, {last_day} in the last 24 hours, {reported} reported and undecided, {hidden} hidden.</p>
<p class="muted">Undecided reports come first, then the newest {SHOWN}. An undecided report keeps a tune out of the search.
An approved tune is not affected by further reports. Hidden tunes are deleted after {days} days.</p>
<p class="muted">Pro tunes are shown on the start page. Anyone can type in any pilot's name, so make sure the tune really is
from that pilot. Tunes shared with their link only can't be chosen.</p>
{form}</div>
<ul class="admin-list">{rows}</ul></section>"#,
        shield = icon("shield"),
        login = escape(&admin.login),
        total = totals.tunes,
        last_day = totals.last_day,
        reported = totals.reported,
        hidden = totals.hidden,
        days = db::HIDDEN_DAYS,
        form = html::search_form("/admin", &search.q),
    );
    let head = html::Head {
        admin: true,
        ..html::Head::titled("Admin")
    };
    ([(header::CACHE_CONTROL, "no-store")], Html(html::page(&head, &body))).into_response()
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
    headers: HeaderMap,
    Path(action): Path<String>,
    Form(form): Form<ActForm>,
) -> Response {
    let Some(admin) = current_admin(&app, &headers) else {
        return error_page(StatusCode::FORBIDDEN, "Please sign in on the admin page first.");
    };
    if !same_origin(&app, &headers) {
        return error_page(StatusCode::FORBIDDEN, "Please use the buttons on the admin page.");
    }
    let conn = app.db.lock().unwrap();
    let result = match action.as_str() {
        "feature" => db::set_featured(&conn, &form.id, true),
        "unfeature" => db::set_featured(&conn, &form.id, false),
        "approve" => db::set_hidden(&conn, &form.id, false),
        "hide" => db::set_hidden(&conn, &form.id, true),
        "delete" => db::delete(&conn, &form.id).map(usize::from),
        "delete-sender" => db::delete_from_sender(&conn, &form.sender),
        _ => return error_page(StatusCode::NOT_FOUND, "This page doesn't exist."),
    };
    match result {
        Ok(n) => {
            println!("admin {}: {action} {} ({n} tunes)", admin.login, form.id.escape_debug());
            // Back to the tune when its own page was used, unless it's gone.
            let on_tune = headers
                .get(header::REFERER)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v == format!("{}/t/{}", app.config.base_url, form.id));
            if on_tune && n > 0 && action != "delete" {
                Redirect::to(&format!("/t/{}", form.id)).into_response()
            } else {
                Redirect::to("/admin").into_response()
            }
        }
        Err(e) => {
            eprintln!("database error: {e}");
            error_page(StatusCode::INTERNAL_SERVER_ERROR, "The database can't be written.")
        }
    }
}
