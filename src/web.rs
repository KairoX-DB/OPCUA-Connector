//! The connector's own page and the API behind it.

use crate::app::{self, App, Edit, Filter};
use crate::auth::{self, Auth, Role};
use crate::config::{Config, Connection, Group, Kairox, Login, Tags};
use crate::{finder, opc};
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value as J, json};
use std::net::SocketAddr;
use std::sync::Arc;

#[derive(rust_embed::RustEmbed)]
#[folder = "ui/dist"]
#[allow_missing = true]
struct Ui;

const COOKIE: &str = "kairox_opcua";
const SETUP_CODE: &str = "setup-code";
const RESET_FILE: &str = "new-admin-password.json";

#[derive(Clone)]
pub struct Ctx {
    app: Arc<App>,
    auth: Arc<Auth>,
    /// The page is served over HTTPS.
    secure: bool,
}

/// An error in plain words for the page.
struct Fail(StatusCode, String);

impl From<String> for Fail {
    fn from(e: String) -> Fail {
        Fail(StatusCode::BAD_REQUEST, e)
    }
}

impl IntoResponse for Fail {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

type Out = Result<Json<J>, Fail>;
type S = State<Ctx>;

fn ok() -> Out {
    Ok(Json(json!({})))
}

pub fn router(app: Arc<App>, secure: bool) -> Router {
    let ctx = Ctx { app, auth: Arc::new(Auth::default()), secure };
    // Anyone signed in.
    let view = Router::new()
        .route("/status", get(status))
        .route("/settings", get(settings))
        .route("/own-certificate", get(own_certificate))
        .route("/connections/{id}/browse", get(browse))
        .route("/connections/{id}/read", post(read))
        .route("/connections/{id}/variables", get(variables))
        .route("/connections/{id}/recorded", get(recorded))
        .route("/connections/{id}/all-recorded", get(all_recorded))
        .route("/connections/{id}/pending", get(pending))
        .route("/connections/{id}/alarms", get(open_alarms))
        .route("/connections/{id}/export.csv", get(export))
        .route_layer(middleware::from_fn_with_state(ctx.clone(), viewer));
    let change = Router::new()
        .route("/settings", put(save_settings))
        .route("/passwords", put(save_password))
        .route("/kairox", put(save_kairox))
        .route("/kairox/find", get(find_kairox))
        .route("/kairox/ask", get(asked).post(ask).delete(stop_asking))
        .route("/groups", put(save_groups))
        .route("/find", post(find))
        .route("/discover", post(discover))
        .route("/connections", post(save_connection))
        .route("/connections/{id}", delete(remove_connection))
        .route("/connections/{id}/trust", post(trust))
        .route("/connections/{id}/enabled", post(set_enabled))
        .route("/connections/{id}/scan", post(scan))
        .route("/scans/{job}", get(scan_state))
        .route("/scans/{job}/record", post(record_scan))
        .route("/connections/{id}/record", post(record))
        .route("/connections/{id}/edit", post(edit))
        .route("/connections/{id}/remove", post(remove))
        .route("/connections/{id}/folders/remove", post(remove_folder))
        .route("/connections/{id}/pending", post(answer_pending))
        .route("/connections/{id}/import", post(import))
        .route("/backup", get(export_settings).post(import_settings))
        .route("/backup/before", get(settings_before))
        .route_layer(middleware::from_fn_with_state(ctx.clone(), admin));
    let open = Router::new()
        .route("/session", get(session).post(sign_in).delete(sign_out))
        .route("/setup", post(setup))
        .route("/health", get(|| async { "ok" }));
    Router::new()
        .nest(
            "/api",
            open.merge(view).merge(change).fallback(|| async { Fail(StatusCode::NOT_FOUND, "No such page.".into()) }),
        )
        .fallback(page)
        .layer(DefaultBodyLimit::max(64 << 20))
        .layer(middleware::from_fn(headers))
        .with_state(ctx)
}

async fn headers(req: Request, next: Next) -> Response {
    // Browsers send this header only from the page itself, so another site
    // can't make a signed-in browser change anything.
    let safe = req.method().is_safe() || req.headers().contains_key("x-kairox");
    let mut r =
        if safe { next.run(req).await } else { Fail(StatusCode::FORBIDDEN, "Missing header.".into()).into_response() };
    let h = r.headers_mut();
    let mut set = |k: &'static str, v: &'static str| h.insert(k, HeaderValue::from_static(v));
    set(
        "content-security-policy",
        "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; frame-ancestors 'none'; base-uri 'none'; form-action 'self'",
    );
    set("x-content-type-options", "nosniff");
    set("x-frame-options", "DENY");
    set("referrer-policy", "no-referrer");
    r
}

async fn page(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    let (file, name) = match Ui::get(path).filter(|_| !path.is_empty()) {
        Some(f) => (f, path),
        None if path.starts_with("assets/") => return StatusCode::NOT_FOUND.into_response(),
        None => match Ui::get("index.html") {
            Some(f) => (f, "index.html"),
            None => return "This build has no page. Build the ui folder first.".into_response(),
        },
    };
    let kind = match name.rsplit('.').next().unwrap_or_default() {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript",
        "css" => "text/css",
        "svg" => "image/svg+xml",
        "woff2" => "font/woff2",
        "png" => "image/png",
        _ => "application/octet-stream",
    };
    let cache = if name.starts_with("assets/") { "public, max-age=31536000, immutable" } else { "no-cache" };
    ([(header::CONTENT_TYPE, kind), (header::CACHE_CONTROL, cache)], file.data).into_response()
}

// -------------------------------------------------------------- sign-in

fn token(h: &HeaderMap) -> Option<&str> {
    h.get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|c| c.trim().strip_prefix(COOKIE)?.strip_prefix('='))
}

