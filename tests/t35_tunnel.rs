mod common;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Body;
use axum::extract::Request;
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::{self, Next};
use axum::routing::any;
use common::{TestApp, TestResponse};
use openrustsimponpes::app::build_router;
use openrustsimponpes::finance::settings as app_settings;
use openrustsimponpes::tunnel::{self, Nonce, Probe, Reach, UrlError};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tower::ServiceExt;

const PASSWORD: &str = "rahasia123";
const PAGE: &str = "/akses-luar";
const CHECK: &str = "/akses-luar/periksa";
const CHECK_FORM: &str = r#"action="/akses-luar/periksa""#;
const NAV_LINK: &str = r#"<a href="/akses-luar">Akses dari luar</a>"#;
const REPLY: &str = "openrustsimponpes";
const ADDRESS: &str = "https://sim.pondok.id";
const QUICK_WARNING: &str =
    "Alamat ini berubah setiap kali tunnel dijalankan. Tidak bisa dipakai untuk mode API.";
const WHOLE: &str = "Seluruh program bisa dibuka dari internet.";
const WEBHOOK_ONLY: &str = "Tersambung. Hanya webhook yang terbuka.";
const UNFINISHED: &str = "Pemeriksaan tidak bisa diselesaikan";

async fn logged_in(role: &str) -> TestApp {
    let app = TestApp::new().await;
    app.create_user(role, PASSWORD, &[role]).await;
    let res = app.login(role, PASSWORD).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "login {role}");
    app
}

#[track_caller]
fn assert_shows(res: &TestResponse, text: &str) {
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    assert!(res.body.contains(text), "missing {text:?} in {}", res.body);
}

async fn stored(app: &TestApp) -> Option<String> {
    app_settings::get(&app.state.pool, "public_url")
        .await
        .unwrap()
}

/// Puts an address in the settings as is, so that it can be a local one.
async fn store(app: &TestApp, address: &str) {
    let mut conn = app.state.pool.acquire().await.unwrap();
    app_settings::set_in(&mut conn, "public_url", address)
        .await
        .unwrap();
}

async fn audited(app: &TestApp) -> Vec<String> {
    sqlx::query_scalar("SELECT detail FROM audit_log WHERE entity = 'setting' ORDER BY id")
        .fetch_all(&app.state.pool)
        .await
        .unwrap()
}

#[test]
fn url_rules() {
    for (typed, saved) in [
        ("https://sim.pondok.id", "https://sim.pondok.id"),
        ("https://sim.pondok.id/", "https://sim.pondok.id"),
        ("  HTTPS://Sim.Pondok.ID/  ", "https://sim.pondok.id"),
        ("https://pondok.id", "https://pondok.id"),
        (
            "https://acak-kata-lain.trycloudflare.com",
            "https://acak-kata-lain.trycloudflare.com",
        ),
    ] {
        assert_eq!(
            tunnel::parse_public_url(typed).as_deref(),
            Ok(saved),
            "{typed}"
        );
    }
    use UrlError::*;
    for (typed, error) in [
        ("", NotHttps),
        ("sim.pondok.id", NotHttps),
        ("http://sim.pondok.id", NotHttps),
        ("https:sim.pondok.id", NotHttps),
        ("ftp://sim.pondok.id", NotHttps),
        ("https://", NotADomain),
        ("https://localhost", NotADomain),
        ("https://sim.localhost", NotADomain),
        ("https://server", NotADomain),
        ("https://192.168.1.10", NotADomain),
        ("https://127.1", NotADomain),
        ("https://0x7f.0x1", NotADomain),
        ("https://[::1]", NotADomain),
        ("https://sim.pondok.id.", BadName),
        ("https://sim..pondok.id", BadName),
        ("https://-sim.pondok.id", BadName),
        ("https://sim pondok.id", BadName),
        ("https://sim%2epondok.id", BadName),
        ("https:// sim.pondok.id", BadName),
        ("https://sim.pondók.id", BadName),
        ("https://sim_1.pondok.id", BadName),
        ("https://sim.pondok.id/wa/webhook", HasPath),
        ("https://sim.pondok.id//", HasPath),
        ("https://sim.pondok.id?a=1", HasPath),
        ("https://sim.pondok.id/#x", HasPath),
        ("https://sim.pondok.id\\x", HasPath),
        ("https://sim.pondok.id:8080", HasPort),
        ("https://sim.pondok.id:443", HasPort),
        ("https://admin@sim.pondok.id", HasUser),
        ("https://admin:rahasia@sim.pondok.id", HasUser),
    ] {
        assert_eq!(tunnel::parse_public_url(typed), Err(error), "{typed}");
    }
}

