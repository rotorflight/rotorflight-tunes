use std::sync::Arc;

use axum::body::Body;
use axum::http::request::Builder;
use axum::http::{HeaderMap, Request, StatusCode, header};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::{App, AppState, Config, auth, db, router, spam};

const BASE: &str = "https://tunes.rotorflight.org";

fn test_app(name: &str) -> AppState {
    let dir = std::env::temp_dir().join(format!("rotorflight-tunes-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let config = Config {
        base_url: BASE.into(),
        data_dir: dir,
        trust_forwarded_for: true,
        admins: vec!["42".into()],
        difficulty: 4,
        ..Config::default()
    };
    Arc::new(App::new(config).unwrap())
}

fn tune(model: &str) -> Value {
    let cyclic = json!({"p": 75, "i": 90, "d": 0, "f": 115, "b": 7, "o": 30, "gyro_hz": 50, "d_hz": 15, "b_hz": 15});
    let yaw = json!({"p": 70, "i": 200, "d": 12, "f": 15, "b": 10, "gyro_hz": 100, "d_hz": 20, "b_hz": 20});
    let rates = json!({"rc_rate": 330, "rate": 10, "expo": 20.000000001, "boost": 0});
    let collective = json!({"rc_rate": 13.5, "rate": 24, "expo": 0, "boost": 0});
    json!({
        "version": 1, "model": model, "pilot": "Test Pilot", "notes": "First line\nSecond <b>line</b>",
        "equipment": {"servos": "JR S89 @ 8.4v"}, "firmware": "4.6.0-RC1",
        "commit": "7cd3d21", "manufacturer": "RadioMaster", "board": "NEXUS_XR",
        "pid_profiles": [{
            "index": 1, "roll": cyclic, "pitch": cyclic, "yaw": yaw,
            "tail": {"stop_cw": 115, "stop_ccw": 95, "cyclic_ff": 0, "collective_ff": 30},
            "governor": {"headspeed": 1230, "gain": 20, "p": 20, "i": 50, "d": 0, "f": 10},
        }],
        "rate_profiles": [{
            "index": 1, "rates_type": 6, "cyclic_ring": 150,
            "roll": rates, "pitch": rates, "yaw": rates, "collective": collective,
        }],
        "servos": {"cyclic": {"center_us": 760, "rate_hz": 800}, "tail": {"center_us": 760, "rate_hz": 800}},
        "gearing": {"main": [13, 125], "tail": [22, 112]},
        "receiver": {"packet_rate_hz": 500, "telemetry_ratio": 4},
    })
}

struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    body: String,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap()
    }
}

async fn send(app: &AppState, ip: &str, request: Builder, body: String) -> Reply {
    let request = request.header("x-forwarded-for", ip).body(Body::from(body)).unwrap();
    let response = router(app.clone()).oneshot(request).await.unwrap();
    let (parts, body) = response.into_parts();
    let body = body.collect().await.unwrap().to_bytes();
    Reply {
        status: parts.status,
        headers: parts.headers,
        body: String::from_utf8_lossy(&body).into_owned(),
    }
}

async fn get(app: &AppState, path: &str) -> Reply {
    send(app, "192.0.2.1", Request::get(path), String::new()).await
}

async fn share(app: &AppState, ip: &str, tune: Value) -> Reply {
    share_as(app, ip, tune, true).await
}

async fn share_as(app: &AppState, ip: &str, tune: Value, listed: bool) -> Reply {
    let request = Request::get("/api/v1/challenge");
    let challenge = send(app, ip, request, String::new()).await.json();
    let text = challenge["challenge"].as_str().unwrap();
    let difficulty = challenge["difficulty"].as_u64().unwrap() as u32;
    let nonce = (0u32..)
        .map(|n| n.to_string())
        .find(|n| spam::work(text, n) >= difficulty)
        .unwrap();
    let body = json!({"challenge": text, "nonce": nonce, "tune": tune, "listed": listed}).to_string();
    let request = Request::post("/api/v1/tunes").header(header::CONTENT_TYPE, "application/json");
    send(app, ip, request, body).await
}

async fn report(app: &AppState, ip: &str, id: &str, origin: &str) -> StatusCode {
    let request = Request::post(format!("/t/{id}/report"))
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header(header::ORIGIN, origin);
    send(app, ip, request, "reason=spam".into()).await.status
}