fn role(c: &Ctx, h: &HeaderMap) -> Option<Role> {
    c.auth.role(token(h)?)
}

async fn viewer(State(c): S, req: Request, next: Next) -> Response {
    match role(&c, req.headers()) {
        Some(_) => next.run(req).await,
        None => Fail(StatusCode::UNAUTHORIZED, "Sign in first.".into()).into_response(),
    }
}

async fn admin(State(c): S, req: Request, next: Next) -> Response {
    match role(&c, req.headers()) {
        Some(Role::Admin) => next.run(req).await,
        Some(_) => Fail(StatusCode::FORBIDDEN, "Your login can look but not change anything.".into()).into_response(),
        None => Fail(StatusCode::UNAUTHORIZED, "Sign in first.".into()).into_response(),
    }
}

async fn session(State(c): S, h: HeaderMap) -> Json<J> {
    let cfg = c.app.cfg();
    Json(json!({
        "setup": cfg.admin_hash.is_none(),
        "role": role(&c, &h),
        "name": role(&c, &h).map(|_| cfg.name),
        "viewer": cfg.viewer_hash.is_some(),
    }))
}

fn cookie(c: &Ctx, token: &str, age: u32) -> [(header::HeaderName, String); 1] {
    let secure = if c.secure { "; Secure" } else { "" };
    [(header::SET_COOKIE, format!("{COOKIE}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={age}{secure}"))]
}

#[derive(Deserialize)]
struct SignIn {
    role: String,
    password: String,
}

async fn sign_in(
    State(c): S,
    ConnectInfo(a): ConnectInfo<SocketAddr>,
    Json(b): Json<SignIn>,
) -> Result<Response, Fail> {
    let ip = a.ip();
    c.auth.allowed(ip).map_err(|e| Fail(StatusCode::TOO_MANY_REQUESTS, e))?;
    take_reset(&c);
    let cfg = c.app.cfg();
    let (role, hash) = match b.role.as_str() {
        "viewer" => (Role::Viewer, cfg.viewer_hash),
        _ => (Role::Admin, cfg.admin_hash),
    };
    let good =
        tokio::task::spawn_blocking(move || hash.is_some_and(|h| auth::verify(&b.password, &h))).await.unwrap_or(false);
    if !good {
        c.auth.failed(ip);
        tracing::warn!(%ip, "wrong password");
        return Err(Fail(StatusCode::UNAUTHORIZED, "Wrong password.".into()));
    }
    let t = c.auth.sign_in(ip, role);
    Ok((cookie(&c, &t, 12 * 3600), Json(json!({ "role": role }))).into_response())
}

