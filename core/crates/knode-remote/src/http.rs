//! The HTTP server on `127.0.0.1`: who may ask what, before anything is looked at.
//!
//! Nothing here writes to a log: not addresses, not names, not tokens, not what was asked.

use std::collections::HashMap;
use std::convert::Infallible;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use http::header::{self, HeaderMap, HeaderName, HeaderValue};
use http::{Method, Request, Response, StatusCode};
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use percent_encoding::percent_decode_str;
use rmcp::transport::streamable_http_server::session::never::NeverSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::Semaphore;

use crate::Shared;
use crate::config::MCP_PATH;
use crate::door::{ACCESS_LIFE, Asked, Refused, Tokens, View, may_return_to, with_query};
use crate::mcp::RemoteServer;
use crate::{lock, page};

/// The only scope: what an agent may do is chosen by the person, space by space.
pub const SCOPE: &str = "knode";
/// Asks for a refresh token. Knode always gives one; Claude and ChatGPT look for it.
const OFFLINE: &str = "offline_access";
/// Sites whose agents may name themselves in `Origin`. No page is ever told it may read an
/// answer, and a token is needed all the same.
const KNOWN_ORIGINS: [&str; 3] = [
    "https://claude.ai",
    "https://claude.com",
    "https://chatgpt.com",
];
/// The most connections open at once.
const MAX_CONNECTIONS: usize = 128;
/// The most agent requests answered at once, in all and for one connection.
const MAX_ACTIVE: usize = 16;
const MAX_ACTIVE_EACH: usize = 4;
/// The largest request of an agent: an attachment of a few megabytes in base64.
const MAX_MCP_BODY: usize = 8 * 1024 * 1024;
/// The largest request to sign in.
const MAX_FORM: usize = 16 * 1024;
/// How long the headers, a sign-in request and an agent request may take.
const HEADERS_TIMEOUT: Duration = Duration::from_secs(10);
const FORM_TIMEOUT: Duration = Duration::from_secs(9);
const MCP_TIMEOUT: Duration = Duration::from_secs(120);

type Body = BoxBody<Bytes, Infallible>;
type Reply = Response<Body>;

fn body(text: impl Into<Bytes>) -> Body {
    Full::new(text.into()).boxed()
}

fn reply(status: StatusCode, kind: &'static str, text: impl Into<Bytes>) -> Reply {
    let mut response = Response::new(body(text));
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(kind));
    response
}

fn json_reply(status: StatusCode, value: &Value) -> Reply {
    reply(status, "application/json", value.to_string())
}

/// An error of OAuth, as programs read it.
fn oauth_error(status: StatusCode, error: &str, description: &str) -> Reply {
    json_reply(
        status,
        &json!({ "error": error, "error_description": description }),
    )
}

fn html(status: StatusCode, text: String) -> Reply {
    let mut response = reply(status, "text/html; charset=utf-8", text);
    if let Ok(policy) = HeaderValue::from_str(&page::policy()) {
        response
            .headers_mut()
            .insert(header::CONTENT_SECURITY_POLICY, policy);
    }
    response
}

fn go(address: &str) -> Reply {
    let mut response = reply(StatusCode::FOUND, "text/plain", "");
    match HeaderValue::from_str(address) {
        Ok(address) => {
            response.headers_mut().insert(header::LOCATION, address);
            response
        }
        Err(_) => html(
            StatusCode::BAD_REQUEST,
            page::problem("The app gave an address Knode cannot open."),
        ),
    }
}

fn too_many() -> Reply {
    let mut response = oauth_error(
        StatusCode::TOO_MANY_REQUESTS,
        "temporarily_unavailable",
        "too many requests; try again in a minute",
    );
    response
        .headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from_static("60"));
    response
}

/// A running server.
pub struct Server {
    runtime: Option<tokio::runtime::Runtime>,
    /// The port it listens on.
    pub port: u16,
}

