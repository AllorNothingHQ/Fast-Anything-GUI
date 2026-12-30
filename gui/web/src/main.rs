//! The web GUI: a small server on top of the shared core.
//!
//! Settings: `FA_GUI_BIND` (default 127.0.0.1:8177), `FA_GUI_DATA`, `AUTH_USERNAME`,
//! `TRUSTED_PROXIES`, `CORS_ORIGINS`, `FAST_ANYTHING_CLI`, `FA_GUI_ROOT` (folder the
//! project picker starts in).

mod auth;

use aon_signin::{Proxies, RequestInfo, SESSION_MAX_AGE, read_cookie, session_cookie};
use auth::{Auth, COOKIE, Refused};
use axum::body::Body;
use axum::extract::{ConnectInfo, Path as UrlPath, Query, Request as HttpRequest, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use fa_gui_core::{Catalog, Job, Request, cli_path, split_words};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// Finished jobs kept for viewing.
const KEEP: usize = 20;

/// A started command and the words it was started with.
struct Entry {
    job: Arc<Job>,
    label: String,
}

struct App {
    auth: Auth,
    catalog: Catalog,
    cli: PathBuf,
    jobs: Mutex<BTreeMap<u64, Entry>>,
    next: Mutex<u64>,
    proxies: Proxies,
    origins: Vec<String>,
    root: PathBuf,
}

type Shared = Arc<App>;
type Answer = Result<Json<Value>, (StatusCode, Json<Value>)>;

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn fail(status: StatusCode, message: impl ToString) -> (StatusCode, Json<Value>) {
    (status, Json(json!({ "error": message.to_string() })))
}

fn bad(message: impl ToString) -> (StatusCode, Json<Value>) {
    fail(StatusCode::BAD_REQUEST, message)
}

/// Every write must come from this site (spec section 6). Every `/api` route but
/// the sign-in ones needs a session.
async fn guard(
    State(app): State<Shared>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    request: HttpRequest,
    next: Next,
) -> Response {
    let (parts, body) = request.into_parts();
    let info = RequestInfo::new(&parts, peer);
    if !app.proxies.check_write(&info, &app.origins, &[]) {
        return fail(StatusCode::FORBIDDEN, "Request from another site refused.").into_response();
    }
    let path = parts.uri.path();
    let open = !path.starts_with("/api/") || ["/api/state", "/api/setup", "/api/login"].contains(&path);
    let token = read_cookie(&parts.headers, COOKIE).unwrap_or_default();
    if !open && !app.auth.signed_in(token) {
        return fail(StatusCode::UNAUTHORIZED, "Sign in first.").into_response();
    }
    let mut response = next.run(HttpRequest::from_parts(parts, body)).await;
    let headers = response.headers_mut();
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(header::REFERRER_POLICY, HeaderValue::from_static("same-origin"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers
        .entry(header::CONTENT_SECURITY_POLICY)
        .or_insert(HeaderValue::from_static("default-src 'self'; frame-ancestors 'none'"));
    response
}

async fn state(State(app): State<Shared>, request: HttpRequest) -> Json<Value> {
    app.auth.ensure_code();
    let token = read_cookie(request.headers(), COOKIE).unwrap_or_default();
    let signed_in = app.auth.signed_in(token);
    Json(json!({
        "claimed": app.auth.claimed(),
        "signedIn": signed_in,
        "username": if signed_in || !app.auth.claimed() { app.auth.username() } else { String::new() },
        "version": app.catalog.version,
        "root": if signed_in { app.root.display().to_string() } else { String::new() },
    }))
}

#[derive(Deserialize)]
struct Credentials {
    #[serde(default)]
    code: String,
    #[serde(default)]
    username: String,
    password: String,
}

fn answer_sign_in(app: &App, https: bool, client: &str, result: Result<String, Refused>) -> Response {
    match result {
        Ok(token) => {
            println!("sign-in ok from {client}");
            let cookie = session_cookie(COOKIE, &token, https, SESSION_MAX_AGE);
            ([(header::SET_COOKIE, cookie)], Json(json!({ "ok": true }))).into_response()
        }
        Err(refused) => {
            let (status, message) = match refused {
                Refused::Wrong => (StatusCode::UNAUTHORIZED, "That is not correct.".into()),
                Refused::TooMany => (StatusCode::TOO_MANY_REQUESTS, "Too many tries. Wait 15 minutes.".into()),
                Refused::Invalid(message) => (StatusCode::BAD_REQUEST, message),
            };
            println!("sign-in failed for {} from {client}: {message}", app.auth.username());
            fail(status, message).into_response()
        }
    }
}

async fn sign_in(
    State(app): State<Shared>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    request: HttpRequest,
) -> Response {
    let (parts, body) = request.into_parts();
    let setup = parts.uri.path() == "/api/setup";
    let info = RequestInfo::new(&parts, peer);
    let client = app.proxies.client(&info);
    let https = app.proxies.is_https(&info);
    if setup && !client.local {
        return fail(StatusCode::FORBIDDEN, "The first login works only from the local network.").into_response();
    }
    let Ok(bytes) = axum::body::to_bytes(body, 16 * 1024).await else {
        return bad("Request too large.").into_response();
    };
    let Ok(given) = serde_json::from_slice::<Credentials>(&bytes) else {
        return bad("Send JSON with a password.").into_response();
    };
    let shared = app.clone();
    let address = client.address.clone();
    // Password hashing blocks, so it runs off the async threads.
    let result = tokio::task::spawn_blocking(move || {
        if setup {
            shared.auth.claim(&address, &given.code, &given.password)
        } else {
            shared.auth.sign_in(&address, &given.username, &given.password)
        }
    })
    .await;
    match result {
        Ok(result) => answer_sign_in(&app, https, &client.address, result),
        Err(error) => fail(StatusCode::INTERNAL_SERVER_ERROR, error).into_response(),
    }
}

async fn sign_out(State(app): State<Shared>, request: HttpRequest) -> Response {
    app.auth.sign_out(read_cookie(request.headers(), COOKIE).unwrap_or_default());
    let cookie = session_cookie(COOKIE, "", false, Duration::ZERO);
    ([(header::SET_COOKIE, cookie)], Json(json!({ "ok": true }))).into_response()
}

async fn catalog(State(app): State<Shared>) -> Json<Value> {
    let commands: Vec<Value> = app
        .catalog
        .commands
        .iter()
        .map(|c| {
            json!({
                "name": c.name, "title": c.title, "usage": c.usage, "impact": c.impact,
                "examples": c.examples, "flags": c.flags,
                "confirm": c.needs_confirmation(), "workload": c.takes_workload(),
            })
        })
        .collect();
    Json(json!({ "commands": commands }))
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Run {
    form: Request,
    /// Arguments typed by hand, used instead of the form.
    raw: Option<String>,
    /// Open the CLI's own keyboard menu.
    menu: bool,
    confirmed: bool,
}

/// The argument list and whether the user must confirm it first.
fn prepare(app: &App, run: &Run) -> anyhow::Result<(Vec<String>, bool)> {
    if run.menu {
        return Ok((vec!["--cwd".into(), run.form.cwd.clone()], false));
    }
    if let Some(raw) = &run.raw {
        return Ok((split_words(raw)?, true));
    }
    let args = app.catalog.args(&run.form)?;
    let confirm = app.catalog.command(&run.form.command).is_some_and(|c| c.needs_confirmation());
    Ok((args, confirm))
}

async fn preview(State(app): State<Shared>, Json(run): Json<Run>) -> Answer {
    let (args, confirm) = prepare(&app, &run).map_err(bad)?;
    Ok(Json(json!({ "args": args, "confirm": confirm })))
}

async fn run(State(app): State<Shared>, Json(mut run): Json<Run>) -> Answer {
    if run.form.cwd.trim().is_empty() {
        run.form.cwd = app.root.display().to_string();
    }
    let cwd = PathBuf::from(run.form.cwd.trim());
    if !cwd.is_dir() {
        return Err(bad(format!("Project folder not found: {}", cwd.display())));
    }
    let (args, confirm) = prepare(&app, &run).map_err(bad)?;
    if confirm && !run.confirmed {
        return Err(fail(StatusCode::CONFLICT, "Confirm this command first."));
    }
    let job = Job::cli(&app.cli, &args, Some(&cwd)).map_err(bad)?;
    let id = {
        let mut next = lock(&app.next);
        *next += 1;
        *next
    };
    let mut jobs = lock(&app.jobs);
    let label = if run.menu { "keyboard menu".to_string() } else { format!("fast-anything {}", args.join(" ")) };
    jobs.insert(id, Entry { job: Arc::new(job), label });
    let finished: Vec<u64> = jobs.iter().filter(|(_, e)| e.job.exit_code().is_some()).map(|(id, _)| *id).collect();
    for old in finished.iter().take(finished.len().saturating_sub(KEEP)) {
        jobs.remove(old);
    }
    println!("job {id}: fast-anything {}", args.join(" "));
    Ok(Json(json!({ "id": id, "args": args })))
}

fn job(app: &App, id: u64) -> Result<Arc<Job>, (StatusCode, Json<Value>)> {
    lock(&app.jobs).get(&id).map(|e| e.job.clone()).ok_or_else(|| fail(StatusCode::NOT_FOUND, "No such job."))
}

/// Every job the server holds, so a reloaded page can find it again.
async fn list_jobs(State(app): State<Shared>) -> Json<Value> {
    let jobs: Vec<Value> = lock(&app.jobs)
        .iter()
        .map(|(id, e)| json!({ "id": id, "label": e.label, "exit": e.job.exit_code() }))
        .collect();
    Json(json!({ "jobs": jobs }))
}

/// Ctrl+C to every running job, then wait, so no private copy stays behind.
async fn stop_jobs(app: &App) {
    let running: Vec<Arc<Job>> =
        lock(&app.jobs).values().map(|e| e.job.clone()).filter(|j| j.exit_code().is_none()).collect();
    running.iter().for_each(|j| j.cancel());
    for _ in 0..80 {
        if running.iter().all(|j| j.exit_code().is_some()) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Ctrl+C, or the `docker stop` signal.
async fn stopped() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = term.recv() => {}
                _ = tokio::signal::ctrl_c() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

#[derive(Deserialize)]
struct Seen {
    /// The revision the page already shows.
    #[serde(default)]
    seen: u64,
}

async fn read_job(State(app): State<Shared>, UrlPath(id): UrlPath<u64>, Query(query): Query<Seen>) -> Answer {
    let job = job(&app, id)?;
    let revision = job.revision();
    let exit = job.exit_code();
    let lines = (revision != query.seen || exit.is_some()).then(|| job.lines());
    Ok(Json(json!({ "revision": revision, "exit": exit, "lines": lines })))
}

#[derive(Deserialize)]
struct Keys {
    keys: String,
}

async fn keys(State(app): State<Shared>, UrlPath(id): UrlPath<u64>, Json(body): Json<Keys>) -> Answer {
    job(&app, id)?.send(&body.keys).map_err(bad)?;
    Ok(Json(json!({ "ok": true })))
}

async fn cancel(State(app): State<Shared>, UrlPath(id): UrlPath<u64>) -> Answer {
    job(&app, id)?.cancel();
    Ok(Json(json!({ "ok": true })))
}

async fn kill(State(app): State<Shared>, UrlPath(id): UrlPath<u64>) -> Answer {
    job(&app, id)?.kill();
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct At {
    #[serde(default)]
    path: String,
}

async fn folders(State(app): State<Shared>, Query(at): Query<At>) -> Answer {
    let path = if at.path.is_empty() { app.root.clone() } else { PathBuf::from(&at.path) };
    let mut names: Vec<String> = std::fs::read_dir(&path)
        .map_err(bad)?
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !n.starts_with('.'))
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    let parent = path.parent().map(|p| p.display().to_string());
    Ok(Json(json!({
        "path": path.display().to_string(),
        "parent": parent,
        "folders": names.iter().map(|n| json!({
            "name": n, "path": path.join(n).display().to_string()
        })).collect::<Vec<_>>(),
    })))
}

/// The CLI prints paths under the home folder as `~`.
fn expand_home(text: &str) -> PathBuf {
    let rest = text.strip_prefix("~/").or_else(|| text.strip_prefix("~\\"));
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"));
    match (rest, home) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ => text.into(),
    }
}

/// The files `report` and `studio` write. Nothing else is served from disk.
const REPORTS: [(&str, &str); 4] = [
    ("report.html", "text/html; charset=utf-8"),
    ("studio.html", "text/html; charset=utf-8"),
    ("report.json", "application/json"),
    ("PROOF.md", "text/plain; charset=utf-8"),
];

async fn report(Query(at): Query<At>) -> Response {
    let path = &expand_home(&at.path);
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let Some((_, kind)) = REPORTS.iter().find(|(file, _)| *file == name) else {
        return bad("Only report files can be opened.").into_response();
    };
    match std::fs::read(path) {
        // The report may run its own scripts, but gets no access to this site.
        Ok(bytes) => (
            [(header::CONTENT_TYPE, *kind), (header::CONTENT_SECURITY_POLICY, "sandbox allow-scripts")],
            Body::from(bytes),
        )
            .into_response(),
        Err(error) => fail(StatusCode::NOT_FOUND, error).into_response(),
    }
}

async fn asset(UrlPath(name): UrlPath<String>) -> Response {
    let (kind, body) = match name.as_str() {
        "app.js" => ("text/javascript", include_str!("../static/app.js")),
        "style.css" => ("text/css", include_str!("../static/style.css")),
        "mark.svg" => ("image/svg+xml", include_str!("../../../docs/assets/mark.svg")),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    ([(header::CONTENT_TYPE, kind)], body).into_response()
}

async fn index() -> Response {
    ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], include_str!("../static/index.html")).into_response()
}

fn data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("FA_GUI_DATA") {
        return dir.into();
    }
    let base = std::env::var_os("APPDATA")
        .or_else(|| std::env::var_os("XDG_CONFIG_HOME"))
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| Path::new(&h).join(".config")))
        .unwrap_or_else(|| ".".into());
    base.join("fast-anything-gui")
}

fn setting(name: &str, default: &str) -> String {
    std::env::var(name).ok().filter(|v| !v.is_empty()).unwrap_or_else(|| default.into())
}

/// `health` asks a running server whether it answers, for the container check.
fn health(bind: &str) -> anyhow::Result<()> {
    use std::io::{Read, Write};
    let port = bind.rsplit(':').next().unwrap_or("8177");
    let mut stream = std::net::TcpStream::connect(format!("127.0.0.1:{port}"))?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.write_all(b"GET /api/state HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer)?;
    anyhow::ensure!(answer.starts_with("HTTP/1.1 200"), "not healthy");
    Ok(())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let bind = setting("FA_GUI_BIND", "127.0.0.1:8177");
    let announce = |code: &str| println!("First-login setup code: {code}");
    let username = setting("AUTH_USERNAME", "admin");
    match std::env::args().nth(1).as_deref() {
        Some("health") => return health(&bind),
        Some("reset-password") => {
            Auth::new(data_dir(), username, |_| {}).reset_password()?;
            println!("Password cleared. The server log shows a new setup code.");
            return Ok(());
        }
        Some(other) => anyhow::bail!("Unknown argument {other}. Use health or reset-password."),
        None => {}
    }
    let cli = cli_path()
        .ok_or_else(|| anyhow::anyhow!("dist/cli.js not found. Run `npm run build` or set FAST_ANYTHING_CLI."))?;
    let (proxies, unread) = Proxies::parse(&setting("TRUSTED_PROXIES", ""));
    if !unread.is_empty() {
        println!("TRUSTED_PROXIES entries not read: {}", unread.join(", "));
    }
    let app = Arc::new(App {
        catalog: Catalog::load(&cli)?,
        cli,
        auth: Auth::new(data_dir(), username, announce),
        jobs: Mutex::default(),
        next: Mutex::default(),
        proxies,
        origins: setting("CORS_ORIGINS", "")
            .split(',')
            .map(str::trim)
            .filter(|o| !o.is_empty())
            .map(String::from)
            .collect(),
        root: std::env::var_os("FA_GUI_ROOT").map(PathBuf::from).map_or_else(std::env::current_dir, Ok)?,
    });
    let router = Router::new()
        .route("/", get(index))
        .route("/assets/{name}", get(asset))
        .route("/api/state", get(state))
        .route("/api/setup", post(sign_in))
        .route("/api/login", post(sign_in))
        .route("/api/logout", post(sign_out))
        .route("/api/catalog", get(catalog))
        .route("/api/preview", post(preview))
        .route("/api/run", post(run))
        .route("/api/jobs", get(list_jobs))
        .route("/api/job/{id}", get(read_job))
        .route("/api/job/{id}/keys", post(keys))
        .route("/api/job/{id}/cancel", post(cancel))
        .route("/api/job/{id}/kill", post(kill))
        .route("/api/folders", get(folders))
        .route("/api/report", get(report))
        .layer(from_fn_with_state(app.clone(), guard))
        .with_state(app.clone());
    let listener = tokio::net::TcpListener::bind(&bind).await?;
    println!("Fast Anything GUI on http://{bind}");
    axum::serve(listener, router.into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(async move {
            stopped().await;
            stop_jobs(&app).await;
        })
        .await?;
    Ok(())
}
