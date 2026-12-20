//! Shared tunes for Rotorflight (tunes.rotorflight.org).
//!
//! Pilots share the tune of their helicopter from the Rotorflight
//! Configurator and get a link to a tune sheet that anyone can open. There
//! are no accounts; spam.rs explains what keeps spam out instead.
//!
//! Run behind a TLS-terminating reverse proxy (Caddy in production, see
//! deploy/). Everything is stored in one SQLite file in `--data-dir`.

mod admin;
mod api;
mod auth;
mod cli;
mod db;
mod html;
mod pages;
mod spam;
mod tune;

use std::convert::Infallible;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{ConnectInfo, DefaultBodyLimit, FromRequestParts, Path, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};

pub const STYLE_CSS: &str = include_str!("../assets/style.css");
pub const APP_JS: &str = include_str!("../assets/app.js");

const CLEANUP_INTERVAL: Duration = Duration::from_secs(3600);

/// A full tune is about 5 KB.
const MAX_BODY: usize = 16 << 10;

#[derive(Clone)]
pub struct Config {
    pub listen: SocketAddr,
    /// Public URL without a trailing slash.
    pub base_url: String,
    pub data_dir: PathBuf,
    /// Take the client address from X-Forwarded-For, behind a proxy.
    pub trust_forwarded_for: bool,
    /// GitHub accounts (numeric user IDs or logins) that may use /admin.
    pub admins: Vec<String>,
    /// Client ID and secret of the GitHub OAuth app they sign in with.
    pub github_app: Option<(String, String)>,
    /// Local development only: signs in as this login without GitHub.
    pub dev_user: Option<String>,
    /// Leading zero bits of the proof of work, see spam.rs.
    pub difficulty: u32,
    /// All tunes together; at about 5 KB each this is 250 MB.
    pub max_tunes: i64,
    /// A tune is hidden once this many visitors have reported it.
    pub hide_at_reports: i64,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            listen: "127.0.0.1:8767".parse().unwrap(),
            base_url: "http://localhost:8767".into(),
            data_dir: PathBuf::from("data"),
            trust_forwarded_for: false,
            admins: Vec::new(),
            github_app: None,
            dev_user: None,
            difficulty: spam::BASE_DIFFICULTY,
            max_tunes: 50_000,
            hide_at_reports: 3,
        }
    }
}

impl Config {
    /// A numeric entry matches the GitHub user ID, which never changes;
    /// anything else matches the login, which can be renamed and then taken
    /// by someone else.
    pub fn is_admin(&self, user: &auth::User) -> bool {
        self.admins.iter().any(|a| match a.parse::<i64>() {
            Ok(id) => id == user.id,
            Err(_) => a.eq_ignore_ascii_case(&user.login),
        })
    }
}

pub struct App {
    pub config: Config,
    pub db: Mutex<rusqlite::Connection>,
    pub guard: spam::Guard,
    /// For GitHub.
    pub http: reqwest::Client,
    pub started: Instant,
}

pub type AppState = Arc<App>;