impl Server {
    /// Listens on `127.0.0.1:port` and answers until it is stopped.
    pub fn start(shared: Arc<Shared>, port: u16) -> std::io::Result<Server> {
        let listener = std::net::TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .thread_name("knode-remote")
            .enable_all()
            .build()?;
        runtime.spawn(async move {
            match TcpListener::from_std(listener) {
                Ok(listener) => serve(listener, shared).await,
                Err(e) => eprintln!("Knode remote access cannot listen: {e}"),
            }
        });
        Ok(Server {
            runtime: Some(runtime),
            port,
        })
    }

    /// Stops listening and closes every connection.
    pub fn stop(mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_timeout(Duration::from_secs(3));
        }
    }
}

async fn serve(listener: TcpListener, shared: Arc<Shared>) {
    let connections = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    let active = Arc::new(Active::default());
    let mut sweep = tokio::time::interval(Duration::from_secs(60));
    loop {
        let stream = tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => stream,
                Err(_) => {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
            },
            _ = sweep.tick() => {
                let shared = shared.clone();
                tokio::task::spawn_blocking(move || shared.sweep());
                continue;
            }
        };
        let Ok(permit) = connections.clone().try_acquire_owned() else {
            continue;
        };
        let (shared, active) = (shared.clone(), active.clone());
        tokio::spawn(async move {
            let service = service_fn(move |request| {
                let (shared, active) = (shared.clone(), active.clone());
                async move { Ok::<_, Infallible>(answer(shared, active, request).await) }
            });
            let _ = hyper::server::conn::http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(HEADERS_TIMEOUT)
                .max_buf_size(32 * 1024)
                .serve_connection(TokioIo::new(stream), service)
                .await;
            drop(permit);
        });
    }
}

/// How many agent requests are being answered.
struct Active {
    all: Arc<Semaphore>,
    each: std::sync::Mutex<HashMap<String, Arc<Semaphore>>>,
}

impl Default for Active {
    fn default() -> Self {
        Active {
            all: Arc::new(Semaphore::new(MAX_ACTIVE)),
            each: Default::default(),
        }
    }
}

impl Active {
    fn of(&self, connection: &str) -> Arc<Semaphore> {
        let mut each = lock(&self.each);
        each.retain(|_, s| Arc::strong_count(s) > 1 || s.available_permits() < MAX_ACTIVE_EACH);
        each.entry(connection.to_string())
            .or_insert_with(|| Arc::new(Semaphore::new(MAX_ACTIVE_EACH)))
            .clone()
    }
}

/// Where Knode is reached from the internet.
struct Site {
    issuer: String,
    resource: String,
    host: String,
}

fn site(shared: &Shared) -> Option<Site> {
    let issuer = lock(&shared.settings).public_url.clone()?;
    let host = issuer.split_once("://")?.1.to_string();
    Some(Site {
        resource: format!("{issuer}{MCP_PATH}"),
        issuer,
        host,
    })
}

/// The one value of a header, or `Err` when it comes twice or is not text.
fn one<'a>(headers: &'a HeaderMap, name: &HeaderName) -> Result<Option<&'a str>, ()> {
    let mut values = headers.get_all(name).iter();
    let first = values.next();
    if values.next().is_some() {
        return Err(());
    }
    first.map(|v| v.to_str().map_err(|_| ())).transpose()
}

/// Whether the request names the public host. A page that makes its own name point at this
/// computer (DNS rebinding) names another.
fn right_host(site: &Site, request: &Request<Incoming>) -> bool {
    let Ok(Some(host)) = one(request.headers(), &header::HOST) else {
        return false;
    };
    let host = host.to_ascii_lowercase();
    let default = if site.issuer.starts_with("https:") {
        ":443"
    } else {
        ":80"
    };
    host.strip_suffix(default).unwrap_or(&host)
        == site.host.strip_suffix(default).unwrap_or(&site.host)
        && request.uri().authority().is_none()
}