async fn admin(app: &AppState, request: Builder, body: &str) -> Reply {
    as_user(app, 42, request, body).await
}

/// With a session of this GitHub user.
async fn as_user(app: &AppState, id: i64, request: Builder, body: &str) -> Reply {
    let token = db::random_token(43);
    let user = auth::User {
        id,
        login: "someone".into(),
    };
    db::create_session(&app.db.lock().unwrap(), &spam::sha256_hex(token.as_bytes()), &user).unwrap();
    let request = request
        .header(header::COOKIE, format!("other=1; tunes_session={token}"))
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
    send(app, "198.51.100.1", request, body.into()).await
}

#[tokio::test]
async fn share_view_delete() {
    let app = test_app("flow");
    let reply = share(&app, "192.0.2.1", tune("Elite <7.0>")).await;
    assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.body);
    assert_eq!(reply.headers["access-control-allow-origin"], "*");
    let shared = reply.json();
    let id = shared["id"].as_str().unwrap();
    assert_eq!(shared["url"], format!("{BASE}/t/{id}"));

    let page = get(&app, &format!("/t/{id}")).await;
    assert_eq!(page.status, StatusCode::OK);
    assert_eq!(page.headers["x-robots-tag"], "noindex, nofollow");
    for part in [
        "<h1>Elite &lt;7.0&gt;</h1>",
        "Test Pilot",
        "Second &lt;b&gt;line&lt;/b&gt;",
        "<strong>1230</strong> rpm",
        "13:125 · 9.62:1",
        "760 µs · 800 Hz",
        "RadioMaster NEXUS XR",
        "Firmware 4.6.0-RC1 (commit 7cd3d21)",
        "# on RadioMaster NEXUS_XR",
        "Rotorflight</span>",
        "Cyclic ring 150",
        "1:4",
        "1230 rpm · NEXUS_XR · Rotorflight 4.6.0-RC1",
    ] {
        assert!(page.body.contains(part), "{part}");
    }
    assert!(!page.body.contains("<b>line"));
    let (_, cli) = page.body.split_once(r#"<pre id="cli" tabindex="0">"#).unwrap();
    let (cli, _) = cli.split_once("</pre>").unwrap();
    for line in [
        &format!("# Rotorflight tune {BASE}/t/{id}"),
        "profile 0",
        "set roll_p_gain = 75",
        "set yaw_gyro_cutoff = 100",
        "set gov_headspeed = 1230",
        "rateprofile 0",
        "set rates_type = ROTORFLIGHT",
        "set roll_rc_rate = 66",
        "set setpoint_boost_gain = 0,0,0,0",
        "batch end",
    ] {
        assert!(cli.lines().any(|l| l == line), "{line}");
    }
    // Nothing the pilot typed in, and nothing about the helicopter.
    for text in ["Elite", "Pilot", "Second", "JR", "760", "gear", "yaw_o_gain"] {
        assert!(!cli.contains(text), "{text}");
    }

    let api = get(&app, &format!("/api/v1/tunes/{id}")).await.json();
    assert_eq!(api["tune"]["rate_profiles"][0]["roll"]["expo"], 20.0);

    let delete = |key: &str| {
        let request = Request::delete(format!("/api/v1/tunes/{id}"));
        let request = request.header(header::AUTHORIZATION, format!("Bearer {key}"));
        send(&app, "192.0.2.1", request, String::new())
    };
    assert_eq!(delete("wrong").await.status, 403);
    assert_eq!(delete(shared["delete_key"].as_str().unwrap()).await.status, 204);
    assert_eq!(get(&app, &format!("/t/{id}")).await.status, 404);
    assert_eq!(get(&app, &format!("/api/v1/tunes/{id}")).await.status, 404);
}

#[tokio::test]
async fn sharing_needs_work() {
    let app = test_app("work");
    let body = json!({"challenge": "1.2.0.x.y", "nonce": "1", "tune": tune("A")}).to_string();
    let request = Request::post("/api/v1/tunes").header(header::CONTENT_TYPE, "application/json");
    let reply = send(&app, "192.0.2.1", request, body).await;
    assert_eq!(reply.status, 403);
    assert_eq!(reply.headers[header::CONTENT_TYPE], "application/problem+json");
    assert!(reply.json()["detail"].as_str().unwrap().contains("proof of work"));
}