#[test]
fn a_bad_name_is_not_called_an_address() {
    let said = |typed| tunnel::parse_public_url(typed).unwrap_err().to_string();
    assert_eq!(
        said("https://sim.pondók.id"),
        "Nama domain tidak valid. Contoh: sim.pondok.id (huruf, angka, dan tanda hubung saja)"
    );
    for typed in ["https://192.168.1.10", "https://localhost"] {
        assert_eq!(
            said(typed),
            "Pakai nama domain, misalnya sim.pondok.id, bukan alamat IP atau localhost"
        );
    }
}

#[test]
fn a_nonce_lives_for_a_minute() {
    let probe = Probe::default();
    let start = Instant::now();
    let nonce = probe.issue_at(start);
    let text = nonce.as_str().to_owned();
    assert_eq!(text.len(), 32);
    assert!(text.bytes().all(|b| b.is_ascii_hexdigit()));
    assert!(probe.matches_at(&text, start + Duration::from_secs(59)));
    assert!(!probe.matches_at(&text, start + Duration::from_secs(60)));
    assert!(!probe.matches_at("", start));
    assert!(!probe.matches_at(&text[1..], start));
    // A new one replaces it.
    let next = probe.issue_at(start);
    assert_ne!(next.as_str(), text);
    assert!(!probe.matches_at(&text, start));
    // Ending an old one leaves the new one.
    probe.end(&nonce);
    assert!(probe.matches_at(next.as_str(), start));
    probe.end(&next);
    assert!(!probe.matches_at(next.as_str(), start));
}

fn expired(app: &TestApp) -> Nonce {
    let past = Instant::now()
        .checked_sub(Duration::from_secs(61))
        .expect("a minute of uptime");
    app.state.tunnel.issue_at(past)
}

#[tokio::test]
async fn webhook_answers_only_a_live_nonce() {
    let app = logged_in("admin").await;
    for mode in ["manual", "api"] {
        let mut conn = app.state.pool.acquire().await.unwrap();
        app_settings::set_in(&mut conn, "wa_mode", mode)
            .await
            .unwrap();
        drop(conn);
        // What the webhook says without a nonce.
        let usual = if mode == "api" {
            StatusCode::FORBIDDEN
        } else {
            StatusCode::NOT_FOUND
        };
        let old = expired(&app);
        for path in ["/wa/webhook", "/health"] {
            let res = app.get(&format!("{path}?cek={}", old.as_str())).await;
            assert_ne!(res.body, REPLY, "{mode} {path} expired");
        }
        let nonce = app.state.tunnel.issue();
        for path in ["/wa/webhook", "/health"] {
            let res = app.get(&format!("{path}?cek={}", nonce.as_str())).await;
            assert_eq!(
                (res.status, res.body.as_str()),
                (StatusCode::OK, REPLY),
                "{mode} {path}"
            );
            assert_eq!(res.headers[header::CACHE_CONTROL], "no-store");
        }
        for query in ["", "?cek=", "?cek=salah", "?cek=a&cek=b", "?x=%zz"] {
            let res = app.get(&format!("/health{query}")).await;
            assert_eq!(
                (res.status, res.body.as_str()),
                (StatusCode::OK, "ok"),
                "{query}"
            );
        }
        for query in ["", "?cek=salah", &format!("?cek={}", old.as_str())] {
            let res = app.get(&format!("/wa/webhook{query}")).await;
            assert_eq!(res.status, usual, "{mode} {query}");
        }
    }
}