fn right_origin(site: &Site, headers: &HeaderMap) -> bool {
    match one(headers, &header::ORIGIN) {
        Ok(None) => true,
        Ok(Some(origin)) => origin == site.issuer || KNOWN_ORIGINS.contains(&origin),
        Err(()) => false,
    }
}

/// Who is calling, to limit how often: the address the nearest proxy saw. An IPv6 caller is
/// its network, since one has many addresses.
fn caller(headers: &HeaderMap) -> String {
    let last = headers
        .get_all("x-forwarded-for")
        .iter()
        .next_back()
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.rsplit(',').next())
        .and_then(|v| v.trim().parse::<std::net::IpAddr>().ok());
    match last {
        Some(std::net::IpAddr::V4(ip)) => ip.to_string(),
        Some(std::net::IpAddr::V6(ip)) => {
            let s = ip.segments();
            format!("{:x}:{:x}:{:x}:{:x}", s[0], s[1], s[2], s[3])
        }
        None => "local".into(),
    }
}

async fn answer(shared: Arc<Shared>, active: Arc<Active>, request: Request<Incoming>) -> Reply {
    let mut response = route(shared, active, request).await;
    let headers = response.headers_mut();
    for (name, value) in [
        (header::CACHE_CONTROL, "no-store"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::X_FRAME_OPTIONS, "DENY"),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    response
}

fn not_found() -> Reply {
    reply(StatusCode::NOT_FOUND, "text/plain", "not found")
}

async fn route(shared: Arc<Shared>, active: Arc<Active>, request: Request<Incoming>) -> Reply {
    let Some(site) = site(&shared) else {
        return not_found();
    };
    if !right_host(&site, &request) {
        return reply(StatusCode::FORBIDDEN, "text/plain", "wrong host");
    }
    if !right_origin(&site, request.headers()) {
        return reply(StatusCode::FORBIDDEN, "text/plain", "wrong origin");
    }
    let path = request.uri().path().to_string();
    if path == MCP_PATH {
        return match tokio::time::timeout(MCP_TIMEOUT, mcp(shared, active, &site, request)).await {
            Ok(reply) => reply,
            Err(_) => reply(
                StatusCode::GATEWAY_TIMEOUT,
                "text/plain",
                "it took too long",
            ),
        };
    }
    let known: &[Method] = match path.as_str() {
        "/.well-known/oauth-protected-resource"
        | "/.well-known/oauth-protected-resource/mcp"
        | "/.well-known/oauth-authorization-server"
        | "/authorize"
        | "/authorize/wait" => &[Method::GET, Method::HEAD],
        "/register" | "/token" | "/revoke" => &[Method::POST],
        _ => return not_found(),
    };
    if !known.contains(request.method()) {
        return reply(StatusCode::METHOD_NOT_ALLOWED, "text/plain", "wrong method");
    }
    let caller = caller(request.headers());
    let limits = &shared.limits;
    let limit = match path.as_str() {
        "/authorize" => &limits.authorize,
        "/register" => &limits.register,
        "/token" | "/revoke" => &limits.token,
        _ => &limits.pages,
    };
    if !lock(limit).allow(&caller, Instant::now()) {
        return too_many();
    }
    let answered = async {
        match path.as_str() {
            "/authorize" => authorize(&shared, &site, &request, caller).await,
            "/authorize/wait" => wait(&shared, &site, &request),
            "/register" => register(&shared, request).await,
            "/token" => token(&shared, &site, request).await,
            "/revoke" => revoke(&shared, request).await,
            "/.well-known/oauth-authorization-server" => {
                json_reply(StatusCode::OK, &server_metadata(&site))
            }
            _ => json_reply(StatusCode::OK, &resource_metadata(&site)),
        }
    };
    tokio::time::timeout(FORM_TIMEOUT, answered)
        .await
        .unwrap_or_else(|_| {
            reply(
                StatusCode::REQUEST_TIMEOUT,
                "text/plain",
                "it took too long",
            )
        })
}

/// The protected resource metadata (RFC 9728).
fn resource_metadata(site: &Site) -> Value {
    json!({
        "resource": site.resource,
        "resource_name": "Knode",
        "authorization_servers": [site.issuer],
        "scopes_supported": [SCOPE],
        "bearer_methods_supported": ["header"],
    })
}

/// The authorization server metadata (RFC 8414).
fn server_metadata(site: &Site) -> Value {
    let at = |path: &str| format!("{}{path}", site.issuer);
    json!({
        "issuer": site.issuer,
        "authorization_endpoint": at("/authorize"),
        "token_endpoint": at("/token"),
        "registration_endpoint": at("/register"),
        "revocation_endpoint": at("/revoke"),
        "scopes_supported": [SCOPE, OFFLINE],
        "response_types_supported": ["code"],
        "response_modes_supported": ["query"],
        "grant_types_supported": ["authorization_code", "refresh_token"],
        "code_challenge_methods_supported": ["S256"],
        "token_endpoint_auth_methods_supported": ["none"],
        "revocation_endpoint_auth_methods_supported": ["none"],
        "client_id_metadata_document_supported": true,
        "authorization_response_iss_parameter_supported": true,
    })
}

/// Reads `a=b&c=d`. A name that comes twice makes the whole of it wrong.
fn fields(text: &str) -> Option<HashMap<String, String>> {
    let decode = |part: &str| {
        percent_decode_str(&part.replace('+', " "))
            .decode_utf8()
            .ok()
            .map(|s| s.into_owned())
    };
    let mut out = HashMap::new();
    for pair in text.split('&').filter(|p| !p.is_empty()) {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        if out.insert(decode(name)?, decode(value)?).is_some() {
            return None;
        }
    }
    Some(out)
}

async fn read(request: Request<Incoming>, kind: &str) -> Result<Bytes, Box<Reply>> {
    let right = one(request.headers(), &header::CONTENT_TYPE)
        .ok()
        .flatten()
        .and_then(|v| v.split(';').next())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case(kind));
    if !right {
        return Err(Box::new(oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            &format!("the content type must be {kind}"),
        )));
    }
    Limited::new(request.into_body(), MAX_FORM)
        .collect()
        .await
        .map(|body| body.to_bytes())
        .map_err(|_| {
            Box::new(oauth_error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "invalid_request",
                "the request is too large",
            ))
        })
}