#[tokio::test]
async fn refuses_what_is_not_a_tune() {
    let app = test_app("invalid");
    let cases = vec![
        ("/model", json!("  "), "model name is missing"),
        ("/model", json!("x".repeat(61)), "at most 60"),
        ("/notes", json!("Buy at https://spam.example"), "can't contain links"),
        ("/equipment/servos", json!("spam.com"), "can't contain links"),
        ("/board", json!("<script>"), "board name"),
        ("/commit", json!("norevis"), "commit"),
        ("/manufacturer", json!("<b>"), "manufacturer"),
        ("/pid_profiles", json!([]), "PID profiles"),
        ("/pid_profiles/0/index", json!(7), "PID profiles"),
        ("/pid_profiles/0/roll/p", json!(1001), "PID gain"),
        ("/pid_profiles/0/roll/p", json!(-1), "understands"),
        ("/pid_profiles/0/roll/p", json!("<b>"), "understands"),
        ("/rate_profiles/0/roll/rate", json!(1e9), "rate is out of range"),
        ("/rate_profiles/0/roll/rc_rate", json!(1300), "rate is out of range"),
        ("/gearing/main", json!([0, 125]), "gear ratio"),
        ("/version", json!(2), "newer"),
    ];
    for (path, value, message) in cases {
        let mut tune = tune("A");
        *tune.pointer_mut(path).unwrap() = value;
        let reply = share(&app, "192.0.2.1", tune).await;
        assert_eq!(reply.status, 422, "{path}");
        let detail = reply.json()["detail"].as_str().unwrap().to_string();
        assert!(detail.contains(message), "{path}: {detail}");
    }
    let mut extra = tune("A");
    extra["website"] = json!("spam");
    assert_eq!(share(&app, "192.0.2.1", extra).await.status, 422);

    let huge = Request::post("/api/v1/tunes").header(header::CONTENT_TYPE, "application/json");
    let reply = send(&app, "192.0.2.1", huge, " ".repeat(20_000)).await;
    assert_eq!(reply.status, 400);
    assert_eq!(db::totals(&app.db.lock().unwrap()).unwrap().tunes, 0);
}

#[tokio::test]
async fn the_same_tune_gets_the_same_link() {
    let app = test_app("same");
    let first = share(&app, "192.0.2.1", tune("A")).await.json();
    let again = share(&app, "192.0.2.2", tune("  A ")).await;
    assert_eq!(again.status, StatusCode::OK);
    assert_eq!(again.json()["url"], first["url"]);
    assert!(again.json().get("delete_key").is_none());
}

#[tokio::test]
async fn limits_per_sender() {
    let app = test_app("limits");
    for n in 0..spam::LIMITS.shares_per_hour {
        assert_eq!(share(&app, "192.0.2.1", tune(&format!("Heli {n}"))).await.status, 201);
    }
    assert_eq!(share(&app, "192.0.2.1", tune("One more")).await.status, 429);
    // A made-up address in front of the real one doesn't help.
    assert_eq!(
        share(&app, "203.0.113.9, 192.0.2.1", tune("One more")).await.status,
        429
    );
    assert_eq!(share(&app, "192.0.2.2", tune("One more")).await.status, 201);
}