#[tokio::test]
async fn health_is_open_before_the_setup() {
    let app = TestApp::new_fresh().await;
    let res = app.get("/health?cek=salah").await;
    assert_eq!((res.status, res.body.as_str()), (StatusCode::OK, "ok"));
}

/// What the stand-in does with a request.
#[derive(Clone)]
enum Answer {
    Say(u16, String),
    /// Like `Say`, marked as answered by Cloudflare's protection.
    Challenge(u16, String),
    Redirect(&'static str),
    /// Closes the connection without a word.
    Hang,
    /// Never answers.
    Silence,
    /// Promises more than it sends.
    CutShort,
}

/// A stand-in for whatever is behind a public address: its address, and the
/// paths that were asked for.
async fn stand_in(
    answer: impl Fn(&str) -> Answer + Send + Sync + 'static,
) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let log = seen.clone();
    let answer = Arc::new(answer);
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let (log, answer) = (log.clone(), answer.clone());
            tokio::spawn(async move {
                let mut request = Vec::new();
                let mut piece = [0; 1024];
                while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut piece).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => request.extend_from_slice(&piece[..n]),
                    }
                }
                let request = String::from_utf8_lossy(&request).into_owned();
                let target = request.split(' ').nth(1).unwrap().to_owned();
                let path = target.split('?').next().unwrap().to_owned();
                log.lock().unwrap().push(target);
                let text = match answer(&path) {
                    Answer::Say(status, body) => format!(
                        "HTTP/1.1 {status} X\r\nContent-Length: {}\r\n\
                         Connection: close\r\n\r\n{body}",
                        body.len()
                    ),
                    Answer::Challenge(status, body) => format!(
                        "HTTP/1.1 {status} X\r\ncf-mitigated: challenge\r\nContent-Length: {}\r\n\
                         Connection: close\r\n\r\n{body}",
                        body.len()
                    ),
                    Answer::Redirect(to) => format!(
                        "HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\n\
                         Connection: close\r\n\r\n"
                    ),
                    Answer::Hang => return,
                    Answer::Silence => return std::future::pending().await,
                    Answer::CutShort => {
                        "HTTP/1.1 200 X\r\nContent-Length: 50\r\n\r\nope".to_owned()
                    }
                };
                let _ = stream.write_all(text.as_bytes()).await;
                let _ = stream.shutdown().await;
            });
        }
    });
    (base, seen)
}

fn say(status: u16, body: &str) -> Answer {
    Answer::Say(status, body.to_owned())
}

async fn reach(webhook: Answer, health: Answer) -> (Reach, Vec<String>) {
    let (base, seen) = stand_in(move |path| match path {
        "/wa/webhook" => webhook.clone(),
        "/health" => health.clone(),
        // Where a redirect would lead: an answer that must not be read.
        _ => say(200, REPLY),
    })
    .await;
    let nonce = Probe::default().issue();
    let reach = tunnel::check(&tunnel::client(&base), &base, &nonce).await;
    let seen = seen.lock().unwrap().clone();
    let asked: Vec<String> = seen
        .iter()
        .map(|target| target.replace(nonce.as_str(), "NONCE"))
        .collect();
    (reach, asked)
}