async fn form(request: Request<Incoming>) -> Result<HashMap<String, String>, Box<Reply>> {
    let bytes = read(request, "application/x-www-form-urlencoded").await?;
    std::str::from_utf8(&bytes)
        .ok()
        .and_then(fields)
        .ok_or_else(|| {
            Box::new(oauth_error(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "the form is not valid",
            ))
        })
}

/// `GET /authorize`: a browser starts a request. Until the program and its address are
/// known to be right, a mistake is shown here and never sent on.
async fn authorize(
    shared: &Arc<Shared>,
    site: &Site,
    request: &Request<Incoming>,
    caller: String,
) -> Reply {
    let wrong = |text: &str| html(StatusCode::BAD_REQUEST, page::problem(text));
    // Only a page of its own: not a frame, an image or a script of another site.
    if let Some(to) = request.headers().get("sec-fetch-dest")
        && to != "document"
    {
        return wrong("This page only opens on its own.");
    }
    let Some(asked) = request.uri().query().and_then(fields) else {
        return wrong("The address is not complete. Start again from your agent.");
    };
    let get = |name: &str| asked.get(name).map(String::as_str);
    let (Some(client_id), Some(redirect)) = (get("client_id"), get("redirect_uri")) else {
        return wrong("The app did not say who it is or where to go back to.");
    };
    let app = {
        let (shared, id) = (shared.clone(), client_id.to_string());
        tokio::task::spawn_blocking(move || shared.app(&id)).await
    };
    let app = match app {
        Ok(Ok(app)) => app,
        Ok(Err(why)) => return wrong(&format!("Knode does not know this app: {why}.")),
        Err(_) => return wrong("Knode could not read about this app."),
    };
    if !may_return_to(&app, redirect) {
        return wrong("The app asked to go back to an address that is not one of its own.");
    }
    let state = get("state").map(str::to_string);
    let refuse = |error: &str, description: &str| {
        let mut pairs = vec![("error", error), ("error_description", description)];
        if let Some(state) = &state {
            pairs.push(("state", state));
        }
        pairs.push(("iss", &site.issuer));
        go(&with_query(redirect, &pairs))
    };
    if get("response_type") != Some("code") {
        return refuse("unsupported_response_type", "response_type must be code");
    }
    let challenge = get("code_challenge").unwrap_or("");
    let is_s256 = challenge.len() == 43
        && challenge
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if get("code_challenge_method") != Some("S256") || !is_s256 {
        return refuse("invalid_request", "PKCE with S256 is required");
    }
    if get("resource").is_some_and(|r| r != site.resource) {
        return refuse("invalid_target", "this server only gives access to itself");
    }
    if state.as_ref().is_some_and(|s| s.len() > 4096) {
        return wrong("The request is too long.");
    }
    let asked = Asked {
        app,
        redirect: redirect.to_string(),
        state: state.clone(),
        challenge: challenge.to_string(),
        resource: site.resource.clone(),
        caller,
    };
    let kept = lock(&shared.door).ask(asked, shared.now());
    match kept {
        Ok(Some((id, browser))) => {
            let mut response = go(&format!("/authorize/wait?request={id}"));
            let cookie = format!(
                "{}={browser}; Path=/; Max-Age=600; Secure; HttpOnly; SameSite=Lax",
                cookie_name(&id)
            );
            if let Ok(cookie) = HeaderValue::from_str(&cookie) {
                response.headers_mut().insert(header::SET_COOKIE, cookie);
            }
            response
        }
        Ok(None) => html(
            StatusCode::TOO_MANY_REQUESTS,
            page::problem("Too many requests are waiting. Try again in ten minutes."),
        ),
        Err(_) => html(
            StatusCode::INTERNAL_SERVER_ERROR,
            page::problem("Knode could not keep this request. Try again."),
        ),
    }
}