impl App {
    pub fn new(config: Config) -> std::io::Result<App> {
        std::fs::create_dir_all(&config.data_dir)?;
        let conn = db::open(&config.data_dir.join("tunes.sqlite3")).map_err(std::io::Error::other)?;
        let secret = db::secret(&conn).map_err(std::io::Error::other)?;
        // TLS uses ring rather than reqwest's default aws-lc, which is much
        // heavier to build. Fails harmlessly if it is already installed (tests
        // create several Apps).
        #[allow(deprecated)] // For its lack of post-quantum algorithms.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let http = reqwest::Client::builder()
            .user_agent(concat!("rotorflight-tunes/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(15))
            .build()
            .map_err(std::io::Error::other)?;
        Ok(App {
            http,
            guard: spam::Guard::new(&secret, config.difficulty),
            config,
            db: Mutex::new(conn),
            started: Instant::now(),
        })
    }

    pub fn cleanup(&self) {
        self.guard.cleanup();
        match db::cleanup(&self.db.lock().unwrap()) {
            Ok(0) => {}
            Ok(n) => println!("deleted {n} unused or hidden tunes"),
            Err(e) => eprintln!("cleanup failed: {e}"),
        }
    }
}

/// The sender of a request, as a keyed hash of the address (see spam.rs).
pub struct Sender(pub String);

impl FromRequestParts<AppState> for Sender {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, app: &AppState) -> Result<Self, Infallible> {
        let forwarded = || {
            // The proxy appends the address it saw, so the last one is real.
            let last = parts.headers.get_all("x-forwarded-for").iter().next_back()?;
            last.to_str().ok()?.rsplit(',').next()?.trim().parse::<IpAddr>().ok()
        };
        let direct = || parts.extensions.get::<ConnectInfo<SocketAddr>>().map(|c| c.0.ip());
        let ip = if app.config.trust_forwarded_for {
            forwarded().or_else(direct)
        } else {
            direct()
        };
        Ok(Sender(app.guard.sender(ip.unwrap_or(Ipv4Addr::LOCALHOST.into()))))
    }
}

/// Whether a form was sent from one of our own pages. Browsers send at least
/// one of these headers with every POST.
pub fn same_origin(app: &App, headers: &HeaderMap) -> bool {
    let value = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    match value("sec-fetch-site") {
        Some(site) => site == "same-origin",
        None => value("origin") == Some(app.config.base_url.as_str()),
    }
}

pub fn router(app: AppState) -> Router {
    Router::new()
        .route("/", get(pages::home))
        .route("/t/{id}", get(pages::view))
        .route("/t/{id}/report", post(pages::report))
        .route("/api/v1/challenge", get(api::challenge).options(api::preflight))
        .route("/api/v1/tunes", post(api::share).options(api::preflight))
        .route(
            "/api/v1/tunes/{id}",
            get(api::get_tune).delete(api::delete_tune).options(api::preflight),
        )
        .route("/admin", get(admin::page))
        .route("/admin/bulk", post(admin::bulk))
        .route("/admin/{action}", post(admin::act))
        .route("/auth/login", get(auth::login))
        .route("/auth/callback", get(auth::callback))
        .route("/auth/logout", post(auth::logout))
        .route("/health", get(health))
        .route("/assets/{name}", get(asset))
        .fallback(|| async { html::error_page(StatusCode::NOT_FOUND, "This page doesn't exist.") })
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .layer(axum::middleware::map_response(security_headers))
        .with_state(app)
}

async fn security_headers(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        // data: images are for "Save as image" (assets/app.js).
        HeaderValue::from_static(
            "default-src 'self'; img-src 'self' data:; frame-ancestors 'none'; base-uri 'none'; form-action 'self'",
        ),
    );
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(header::REFERRER_POLICY, HeaderValue::from_static("same-origin"));
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    response
}

async fn health(State(app): State<AppState>) -> Response {
    let totals = db::totals(&app.db.lock().unwrap());
    let (status, text) = match totals {
        Ok(_) => (StatusCode::OK, "ok"),
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, "error"),
    };
    let body = serde_json::json!({
        "status": text,
        "version": env!("CARGO_PKG_VERSION"),
        // Set by CI.
        "commit": option_env!("TUNES_COMMIT"),
        "uptime_seconds": app.started.elapsed().as_secs(),
        "tunes": totals.map(|t| t.tunes).ok(),
    });
    (status, [(header::CACHE_CONTROL, "no-store")], Json(body)).into_response()
}

async fn asset(Path(name): Path<String>) -> Response {
    let (content_type, body): (&str, &'static [u8]) = match name.as_str() {
        "style.css" => ("text/css; charset=utf-8", STYLE_CSS.as_bytes()),
        "app.js" => ("text/javascript; charset=utf-8", APP_JS.as_bytes()),
        "logo.svg" => ("image/svg+xml", include_bytes!("../assets/logo.svg")),
        "favicon.png" => ("image/png", include_bytes!("../assets/favicon.png")),
        "opensans-regular.woff2" => ("font/woff2", include_bytes!("../assets/fonts/opensans-regular.woff2")),
        "opensans-semibold.woff2" => ("font/woff2", include_bytes!("../assets/fonts/opensans-semibold.woff2")),
        "jetbrainsmono-regular.woff2" => (
            "font/woff2",
            include_bytes!("../assets/fonts/jetbrainsmono-regular.woff2"),
        ),
        "opensans-bold.woff2" => ("font/woff2", include_bytes!("../assets/fonts/opensans-bold.woff2")),
        _ => return html::error_page(StatusCode::NOT_FOUND, "This page doesn't exist."),
    };
    // Fonts never change; the rest may with any deploy.
    let cache = if content_type.starts_with("font/") {
        "public, max-age=31536000, immutable"
    } else {
        "public, max-age=3600"
    };
    (
        [(header::CONTENT_TYPE, content_type), (header::CACHE_CONTROL, cache)],
        body,
    )
        .into_response()
}