#[tokio::test]
async fn reach_is_told_apart() {
    let ours = || say(200, REPLY);
    let both = ["/wa/webhook?cek=NONCE", "/health?cek=NONCE"];
    let first = ["/wa/webhook?cek=NONCE"];

    for health in [ours(), say(200, "ok")] {
        let (got, asked) = reach(ours(), health).await;
        assert_eq!(got, Reach::WholeProgram);
        assert_eq!(asked, both);
    }
    for health in [
        say(404, ""),
        say(403, "ok"),
        say(200, "<html>halaman masuk</html>"),
        say(200, &format!("{REPLY}{}", "x".repeat(5000))),
        Answer::Redirect("/login"),
    ] {
        let (got, asked) = reach(ours(), health).await;
        assert_eq!(got, Reach::WebhookOnly);
        assert_eq!(asked, both, "no redirect is followed");
    }
    for webhook in [
        say(200, "ok"),
        say(200, "situs lain"),
        say(404, REPLY),
        say(502, "Bad gateway"),
        say(200, &format!("{REPLY}{}", "x".repeat(5000))),
        Answer::Redirect("/login"),
    ] {
        let (got, asked) = reach(webhook, ours()).await;
        assert_eq!(got, Reach::OtherSite);
        assert_eq!(asked, first);
    }
    for webhook in [Answer::Hang, Answer::CutShort] {
        let (got, _) = reach(webhook, ours()).await;
        assert!(
            matches!(&got, Reach::Unreachable(text) if !text.contains(UNFINISHED)),
            "{got:?}"
        );
    }
    // Without an answer about the rest, it is not said to be closed.
    for health in [Answer::Hang, Answer::CutShort, Answer::Silence] {
        let (got, _) = reach(ours(), health).await;
        assert!(
            matches!(&got, Reach::Unreachable(text) if text.contains(UNFINISHED)),
            "{got:?}"
        );
    }
}

#[tokio::test]
async fn trouble_on_the_way_does_not_mean_closed() {
    let challenge = |status, body: &str| Answer::Challenge(status, body.to_owned());
    for health in [
        say(500, ""),
        say(502, "Bad gateway"),
        say(503, ""),
        say(504, ""),
        say(530, ""),
        say(429, ""),
        challenge(403, "Just a moment..."),
        challenge(403, &"x".repeat(5000)),
        challenge(200, "Just a moment..."),
    ] {
        let (got, asked) = reach(say(200, REPLY), health).await;
        // Said so that it is true although something did answer.
        assert!(
            matches!(&got, Reach::Unreachable(text)
                if text.contains(UNFINISHED) && !text.contains("tidak memberi jawaban")),
            "{got:?}"
        );
        assert_eq!(asked.len(), 2);
    }
    for health in [say(403, ""), say(404, ""), Answer::Redirect("/login")] {
        let (got, _) = reach(say(200, REPLY), health).await;
        assert_eq!(got, Reach::WebhookOnly);
    }
}

#[tokio::test]
async fn nothing_listening_is_unreachable() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    let nonce = Probe::default().issue();
    let got = tunnel::check(&tunnel::client(&base), &base, &nonce).await;
    let Reach::Unreachable(text) = got else {
        panic!("{got:?}");
    };
    // Said in our words, without the address or the library's.
    assert!(text.starts_with("Alamat tidak bisa dihubungi"), "{text}");
    assert!(!text.contains("error") && !text.contains(nonce.as_str()));
}

/// Serves `router` on this PC and notes what it is asked.
async fn serve(router: Router) -> (String, Arc<Mutex<Vec<String>>>) {
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let log = seen.clone();
    let router = router.layer(middleware::from_fn(
        move |request: Request<Body>, next: Next| {
            log.lock().unwrap().push(request.uri().to_string());
            next.run(request)
        },
    ));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (base, seen)
}

