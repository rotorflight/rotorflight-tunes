//! Shared tunes for Rotorflight (tune.rotorflight.org).
//!
//! Pilots share the tune of their helicopter from the Rotorflight
//! Configurator and get a link to a tune sheet that anyone can open. There
//! are no accounts; spam.rs explains what keeps spam out instead.
//!
//! Run behind a TLS-terminating reverse proxy (Caddy in production, see
//! deploy/). Everything is stored in one SQLite file in `--data-dir`.

mod admin;
mod api;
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

pub struct Config {
    pub listen: SocketAddr,
    /// Public URL without a trailing slash.
    pub base_url: String,
    pub data_dir: PathBuf,
    /// Take the client address from X-Forwarded-For, behind a proxy.
    pub trust_forwarded_for: bool,
    /// For /admin; without one that page doesn't exist.
    pub admin_password: Option<String>,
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
            admin_password: None,
            difficulty: spam::BASE_DIFFICULTY,
            max_tunes: 50_000,
            hide_at_reports: 3,
        }
    }
}

pub struct App {
    pub config: Config,
    pub db: Mutex<rusqlite::Connection>,
    pub guard: spam::Guard,
    pub started: Instant,
}

pub type AppState = Arc<App>;

impl App {
    pub fn new(config: Config) -> std::io::Result<App> {
        std::fs::create_dir_all(&config.data_dir)?;
        let conn = db::open(&config.data_dir.join("tunes.sqlite3")).map_err(std::io::Error::other)?;
        let secret = db::secret(&conn).map_err(std::io::Error::other)?;
        Ok(App {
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
        .route("/admin/{action}", post(admin::act))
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

TUNES_ADMIN_PASSWORD in the environment turns on /admin (any user name).";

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
            "-h" | "--help" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            other => fail(format!("unknown argument: {other}")),
        }
    }
    config.admin_password = std::env::var("TUNES_ADMIN_PASSWORD").ok().filter(|p| !p.is_empty());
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
    if config.admin_password.is_none() {
        eprintln!("warning: TUNES_ADMIN_PASSWORD not set, there is no /admin");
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