async fn sign_out(State(c): S, h: HeaderMap) -> Response {
    if let Some(t) = token(&h) {
        c.auth.sign_out(t);
    }
    (cookie(&c, "", 0), Json(json!({}))).into_response()
}

/// `kairox-opcua reset-password` leaves the new password's hash in a file,
/// so it works while the connector runs.
fn take_reset(c: &Ctx) {
    if let Ok(Some(h)) = c.app.store.load::<String>(RESET_FILE) {
        let done = c.app.change(|cfg| {
            cfg.admin_hash = Some(h);
            Ok(())
        });
        if done.is_ok() {
            c.app.store.remove(RESET_FILE);
            c.auth.sign_out_all(Role::Admin);
        }
    }
}

pub fn reset_password(store: &crate::config::Store) -> anyhow::Result<String> {
    let p = app::random_id(16);
    store.save(RESET_FILE, &auth::hash(&p).map_err(anyhow::Error::msg)?)?;
    Ok(p)
}

/// The code to type at the first start, or none once an admin exists.
pub fn setup_code(app: &App) -> anyhow::Result<Option<String>> {
    if app.cfg().admin_hash.is_some() {
        app.store.remove(SETUP_CODE);
        return Ok(None);
    }
    if let Some(c) = app.store.load::<String>(SETUP_CODE)? {
        return Ok(Some(c));
    }
    let c = format!("{}-{}", app::random_id(4), app::random_id(4)).to_uppercase();
    app.store.save(SETUP_CODE, &c)?;
    Ok(Some(c))
}

#[derive(Deserialize)]
struct Setup {
    code: String,
    password: String,
    name: String,
    prefix: String,
}

async fn setup(State(c): S, ConnectInfo(a): ConnectInfo<SocketAddr>, Json(b): Json<Setup>) -> Result<Response, Fail> {
    let ip = a.ip();
    c.auth.allowed(ip).map_err(|e| Fail(StatusCode::TOO_MANY_REQUESTS, e))?;
    let Some(code) = setup_code(&c.app).map_err(|e| e.to_string())? else {
        return Err("The setup is already done. Sign in.".to_string().into());
    };
    let typed: String = b.code.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_uppercase();
    if !auth::same(&typed, &code.replace('-', "")) {
        c.auth.failed(ip);
        return Err("This is not the setup code. The install script printed it.".to_string().into());
    }
    crate::naming::check_prefix(b.prefix.trim())?;
    let name = connector_name(&b.name)?;
    let hash = auth::hash(&b.password)?;
    c.app.change(|cfg| {
        if cfg.admin_hash.is_some() {
            return Err("The setup is already done. Sign in.".into());
        }
        cfg.admin_hash = Some(hash);
        cfg.name = name;
        cfg.prefix = b.prefix.trim().into();
        Ok(())
    })?;
    c.app.store.remove(SETUP_CODE);
    let t = c.auth.sign_in(ip, Role::Admin);
    Ok((cookie(&c, &t, 12 * 3600), Json(json!({ "role": "admin" }))).into_response())
}

fn connector_name(n: &str) -> Result<String, String> {
    let n = n.trim();
    if n.is_empty() || n.len() > 100 {
        return Err("Give this connector a short name, for example boiler-house.".into());
    }
    Ok(n.into())
}

// ------------------------------------------------------------- settings

async fn status(State(c): S) -> Json<J> {
    Json(c.app.status())
}