#[tokio::test]
async fn the_page_checks_through_the_program() {
    let app = logged_in("admin").await;
    let whole = build_router(app.state.clone());
    let program = build_router(app.state.clone());
    let webhook_only = Router::new().route(
        "/wa/webhook",
        any(move |request: Request<Body>| program.clone().oneshot(request)),
    );
    for (router, said) in [(whole, WHOLE), (webhook_only, WEBHOOK_ONLY)] {
        let (base, seen) = serve(router).await;
        store(&app, &base).await;
        let res = app.post_form(CHECK, &[]).await;
        assert_shows(&res, said);
        let asked = seen.lock().unwrap().clone();
        assert_eq!(asked.len(), 2, "{asked:?}");
        let nonce = asked[0].split_once("cek=").unwrap().1.to_owned();
        assert!(!res.body.contains(&nonce), "{}", res.body);
        // Dead once the check is over.
        let after = app.get(&format!("/health?cek={nonce}")).await;
        assert_eq!(after.body, "ok");
    }
    assert_eq!(audited(&app).await, Vec::<String>::new());
}

/// The second waits, so that its nonce does not replace the first one's.
#[tokio::test]
async fn one_check_at_a_time() {
    let app = logged_in("admin").await;
    // Slow enough that the two would overlap.
    let slow = build_router(app.state.clone()).layer(middleware::from_fn(
        |request: Request<Body>, next: Next| async move {
            tokio::time::sleep(Duration::from_millis(200)).await;
            next.run(request).await
        },
    ));
    let (base, seen) = serve(slow).await;
    store(&app, &base).await;
    let (first, second) = tokio::join!(app.post_form(CHECK, &[]), app.post_form(CHECK, &[]));
    assert_shows(&first, WHOLE);
    assert_shows(&second, WHOLE);
    let paths: Vec<String> = seen
        .lock()
        .unwrap()
        .iter()
        .map(|target| target.split('?').next().unwrap().to_owned())
        .collect();
    assert_eq!(paths, ["/wa/webhook", "/health", "/wa/webhook", "/health"]);
}

#[tokio::test]
async fn the_check_says_who_is_asking() {
    let agents: Arc<Mutex<Vec<String>>> = Arc::default();
    let log = agents.clone();
    let router = Router::new().fallback(move |headers: HeaderMap| {
        let agent = headers
            .get(header::USER_AGENT)
            .map(|value| value.to_str().unwrap().to_owned());
        log.lock().unwrap().push(agent.unwrap_or_default());
        async { REPLY }
    });
    let (base, _) = serve(router).await;
    let nonce = Probe::default().issue();
    tunnel::check(&tunnel::client(&base), &base, &nonce).await;
    let wanted = concat!("OpenRustSIMPONPES/", env!("CARGO_PKG_VERSION"));
    assert_eq!(*agents.lock().unwrap(), [wanted, wanted]);
}

#[tokio::test]
async fn the_page_tells_how_to_run_the_tunnel() {
    let app = logged_in("admin").await;
    let res = app.get(PAGE).await;
    for text in [
        "cloudflared tunnel run pondok",
        "sudo cloudflared --config /home/NAMA/.cloudflared/config.yml service install",
        "tunnel: (ID tunnel dari langkah 2)",
        "Nyalakan ulang PC, lalu tekan \"Periksa tunnel\" sekali lagi.",
    ] {
        assert_shows(&res, text);
    }
    // By itself it reads no configuration, on either system.
    assert!(
        !res.body
            .contains("<code>cloudflared service install</code>")
    );
}

/// The part of the guide that the page leads to is there, with the commands.
#[tokio::test]
async fn the_page_leads_to_the_windows_steps_of_the_guide() {
    const HEADING: &str = "Tunnel sebagai layanan di Windows";
    let app = logged_in("admin").await;
    let res = app.get(PAGE).await;
    // As GitHub makes it from the heading.
    let anchor = HEADING.to_lowercase().replace(' ', "-");
    assert_shows(&res, &format!("docs/panduan/src/operasional.md#{anchor}\""));
    let guide = include_str!("../docs/panduan/src/operasional.md");
    let steps = guide
        .split_once(&format!("\n### {HEADING}\n"))
        .expect("the heading")
        .1;
    let steps = steps.split("\n### ").next().unwrap();
    for command in [
        "cloudflared.exe service install",
        r"--config=C:\Windows\System32\config\systemprofile\.cloudflared\config.yml tunnel run",
        "as-a-service/windows/",
    ] {
        assert!(steps.contains(command), "{command}");
    }
}

