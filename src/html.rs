//! Page layout and formatting helpers. Pages are plain server-rendered HTML;
//! assets/app.js only adds copying the link, saving the sheet as an image and
//! local dates.

use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};

pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// "2026-11-12" for a Unix time, in UTC.
pub fn date(ts: i64) -> String {
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = ts.div_euclid(86400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// A date that app.js shows in the viewer's time zone and format.
pub fn time(ts: i64) -> String {
    format!(r#"<time data-ts="{ts}">{}</time>"#, date(ts))
}

/// Stroke icons (Lucide, ISC licence) as inline SVG, so they follow the text
/// colour and need no extra requests.
pub fn icon(name: &str) -> String {
    let paths = match name {
        "copy" => {
            r#"<rect width="14" height="14" x="8" y="8" rx="2"/><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2"/>"#
        }
        "image" => {
            r#"<rect width="18" height="18" x="3" y="3" rx="2"/><circle cx="9" cy="9" r="2"/><path d="m21 15-3.1-3.1a2 2 0 0 0-2.8 0L6 21"/>"#
        }
        "flag" => {
            r#"<path d="M4 15s1-1 4-1 5 2 8 2 4-1 4-1V3s-1 1-4 1-5-2-8-2-4 1-4 1z"/><line x1="4" y1="22" x2="4" y2="15"/>"#
        }
        "shield" => r#"<path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z"/>"#,
        "share" => {
            r#"<circle cx="18" cy="5" r="3"/><circle cx="6" cy="12" r="3"/><circle cx="18" cy="19" r="3"/><line x1="8.59" y1="13.51" x2="15.42" y2="17.49"/><line x1="15.41" y1="6.51" x2="8.59" y2="10.49"/>"#
        }
        "search" => r#"<circle cx="11" cy="11" r="8"/><path d="m21 21-4.3-4.3"/>"#,
        "award" => r#"<circle cx="12" cy="8" r="6"/><path d="M15.5 12.9 17 22l-5-3-5 3 1.5-9.1"/>"#,
        "link" => {
            r#"<path d="M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71"/><path d="M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71"/>"#
        }
        "file" => {
            r#"<path d="M14.5 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7.5L14.5 2z"/><polyline points="14 2 14 8 20 8"/>"#
        }
        "logout" => {
            r#"<path d="M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4"/><polyline points="16 17 21 12 16 7"/><line x1="21" y1="12" x2="9" y2="12"/>"#
        }
        "github" => {
            return r#"<svg class="icon" viewBox="0 0 16 16" aria-hidden="true"><path fill="currentColor" d="M8 0C3.58 0 0 3.58 0 8c0 3.54 2.29 6.53 5.47 7.59.4.07.55-.17.55-.38 0-.19-.01-.82-.01-1.49-2.01.37-2.53-.49-2.69-.94-.09-.23-.48-.94-.82-1.13-.28-.15-.68-.52-.01-.53.63-.01 1.08.58 1.23.82.72 1.21 1.87.87 2.33.66.07-.52.28-.87.51-1.07-1.78-.2-3.64-.89-3.64-3.95 0-.87.31-1.59.82-2.15-.08-.2-.36-1.02.08-2.12 0 0 .67-.21 2.2.82.64-.18 1.32-.27 2-.27.68 0 1.36.09 2 .27 1.53-1.04 2.2-.82 2.2-.82.44 1.1.16 1.92.08 2.12.51.56.82 1.27.82 2.15 0 3.07-1.87 3.75-3.65 3.95.29.25.54.73.54 1.48 0 1.07-.01 1.93-.01 2.2 0 .21.15.46.55.38A8.013 8.013 0 0 0 16 8c0-4.42-3.58-8-8-8z"/></svg>"#.into();
        }
        "x" => r#"<line x1="18" y1="6" x2="6" y2="18"/><line x1="6" y1="6" x2="18" y2="18"/>"#,
        "user" => r#"<circle cx="12" cy="8" r="4"/><path d="M20 21a8 8 0 0 0-16 0"/>"#,
        "chip" => {
            r#"<rect x="5" y="5" width="14" height="14" rx="2"/><rect x="9" y="9" width="6" height="6" rx="1"/><path d="M9 2v3M15 2v3M9 19v3M15 19v3M2 9h3M2 15h3M19 9h3M19 15h3"/>"#
        }
        "calendar" => {
            r#"<rect width="18" height="18" x="3" y="4" rx="2"/><line x1="16" y1="2" x2="16" y2="6"/><line x1="8" y1="2" x2="8" y2="6"/><line x1="3" y1="10" x2="21" y2="10"/>"#
        }
        "terminal" => r#"<polyline points="4 17 10 11 4 5"/><line x1="12" y1="19" x2="20" y2="19"/>"#,
        "cw" => r#"<path d="M21 12a9 9 0 1 1-2.64-6.36L21 8"/><path d="M21 3v5h-5"/>"#,
        "ccw" => r#"<path d="M3 12a9 9 0 1 0 2.64-6.36L3 8"/><path d="M3 3v5h5"/>"#,
        _ => "",
    };
    format!(
        r#"<svg class="icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">{paths}</svg>"#
    )
}

pub fn search_form(action: &str, query: &str) -> String {
    format!(
        r#"<form class="search" action="{action}" role="search"><input type="search" name="q" value="{}" maxlength="100" placeholder="Helicopter, pilot or part" aria-label="Search tunes"><button class="button button-lg">{}<span>Search</span></button></form>"#,
        escape(query),
        icon("search")
    )
}

/// Changes whenever the stylesheet or script does, so browsers load the new
/// ones right after a deploy instead of using a cached copy for an hour.
static ASSET_VERSION: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    let both = format!("{}{}", crate::STYLE_CSS, crate::APP_JS);
    crate::spam::sha256_hex(both.as_bytes())[..8].to_string()
});

#[derive(Default)]
pub struct Head {
    pub title: String,
    /// For link previews in chats and forums, with the page's URL.
    pub description: String,
    pub url: String,
    pub image: String,
    /// The signed-in admin's GitHub login, for the header.
    pub admin: Option<String>,
}

impl Head {
    pub fn titled(title: &str) -> Head {
        Head {
            title: title.into(),
            ..Head::default()
        }
    }
}

pub fn page(head: &Head, body: &str) -> String {
    let (title, short_title) = if head.title.is_empty() {
        ("Rotorflight Tunes".to_string(), "Rotorflight Tunes".to_string())
    } else {
        let title = escape(&head.title);
        (format!("{title} · Rotorflight Tunes"), title)
    };
    let mut preview = String::new();
    if !head.url.is_empty() {
        preview = format!(
            r##"<meta name="description" content="{description}">
<meta property="og:type" content="website">
<meta property="og:site_name" content="Rotorflight Tunes">
<meta property="og:title" content="{short_title}">
<meta property="og:description" content="{description}">
<meta property="og:url" content="{url}">
<meta property="og:image" content="{image}">
<meta name="twitter:card" content="summary">
<meta name="theme-color" content="#007cc7">
"##,
            description = escape(&head.description),
            url = escape(&head.url),
            image = escape(&head.image),
        );
    }
    // Only the team has accounts, so this doesn't invite everyone to sign in.
    let account = match &head.admin {
        Some(login) => format!(
            r#"<a class="nav-btn" href="/admin">{shield}<span class="wide-only">Admin</span></a><span class="user-chip">{github}{login}</span>
<form method="post" action="/auth/logout"><button class="nav-icon" title="Sign out" aria-label="Sign out">{logout}</button></form>"#,
            shield = icon("shield"),
            github = icon("github"),
            login = escape(login),
            logout = icon("logout"),
        ),
        None => format!(
            r#"<a class="nav-btn" href="/auth/login?next=/admin">{}<span>Team sign-in</span></a>"#,
            icon("github")
        ),
    };
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title}</title>
{preview}<link rel="icon" href="/assets/favicon.png">
<link rel="preload" href="/assets/opensans-regular.woff2" as="font" type="font/woff2" crossorigin>
<link rel="preload" href="/assets/opensans-semibold.woff2" as="font" type="font/woff2" crossorigin>
<link rel="stylesheet" href="/assets/style.css?v={version}">
<script src="/assets/app.js?v={version}" defer></script>
</head>
<body>
<header class="navbar">
<div class="navbar-inner">
<a href="/" class="brand"><img class="logo" src="/assets/logo.svg" alt="Rotorflight"><span class="navbar-divider"></span><span class="navbar-title">Tunes</span></a>
<nav class="account" aria-label="Account">{account}</nav>
</div>
</header>
<main>
{body}
</main>
<footer>
<a href="https://www.rotorflight.org/">rotorflight.org</a>
<a href="https://logs.rotorflight.org/">Blackbox Logs</a>
<a href="https://github.com/rotorflight">GitHub</a>
</footer>
</body>
</html>
"#,
        version = *ASSET_VERSION,
    )
}

pub fn message_page(status: StatusCode, icon_name: &str, heading: &str, message: &str) -> Response {
    let body = format!(
        r#"<section class="card message-card"><div class="card-body"><div class="message-icon">{icon}</div><h1>{heading}</h1>
<p class="muted">{message}</p><a class="button" href="/">To the start page</a></div></section>"#,
        icon = icon(icon_name),
        heading = escape(heading),
        message = escape(message)
    );
    (status, Html(page(&Head::titled(heading), &body))).into_response()
}

pub fn error_page(status: StatusCode, message: &str) -> Response {
    let (icon_name, heading) = match status {
        StatusCode::NOT_FOUND => ("file", "Not found"),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => ("shield", "Not allowed"),
        s if s.is_server_error() => ("x", "Something went wrong"),
        _ => ("x", "That didn't work"),
    };
    message_page(status, icon_name, heading, message)
}

#[cfg(test)]
mod tests {
    #[test]
    fn dates() {
        assert_eq!(super::date(0), "1970-01-01");
        assert_eq!(super::date(1_709_164_800), "2024-02-29");
        assert_eq!(super::date(1_797_552_000), "2026-12-18");
    }
}