#[tokio::test]
async fn reports_hide_until_an_admin_decides() {
    let app = test_app("reports");
    let shared = share(&app, "192.0.2.1", tune("A")).await.json();
    let id = shared["id"].as_str().unwrap();
    let path = format!("/t/{id}");

    assert_eq!(report(&app, "192.0.2.1", id, "https://evil.example").await, 403);
    // One visitor counts once.
    for _ in 0..4 {
        assert_eq!(report(&app, "192.0.2.1", id, BASE).await, 200);
    }
    assert_eq!(report(&app, "192.0.2.2", id, BASE).await, 200);
    assert_eq!(get(&app, &path).await.status, 200);
    assert_eq!(report(&app, "192.0.2.3", id, BASE).await, 200);
    assert_eq!(get(&app, &path).await.status, 404);
    assert_eq!(get(&app, &format!("/api/v1/tunes/{id}")).await.status, 404);
    // Nor can it be shared again.
    assert_eq!(share(&app, "192.0.2.4", tune("A")).await.status, 403);

    // The admin still sees it, and approves it for good.
    assert_eq!(admin(&app, Request::get(&path), "").await.status, 200);
    let list = admin(&app, Request::get("/admin"), "").await.body;
    assert!(list.contains("3 × spam"));
    let form = format!("id={id}");
    let foreign = Request::post("/admin/approve").header("sec-fetch-site", "cross-site");
    assert_eq!(admin(&app, foreign, &form).await.status, 403);
    let approve = Request::post("/admin/approve").header("sec-fetch-site", "same-origin");
    assert_eq!(admin(&app, approve, &form).await.status, 303);
    assert_eq!(get(&app, &path).await.status, 200);
    assert_eq!(report(&app, "192.0.2.5", id, BASE).await, 200);
    assert_eq!(get(&app, &path).await.status, 200);
}

async fn bulk(app: &AppState, form: &str) -> Reply {
    let request = Request::post("/admin/bulk").header(header::ORIGIN, BASE);
    admin(app, request, form).await
}

fn set_age(app: &AppState, column: &str, model: &str, days: i64) {
    let sql = format!("UPDATE tunes SET {column} = ?1 WHERE json_extract(tune, '$.model') = ?2");
    let conn = app.db.lock().unwrap();
    assert_eq!(conn.execute(&sql, (db::now() - days * 86400, model)).unwrap(), 1);
}

#[tokio::test]
async fn admin_deletes_a_senders_tunes() {
    let app = test_app("admin");
    for n in 0..3 {
        share(&app, "192.0.2.1", tune(&format!("Spam {n}"))).await;
    }
    share(&app, "192.0.2.2", tune("Fine")).await;
    let sender = app.guard.sender("192.0.2.1".parse().unwrap());
    let page = admin(&app, Request::get("/admin"), "").await.body;
    let link = format!("/admin?sender={sender}");
    assert!(page.contains("3 from this sender") && page.contains(&link));
    let page = admin(&app, Request::get(&link), "").await.body;
    assert!(page.contains("Delete all 3 found") && !page.contains("Fine"));

    // Asks first, and again when the number has changed.
    let form = format!("do=delete-found&sender={sender}");
    assert!(bulk(&app, &form).await.body.contains("Delete 3 tunes?"));
    share(&app, "192.0.2.1", tune("Spam 3")).await;
    let again = bulk(&app, &format!("{form}&confirmed=3")).await;
    assert!(again.body.contains("Delete 4 tunes?"));
    assert_eq!(bulk(&app, &format!("{form}&confirmed=4")).await.status, 303);
    let page = admin(&app, Request::get("/admin"), "").await.body;
    assert!(page.contains("Fine") && !page.contains("Spam"));
}

#[tokio::test]
async fn admin_filters_and_sorts() {
    let app = test_app("sort");
    for (model, age, unopened) in [("Middle", 100, 1), ("Newest", 0, 0), ("Oldest", 200, 95)] {
        share(&app, "192.0.2.1", tune(model)).await;
        set_age(&app, "created_at", model, age);
        set_age(&app, "last_viewed", model, unopened);
    }
    let list = async |query: &str| {
        let page = admin(&app, Request::get(format!("/admin?{query}")), "").await.body;
        let mut found: Vec<(usize, &str)> = ["Newest", "Middle", "Oldest"]
            .iter()
            .filter_map(|m| Some((page.find(&format!("<strong>{m}</strong>"))?, *m)))
            .collect();
        found.sort();
        found.iter().map(|f| f.1).collect::<Vec<_>>().join(" ")
    };
    for (query, expected) in [
        ("", "Newest Middle Oldest"),
        ("sort=newest", "Newest Middle Oldest"),
        ("sort=oldest", "Oldest Middle Newest"),
        ("sort=unopened", "Oldest Middle Newest"),
        ("age=90&sort=oldest", "Oldest Middle"),
        ("unopened=90", "Oldest"),
        ("age=90&q=middle", "Middle"),
        ("q=%21%21", ""),
        ("show=pro", ""),
        ("show=nonsense&age=1;x&page=99", "Newest Middle Oldest"),
    ] {
        assert_eq!(list(query).await, expected, "{query}");
    }
    let page = admin(&app, Request::get("/admin?sort=oldest"), "").await.body;
    assert!(page.contains("200 days ago") && !page.contains("Delete all"));

    // Deleting what was found takes only that.
    let form = "do=delete-found&unopened=90&sort=oldest&confirmed=1";
    let reply = bulk(&app, form).await;
    assert_eq!(reply.headers[header::LOCATION], "/admin?unopened=90&sort=oldest");
    assert_eq!(list("").await, "Newest Middle");
}