/// The cookie that ties a request to the browser that started it.
fn cookie_name(id: &str) -> String {
    format!("__Host-knode-{id}")
}

/// `GET /authorize/wait`: the code, until the person answers in Knode.
fn wait(shared: &Shared, site: &Site, request: &Request<Incoming>) -> Reply {
    let id = request
        .uri()
        .query()
        .and_then(fields)
        .and_then(|mut f| f.remove("request"))
        .unwrap_or_default();
    let name = cookie_name(&id);
    let browser = request
        .headers()
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(n, _)| *n == name)
        .map(|(_, v)| v.to_string());
    let view = browser.map_or(Ok(View::Gone), |browser| {
        lock(&shared.door).view(&id, &browser, &site.issuer, shared.now())
    });
    match view {
        Ok(View::Wait { code, pending }) => html(StatusCode::OK, page::waiting(&code, &pending)),
        Ok(View::Go(address)) => go(&address),
        Ok(View::Gone) => html(
            StatusCode::GONE,
            page::problem(
                "This request is over, or was started in another browser. Start again from \
                 your agent.",
            ),
        ),
        Err(_) => html(
            StatusCode::INTERNAL_SERVER_ERROR,
            page::problem("Knode could not finish this request. Start again from your agent."),
        ),
    }
}

/// `POST /register`: a program describes itself (RFC 7591).
async fn register(shared: &Arc<Shared>, request: Request<Incoming>) -> Reply {
    let bytes = match read(request, "application/json").await {
        Ok(bytes) => bytes,
        Err(reply) => return *reply,
    };
    let bad = |why: &str| oauth_error(StatusCode::BAD_REQUEST, "invalid_client_metadata", why);
    let Ok(doc) = serde_json::from_slice::<Value>(&bytes) else {
        return bad("the body is not JSON");
    };
    let app = match crate::secret::id()
        .map_err(|e| e.to_string())
        .and_then(|id| crate::clients::from_metadata(&format!("knode-{id}"), &doc))
    {
        Ok(app) => app,
        Err(why) => return bad(&why),
    };
    let now = shared.now();
    if lock(&shared.door).register(app.clone(), now).is_err() {
        return oauth_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "temporarily_unavailable",
            "Knode could not register the program",
        );
    }
    json_reply(
        StatusCode::CREATED,
        &json!({
            "client_id": app.id,
            "client_id_issued_at": now / 1000,
            "client_name": app.name,
            "redirect_uris": app.redirects,
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
            "token_endpoint_auth_method": "none",
            "scope": format!("{SCOPE} {OFFLINE}"),
        }),
    )
}