/// The settings without passwords and keys.
fn public(cfg: &Config) -> J {
    let conns: Vec<J> = cfg
        .connections
        .iter()
        .map(|c| {
            let mut v = json!(c);
            v["login"] = match &c.login {
                Login::Anonymous => json!({ "kind": "anonymous" }),
                Login::User { username, .. } => json!({ "kind": "user", "username": username, "password": "" }),
                Login::Certificate { .. } => json!({ "kind": "certificate", "cert_pem": "", "key_pem": "" }),
            };
            v
        })
        .collect();
    json!({
        "name": cfg.name, "prefix": cfg.prefix, "groups": cfg.groups, "connections": conns,
        "viewer": cfg.viewer_hash.is_some(),
        "kairox": cfg.kairox.as_ref().map(|k| json!({ "url": k.url, "has_key": !k.key.is_empty(), "ca_pem": k.ca_pem })),
    })
}

async fn settings(State(c): S) -> Json<J> {
    let mut s = public(&c.app.cfg());
    s["was_imported"] = json!(c.app.was_imported());
    Json(s)
}

#[derive(Deserialize)]
struct Settings {
    name: String,
    prefix: String,
}

async fn save_settings(State(c): S, Json(b): Json<Settings>) -> Out {
    let name = connector_name(&b.name)?;
    c.app.set_prefix(b.prefix.trim()).await?;
    c.app.change(|cfg| {
        cfg.name = name;
        Ok(())
    })?;
    ok()
}

#[derive(Deserialize)]
struct Password {
    role: String,
    /// The admin's own password, asked again for this.
    current: String,
    /// Empty removes the viewer login.
    new: String,
}

async fn save_password(State(c): S, ConnectInfo(a): ConnectInfo<SocketAddr>, Json(b): Json<Password>) -> Out {
    c.auth.allowed(a.ip()).map_err(|e| Fail(StatusCode::TOO_MANY_REQUESTS, e))?;
    if !c.app.cfg().admin_hash.is_some_and(|h| auth::verify(&b.current, &h)) {
        c.auth.failed(a.ip());
        return Err("Your current password is wrong.".to_string().into());
    }
    let viewer = b.role == "viewer";
    let hash = if viewer && b.new.is_empty() { None } else { Some(auth::hash(&b.new)?) };
    c.app.change(|cfg| {
        if viewer {
            cfg.viewer_hash = hash;
        } else {
            cfg.admin_hash = hash;
        }
        Ok(())
    })?;
    c.auth.sign_out_all(if viewer { Role::Viewer } else { Role::Admin });
    ok()
}

async fn save_kairox(State(c): S, Json(b): Json<Kairox>) -> Out {
    c.app.set_kairox(b).await?;
    ok()
}

async fn find_kairox() -> Json<Vec<finder::Found>> {
    Json(finder::search().await)
}

#[derive(Deserialize)]
struct Ask {
    url: String,
    /// Certificate the person decided to trust.
    ca_pem: Option<String>,
}

async fn ask(State(c): S, Json(b): Json<Ask>) -> Result<Json<finder::Asked>, Fail> {
    let k = Kairox { url: app::kairox_url(&b.url)?, key: String::new(), ca_pem: b.ca_pem };
    Ok(Json(finder::ask(&c.app, k).await?))
}

async fn asked(State(c): S) -> Json<Option<finder::Asked>> {
    Json(c.app.asking.state())
}

async fn stop_asking(State(c): S) -> Out {
    c.app.asking.stop();
    ok()
}

async fn save_groups(State(c): S, Json(b): Json<Vec<Group>>) -> Out {
    c.app.save_groups(b)?;
    ok()
}

/// The alarms that are open on a server, the most severe first.
async fn open_alarms(State(c): S, Path(id): Path<String>) -> Out {
    let mut all = c.app.link(&id)?.alarms.list().await;
    all.sort_by(|a, b| b.severity.cmp(&a.severity).then(b.time.cmp(&a.time)));
    let total = all.len();
    all.truncate(1000);
    Ok(Json(json!({ "total": total, "alarms": all })))
}

async fn own_certificate(
    State(c): S,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> Result<Response, Fail> {
    if q.contains_key("info") {
        return Ok(Json(json!(c.app.identity.cert_info())).into_response());
    }
    let der = c.app.identity.cert_der().map_err(|e| e.to_string())?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/pkix-cert"),
            (header::CONTENT_DISPOSITION, "attachment; filename=\"kairox-opcua-connector.der\""),
        ],
        der,
    )
        .into_response())
}