#[tokio::test]
async fn admin_list_has_pages() {
    let app = test_app("paging");
    {
        let conn = app.db.lock().unwrap();
        for n in 0..51 {
            let (id, text) = (format!("id{n}"), tune(&format!("Tune {n}")).to_string());
            let new = db::NewTune {
                id: &id,
                tune: &text,
                hash: &id,
                delete_key_hash: "",
                sender: "s",
                listed: true,
                search: ["", "", ""],
            };
            db::insert(&conn, &new).unwrap();
        }
    }
    let first = admin(&app, Request::get("/admin?sort=oldest"), "").await.body;
    assert!(first.contains("Page 1 of 2") && first.contains("/admin?sort=oldest&amp;page=2"));
    assert!(first.contains(">Tune 49<") && !first.contains(">Tune 50<"));
    let second = admin(&app, Request::get("/admin?sort=oldest&page=2"), "").await.body;
    assert!(second.contains(">Tune 50<") && !second.contains(">Tune 49<"));
}

#[tokio::test]
async fn admin_handles_several_at_once() {
    let app = test_app("bulk");
    let mut ids = Vec::new();
    for model in ["One", "Two", "Pro", "Kept"] {
        let shared = share(&app, "192.0.2.1", tune(model)).await.json();
        ids.push(shared["id"].as_str().unwrap().to_string());
    }
    let feature = Request::post("/admin/feature").header(header::ORIGIN, BASE);
    admin(&app, feature, &format!("id={}", ids[2])).await;
    let selected = format!("id={}&id={}&id={}", ids[0], ids[1], ids[2]);

    // Not for others, nor from other sites, nor without saying which ones.
    let request = || Request::post("/admin/bulk").header(header::ORIGIN, BASE);
    let delete = format!("do=delete&confirmed=1&{selected}");
    assert_eq!(as_user(&app, 43, request(), &delete).await.status, 403);
    let foreign = Request::post("/admin/bulk").header(header::ORIGIN, "https://evil.example");
    assert_eq!(admin(&app, foreign, &delete).await.status, 403);
    assert_eq!(bulk(&app, "do=delete&confirmed=1").await.status, 400);
    assert_eq!(bulk(&app, "do=delete-found&confirmed=3").await.status, 400);
    assert_eq!(bulk(&app, "do=delete-found&q=%21&confirmed=0").await.status, 400);

    let hide = format!("do=hide&id={}&show=link&q=a%26b", ids[0]);
    let reply = bulk(&app, &hide).await;
    assert_eq!(reply.headers[header::LOCATION], "/admin?q=a%26b&show=link");
    assert_eq!(get(&app, &format!("/t/{}", ids[0])).await.status, 404);

    // Deleting asks first, and leaves pro tunes alone.
    let ask = bulk(&app, &format!("do=delete&{selected}")).await.body;
    assert!(ask.contains("Delete 2 tunes?") && ask.contains("1 pro tune left out"));
    assert_eq!(db::totals(&app.db.lock().unwrap()).unwrap().tunes, 4);
    assert_eq!(bulk(&app, &delete).await.status, 303);
    for (id, status) in ids.iter().zip([404, 404, 200, 200]) {
        assert_eq!(get(&app, &format!("/t/{id}")).await.status, status);
    }
    assert_eq!(db::totals(&app.db.lock().unwrap()).unwrap().tunes, 2);
}

#[tokio::test]
async fn admins_do_not_count_as_visitors() {
    let app = test_app("visits");
    let shared = share(&app, "192.0.2.1", tune("A")).await.json();
    let path = format!("/t/{}", shared["id"].as_str().unwrap());
    set_age(&app, "last_viewed", "A", 100);
    let unopened = async || {
        let page = admin(&app, Request::get("/admin?unopened=90"), "").await.body;
        page.contains("<strong>A</strong>")
    };
    admin(&app, Request::get(&path), "").await;
    assert!(unopened().await);
    get(&app, &path).await;
    assert!(!unopened().await);
}

