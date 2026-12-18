use std::sync::Arc;

use axum::body::Body;
use axum::http::request::Builder;
use axum::http::{HeaderMap, Request, StatusCode, header};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::{App, AppState, Config, db, router, spam};

const BASE: &str = "https://tune.rotorflight.org";

fn test_app(name: &str) -> AppState {
    let dir = std::env::temp_dir().join(format!("rotorflight-tunes-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let config = Config {
        base_url: BASE.into(),
        data_dir: dir,
        trust_forwarded_for: true,
        admin_password: Some("pass:word".into()),
        difficulty: 4,
        ..Config::default()
    };
    Arc::new(App::new(config).unwrap())
}

fn tune(model: &str) -> Value {
    let cyclic = json!({"p": 75, "i": 90, "d": 0, "f": 115, "b": 7, "o": 30, "gyro_hz": 50, "d_hz": 15, "b_hz": 15});
    let yaw = json!({"p": 70, "i": 200, "d": 12, "f": 15, "b": 10, "gyro_hz": 100, "d_hz": 20, "b_hz": 20});
    let rates = json!({"rc_rate": 330, "rate": 10, "expo": 20.000000001, "boost": 0});
    json!({
        "version": 1, "model": model, "pilot": "Test Pilot", "notes": "First line\nSecond <b>line</b>",
        "equipment": {"servos": "JR S89 @ 8.4v"}, "firmware": "4.6.0", "board": "NEXUS_XR",
        "pid_profiles": [{
            "index": 1, "roll": cyclic, "pitch": cyclic, "yaw": yaw,
            "tail": {"stop_cw": 115, "stop_ccw": 95, "cyclic_ff": 0, "collective_ff": 30},
            "governor": {"headspeed": 1230, "gain": 20, "p": 20, "i": 50, "d": 0, "f": 10},
        }],
        "rate_profiles": [{
            "index": 1, "rates_type": 6, "cyclic_ring": 150,
            "roll": rates, "pitch": rates, "yaw": rates, "collective": rates,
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
    let request = Request::get("/api/v1/challenge");
    let challenge = send(app, ip, request, String::new()).await.json();
    let text = challenge["challenge"].as_str().unwrap();
    let difficulty = challenge["difficulty"].as_u64().unwrap() as u32;
    let nonce = (0u32..)
        .map(|n| n.to_string())
        .find(|n| spam::work(text, n) >= difficulty)
        .unwrap();
    let body = json!({"challenge": text, "nonce": nonce, "tune": tune}).to_string();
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
    // admin:pass:word
    let request = request
        .header(header::AUTHORIZATION, "Basic YWRtaW46cGFzczp3b3Jk")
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
        "NEXUS XR",
        "Rotorflight</span>",
        "Cyclic ring 150",
        "1:4",
        "1230 rpm · NEXUS_XR · Rotorflight 4.6.0",
    ] {
        assert!(page.body.contains(part), "{part}");
    }
    assert!(!page.body.contains("<b>line"));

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
        ("/pid_profiles", json!([]), "PID profiles"),
        ("/pid_profiles/0/index", json!(7), "PID profiles"),
        ("/pid_profiles/0/roll/p", json!(1001), "PID gain"),
        ("/pid_profiles/0/roll/p", json!(-1), "understands"),
        ("/pid_profiles/0/roll/p", json!("<b>"), "understands"),
        ("/rate_profiles/0/roll/rate", json!(1e9), "rate is out of range"),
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

#[tokio::test]
async fn admin_deletes_a_senders_tunes() {
    let app = test_app("admin");
    for n in 0..3 {
        share(&app, "192.0.2.1", tune(&format!("Spam {n}"))).await;
    }
    share(&app, "192.0.2.2", tune("Fine")).await;
    let page = admin(&app, Request::get("/admin"), "").await.body;
    assert!(page.contains("Delete all 3 from this sender"));
    let sender = app.guard.sender("192.0.2.1".parse().unwrap());
    let request = Request::post("/admin/delete-sender").header(header::ORIGIN, BASE);
    admin(&app, request, &format!("sender={sender}")).await;
    let page = admin(&app, Request::get("/admin"), "").await.body;
    assert!(page.contains("Fine") && !page.contains("Spam"));
}

#[tokio::test]
async fn admin_needs_the_password() {
    let app = test_app("password");
    let reply = get(&app, "/admin").await;
    assert_eq!(reply.status, 401);
    assert!(reply.headers.contains_key(header::WWW_AUTHENTICATE));
    // admin:wrong
    let wrong = || Request::get("/admin").header(header::AUTHORIZATION, "Basic YWRtaW46d3Jvbmc=");
    for _ in 0..spam::LIMITS.admin_failures_per_hour {
        assert_eq!(send(&app, "192.0.2.1", wrong(), String::new()).await.status, 401);
    }
    assert_eq!(send(&app, "192.0.2.1", wrong(), String::new()).await.status, 429);
    assert_eq!(admin(&app, Request::get("/admin"), "").await.status, 200);
}

#[tokio::test]
async fn cleanup_deletes_unused_tunes_and_forgets_senders() {
    let app = test_app("cleanup");
    for model in ["Unused", "Hidden", "Old", "New"] {
        share(&app, "192.0.2.1", tune(model)).await;
    }
    {
        let conn = app.db.lock().unwrap();
        let age = |days: i64, set: &str, model: &str| {
            let sql = format!("UPDATE tunes SET {set} WHERE json_extract(tune, '$.model') = '{model}'");
            assert_eq!(conn.execute(&sql, [db::now() - days * 86400]).unwrap(), 1);
        };
        age(366, "last_viewed = ?1", "Unused");
        age(91, "last_viewed = ?1, hidden = 1", "Hidden");
        age(91, "last_viewed = ?1, created_at = ?1", "Old");
    }
    app.cleanup();
    let conn = app.db.lock().unwrap();
    let left: Vec<(bool, bool)> = db::list(&conn, 10)
        .unwrap()
        .iter()
        .map(|t| (t.tune.contains("\"New\""), t.sender.is_some()))
        .collect();
    // The new one, and the old one without its sender.
    assert_eq!(left, [(true, true), (false, false)]);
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
