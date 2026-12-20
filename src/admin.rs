//! /admin, for the Rotorflight team (see auth.rs): all tunes, to filter and
//! sort them, to hide, approve or delete one or several, and to choose the pro
//! pilot tunes for the start page. A tune's own page has the same buttons.

use axum::extract::{self, Form, Path, Query};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use rusqlite::Connection;
use serde::Deserialize;

use crate::auth::{User, current_admin};
use crate::db::{self, Filter, Order, Shared, State};
use crate::html::{self, error_page, escape, icon, time};
use crate::tune::Tune;
use crate::{AppState, same_origin};

const PER_PAGE: i64 = 50;

/// What an admin can do with a tune.
pub fn actions(shared: &Shared) -> String {
    let act = |action: &str, label: &str, class: &str| {
        format!(
            r#"<form method="post" action="/admin/{action}">{}<button class="button button-small {class}">{label}</button></form>"#,
            hidden("id", &shared.id)
        )
    };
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

/// What the list shows, as in the page's address. Anything that isn't
/// understood counts as not set.
#[derive(Clone, Default, Deserialize)]
#[serde(default)]
pub struct View {
    q: String,
    show: String,
    age: String,
    unopened: String,
    sender: String,
    sort: String,
    page: String,
}

const STATES: &[(&str, &str, State)] = &[
    ("", "All tunes", State::Any),
    ("reported", "Reported, undecided", State::Reported),
    ("hidden", "Hidden", State::Hidden),
    ("pro", "Pro tunes", State::Pro),
    ("link", "Link only", State::LinkOnly),
];
const ORDERS: &[(&str, &str, Order)] = &[
    ("", "Reports first, then newest", Order::Reports),
    ("newest", "Newest first", Order::Newest),
    ("oldest", "Oldest first", Order::Oldest),
    ("unopened", "Longest not opened first", Order::Unopened),
];
const DAYS: &[&str] = &["7", "30", "90", "180", "270"];

fn pick<T: Copy + Default>(options: &[(&str, &str, T)], value: &str) -> T {
    options
        .iter()
        .find(|(name, ..)| *name == value)
        .map(|o| o.2)
        .unwrap_or_default()
}

impl View {
    /// None if the search text has no word in it: that finds nothing.
    fn filter(&self) -> Option<Filter<'_>> {
        let query = db::search_query(&self.q);
        if query.is_none() && !self.q.trim().is_empty() {
            return None;
        }
        let days = |value: &str| DAYS.contains(&value).then(|| value.parse().ok()).flatten();
        Some(Filter {
            query,
            state: pick(STATES, &self.show),
            sender: (!self.sender.is_empty()).then_some(self.sender.as_str()),
            age: days(&self.age),
            unopened: days(&self.unopened),
        })
    }

    /// In words, such as "hidden, not opened for 90 days"; empty for all tunes.
    fn describe(&self) -> String {
        let Some(filter) = self.filter() else {
            return String::new();
        };
        let mut parts = Vec::new();
        if filter.state != State::Any {
            let label = STATES.iter().find(|s| s.2 == filter.state).map_or("", |s| s.1);
            parts.push(label.to_lowercase());
        }
        if let Some(days) = filter.age {
            parts.push(format!("shared at least {days} days ago"));
        }
        if let Some(days) = filter.unopened {
            parts.push(format!("not opened for {days} days"));
        }
        if filter.sender.is_some() {
            parts.push("from one sender".into());
        }
        if filter.query.is_some() {
            parts.push(format!("matching “{}”", self.q.trim()));
        }
        parts.join(", ")
    }

    fn fields(&self) -> impl Iterator<Item = (&'static str, &str)> {
        [
            ("q", &self.q),
            ("show", &self.show),
            ("age", &self.age),
            ("unopened", &self.unopened),
            ("sender", &self.sender),
            ("sort", &self.sort),
            ("page", &self.page),
        ]
        .into_iter()
        .map(|(name, value)| (name, value.as_str()))
        .filter(|(_, value)| !value.is_empty())
    }

    fn url(&self) -> String {
        let query: Vec<String> = self.fields().map(|(k, v)| format!("{k}={}", encode(v))).collect();
        if query.is_empty() {
            "/admin".into()
        } else {
            format!("/admin?{}", query.join("&"))
        }
    }

    fn hidden_inputs(&self) -> String {
        self.fields().map(|(name, value)| hidden(name, value)).collect()
    }
}

fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|b| match b {
            b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z' | b'-' | b'_' | b'.' => char::from(b).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn hidden(name: &str, value: &str) -> String {
    format!(r#"<input type="hidden" name="{name}" value="{}">"#, escape(value))
}

fn select<'a>(name: &str, label: &str, value: &str, options: impl Iterator<Item = (&'a str, String)>) -> String {
    let options: String = options
        .map(|(option, text)| {
            let selected = if option == value { " selected" } else { "" };
            format!(r#"<option value="{option}"{selected}>{text}</option>"#)
        })
        .collect();
    format!(r#"<label>{label}<select name="{name}">{options}</select></label>"#)
}

fn filter_form(view: &View) -> String {
    let days = |any: &'static str| {
        std::iter::once(("", any.to_string())).chain(DAYS.iter().map(|d| (*d, format!("{d} days or more"))))
    };
    let states = STATES.iter().map(|s| (s.0, s.1.to_string()));
    let orders = ORDERS.iter().map(|o| (o.0, o.1.to_string()));
    format!(
        r#"<form class="admin-filter" action="/admin">
<label class="admin-search">Search<input type="search" name="q" value="{q}" maxlength="100" placeholder="Helicopter, pilot or part"></label>
{show}{age}{unopened}{sort}{sender}<button class="button">{icon}<span>Show</span></button></form>"#,
        q = escape(&view.q),
        show = select("show", "Show", &view.show, states),
        age = select("age", "Age", &view.age, days("Any")),
        unopened = select("unopened", "Not opened for", &view.unopened, days("Any time")),
        sort = select("sort", "Sort by", &view.sort, orders),
        sender = if view.sender.is_empty() {
            String::new()
        } else {
            hidden("sender", &view.sender)
        },
        icon = icon("search"),
    )
}

fn plural(n: i64, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

fn days_ago(ts: i64) -> String {
    match (db::now() - ts) / (24 * 3600) {
        ..=0 => "today".into(),
        days => format!("{} ago", plural(days, "day")),
    }
}

fn model(shared: &Shared) -> String {
    serde_json::from_str::<Tune>(&shared.tune).map_or("(unreadable)".into(), |t| t.model)
}

/// One tune in the list. `same_sender`: how many tunes its sender has shared.
fn row(shared: &Shared, same_sender: i64) -> String {
    let texts = serde_json::from_str::<Tune>(&shared.tune).map_or(String::new(), |tune| {
        let mut texts = vec![tune.pilot.clone()];
        texts.extend(tune.equipment.parts().iter().map(|(_, v)| v.to_string()));
        texts.push(tune.notes.clone());
        texts.retain(|t| !t.is_empty());
        texts.join(" · ")
    });
    let sender = match &shared.sender {
        Some(sender) if same_sender > 1 => {
            let view = View {
                sender: sender.clone(),
                ..View::default()
            };
            let url = escape(&view.url());
            format!(r#" · <a href="{url}">{same_sender} from this sender</a>"#)
        }
        _ => String::new(),
    };
    format!(
        r#"<li><input type="checkbox" form="bulk" name="id" value="{id}" aria-label="Select {name}"><div class="admin-tune"><a href="/t/{id}"><strong>{name}</strong></a> {tags}
<p class="muted">Shared {created} ({age}) · last opened {opened}{sender}</p><p class="muted">{texts}</p></div><div class="admin-actions">{actions}</div></li>"#,
        id = escape(&shared.id),
        name = escape(&model(shared)),
        tags = tags(shared),
        created = time(shared.created_at),
        age = days_ago(shared.created_at),
        opened = days_ago(shared.last_viewed),
        texts = escape(&texts),
        actions = actions(shared),
    )
}

fn database_error(e: rusqlite::Error) -> Response {
    eprintln!("database error: {e}");
    error_page(
        StatusCode::INTERNAL_SERVER_ERROR,
        "The database can't be read or written.",
    )
}

struct Listing {
    totals: db::Totals,
    /// All that were found, and those that aren't pro tunes.
    found: (i64, i64),
    page: i64,
    rows: String,
}

fn listing(conn: &Connection, view: &View) -> rusqlite::Result<Listing> {
    let totals = db::totals(conn)?;
    let Some(filter) = view.filter() else {
        return Ok(Listing {
            totals,
            found: (0, 0),
            page: 1,
            rows: String::new(),
        });
    };
    let found = db::count(conn, &filter)?;
    // The last page if there are fewer by now, such as after deleting some.
    let last = ((found.0 + PER_PAGE - 1) / PER_PAGE).max(1);
    let page = view.page.parse().unwrap_or(1).clamp(1, last);
    let order = pick(ORDERS, &view.sort);
    let mut rows = String::new();
    for shared in db::list(conn, &filter, order, PER_PAGE, (page - 1) * PER_PAGE)? {
        let same_sender = match &shared.sender {
            Some(sender) => db::from_sender(conn, sender)?,
            None => 0,
        };
        rows += &row(&shared, same_sender);
    }
    Ok(Listing {
        totals,
        found,
        page,
        rows,
    })
}

pub async fn page(
    extract::State(app): extract::State<AppState>,
    headers: HeaderMap,
    Query(view): Query<View>,
) -> Response {
    let Some(admin) = current_admin(&app, &headers) else {
        return Redirect::to("/auth/login?next=/admin").into_response();
    };
    let listing = listing(&app.db.lock().unwrap(), &view);
    let Listing {
        totals,
        found: (found, deletable),
        page,
        mut rows,
    } = match listing {
        Ok(listing) => listing,
        Err(e) => return database_error(e),
    };
    let pages = (found + PER_PAGE - 1) / PER_PAGE;
    let to_page = |label: &str, to: i64| {
        if !(1..=pages).contains(&to) {
            return String::new();
        }
        let view = View {
            page: to.to_string(),
            ..view.clone()
        };
        format!(
            r#"<a class="button button-small button-secondary" href="{}">{label}</a>"#,
            escape(&view.url())
        )
    };
    let pager = if pages > 1 {
        format!(
            r#"<nav class="admin-pager" aria-label="Pages">{}<span class="muted">Page {page} of {pages}</span>{}</nav>"#,
            to_page("Previous", page - 1),
            to_page("Next", page + 1)
        )
    } else {
        String::new()
    };
    let description = view.describe();
    let bulk = if rows.is_empty() {
        rows = r#"<li class="muted">No tunes found.</li>"#.into();
        String::new()
    } else {
        // Never offers to delete simply everything.
        let all = if deletable > 0 && !description.is_empty() {
            format!(
                r#"<button class="button button-small button-danger" name="do" value="delete-found">Delete all {deletable} found…</button>"#
            )
        } else {
            String::new()
        };
        format!(
            r#"<form id="bulk" class="admin-bulk" method="post" action="/admin/bulk">{fields}
<label data-select-all hidden><input type="checkbox"> Select all on this page</label>
<span class="admin-actions"><button class="button button-small button-secondary" name="do" value="approve">Approve selected</button>
<button class="button button-small button-secondary" name="do" value="hide">Hide selected</button>
<button class="button button-small button-danger" name="do" value="delete">Delete selected…</button>{all}</span></form>"#,
            fields = view.hidden_inputs(),
        )
    };
    let body = format!(
        r#"<section class="card wide"><h1 class="card-header">{shield}Admin</h1><div class="card-body">
<div class="stats">{stats}</div>
<details class="admin-help"><summary>How this works</summary><ul class="facts">
<li>An undecided report keeps a tune out of the search. An approved tune is not affected by further reports.</li>
<li>Pro tunes are shown on the start page. Anyone can type in any pilot's name, so make sure the tune really is from that pilot. Tunes shared with their link only can't be chosen.</li>
<li>The server cleans up by itself: hidden tunes after {hidden_days} days, and those nobody has opened for {unused_days} days.</li>
<li>To clean up yourself, filter the list, then delete the selected tunes or all that were found. Deleting can't be undone. Pro tunes are left out; remove them from the pro tunes first.</li>
</ul></details></div></section>
<section class="card"><div class="card-header">{file}Tunes</div><div class="card-body">{form}</div>
<div class="admin-found"><h2>{found}{description}</h2>{clear}</div>{bulk}
<ul class="admin-list">{rows}</ul>{pager}</section>"#,
        shield = icon("shield"),
        file = icon("file"),
        stats = [
            ("Tunes", totals.tunes),
            ("Last 24 hours", totals.last_day),
            ("Reported, undecided", totals.reported),
            ("Hidden", totals.hidden),
        ]
        .map(|(label, n)| format!(
            r#"<div class="stat"><div class="stat-label">{label}</div><div class="stat-value">{n}</div></div>"#
        ))
        .concat(),
        hidden_days = db::HIDDEN_DAYS,
        unused_days = db::UNUSED_DAYS,
        form = filter_form(&view),
        found = plural(found, "tune"),
        clear = if description.is_empty() && view.q.is_empty() {
            ""
        } else {
            r#"<a href="/admin">Show all</a>"#
        },
        description = if description.is_empty() {
            String::new()
        } else {
            format!(": {}", escape(&description))
        },
    );
    admin_page(admin, &body)
}

fn admin_page(admin: User, body: &str) -> Response {
    let head = html::Head {
        admin: Some(admin.login),
        ..html::Head::titled("Admin")
    };
    ([(header::CACHE_CONTROL, "no-store")], Html(html::page(&head, body))).into_response()
}

/// Who is signed in, if the request comes from one of our own pages.
fn authorize(app: &AppState, headers: &HeaderMap) -> Result<User, &'static str> {
    let admin = current_admin(app, headers).ok_or("Please sign in on the admin page first.")?;
    if !same_origin(app, headers) {
        return Err("Please use the buttons on the admin page.");
    }
    Ok(admin)
}

/// The buttons above the list, for several tunes at once. Deleting asks first.
pub async fn bulk(
    extract::State(app): extract::State<AppState>,
    headers: HeaderMap,
    // Pairs, as "id" comes once per tune.
    Form(form): Form<Vec<(String, String)>>,
) -> Response {
    let admin = match authorize(&app, &headers) {
        Ok(admin) => admin,
        Err(message) => return error_page(StatusCode::FORBIDDEN, message),
    };
    let field = |name: &str| {
        let found = form.iter().find(|(n, _)| n == name);
        found.map(|(_, value)| value.clone()).unwrap_or_default()
    };
    let view = View {
        q: field("q"),
        show: field("show"),
        age: field("age"),
        unopened: field("unopened"),
        sender: field("sender"),
        sort: field("sort"),
        page: field("page"),
    };
    let ids: Vec<&str> = form
        .iter()
        .filter(|(n, _)| n == "id")
        .map(|(_, v)| v.as_str())
        .collect();
    let action = field("do");
    if action != "delete-found" && ids.is_empty() {
        return error_page(StatusCode::BAD_REQUEST, "Select some tunes first.");
    }

    let conn = app.db.lock().unwrap();
    let result: rusqlite::Result<usize> = match action.as_str() {
        "approve" | "hide" => ids
            .iter()
            .try_fold(0, |n, id| Ok(n + db::set_hidden(&conn, id, action == "hide")?)),
        "delete" => {
            let mut tunes = Vec::new();
            for id in &ids {
                match db::get(&conn, id) {
                    Ok(Some(shared)) if !shared.featured => tunes.push(shared),
                    Ok(_) => {}
                    Err(e) => return database_error(e),
                }
            }
            if field("confirmed").is_empty() {
                return Confirm {
                    action: "delete",
                    count: tunes.len() as i64,
                    left_out: (ids.len() - tunes.len()) as i64,
                    description: String::new(),
                    names: tunes
                        .iter()
                        .map(|t| format!("{} ({})", model(t), days_ago(t.created_at)))
                        .collect(),
                    fields: tunes.iter().map(|t| hidden("id", &t.id)).collect::<String>() + &hidden("confirmed", "1"),
                }
                .page(admin, &view);
            }
            tunes
                .iter()
                .try_fold(0, |n, t| Ok(n + usize::from(db::delete(&conn, &t.id)?)))
        }
        "delete-found" => {
            let description = view.describe();
            let filter = match view.filter() {
                Some(filter) if !description.is_empty() => filter,
                _ => return error_page(StatusCode::BAD_REQUEST, "Choose which tunes to delete first."),
            };
            let (found, deletable) = match db::count(&conn, &filter) {
                Ok(counts) => counts,
                Err(e) => return database_error(e),
            };
            // Asks again if it isn't the number any more that the admin saw.
            if field("confirmed") != deletable.to_string() {
                return Confirm {
                    action: "delete-found",
                    count: deletable,
                    left_out: found - deletable,
                    description,
                    names: Vec::new(),
                    fields: hidden("confirmed", &deletable.to_string()),
                }
                .page(admin, &view);
            }
            db::delete_found(&conn, &filter)
        }
        _ => return error_page(StatusCode::NOT_FOUND, "This page doesn't exist."),
    };
    match result {
        Ok(n) => {
            println!("admin {}: {action} several ({n} tunes)", admin.login);
            Redirect::to(&view.url()).into_response()
        }
        Err(e) => database_error(e),
    }
}

/// The question before several tunes are deleted.
struct Confirm {
    action: &'static str,
    count: i64,
    /// Pro tunes that stay.
    left_out: i64,
    description: String,
    names: Vec<String>,
    fields: String,
}

impl Confirm {
    fn page(&self, admin: User, view: &View) -> Response {
        let count = plural(self.count, "tune");
        let mut facts = String::new();
        if !self.description.is_empty() {
            facts += &format!("<p>The tunes: {}.</p>", escape(&self.description));
        }
        if !self.names.is_empty() {
            let names: String = self.names.iter().map(|n| format!("<li>{}</li>", escape(n))).collect();
            facts += &format!(r#"<ul class="facts">{names}</ul>"#);
        }
        if self.left_out > 0 {
            facts += &format!(
                "<p>{} left out. To delete those, remove them from the pro tunes first.</p>",
                plural(self.left_out, "pro tune")
            );
        }
        let mut delete = String::new();
        if self.count > 0 {
            facts += "<p>Their links stop working. This can't be undone.</p>";
            delete = format!(
                r#"<button class="button button-danger" name="do" value="{}">Delete {count}</button>"#,
                self.action
            );
        }
        admin_page(
            admin,
            &format!(
                r#"<section class="card"><h1 class="card-header">{icon} Delete {count}?</h1>
<div class="card-body admin-confirm">{facts}<form class="admin-actions" method="post" action="/admin/bulk">{view_fields}{fields}{delete}
<a class="button button-secondary" href="{back}">Cancel</a></form></div></section>"#,
                icon = icon("shield"),
                view_fields = view.hidden_inputs(),
                fields = self.fields,
                back = escape(&view.url()),
            ),
        )
    }
}

#[derive(Deserialize)]
pub struct ActForm {
    id: String,
}

pub async fn act(
    extract::State(app): extract::State<AppState>,
    headers: HeaderMap,
    Path(action): Path<String>,
    Form(form): Form<ActForm>,
) -> Response {
    let admin = match authorize(&app, &headers) {
        Ok(admin) => admin,
        Err(message) => return error_page(StatusCode::FORBIDDEN, message),
    };
    let conn = app.db.lock().unwrap();
    let result = match action.as_str() {
        "feature" => db::set_featured(&conn, &form.id, true),
        "unfeature" => db::set_featured(&conn, &form.id, false),
        "approve" => db::set_hidden(&conn, &form.id, false),
        "hide" => db::set_hidden(&conn, &form.id, true),
        "delete" => db::delete(&conn, &form.id).map(usize::from),
        _ => return error_page(StatusCode::NOT_FOUND, "This page doesn't exist."),
    };
    match result {
        Ok(n) => {
            println!("admin {}: {action} {} ({n} tunes)", admin.login, form.id.escape_debug());
            // Back to the same list, or to the tune when its own page was
            // used, unless it's gone.
            let from = headers
                .get(header::REFERER)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.strip_prefix(app.config.base_url.as_str()))
                .unwrap_or_default();
            let on_tune = n > 0 && action != "delete" && from == format!("/t/{}", form.id);
            let to = if on_tune || from.starts_with("/admin?") {
                from
            } else {
                "/admin"
            };
            Redirect::to(to).into_response()
        }
        Err(e) => database_error(e),
    }
}
