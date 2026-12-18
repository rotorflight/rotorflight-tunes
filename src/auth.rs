//! Admins sign in with GitHub (OAuth web application flow), as on
//! logs.rotorflight.org. Only accounts given with `--admin` get a session;
//! nobody else needs one. Only the public profile's ID and login are used, and
//! the access token is discarded right after reading them.

use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use serde::Deserialize;

use crate::html::error_page;
use crate::spam::sha256_hex;
use crate::{App, AppState, db, same_origin};

const SESSION_COOKIE: &str = "tunes_session";
const STATE_COOKIE: &str = "tunes_oauth";
const STATE_SECONDS: i64 = 600;

/// A GitHub account.
#[derive(Clone, Debug, Deserialize)]
pub struct User {
    pub id: i64,
    pub login: String,
}

fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v)
}

fn set_cookie(app: &App, name: &str, value: &str, max_age: i64, path: &str) -> HeaderValue {
    let secure = if app.config.base_url.starts_with("https://") {
        "; Secure"
    } else {
        ""
    };
    HeaderValue::from_str(&format!(
        "{name}={value}; Max-Age={max_age}; Path={path}; HttpOnly; SameSite=Lax{secure}"
    ))
    .expect("cookie values are plain ASCII")
}

/// The signed-in admin, if any. Someone who is no longer an admin loses
/// access with the next request.
pub fn current_admin(app: &App, headers: &HeaderMap) -> Option<User> {
    let token = cookie(headers, SESSION_COOKIE)?;
    let user = match db::session(&app.db.lock().unwrap(), &sha256_hex(token.as_bytes())) {
        Ok(user) => user?,
        Err(e) => {
            eprintln!("database error: {e}");
            return None;
        }
    };
    app.config.is_admin(&user).then_some(user)
}

/// Where to go after signing in: only paths on this site.
fn safe_next(next: Option<&str>) -> &str {
    match next {
        Some(n)
            if n.starts_with('/')
                && !n.starts_with("//")
                && n.len() <= 200
                && n.chars().all(|c| c.is_ascii_alphanumeric() || "/-_".contains(c)) =>
        {
            n
        }
        _ => "/admin",
    }
}

fn not_set_up() -> Response {
    error_page(
        StatusCode::SERVICE_UNAVAILABLE,
        "Signing in is not set up on this server yet.",
    )
}

/// Starts a session, if the account is an admin's.
fn sign_in(app: &App, user: &User, next: &str) -> Response {
    if !app.config.is_admin(user) {
        return error_page(
            StatusCode::FORBIDDEN,
            &format!(
                "Only the Rotorflight team can sign in here. You are {} on GitHub, with the user ID {}.",
                user.login, user.id
            ),
        );
    }
    let token = db::random_token(43);
    if let Err(e) = db::create_session(&app.db.lock().unwrap(), &sha256_hex(token.as_bytes()), user) {
        eprintln!("database error: {e}");
        return error_page(StatusCode::INTERNAL_SERVER_ERROR, "The session couldn't be saved.");
    }
    println!("admin {} signed in", user.login);
    let mut response = Redirect::to(next).into_response();
    response.headers_mut().append(
        header::SET_COOKIE,
        set_cookie(app, SESSION_COOKIE, &token, db::SESSION_SECONDS, "/"),
    );
    response
}

#[derive(Deserialize)]
pub struct LoginQuery {
    next: Option<String>,
}

pub async fn login(State(app): State<AppState>, Query(query): Query<LoginQuery>) -> Response {
    let next = safe_next(query.next.as_deref());
    if let Some(login) = &app.config.dev_user {
        // Local development only, see parse_args.
        let user = User {
            id: 1,
            login: login.clone(),
        };
        return sign_in(&app, &user, next);
    }
    let Some((client_id, _)) = &app.config.github_app else {
        return not_set_up();
    };
    let state = db::random_token(32);
    let redirect_uri = format!("{}/auth/callback", app.config.base_url);
    let url = reqwest::Url::parse_with_params(
        "https://github.com/login/oauth/authorize",
        [
            ("client_id", client_id.as_str()),
            ("redirect_uri", &redirect_uri),
            ("state", &state),
        ],
    )
    .expect("a valid URL");
    let mut response = Redirect::to(url.as_str()).into_response();
    response.headers_mut().append(
        header::SET_COOKIE,
        set_cookie(&app, STATE_COOKIE, &format!("{state}|{next}"), STATE_SECONDS, "/auth"),
    );
    response
}

#[derive(Deserialize)]
pub struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

pub async fn callback(State(app): State<AppState>, headers: HeaderMap, Query(query): Query<CallbackQuery>) -> Response {
    let Some((client_id, client_secret)) = &app.config.github_app else {
        return not_set_up();
    };
    if query.error.is_some() {
        return error_page(StatusCode::FORBIDDEN, "Signing in with GitHub was cancelled.");
    }
    let saved = cookie(&headers, STATE_COOKIE).and_then(|v| v.split_once('|'));
    let (next, code) = match (saved, &query.code, &query.state) {
        // The sign-in has to have been started in this browser.
        (Some((state, next)), Some(code), Some(returned)) if state == returned => (safe_next(Some(next)), code),
        _ => {
            return error_page(StatusCode::BAD_REQUEST, "The sign-in link expired. Please try again.");
        }
    };
    let mut response = match fetch_user(&app, client_id, client_secret, code).await {
        Ok(user) => sign_in(&app, &user, next),
        Err(error) => {
            eprintln!("GitHub sign-in failed: {error}");
            error_page(
                StatusCode::BAD_GATEWAY,
                "Signing in with GitHub failed. Please try again.",
            )
        }
    };
    response
        .headers_mut()
        .append(header::SET_COOKIE, set_cookie(&app, STATE_COOKIE, "", 0, "/auth"));
    response
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: Option<String>,
    error_description: Option<String>,
}

async fn fetch_user(app: &App, client_id: &str, client_secret: &str, code: &str) -> Result<User, String> {
    let redirect_uri = format!("{}/auth/callback", app.config.base_url);
    let token: TokenResponse = app
        .http
        .post("https://github.com/login/oauth/access_token")
        .header(header::ACCEPT, "application/json")
        .form(&[
            ("client_id", client_id),
            ("client_secret", client_secret),
            ("code", code),
            ("redirect_uri", &redirect_uri),
        ])
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    let Some(access_token) = token.access_token else {
        return Err(token.error_description.unwrap_or_else(|| "no access token".into()));
    };
    app.http
        .get("https://api.github.com/user")
        .bearer_auth(access_token)
        .header(header::ACCEPT, "application/vnd.github+json")
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())
}

pub async fn logout(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if !same_origin(&app, &headers) {
        return error_page(StatusCode::FORBIDDEN, "Please use the button on the admin page.");
    }
    if let Some(token) = cookie(&headers, SESSION_COOKIE)
        && let Err(e) = db::delete_session(&app.db.lock().unwrap(), &sha256_hex(token.as_bytes()))
    {
        eprintln!("database error: {e}");
    }
    let mut response = Redirect::to("/").into_response();
    response
        .headers_mut()
        .append(header::SET_COOKIE, set_cookie(&app, SESSION_COOKIE, "", 0, "/"));
    response
}