#[tokio::test]
async fn a_check_needs_a_saved_address() {
    let app = logged_in("admin").await;
    let res = app.post_form(CHECK, &[]).await;
    assert_shows(&res, "Simpan alamatnya dulu.");
}

#[tokio::test]
async fn only_admin() {
    for role in ["bendahara", "ustadz"] {
        let app = logged_in(role).await;
        assert_eq!(app.get(PAGE).await.status, StatusCode::FORBIDDEN, "{role}");
        let res = app.post_form(PAGE, &[("address", ADDRESS)]).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN, "{role}");
        let res = app.post_form(CHECK, &[]).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN, "{role}");
        assert_eq!(stored(&app).await, None);
        let home = app.get("/").await;
        assert!(!home.body.contains(r#"href="/pengaturan""#), "{role}");
    }
    let app = TestApp::new().await;
    let res = app.get(PAGE).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
}

#[tokio::test]
async fn the_address_is_saved_and_removed() {
    let app = logged_in("admin").await;
    let res = app.get(PAGE).await;
    assert_shows(&app.get("/pengaturan").await, NAV_LINK);
    assert_shows(&res, "cloudflared");
    assert_shows(&res, "docs/panduan/src/operasional.md");
    assert!(!res.body.contains(CHECK_FORM), "{}", res.body);

    let res = app
        .post_form(PAGE, &[("address", "http://sim.pondok.id")])
        .await;
    assert_shows(&res, "Alamat harus diawali https://");
    assert_shows(&res, r#"value="http://sim.pondok.id""#);
    assert_eq!(stored(&app).await, None);

    for _ in 0..2 {
        let res = app
            .post_form(PAGE, &[("address", " https://Sim.Pondok.id/ ")])
            .await;
        assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.body);
        assert_eq!(res.headers[header::LOCATION], "/akses-luar?disimpan=1");
    }
    assert_eq!(stored(&app).await.as_deref(), Some(ADDRESS));
    let res = app.get("/akses-luar?disimpan=1").await;
    assert_shows(&res, "Alamat disimpan.");
    assert_shows(&res, CHECK_FORM);
    assert!(!res.body.contains(QUICK_WARNING));
    // Once, as the second time changed nothing.
    assert_eq!(
        audited(&app).await,
        [r#"{"public_url":"https://sim.pondok.id"}"#]
    );

    let res = app.post_form(PAGE, &[("address", "  ")]).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.body);
    assert_eq!(stored(&app).await, None);
    assert_eq!(audited(&app).await.len(), 2);
}

#[tokio::test]
async fn a_quick_tunnel_address_is_warned_about() {
    let app = logged_in("admin").await;
    let address = "https://acak-kata.trycloudflare.com";
    let res = app.post_form(PAGE, &[("address", address)]).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.body);
    for path in [PAGE, "/wa/pengaturan"] {
        assert_shows(&app.get(path).await, QUICK_WARNING);
    }
    app.post_form(PAGE, &[("address", ADDRESS)]).await;
    for path in [PAGE, "/wa/pengaturan"] {
        assert!(!app.get(path).await.body.contains(QUICK_WARNING), "{path}");
    }
}

#[tokio::test]
async fn full_webhook_address_is_shown() {
    let app = logged_in("admin").await;
    let full = "https://sim.pondok.id/wa/webhook";
    let before = app.get("/wa/pengaturan").await;
    assert_shows(&before, "&lt;alamat&gt;/wa/webhook");
    app.post_form(PAGE, &[("address", ADDRESS)]).await;
    for path in [PAGE, "/wa/pengaturan"] {
        assert_shows(&app.get(path).await, full);
    }
}