const USAGE: &str = "\
Usage: rotorflight-tunes [OPTIONS]

  --listen ADDR:PORT       address to listen on (default 127.0.0.1:8767)
  --base-url URL           public URL of the site (default http://localhost:8767)
  --data-dir PATH          where the database is kept (default ./data)
  --trust-forwarded-for    take client addresses from X-Forwarded-For (only behind a
                           reverse proxy)
  --difficulty BITS        proof of work per share, in leading zero bits (default 18)
  --max-tunes N            all tunes together (default 50000)
  --hide-at-reports N      hide a tune once N visitors have reported it (default 3)
  --admin ID|LOGIN         GitHub account that may use /admin (repeatable); prefer the
                           numeric user ID, which can't change hands like a login
  --dev-user LOGIN         local development only (localhost --base-url): signing in signs
                           in as LOGIN, with the user ID 1, without GitHub

Admins sign in with the GitHub OAuth app in ROTORFLIGHT_GITHUB_CLIENT_ID and
ROTORFLIGHT_GITHUB_CLIENT_SECRET (environment). Its callback URL is <base-url>/auth/callback.";

fn parse_args() -> Config {
    let mut config = Config::default();
    let mut args = std::env::args().skip(1);
    let fail = |message: String| -> ! {
        eprintln!("{message}\n\n{USAGE}");
        std::process::exit(2);
    };
    while let Some(arg) = args.next() {
        let mut value = || args.next().unwrap_or_else(|| fail(format!("{arg} needs a value")));
        macro_rules! parsed {
            () => {{
                let v = value();
                v.parse()
                    .unwrap_or_else(|_| fail(format!("{arg}: not a valid value: {v}")))
            }};
        }
        match arg.as_str() {
            "--listen" => config.listen = parsed!(),
            "--base-url" => config.base_url = value().trim_end_matches('/').to_string(),
            "--data-dir" => config.data_dir = PathBuf::from(value()),
            "--trust-forwarded-for" => config.trust_forwarded_for = true,
            "--difficulty" => config.difficulty = parsed!(),
            "--max-tunes" => config.max_tunes = parsed!(),
            "--hide-at-reports" => config.hide_at_reports = parsed!(),
            "--admin" => config.admins.push(value()),
            "--dev-user" => config.dev_user = Some(value()),
            "-h" | "--help" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            other => fail(format!("unknown argument: {other}")),
        }
    }
    let local = ["http://localhost", "http://127.0.0.1"]
        .iter()
        .any(|l| config.base_url == *l || config.base_url.starts_with(&format!("{l}:")));
    if config.dev_user.is_some() && (!local || config.trust_forwarded_for) {
        fail("--dev-user only works for local development, with a http://localhost --base-url".into());
    }
    let variable = |name| std::env::var(name).ok().filter(|v| !v.is_empty());
    config.github_app = variable("ROTORFLIGHT_GITHUB_CLIENT_ID").zip(variable("ROTORFLIGHT_GITHUB_CLIENT_SECRET"));
    config
}

/// Ctrl+C, or systemd stopping the service.
async fn shutdown() {
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("failed to listen for SIGTERM");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}

#[tokio::main]
async fn main() {
    let config = parse_args();
    let listen = config.listen;
    println!("serving {}", config.base_url);
    if config.admins.is_empty() || (config.github_app.is_none() && config.dev_user.is_none()) {
        eprintln!("warning: no --admin, or ROTORFLIGHT_GITHUB_CLIENT_ID / _SECRET not set: nobody can use /admin");
    }
    let app = Arc::new(App::new(config).expect("failed to open the data directory"));

    let cleaner = app.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(CLEANUP_INTERVAL);
        loop {
            interval.tick().await;
            let app = cleaner.clone();
            let _ = tokio::task::spawn_blocking(move || app.cleanup()).await;
        }
    });

    let listener = tokio::net::TcpListener::bind(listen)
        .await
        .expect("failed to bind listen address");
    println!("rotorflight-tunes listening on {listen}");
    let service = router(app).into_make_service_with_connect_info::<SocketAddr>();
    axum::serve(listener, service)
        .with_graceful_shutdown(shutdown())
        .await
        .expect("server error");
}

#[cfg(test)]
mod tests;