// ---------------------------------------------------------- connections

#[derive(Deserialize)]
struct Address {
    url: String,
}

async fn find(State(c): S, Json(b): Json<Address>) -> Out {
    Ok(Json(json!(opc::find_servers(&c.app.identity, &b.url).await?)))
}

async fn discover(State(c): S, Json(b): Json<Address>) -> Out {
    Ok(Json(json!(opc::discover(&c.app.identity, &b.url).await?)))
}

async fn save_connection(State(c): S, Json(b): Json<J>) -> Out {
    // Left out means the default.
    let mut full = json!(app::new_connection());
    if let (Some(f), J::Object(b)) = (full.as_object_mut(), b) {
        f.extend(b);
    }
    let conn: Connection = serde_json::from_value(full).map_err(|e| format!("The connection is incomplete: {e}"))?;
    Ok(Json(json!({ "id": c.app.save_connection(conn)? })))
}

async fn remove_connection(State(c): S, Path(id): Path<String>) -> Out {
    c.app.remove_connection(&id).await?;
    ok()
}

#[derive(Deserialize)]
struct Trust {
    fingerprint: String,
}

async fn trust(State(c): S, Path(id): Path<String>, Json(b): Json<Trust>) -> Out {
    c.app.trust(&id, &b.fingerprint)?;
    ok()
}

#[derive(Deserialize)]
struct On {
    enabled: bool,
}

async fn set_enabled(State(c): S, Path(id): Path<String>, Json(b): Json<On>) -> Out {
    c.app.set_enabled(&id, b.enabled)?;
    ok()
}

#[derive(Deserialize)]
struct Node {
    node: Option<String>,
}

async fn browse(State(c): S, Path(id): Path<String>, Query(q): Query<Node>) -> Out {
    let (s, l) = c.app.link(&id)?.session()?;
    Ok(Json(json!(opc::browse(&s, &l, q.node.as_deref()).await?)))
}

#[derive(Deserialize)]
struct Nodes {
    nodes: Vec<String>,
}

async fn read(State(c): S, Path(id): Path<String>, Json(b): Json<Nodes>) -> Out {
    if b.nodes.len() > 200 {
        return Err("Watch at most 200 variables at once.".to_string().into());
    }
    let (s, l) = c.app.link(&id)?.session()?;
    Ok(Json(json!(opc::read_live(&s, &l, &b.nodes).await?)))
}

// -------------------------------------------------------------- picking

#[derive(Deserialize)]
struct Scan {
    node: String,
    path: Vec<String>,
}

async fn scan(State(c): S, Path(id): Path<String>, Json(b): Json<Scan>) -> Out {
    Ok(Json(json!({ "job": c.app.start_scan(&id, b.node, b.path)? })))
}

#[derive(Deserialize)]
struct Endings {
    #[serde(default)]
    endings: String,
}

fn list(s: &str) -> Vec<String> {
    s.split(',').map(|e| e.trim().to_string()).filter(|e| !e.is_empty()).collect()
}

async fn scan_state(State(c): S, Path(job): Path<String>, Query(q): Query<Endings>) -> Out {
    Ok(Json(c.app.scan_state(&job, &list(&q.endings))?))
}

#[derive(Deserialize)]
struct RecordScan {
    #[serde(default)]
    endings: String,
    group: String,
    #[serde(default)]
    tags: Tags,
    /// Keep looking for new variables: `null` no, `false` ask first, `true` record at once.
    watch: Option<bool>,
}

async fn record_scan(State(c): S, Path(job): Path<String>, Json(b): Json<RecordScan>) -> Out {
    Ok(Json(json!({ "added": c.app.add_scanned(&job, list(&b.endings), &b.group, b.tags, b.watch)? })))
}

#[derive(Deserialize)]
struct Record {
    items: Vec<Scan>,
    group: String,
    #[serde(default)]
    tags: Tags,
}

async fn record(State(c): S, Path(id): Path<String>, Json(b): Json<Record>) -> Out {
    let found = b.items.into_iter().map(|i| opc::Found { node: i.node, path: i.path }).collect();
    Ok(Json(json!({ "added": c.app.add(&id, found, &b.group, b.tags)? })))
}