#[tokio::test]
async fn only_admins_get_in() {
    let app = test_app("auth");
    let reply = get(&app, "/admin").await;
    assert_eq!(reply.status, 303);
    assert_eq!(reply.headers[header::LOCATION], "/auth/login?next=/admin");
    assert_eq!(get(&app, "/auth/login").await.status, 503, "no GitHub app");
    assert_eq!(admin(&app, Request::get("/admin"), "").await.status, 200);
    // Someone who isn't an admin (any more), even with a session.
    assert_eq!(as_user(&app, 43, Request::get("/admin"), "").await.status, 303);
    let act = Request::post("/admin/hide").header(header::ORIGIN, BASE);
    assert_eq!(as_user(&app, 43, act, "id=x").await.status, 403);
    // An expired session.
    let expired = Request::get("/admin").header(header::COOKIE, "tunes_session=old");
    let user = auth::User {
        id: 42,
        login: "someone".into(),
    };
    {
        let conn = app.db.lock().unwrap();
        db::create_session(&conn, &spam::sha256_hex(b"old"), &user).unwrap();
        conn.execute("UPDATE sessions SET expires_at = ?1", [db::now()])
            .unwrap();
    }
    assert_eq!(send(&app, "192.0.2.1", expired, String::new()).await.status, 303);
}

#[tokio::test]
async fn sign_in_goes_through_github() {
    let mut config = test_app("oauth").config.clone();
    config.data_dir.set_extension("github");
    config.github_app = Some(("client".into(), "secret".into()));
    let app = Arc::new(App::new(config).unwrap());
    let reply = get(&app, "/auth/login?next=//evil.example").await;
    let location = reply.headers[header::LOCATION].to_str().unwrap();
    assert!(location.starts_with("https://github.com/login/oauth/authorize?client_id=client&"));
    assert!(location.contains("redirect_uri=https%3A%2F%2Ftunes.rotorflight.org%2Fauth%2Fcallback"));
    let cookie = reply.headers[header::SET_COOKIE].to_str().unwrap();
    assert!(cookie.contains("|/admin;") && cookie.contains("HttpOnly") && cookie.contains("Secure"));
    // A callback that this browser didn't ask for.
    let callback = Request::get("/auth/callback?code=x&state=theirs").header(header::COOKIE, "tunes_oauth=mine|/admin");
    assert_eq!(send(&app, "192.0.2.1", callback, String::new()).await.status, 400);
}