/// `POST /token`: a code or a refresh token for new tokens.
async fn token(shared: &Arc<Shared>, site: &Site, request: Request<Incoming>) -> Reply {
    let form = match form(request).await {
        Ok(form) => form,
        Err(reply) => return *reply,
    };
    let get = |name: &str| form.get(name).map(String::as_str);
    let bad = |error: &str, text: &str| oauth_error(StatusCode::BAD_REQUEST, error, text);
    let Some(client_id) = get("client_id") else {
        return bad("invalid_request", "client_id is missing");
    };
    let resource = get("resource");
    if resource.is_some_and(|r| r != site.resource) {
        return bad("invalid_target", "this server only gives access to itself");
    }
    let now = shared.now();
    let result = match get("grant_type") {
        Some("authorization_code") => {
            let (Some(code), Some(verifier)) = (get("code"), get("code_verifier")) else {
                return bad("invalid_request", "code or code_verifier is missing");
            };
            let redirect = get("redirect_uri");
            lock(&shared.door).exchange(code, client_id, redirect, verifier, resource, now)
        }
        Some("refresh_token") => {
            let Some(refresh) = get("refresh_token") else {
                return bad("invalid_request", "refresh_token is missing");
            };
            lock(&shared.door).refresh(refresh, client_id, resource, now)
        }
        _ => return bad("unsupported_grant_type", "grant_type is not supported"),
    };
    match result {
        Ok(Tokens { access, refresh }) => json_reply(
            StatusCode::OK,
            &json!({
                "access_token": access,
                "token_type": "Bearer",
                "expires_in": ACCESS_LIFE / 1000,
                "refresh_token": refresh,
                "scope": SCOPE,
            }),
        ),
        Err(Refused::Target) => bad("invalid_target", "these tokens are for another address"),
        Err(Refused::Grant) => bad("invalid_grant", "it is not valid, or not any more"),
        Err(Refused::Reused(connection)) => {
            let shared = shared.clone();
            let _ = tokio::task::spawn_blocking(move || shared.end(&connection)).await;
            bad(
                "invalid_grant",
                "it was used twice, so the connection is over",
            )
        }
        Err(Refused::Failed(_)) => oauth_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server_error",
            "Knode could not give a token",
        ),
    }
}

/// `POST /revoke`: a program gives a token back (RFC 7009). The answer never says whether it
/// was one.
async fn revoke(shared: &Arc<Shared>, request: Request<Incoming>) -> Reply {
    let form = match form(request).await {
        Ok(form) => form,
        Err(reply) => return *reply,
    };
    let Some(token) = form.get("token") else {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "token is missing",
        );
    };
    let ended = lock(&shared.door).give_back(token);
    if let Ok(Some(connection)) = ended {
        let shared = shared.clone();
        let _ = tokio::task::spawn_blocking(move || shared.end(&connection)).await;
    }
    reply(StatusCode::OK, "text/plain", "")
}