#[derive(Deserialize)]
struct Page {
    /// Only this variable.
    node: Option<String>,
    #[serde(default)]
    search: String,
    #[serde(default)]
    group: String,
    #[serde(default)]
    problems: bool,
    #[serde(default)]
    offset: usize,
    limit: Option<usize>,
}

async fn variables(State(c): S, Path(id): Path<String>, Query(q): Query<Page>) -> Out {
    let f = Filter { nodes: q.node.map(|n| [n].into()), search: q.search, group: q.group, problems: q.problems };
    Ok(Json(c.app.variables(&id, &f, q.offset, q.limit.unwrap_or(100).min(1000))?))
}

async fn recorded(State(c): S, Path(id): Path<String>) -> Json<J> {
    Json(c.app.recorded(&id))
}

async fn all_recorded(State(c): S, Path(id): Path<String>, Query(q): Query<Node>) -> Out {
    let all = c.app.all_recorded(&id, q.node.as_deref().ok_or("Which folder?".to_string())?).await?;
    Ok(Json(json!({ "all": all })))
}

#[derive(Deserialize)]
struct EditBody {
    filter: Filter,
    change: Edit,
}

async fn edit(State(c): S, Path(id): Path<String>, Json(b): Json<EditBody>) -> Out {
    Ok(Json(json!({ "changed": c.app.edit_variables(&id, &b.filter, b.change)? })))
}

#[derive(Deserialize)]
struct RemoveBody {
    filter: Filter,
}

async fn remove(State(c): S, Path(id): Path<String>, Json(b): Json<RemoveBody>) -> Out {
    Ok(Json(json!({ "removed": c.app.remove_variables(&id, &b.filter)? })))
}

async fn remove_folder(State(c): S, Path(id): Path<String>, Json(b): Json<Node>) -> Out {
    c.app.remove_folder(&id, b.node.as_deref().unwrap_or_default())?;
    ok()
}

async fn pending(State(c): S, Path(id): Path<String>) -> Json<J> {
    let p = c.app.pending(&id);
    Json(json!({ "total": p.len(), "rows": &p[..p.len().min(500)] }))
}

#[derive(Deserialize)]
struct Answer {
    /// None means all.
    nodes: Option<Vec<String>>,
    record: bool,
}

async fn answer_pending(State(c): S, Path(id): Path<String>, Json(b): Json<Answer>) -> Out {
    Ok(Json(json!({ "done": c.app.answer_pending(&id, b.nodes, b.record)? })))
}

async fn export(State(c): S, Path(id): Path<String>) -> Result<Response, Fail> {
    Ok((
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8"),
            (header::CONTENT_DISPOSITION, "attachment; filename=\"variables.csv\""),
        ],
        c.app.export_csv(&id)?,
    )
        .into_response())
}

async fn export_settings(State(c): S) -> Response {
    download(&c.app.backup())
}

/// The settings that the last import replaced.
async fn settings_before(State(c): S) -> Result<Response, Fail> {
    Ok(download(&c.app.before_import()?))
}

fn download(b: &impl serde::Serialize) -> Response {
    let head = [
        (header::CONTENT_TYPE, "application/json"),
        (header::CONTENT_DISPOSITION, "attachment; filename=\"kairox-opcua-settings.json\""),
    ];
    (head, serde_json::to_vec_pretty(b).unwrap_or_default()).into_response()
}

#[derive(Deserialize)]
struct Restore {
    file: String,
    apply: bool,
}

async fn import_settings(State(c): S, Json(b): Json<Restore>) -> Out {
    Ok(Json(json!(c.app.restore(&b.file, b.apply).await?)))
}

#[derive(Deserialize)]
struct ImportBody {
    csv: String,
    apply: bool,
}

async fn import(State(c): S, Path(id): Path<String>, Json(b): Json<ImportBody>) -> Out {
    Ok(Json(json!(c.app.import_csv(&id, &b.csv, b.apply)?)))
}