#[tokio::test]
async fn search_finds_listed_tunes() {
    let app = test_app("search");
    let mut goosky = tune("Goosky Legend RS7");
    goosky["pilot"] = json!("Jérôme");
    goosky["equipment"] = json!({"motor": "Xnova 4530"});
    let id = share(&app, "192.0.2.1", goosky).await.json()["id"].clone();
    let id = id.as_str().unwrap();
    share(&app, "192.0.2.1", tune("OXY 5")).await;
    let secret = share_as(&app, "192.0.2.1", tune("Secret Legend"), false).await.json();
    let secret = secret["id"].as_str().unwrap();

    let search = async |q: &str| get(&app, &format!("/?q={q}")).await.body;
    for q in ["goosky", "LEG+rs", "jerome", "rs7+xnova", "%22leg%22*+-"] {
        let page = search(q).await;
        assert!(
            page.contains("Goosky Legend RS7") && page.contains("1 tune found"),
            "{q}"
        );
    }
    for q in ["goosky+oxy", "secret", "AND", "%22+OR+*", "egend", "NEAR(a)"] {
        assert!(!search(q).await.contains("tune-row\""), "{q}");
    }
    // Nothing is listed without a search, nor found by its notes.
    assert!(!get(&app, "/").await.body.contains("Goosky"));
    assert!(search("second").await.contains("0 tunes found"));
    // The admins find all.
    let all = admin(&app, Request::get("/admin?q=legend"), "").await.body;
    assert!(all.contains("Goosky") && all.contains("Secret") && all.contains("Link only") && !all.contains("OXY"));

    // A tune shared with its link only isn't shown elsewhere.
    let feature = || Request::post("/admin/feature").header(header::ORIGIN, BASE);
    admin(&app, feature(), &format!("id={secret}")).await;
    assert!(!get(&app, "/").await.body.contains("Secret"));

    // One report takes a tune out of the search, until an admin has decided.
    report(&app, "192.0.2.9", id, BASE).await;
    assert!(search("goosky").await.contains("0 tunes found"));
    assert_eq!(get(&app, &format!("/t/{id}")).await.status, 200);
    // Choosing it as a pro pilot tune is such a decision.
    let reply = admin(
        &app,
        feature().header(header::REFERER, format!("{BASE}/t/{id}")),
        &format!("id={id}"),
    )
    .await;
    assert_eq!(reply.headers[header::LOCATION], format!("/t/{id}"));
    assert!(search("goosky").await.contains("Pro pilot"));
    assert!(get(&app, "/").await.body.contains("Goosky"));
    assert!(!get(&app, &format!("/t/{id}")).await.body.contains("/admin/hide"));
    let hide = Request::post("/admin/hide").header(header::ORIGIN, BASE);
    admin(&app, hide, &format!("id={id}")).await;
    assert!(!get(&app, "/").await.body.contains("Goosky"));

    // Deleted tunes leave the index.
    let delete = Request::post("/admin/delete").header(header::ORIGIN, BASE);
    admin(&app, delete, &format!("id={id}")).await;
    let conn = app.db.lock().unwrap();
    let left: i64 = conn.query_row("SELECT COUNT(*) FROM search", [], |r| r.get(0)).unwrap();
    assert_eq!(left, 2);
}

#[tokio::test]
async fn cleanup_deletes_unused_tunes_and_forgets_senders() {
    let app = test_app("cleanup");
    for model in ["Unused", "Pro", "Hidden", "Old", "New"] {
        share(&app, "192.0.2.1", tune(model)).await;
    }
    {
        let conn = app.db.lock().unwrap();
        let age = |days: i64, set: &str, model: &str| {
            let sql = format!("UPDATE tunes SET {set} WHERE json_extract(tune, '$.model') = '{model}'");
            assert_eq!(conn.execute(&sql, [db::now() - days * 86400]).unwrap(), 1);
        };
        age(366, "last_viewed = ?1", "Unused");
        age(366, "last_viewed = ?1, featured_at = 1", "Pro");
        age(91, "last_viewed = ?1, hidden = 1", "Hidden");
        age(91, "last_viewed = ?1, created_at = ?1", "Old");
    }
    app.cleanup();
    let conn = app.db.lock().unwrap();
    let mut left: Vec<(bool, bool)> = db::list(&conn, &db::Filter::default(), db::Order::Newest, 10, 0)
        .unwrap()
        .iter()
        .map(|t| (t.featured, t.sender.is_some()))
        .collect();
    left.sort();
    // The old one without its sender, the new one and the pro tune.
    assert_eq!(left, [(false, false), (false, true), (true, true)]);
}

#[tokio::test]
async fn pages_and_health() {
    let app = test_app("pages");
    assert!(get(&app, "/").await.body.contains("Share tune"));
    assert_eq!(get(&app, "/nope").await.status, 404);
    assert_eq!(get(&app, "/t/nope").await.status, 404);
    for asset in [
        "style.css",
        "app.js",
        "logo.svg",
        "favicon.png",
        "opensans-regular.woff2",
        "opensans-semibold.woff2",
        "opensans-bold.woff2",
        "jetbrainsmono-regular.woff2",
    ] {
        assert_eq!(get(&app, &format!("/assets/{asset}")).await.status, 200, "{asset}");
    }
    assert_eq!(get(&app, "/health").await.json()["tunes"], 0);
    let preflight = Request::options("/api/v1/tunes").header(header::ORIGIN, "https://cfg.rotorflight.org");
    let reply = send(&app, "192.0.2.1", preflight, String::new()).await;
    assert_eq!(reply.headers["access-control-allow-origin"], "*");
    let allowed = reply.headers["access-control-allow-headers"].to_str().unwrap();
    assert!(allowed.contains("content-type"));
}