/// Refuses a request without a valid token, and says where to get one.
fn sign_in(site: &Site, tried: bool) -> Reply {
    let mut response = oauth_error(
        StatusCode::UNAUTHORIZED,
        "invalid_token",
        "sign in to use this Knode",
    );
    let error = if tried {
        "error=\"invalid_token\", "
    } else {
        ""
    };
    let value = format!(
        "Bearer {error}resource_metadata=\"{}/.well-known/oauth-protected-resource{MCP_PATH}\", \
         scope=\"{SCOPE}\"",
        site.issuer
    );
    if let Ok(value) = HeaderValue::from_str(&value) {
        response
            .headers_mut()
            .insert(header::WWW_AUTHENTICATE, value);
    }
    response
}

/// `/mcp`: the tools, for a request with a valid token. The body is not read before that.
async fn mcp(
    shared: Arc<Shared>,
    active: Arc<Active>,
    site: &Site,
    request: Request<Incoming>,
) -> Reply {
    let bearer = one(request.headers(), &header::AUTHORIZATION)
        .ok()
        .flatten()
        .and_then(|v| v.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .map(|(_, token)| token.trim().to_string());
    let tried = request.headers().contains_key(header::AUTHORIZATION);
    let Some(connection) = bearer.and_then(|t| shared.admit(&t, &site.resource)) else {
        if !lock(&shared.limits.pages).allow(&caller(request.headers()), Instant::now()) {
            return too_many();
        }
        return sign_in(site, tried);
    };
    if !lock(&shared.limits.mcp).allow(&connection.id, Instant::now()) {
        return too_many();
    }
    let each = active.of(&connection.id);
    let turn = tokio::time::timeout(Duration::from_secs(10), async {
        (
            each.acquire_owned().await,
            active.all.clone().acquire_owned().await,
        )
    });
    let Ok((Ok(_each), Ok(_all))) = turn.await else {
        return too_many();
    };
    let server = {
        let (shared, connection) = (shared.clone(), connection.clone());
        tokio::task::spawn_blocking(move || shared.server(&connection)).await
    };
    let server = match server {
        Ok(Ok(server)) => server,
        // Revoked in the meantime, or with no space left.
        _ if !shared.is_valid(&connection) => return sign_in(site, true),
        _ => {
            return oauth_error(
                StatusCode::FORBIDDEN,
                "access_denied",
                "this connection may not see any space now; the person can change that in Knode",
            );
        }
    };
    let config = StreamableHttpServerConfig::default()
        // No sessions, for any version of the protocol: every request carries its token.
        .with_legacy_session_mode(false)
        .with_json_response(true)
        .with_max_request_body_bytes(MAX_MCP_BODY)
        // Host and Origin were checked for every path before this.
        .disable_allowed_hosts();
    let service = StreamableHttpService::new(
        move || Ok(RemoteServer(server.clone())),
        Arc::new(NeverSessionManager::default()),
        config,
    );
    service.handle(request).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forms_are_read_once_and_strictly() {
        let form = fields("a=1&b=x%20y+z&c").unwrap();
        assert_eq!(form["b"], "x y z");
        assert_eq!(form["c"], "");
        assert!(fields("a=1&a=2").is_none());
        assert!(fields("a=%ff").is_none());
    }

    #[test]
    fn the_caller_is_the_address_the_nearest_proxy_saw() {
        let mut headers = HeaderMap::new();
        assert_eq!(caller(&headers), "local");
        headers.append("x-forwarded-for", "1.2.3.4, 5.6.7.8".parse().unwrap());
        assert_eq!(caller(&headers), "5.6.7.8");
        headers.append("x-forwarded-for", "2606:4700:1:2:3::1".parse().unwrap());
        assert_eq!(caller(&headers), "2606:4700:1:2");
        headers.append("x-forwarded-for", "nonsense".parse().unwrap());
        assert_eq!(caller(&headers), "local");
    }
}
