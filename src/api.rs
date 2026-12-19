//! The JSON API the Configurator uses.
//!
//! Sharing takes two requests: `GET /api/v1/challenge` gives a challenge, and
//! `POST /api/v1/tunes` sends the tune with a nonce that solves it (see
//! spam.rs). The answer has the link and a delete key, the only way to delete
//! the tune later, which the Configurator keeps.
//!
//! The API is open to every origin: the Configurator runs in the browser, as
//! a desktop app and on Android, and there are no cookies to protect.
//! Errors are Problem Details (RFC 9457) whose `detail` is fit to show.

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::spam::{CHALLENGE_SECONDS, Refused, sha256_hex};
use crate::tune::Tune;
use crate::{App, AppState, Sender, db};

const CORS: (&str, &str) = ("access-control-allow-origin", "*");

pub async fn preflight() -> Response {
    (
        StatusCode::NO_CONTENT,
        [
            CORS,
            ("access-control-allow-methods", "GET, POST, DELETE"),
            ("access-control-allow-headers", "authorization, content-type"),
            ("access-control-max-age", "86400"),
        ],
    )
        .into_response()
}

fn answer(status: StatusCode, body: Value) -> Response {
    (status, [CORS, ("cache-control", "no-store")], Json(body)).into_response()
}

fn problem(status: StatusCode, detail: &str) -> Response {
    let body = json!({
        "type": "about:blank",
        "title": status.canonical_reason(),
        "status": status.as_u16(),
        "detail": detail,
    });
    (
        status,
        [
            CORS,
            ("cache-control", "no-store"),
            ("content-type", "application/problem+json"),
        ],
        body.to_string(),
    )
        .into_response()
}

fn server_error(error: rusqlite::Error) -> Response {
    eprintln!("database error: {error}");
    problem(StatusCode::INTERNAL_SERVER_ERROR, "Something went wrong on the server.")
}

pub async fn challenge(State(app): State<AppState>, sender: Sender) -> Response {
    let (challenge, difficulty) = app.guard.challenge(&sender.0);
    answer(
        StatusCode::OK,
        json!({
            "challenge": challenge,
            "difficulty": difficulty,
            "algorithm": "sha256(challenge + \":\" + nonce) starts with <difficulty> zero bits",
            "expires_in": CHALLENGE_SECONDS,
        }),
    )
}

#[derive(Deserialize)]
pub struct ShareRequest {
    challenge: String,
    nonce: String,
    tune: Value,
    /// Whether the search may find it; otherwise only its link leads to it.
    #[serde(default)]
    listed: bool,
}

fn tune_url(app: &App, id: &str) -> String {
    format!("{}/t/{id}", app.config.base_url)
}

pub async fn share(
    State(app): State<AppState>,
    sender: Sender,
    request: Result<Json<ShareRequest>, JsonRejection>,
) -> Response {
    let Ok(Json(request)) = request else {
        return problem(StatusCode::BAD_REQUEST, "This isn't a tune this server understands.");
    };
    let tune = match Tune::parse(&request.tune) {
        Ok(tune) => tune,
        Err(message) => return problem(StatusCode::UNPROCESSABLE_ENTITY, &message),
    };
    if let Err(message) = app.guard.redeem(&request.challenge, &request.nonce) {
        return problem(StatusCode::FORBIDDEN, message);
    }
    if let Err(refused) = app.guard.count_share(&sender.0) {
        let message = match refused {
            Refused::Sender => "You have shared a lot of tunes lately. Please try again later.",
            Refused::Site => "The server is getting too many tunes right now. Please try again later.",
        };
        return problem(StatusCode::TOO_MANY_REQUESTS, message);
    }

    // Cleaned and in a fixed field order, so equal tunes are equal strings.
    let stored = serde_json::to_string(&tune).expect("a tune is always valid JSON");
    let hash = sha256_hex(stored.as_bytes());
    let conn = app.db.lock().unwrap();
    match db::get_by_hash(&conn, &hash) {
        Err(e) => return server_error(e),
        Ok(Some(existing)) if existing.hidden => {
            return problem(StatusCode::FORBIDDEN, "This tune was reported and is not available.");
        }
        Ok(Some(existing)) => {
            return answer(
                StatusCode::OK,
                json!({ "id": existing.id, "url": tune_url(&app, &existing.id), "existing": true, "listed": existing.listed }),
            );
        }
        Ok(None) => {}
    }
    match db::totals(&conn) {
        Err(e) => return server_error(e),
        Ok(totals) if totals.tunes >= app.config.max_tunes => {
            eprintln!("full: {} tunes", totals.tunes);
            return problem(
                StatusCode::INSUFFICIENT_STORAGE,
                "The server is full at the moment. Please try again later.",
            );
        }
        Ok(_) => {}
    }
    let id = db::random_token(10);
    let delete_key = db::random_token(32);
    let key_hash = sha256_hex(delete_key.as_bytes());
    let mut parts: Vec<&str> = tune.equipment.parts().iter().map(|(_, value)| *value).collect();
    parts.extend([tune.manufacturer.as_str(), &tune.board]);
    let new = db::NewTune {
        id: &id,
        tune: &stored,
        hash: &hash,
        delete_key_hash: &key_hash,
        sender: &sender.0,
        listed: request.listed,
        search: [&tune.model, &tune.pilot, &parts.join(" ")],
    };
    if let Err(e) = db::insert(&conn, &new) {
        return server_error(e);
    }
    println!("shared {id}");
    answer(
        StatusCode::CREATED,
        json!({ "id": id, "url": tune_url(&app, &id), "delete_key": delete_key }),
    )
}

const GONE: &str = "This tune doesn't exist (any more).";

pub async fn get_tune(State(app): State<AppState>, Path(id): Path<String>) -> Response {
    match db::get(&app.db.lock().unwrap(), &id) {
        Err(e) => server_error(e),
        Ok(Some(shared)) if !shared.hidden => {
            let tune: Value = serde_json::from_str(&shared.tune).unwrap_or_default();
            answer(
                StatusCode::OK,
                json!({
                    "id": shared.id,
                    "url": tune_url(&app, &shared.id),
                    "created_at": shared.created_at,
                    "tune": tune,
                }),
            )
        }
        Ok(_) => problem(StatusCode::NOT_FOUND, GONE),
    }
}

/// Deletes a tune, for whoever has its delete key.
pub async fn delete_tune(State(app): State<AppState>, Path(id): Path<String>, headers: HeaderMap) -> Response {
    let key = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or_default();
    let conn = app.db.lock().unwrap();
    match db::get(&conn, &id) {
        Err(e) => server_error(e),
        Ok(None) => problem(StatusCode::NOT_FOUND, GONE),
        // Hashes of a random key: comparing them tells nothing by its timing.
        Ok(Some(shared)) if shared.delete_key_hash != sha256_hex(key.as_bytes()) => {
            problem(StatusCode::FORBIDDEN, "The delete key is wrong.")
        }
        Ok(Some(_)) => match db::delete(&conn, &id) {
            Err(e) => server_error(e),
            Ok(_) => {
                println!("deleted {id}");
                (StatusCode::NO_CONTENT, [CORS]).into_response()
            }
        },
    }
}
