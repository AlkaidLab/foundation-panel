use axum::{
    Router,
    body::Body,
    extract::Request,
    middleware::Next,
    response::{IntoResponse, Response},
    routing::get,
};
use bytes::Bytes;
use futures_util::StreamExt;
use log::{debug, error, info, warn};
use std::net::SocketAddr;
use std::path::Path;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use tauri::{AppHandle, Manager, Runtime};
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore};
use tower_http::cors::{AllowOrigin, Any, CorsLayer};

/// 全局 Sunshine 目标 URL（动态配置）
static SUNSHINE_TARGET: LazyLock<Arc<RwLock<String>>> =
    LazyLock::new(|| Arc::new(RwLock::new(String::from("https://localhost:47990"))));

/// 面板当前语言。代理把它写进 WebUI 文档的 cookie（sunshine_panel_locale），让 GUI 内嵌页面按面板语言
/// 解析界面语言，而不是按 WebView2 的浏览器语言（部分机器上两者不一致，见 WebUI config/i18n.js 的回退链）。
static PANEL_LOCALE: LazyLock<RwLock<Option<String>>> = LazyLock::new(|| RwLock::new(None));

/// 托盘/前端语言变化的唯一入口（tray.rs）调用它，保持代理上的语言 cookie 与面板一致。
pub fn set_panel_locale(locale: &str) {
    if let Ok(mut current) = PANEL_LOCALE.write() {
        *current = Some(locale.to_string());
    }
}

fn current_panel_locale() -> Option<String> {
    PANEL_LOCALE.read().ok().and_then(|locale| locale.clone())
}

#[cfg(test)]
static TEST_REFRESH_TARGET: LazyLock<std::sync::Mutex<Option<String>>> =
    LazyLock::new(|| std::sync::Mutex::new(None));

/// 快速失败机制：记录 Sunshine 是否可用
static SUNSHINE_AVAILABLE: AtomicBool = AtomicBool::new(true);
static LAST_CHECK_TIME: AtomicU64 = AtomicU64::new(0);

/// 代理服务器实际使用的端口
static PROXY_PORT: AtomicU16 = AtomicU16::new(48081);

/// The page must not navigate to the local proxy until the listener is bound.
/// On a cold GUI start the main window and the async proxy task otherwise race.
static PROXY_READY: AtomicBool = AtomicBool::new(false);
static PROXY_START_REQUESTED: AtomicBool = AtomicBool::new(false);
static PROXY_READY_NOTIFY: LazyLock<Notify> = LazyLock::new(Notify::new);
static PROXY_REQUEST_PERMITS: LazyLock<Arc<Semaphore>> =
    LazyLock::new(|| Arc::new(Semaphore::new(MAX_CONCURRENT_PROXY_REQUESTS)));
static PROXY_PENDING_PERMITS: LazyLock<Arc<Semaphore>> =
    LazyLock::new(|| Arc::new(Semaphore::new(MAX_PENDING_PROXY_REQUESTS)));
static PROXY_HEALTH_TOKEN: LazyLock<String> = LazyLock::new(|| uuid::Uuid::new_v4().to_string());

#[cfg(test)]
static TEST_LOCAL_AUTH_TOKEN: LazyLock<Mutex<Option<String>>> = LazyLock::new(|| {
    Mutex::new(Some(
        "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_string(),
    ))
});

/// Fast-fail cooldown (s) after the host REFUSED a connection (nothing listens). Only that proves the host is away: a slow or
/// timed-out request proves nothing about the next one and never starts a cooldown (it used to, and the pairing long poll
/// ended in a timeout every few seconds, so every page request of the frame got a 503 for 3 s each time).
const FAST_FAIL_COOLDOWN_SECS: u64 = 1;

/// Default proxy timeout for ordinary pages and API calls. The host is on this computer: a request that takes longer than this is
/// a host that is busy (a VM that is starting, a stream in progress), and an error page for it is worse than waiting.
const DEFAULT_PROXY_TIMEOUT_SECS: u64 = 15;

/// Health and live-session snapshots can run encoder/session probes while the
/// host is streaming. Give those bounded routes the time they need without
/// weakening the failure budget of ordinary page requests.
const SLOW_API_PROXY_TIMEOUT_SECS: u64 = 15;

/// GET /api/doctor runs each group on the host with its own budget. The encoder group
/// allows 90 s. The proxy must outlast that budget so the page receives the host's
/// per-probe timeout instead of a transport failure, and must still end if the host
/// never answers.
const DOCTOR_PROXY_TIMEOUT_SECS: u64 = 100;

/// AI 请求会携带日志、应用列表等上下文，模型首 token 可能明显慢于普通 API。
const AI_PROXY_TIMEOUT_SECS: u64 = 120;

/// A listening loopback socket accepts at once and a missing one is refused at once, so this long a connect only costs time when the
/// host is starved (a VM that has just started): 500 ms made such a connect a failed request.
const PROXY_CONNECT_TIMEOUT_MS: u64 = 3000;

/// The read timeout of the client that carries a long poll (the pairing wait is up to 60 s plus 5 s). The client's own read
/// timeout, not the request's, ends a response that sends no bytes; the shared 5 s one ended every long poll after 5 s.
const LONG_POLL_CLIENT_TIMEOUT_SECS: u64 = 70;

/// Bound memory and active work exposed by the unauthenticated loopback proxy.
const MAX_PROXY_REQUEST_BODY_BYTES: usize = 16 * 1024 * 1024;
const MAX_PROXY_RESPONSE_BODY_BYTES: usize = 64 * 1024 * 1024;
const MAX_INJECTABLE_HTML_BYTES: usize = 8 * 1024 * 1024;
const MAX_CONCURRENT_PROXY_REQUESTS: usize = 16;
const MAX_PENDING_PROXY_REQUESTS: usize = 16;
const PROXY_ADMISSION_WAIT_SECS: u64 = 3;
const PROXY_REQUEST_BODY_TIMEOUT_SECS: u64 = 15;
const PROXY_STREAM_IDLE_TIMEOUT_SECS: u64 = 60;
const PROXY_STREAM_CHUNK_BYTES: usize = 64 * 1024;
const PROXY_HEALTH_PATH: &str = "/__foundation_proxy_health";

#[derive(serde::Serialize)]
pub struct ProxyHealthCheck {
    url: String,
    token: String,
}

struct UnboundedStreamRule {
    method: &'static str,
    path: &'static str,
    bounded_when_header_present: Option<&'static str>,
}

/// Explicit allowlist for responses that are valid unbounded streams.
///
/// Rules must use an exact method and path. Optional headers can select a
/// bounded mode on the same endpoint, as X-Log-Offset does for live log tails.
const UNBOUNDED_STREAM_RULES: &[UnboundedStreamRule] = &[UnboundedStreamRule {
    method: "GET",
    path: "/api/logs",
    bounded_when_header_present: Some("x-log-offset"),
}];

/// 代理服务器端口范围
const PROXY_PORT_START: u16 = 48081;
const PROXY_PORT_END: u16 = 48090;

/// 获取代理服务器实际使用的端口
pub fn get_proxy_port() -> u16 {
    PROXY_PORT.load(Ordering::Relaxed)
}

/// 获取代理服务器的完整 URL
pub fn get_proxy_url() -> String {
    format!("http://127.0.0.1:{}", get_proxy_port())
}

/// Tauri command: 获取代理服务器 URL
#[tauri::command]
pub fn get_proxy_url_command() -> String {
    get_proxy_url()
}

/// Return a per-process challenge used by the WebView to verify loopback routing.
#[tauri::command]
pub fn get_proxy_health_check() -> ProxyHealthCheck {
    ProxyHealthCheck {
        url: format!(
            "{}{}?token={}",
            get_proxy_url(),
            PROXY_HEALTH_PATH,
            PROXY_HEALTH_TOKEN.as_str()
        ),
        token: PROXY_HEALTH_TOKEN.as_str().to_owned(),
    }
}

/// One probe of the host behind the proxy, made by this process and not by the WebView. At a start the WebView's six connections to the proxy are taken by the pages' own first
/// requests, and a probe queued behind them looks like a silent host (the 「主机无响应」 card on a host that answers in a few milliseconds). Returns the HTTP status.
#[tauri::command]
pub async fn probe_sunshine_host(timeout_ms: Option<u64>) -> Result<u16, String> {
    let timeout = std::time::Duration::from_millis(timeout_ms.unwrap_or(2500).clamp(500, 10_000));
    wait_for_host(timeout).await
}

/// How long one answer of the host counts as "ready" for the callers that only need to know it is up (not the status).
const HOST_READY_MEMO_MS: u64 = 4000;
static HOST_READY_UNTIL_MS: AtomicU64 = AtomicU64::new(0);

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// THE host-readiness wait: asks the host for its Web UI until it answers (or `timeout` is over) and returns the HTTP status. Every consumer that contacts the host at the panel's start
/// goes through it (host_ready below): the window's probe, the DLSS NR status, the clipboard and tray event streams. It tolerates what a host that has just started does for a moment:
/// refuses the connection, has not published its credential yet, or has published it before it accepts it.
pub(crate) async fn wait_for_host(timeout: std::time::Duration) -> Result<u16, String> {
    let url = format!("{}/", get_sunshine_target().trim_end_matches('/'));
    // The readiness handshake: this one call waits for the host to be ready, up to the timeout, and answers the moment it is. A host that has just started refuses
    // the connection for a moment, and the credential it publishes (the file read for every request) is not there yet: both end within milliseconds, so the call asks again every 100 ms
    // instead of failing and leaving the window to ask again a second or more later.
    let deadline = std::time::Instant::now() + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now()).max(std::time::Duration::from_millis(300));
        match send_local_authenticated_request(
            get_http_client(),
            &url,
            &axum::http::Method::GET,
            &axum::http::HeaderMap::new(),
            &Bytes::new(),
            Some(remaining),
        )
        .await
        {
            Ok(response) => {
                // the host answers: keep its Web UI on this computer (once per address, in the background)
                tauri::async_runtime::spawn(prewarm_assets());
                mark_available();
                HOST_READY_UNTIL_MS.store(now_ms() + HOST_READY_MEMO_MS, Ordering::Relaxed);
                return Ok(response.status().as_u16());
            }
            Err(error) => {
                let text = error_chain(&*error);
                if std::time::Instant::now() + std::time::Duration::from_millis(100) >= deadline {
                    return Err(text);
                }
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
        }
    }
}

/// True once the host answers, waiting up to `max` for it; a recent answer (4 s) is not asked for again. For the code that starts with the panel and needs the host: it waits here instead of
/// failing at once and trying again at its own pace.
pub async fn host_ready(max: std::time::Duration) -> bool {
    if now_ms() < HOST_READY_UNTIL_MS.load(Ordering::Relaxed) {
        return true;
    }
    wait_for_host(max).await.is_ok()
}

/// The host refused something that says it is not ready after all (a credential it has published and not yet accepts): the next `host_ready` asks again.
pub fn host_not_ready() {
    HOST_READY_UNTIL_MS.store(0, Ordering::Relaxed);
}

async fn proxy_health_handler(request: Request) -> Response {
    let valid_token = request.uri().query().is_some_and(|query| {
        query
            .split('&')
            .any(|pair| pair.strip_prefix("token=") == Some(PROXY_HEALTH_TOKEN.as_str()))
    });

    if !valid_token {
        return axum::http::StatusCode::NOT_FOUND.into_response();
    }

    (
        [
            (axum::http::header::CACHE_CONTROL, "no-store"),
            (
                axum::http::header::CONTENT_TYPE,
                "text/plain; charset=utf-8",
            ),
        ],
        PROXY_HEALTH_TOKEN.as_str(),
    )
        .into_response()
}

/// Wait until the local proxy listener is ready before loading the main frame.
#[tauri::command]
pub async fn wait_for_proxy_ready(app: AppHandle) -> Result<String, String> {
    ensure_started(&app);
    if PROXY_READY.load(Ordering::Acquire) {
        return Ok(get_proxy_url());
    }

    let notified = PROXY_READY_NOTIFY.notified();
    if PROXY_READY.load(Ordering::Acquire) {
        return Ok(get_proxy_url());
    }

    tokio::time::timeout(std::time::Duration::from_secs(15), notified)
        .await
        .map_err(|_| "Timed out waiting for the local Sunshine proxy".to_string())?;

    if PROXY_READY.load(Ordering::Acquire) {
        Ok(get_proxy_url())
    } else {
        Err("The local Sunshine proxy stopped during startup".to_string())
    }
}

/// Start the local Web UI proxy on first use. Hidden tray-only startup does
/// not need the router, listener, or proxy HTTP clients resident in memory.
pub fn ensure_started<R: Runtime>(app: &AppHandle<R>) {
    if PROXY_READY.load(Ordering::Acquire) || PROXY_START_REQUESTED.swap(true, Ordering::AcqRel) {
        return;
    }

    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Ok(dev_target) = std::env::var("WEBUI_DEV_TARGET") {
            info!("🛠️ [开发模式] 检测到 WEBUI_DEV_TARGET 环境变量");
            info!("🎯 代理目标: {}", dev_target);
            set_sunshine_target(dev_target);
        } else {
            match crate::sunshine::get_sunshine_url().await {
                Ok(url) => {
                    info!("🎯 Sunshine URL: {}", url);
                    set_sunshine_target(url.trim_end_matches('/').to_string());
                }
                Err(e) => warn!("⚠️ 无法获取 Sunshine URL，使用默认: {}", e),
            }
        }

        if let Err(e) = start_proxy_server(&app).await {
            error!("❌ 代理服务器启动失败: {}", e);
        }
        PROXY_START_REQUESTED.store(false, Ordering::Release);
    });
}

/// 设置 Sunshine 目标 URL
pub fn set_sunshine_target(url: String) {
    if let Ok(mut target) = SUNSHINE_TARGET.write() {
        if *target != url {
            info!("🎯 代理目标已更新: {}", url);
            *target = url;
        }
    }
}

/// Dynamic Sunshine target helpers.
pub(crate) fn get_sunshine_target() -> String {
    SUNSHINE_TARGET
        .read()
        .map(|url| url.clone())
        .unwrap_or_else(|_| "https://localhost:47990".to_string())
}

async fn refresh_sunshine_target_internal() -> Result<String, String> {
    #[cfg(test)]
    if let Some(base_url) = TEST_REFRESH_TARGET.lock().unwrap().clone() {
        set_sunshine_target(base_url.clone());
        return Ok(base_url);
    }

    let url = crate::sunshine::get_sunshine_url().await?;
    let base_url = url.trim_end_matches('/').to_string();
    set_sunshine_target(base_url.clone());
    Ok(base_url)
}

/// Refresh the proxy target from the current Sunshine config.
#[tauri::command]
pub async fn refresh_sunshine_target() -> Result<String, String> {
    let base_url = refresh_sunshine_target_internal().await?;
    reset_fast_fail();
    Ok(base_url)
}

/// 注入到 Sunshine 页面的 CSS 样式（编译时从文件读取）
const INJECT_STYLES: &str = include_str!("../inject-styles.css");

/// 注入的 JavaScript 脚本（编译时从文件读取）
const INJECT_TRACES: &str = include_str!("../inject-traces.js");
const INJECT_SCRIPT: &str = include_str!("../inject-script.js");
/// Records the page's state (scroll, tabs, sections, drafts) for the window that is made again after a memory release; see inject-viewstate.js.
const INJECT_VIEWSTATE: &str = crate::view_state::SCRIPT;

/// 调皮的404页面（当Sunshine未启动时显示，编译时从文件读取）
const ERROR_404_PAGE: &str = include_str!("../error-404.html");

fn is_trusted_local_browser_url(value: &str) -> bool {
    browser_url_allowed(value, tauri::is_dev())
}

fn browser_url_allowed(value: &str, tauri_dev: bool) -> bool {
    let Ok(url) = url::Url::parse(value) else {
        return false;
    };
    match (url.scheme(), url.host_str(), url.port()) {
        ("http", Some("localhost"), Some(8080)) => tauri_dev,
        ("http", Some("127.0.0.1" | "localhost"), Some(port)) => port == get_proxy_port(),
        ("http" | "https" | "tauri", Some("tauri.localhost"), None) => true,
        ("tauri", Some("localhost"), None) => true,
        _ => false,
    }
}

fn is_mapping_management(path: &str) -> bool {
    path == "/api/v1/file-mapping/mappings" || path.starts_with("/api/v1/file-mapping/mappings/")
}

fn single_header_value<'a>(
    headers: &'a axum::http::HeaderMap,
    name: axum::http::header::HeaderName,
) -> Result<Option<&'a axum::http::HeaderValue>, ()> {
    let mut values = headers.get_all(name).iter();
    let value = values.next();
    if values.next().is_some() {
        return Err(());
    }
    Ok(value)
}

fn browser_request_source_allowed(headers: &axum::http::HeaderMap) -> bool {
    let Ok(origin) = single_header_value(headers, axum::http::header::ORIGIN) else {
        return false;
    };
    if let Some(origin) = origin {
        return origin.to_str().is_ok_and(is_trusted_local_browser_url);
    }

    let Ok(referer) = single_header_value(headers, axum::http::header::REFERER) else {
        return false;
    };
    if let Some(referer) = referer {
        return referer.to_str().is_ok_and(is_trusted_local_browser_url);
    }

    let Ok(fetch_site) = single_header_value(
        headers,
        axum::http::HeaderName::from_static("sec-fetch-site"),
    ) else {
        return false;
    };
    fetch_site.is_none_or(|value| {
        value.to_str().is_ok_and(|value| {
            value.eq_ignore_ascii_case("same-origin") || value.eq_ignore_ascii_case("none")
        })
    })
}

/// Forwarding headers (X-Forwarded-For, Forwarded, X-Real-IP) say a proxy stood between the client and
/// this proxy. The host treats a loopback request that carries one as an unknown origin: cross-site
/// denied for the API, the local token ignored. The panel vouches only for its own WebView, whose
/// requests always carry browser provenance (an Origin, a Referer or Sec-Fetch-Site, already checked
/// by the source middleware): for those the proxy sat on the loopback hop, and the headers are
/// dropped before the host sees them. A request without any of them is another local client, possibly
/// one that arrived through a reverse proxy in front of the panel; its headers are kept so the host's
/// own rule still applies to it.
fn strip_forwarding_headers_for_own_webview(headers: &mut axum::http::HeaderMap) {
    let from_own_webview = headers.contains_key(axum::http::header::ORIGIN)
        || headers.contains_key(axum::http::header::REFERER)
        || headers.contains_key("sec-fetch-site");
    if !from_own_webview {
        return;
    }
    for name in ["x-forwarded-for", "forwarded", "x-real-ip"] {
        headers.remove(name);
    }
}

fn proxy_authority_allowed(req: &Request) -> bool {
    let port = get_proxy_port();
    let allowed = |host: &str| host == format!("127.0.0.1:{port}") || host.eq_ignore_ascii_case(&format!("localhost:{port}"));
    let uri_authority = req.uri().authority();
    if uri_authority.is_some_and(|value| !allowed(value.as_str())) {
        return false;
    }
    match single_header_value(req.headers(), axum::http::header::HOST) {
        Ok(Some(value)) => value.to_str().is_ok_and(allowed),
        Ok(None) => uri_authority.is_some(),
        Err(()) => false,
    }
}

async fn browser_request_source_middleware(req: Request, next: Next) -> Response {
    if !proxy_authority_allowed(&req) || !browser_request_source_allowed(req.headers()) {
        debug!("Rejected a cross-site request to the local Sunshine proxy");
        return axum::http::StatusCode::FORBIDDEN.into_response();
    }
    next.run(req).await
}

fn local_proxy_cors_layer() -> CorsLayer {
    CorsLayer::new()
        .allow_origin(AllowOrigin::predicate(|origin, _| {
            origin.to_str().is_ok_and(is_trusted_local_browser_url)
        }))
        .allow_methods(Any)
        .allow_headers(Any)
        .expose_headers(Any)
        .allow_private_network(true)
        .max_age(std::time::Duration::from_secs(86_400))
}

fn hold_proxy_permit(response: Response, permit: OwnedSemaphorePermit) -> Response {
    hold_proxy_permit_with_timeout(
        response,
        permit,
        std::time::Duration::from_secs(PROXY_STREAM_IDLE_TIMEOUT_SECS),
    )
}

fn hold_proxy_permit_with_timeout(
    response: Response,
    permit: OwnedSemaphorePermit,
    idle_timeout: std::time::Duration,
) -> Response {
    let (parts, body) = response.into_parts();
    let (sender, receiver) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(2);
    tokio::spawn(async move {
        let _permit = permit;
        let mut source = body.into_data_stream();

        loop {
            let item = tokio::select! {
                _ = sender.closed() => break,
                result = tokio::time::timeout(idle_timeout, source.next()) => {
                    match result {
                        Ok(item) => item,
                        Err(_) => break,
                    }
                },
            };
            let Some(item) = item else {
                break;
            };
            let chunk = match item {
                Ok(chunk) => chunk,
                Err(error) => {
                    let _ = tokio::select! {
                        _ = sender.closed() => false,
                        result = tokio::time::timeout(
                            idle_timeout,
                            sender.send(Err(std::io::Error::other(error))),
                        ) => result.is_ok_and(|sent| sent.is_ok()),
                    };
                    break;
                }
            };

            let mut offset = 0;
            while offset < chunk.len() {
                let end = offset
                    .saturating_add(PROXY_STREAM_CHUNK_BYTES)
                    .min(chunk.len());
                let part = chunk.slice(offset..end);
                let sent = tokio::select! {
                    _ = sender.closed() => break,
                    result = tokio::time::timeout(idle_timeout, sender.send(Ok(part))) => {
                        result.is_ok_and(|sent| sent.is_ok())
                    },
                };
                if !sent {
                    return;
                }
                offset = end;
            }
        }
    });
    let stream = futures_util::stream::unfold(receiver, |mut receiver| async move {
        receiver.recv().await.map(|item| (item, receiver))
    });
    Response::from_parts(parts, Body::from_stream(stream))
}

async fn proxy_concurrency_middleware(req: Request, next: Next) -> Response {
    // 健康检查不访问 Sunshine，不能因日志下载占满代理槽位而误报为 TUN 拦截。
    if req.uri().path() == PROXY_HEALTH_PATH {
        return next.run(req).await;
    }

    let permit = acquire_proxy_permit_with_wait(
        PROXY_REQUEST_PERMITS.clone(),
        PROXY_PENDING_PERMITS.clone(),
        std::time::Duration::from_secs(PROXY_ADMISSION_WAIT_SECS),
    )
    .await;
    let Some(permit) = permit else {
        return proxy_limit_response(
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            "Too many concurrent proxy requests",
        );
    };
    hold_proxy_permit(next.run(req).await, permit)
}

async fn acquire_proxy_permit_with_wait(
    active: Arc<Semaphore>,
    pending: Arc<Semaphore>,
    wait_timeout: std::time::Duration,
) -> Option<OwnedSemaphorePermit> {
    if let Ok(permit) = active.clone().try_acquire_owned() {
        return Some(permit);
    }

    let _pending_permit = pending.try_acquire_owned().ok()?;
    tokio::time::timeout(wait_timeout, active.acquire_owned())
        .await
        .ok()?
        .ok()
}

/// 启动本地代理服务器
pub async fn start_proxy_server<R: Runtime>(
    handle: &AppHandle<R>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    PROXY_READY.store(false, Ordering::Release);

    let app = Router::new()
        .route(PROXY_HEALTH_PATH, get(proxy_health_handler))
        .fallback(proxy_handler)
        .layer(axum::middleware::from_fn(proxy_concurrency_middleware))
        .layer(local_proxy_cors_layer())
        .layer(axum::middleware::from_fn(browser_request_source_middleware));

    // 尝试在端口范围内找到可用端口
    let mut listener = None;
    let mut bound_port = PROXY_PORT_START;

    for port in PROXY_PORT_START..=PROXY_PORT_END {
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        match tokio::net::TcpListener::bind(addr).await {
            Ok(l) => {
                info!("✅ 代理服务器成功绑定到 http://{}", addr);
                bound_port = port;
                listener = Some(l);
                break;
            }
            Err(e) => {
                if port == PROXY_PORT_START {
                    warn!("⚠️  端口 {} 被占用，尝试其他端口...", port);
                }
                debug!("   端口 {} 不可用: {}", port, e);
            }
        }
    }

    let listener = match listener {
        Some(l) => l,
        None => {
            error!(
                "❌ 代理服务器绑定端口失败: 端口 {}-{} 均被占用",
                PROXY_PORT_START, PROXY_PORT_END
            );
            return Err(format!("无法绑定端口 {}-{}", PROXY_PORT_START, PROXY_PORT_END).into());
        }
    };

    // Only our bound proxy origin can invoke WebUI commands. Grant before
    // publishing readiness, including when the default port was occupied.
    handle.add_capability(webui_capability(bound_port))?;

    // 保存实际使用的端口
    PROXY_PORT.store(bound_port, Ordering::Relaxed);
    PROXY_READY.store(true, Ordering::Release);
    PROXY_READY_NOTIFY.notify_waiters();
    info!(
        "🚀 Sunshine 代理服务器已启动: http://127.0.0.1:{}",
        bound_port
    );
    info!("   开始监听请求...");

    let result = axum::serve(listener, app).await.map_err(|e| {
        error!("❌ 代理服务器运行失败: {}", e);
        e.into()
    });
    PROXY_READY.store(false, Ordering::Release);
    result
}

fn webui_capability(port: u16) -> tauri::ipc::CapabilityBuilder {
    let permissions: Vec<String> = serde_json::from_str(include_str!("../webui-permissions.json"))
        .expect("build-validated WebUI permissions");
    permissions.into_iter().fold(
        tauri::ipc::CapabilityBuilder::new(format!("sunshine-webui-{port}"))
            .window("main")
            .local(false)
            .remote(format!("http://127.0.0.1:{port}/*")),
        |capability, permission| capability.permission(permission),
    )
}

/// 获取当前时间戳（秒）
#[inline]
fn current_timestamp() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 检查是否应该快速失败（在冷却时间内跳过请求）
/// 返回 true 表示应该快速失败，false 表示应该尝试请求
#[inline]
fn should_fast_fail() -> bool {
    // 如果 Sunshine 标记为可用，不需要快速失败
    if SUNSHINE_AVAILABLE.load(Ordering::Relaxed) {
        return false;
    }

    // Sunshine 标记为不可用，检查是否已过冷却时间
    let last_check = LAST_CHECK_TIME.load(Ordering::Relaxed);
    let elapsed = current_timestamp().saturating_sub(last_check);

    if elapsed >= FAST_FAIL_COOLDOWN_SECS {
        // 冷却时间已过，允许重试（重置状态为可用，让请求尝试连接）
        debug!("⏰ 快速失败冷却时间已过 ({}秒)，允许重试", elapsed);
        mark_available();
        false
    } else {
        // 仍在冷却时间内，快速失败
        true
    }
}

/// 标记 Sunshine 为不可用
#[inline]
fn mark_unavailable() {
    SUNSHINE_AVAILABLE.store(false, Ordering::Relaxed);
    LAST_CHECK_TIME.store(current_timestamp(), Ordering::Relaxed);
}

/// 标记 Sunshine 为可用
#[inline]
fn mark_available() {
    SUNSHINE_AVAILABLE.store(true, Ordering::Relaxed);
}

/// 重置代理快速失败状态（窗口恢复时调用，确保首次请求不被拦截）
pub fn reset_fast_fail() {
    mark_available();
}

/// 检查是否是连接错误
fn is_connection_error(error: &str) -> bool {
    const CONNECTION_ERROR_PATTERNS: &[&str] = &[
        "connection",
        "refused",
        "timed out",
        "timeout",
        "unreachable",
        "error sending request",
        "network",
        "dns",
    ];
    let error_lower = error.to_lowercase();
    CONNECTION_ERROR_PATTERNS
        .iter()
        .any(|p| error_lower.contains(p))
}

/// The whole chain of an error (`reqwest::Error` shows only "error sending request for url" and keeps the reason, "operation timed out" or "connection refused", in its source).
fn error_chain(error: &(dyn std::error::Error + 'static)) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(inner) = source {
        text.push_str(": ");
        text.push_str(&inner.to_string());
        source = inner.source();
    }
    text
}

/// The host is not listening (refused, no route, unreachable): the one failure that proves it is away.
fn host_is_gone(error: &str) -> bool {
    let error_lower = crate::proxy_failure::without_urls(&error.to_lowercase());
    error_lower.contains("refused") || error_lower.contains("10061") || error_lower.contains("unreachable") || error_lower.contains("no route")
}

fn is_timeout_error(error: &str) -> bool {
    let error_lower = error.to_lowercase();
    error_lower.contains("timed out") || error_lower.contains("timeout")
}

fn proxy_error_kind(error: &str) -> &'static str {
    if error.contains("Connection refused") || error.contains("connection refused") {
        "连接被拒绝（后端未启动？）"
    } else if is_timeout_error(error) {
        "连接超时"
    } else if error.contains("certificate") || error.contains("ssl") || error.contains("tls") {
        "TLS/证书错误"
    } else if is_connection_error(error) {
        "连接失败"
    } else {
        "请求失败"
    }
}

/// 检查是否是 API 请求
#[inline]
fn is_api_request(path: &str) -> bool {
    path.starts_with("/api/")
}

/// 检查是否是 AI API 请求。
///
/// AI 配置和对话通常会连续触发多个请求；如果前一个普通 API 请求把
/// Sunshine 标记为不可用，不能让共享 AI 入口在冷却窗口内被直接短路。
#[inline]
fn is_ai_api_request(path: &str) -> bool {
    path.starts_with("/api/ai/")
}

/// 检查是否是外部代理请求
#[inline]
fn is_external_proxy_request(path: &str) -> bool {
    path.starts_with("/_proxy/")
}

/// 检查是否是 Steam API 请求
#[inline]
fn is_steam_api_request(path: &str) -> bool {
    path.starts_with("/steam-store/") || path.starts_with("/steamgriddb/")
}

/// 解析外部代理 URL
fn parse_external_proxy_url(path: &str, query: &str) -> Option<String> {
    use url::form_urlencoded;

    // 路径格式: /_proxy/{encoded_url}
    // 或者: /_proxy/?url={encoded_url}
    if let Some(encoded_url) = path.strip_prefix("/_proxy/") {
        if !encoded_url.is_empty() {
            // URL 编码在路径中，使用 percent_decode 解码
            return percent_decode_str(encoded_url);
        }
    }

    // 检查查询参数
    if !query.is_empty() {
        for (key, value) in form_urlencoded::parse(query.as_bytes()) {
            if key == "url" {
                return Some(value.into_owned());
            }
        }
    }

    None
}

/// 解码 URL 编码的字符串
fn percent_decode_str(s: &str) -> Option<String> {
    let mut result = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(byte) =
                u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or(""), 16)
            {
                result.push(byte);
                i += 3;
                continue;
            }
        }
        result.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(result).ok()
}

/// 创建服务不可用响应（根据请求类型返回不同格式）
fn service_unavailable_response(is_api: bool) -> Response {
    if is_api {
        // API 请求返回 JSON 格式错误
        (
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            [(
                axum::http::header::CONTENT_TYPE,
                "application/json; charset=utf-8",
            )],
            r#"{"success":false,"error":"Sunshine service is unavailable"}"#,
        )
            .into_response()
    } else {
        // 页面请求返回 HTML 错误页面
        (
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            [(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")],
            ERROR_404_PAGE,
        )
            .into_response()
    }
}

fn proxy_error_response(
    is_api: bool,
    status: axum::http::StatusCode,
    message: impl Into<String>,
    detail: Option<&str>,
) -> Response {
    let message = message.into();
    if is_api {
        let body = match detail {
            Some(detail) => serde_json::json!({
                "success": false,
                "error": message,
                "detail": detail,
            }),
            None => serde_json::json!({
                "success": false,
                "error": message,
            }),
        };
        (
            status,
            [(
                axum::http::header::CONTENT_TYPE,
                "application/json; charset=utf-8",
            )],
            body.to_string(),
        )
            .into_response()
    } else {
        (status, message).into_response()
    }
}

fn ai_proxy_error_response(error_kind: &str, error: &str) -> Response {
    let is_timeout = is_timeout_error(error);
    let status = if is_timeout {
        axum::http::StatusCode::GATEWAY_TIMEOUT
    } else {
        axum::http::StatusCode::BAD_GATEWAY
    };
    let message = if is_timeout {
        "AI 请求超时，请稍后重试或减少日志上下文".to_string()
    } else {
        format!("AI 请求代理失败：{}", error_kind)
    };

    proxy_error_response(true, status, message, Some(error))
}

/// The failure of the request that followed a failed HTTPS request (the host does not speak TLS?): kept apart so the log says the fallback was the one that failed.
#[derive(Debug)]
struct HttpFallbackFailed {
    source: Box<dyn std::error::Error + Send + Sync>,
}

impl std::fmt::Display for HttpFallbackFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HTTP fallback failed")
    }
}

impl std::error::Error for HttpFallbackFailed {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&*self.source)
    }
}

fn credential_failure_of(error: &(dyn std::error::Error + 'static)) -> Option<crate::local_credential::CredentialFailure> {
    let mut current: Option<&(dyn std::error::Error + 'static)> = Some(error);
    while let Some(error) = current {
        if let Some(credential) = error.downcast_ref::<crate::local_credential::CredentialError>() {
            return Some(credential.failure);
        }
        current = error.source();
    }
    None
}

/// A failed request as the log needs it: the whole chain as text, the cause in one word, and whether it is the failure of the HTTP fallback.
struct ProxyFailure {
    text: String,
    kind: crate::proxy_failure::ProxyFailureKind,
    http_fallback: bool,
}

impl ProxyFailure {
    fn of(error: &(dyn std::error::Error + 'static)) -> Self {
        let text = error_chain(error);
        let (mut client_timeout, mut client_connect, mut http_fallback) = (false, false, false);
        let mut current: Option<&(dyn std::error::Error + 'static)> = Some(error);
        while let Some(error) = current {
            if let Some(client) = error.downcast_ref::<reqwest::Error>() {
                client_timeout |= client.is_timeout();
                client_connect |= client.is_connect();
            }
            http_fallback |= error.downcast_ref::<HttpFallbackFailed>().is_some();
            current = error.source();
        }
        let kind = crate::proxy_failure::classify(&crate::proxy_failure::FailureFacts {
            chain: &text,
            client_timeout,
            client_connect,
            credential: credential_failure_of(error),
        });
        Self { text, kind, http_fallback }
    }
}

/// Where and since when a request ran, for the line that says why a page was answered with the offline page.
struct OfflineContext {
    target: String,
    path: String,
    started: std::time::Instant,
}

/// The one line that says why the offline page was answered (throttled to one a minute per page and cause).
fn log_offline_page(line: &crate::proxy_failure::OfflineLine<'_>) {
    use std::sync::{LazyLock, Mutex};
    static SEEN: LazyLock<Mutex<std::collections::HashMap<String, (std::time::Instant, u32)>>> =
        LazyLock::new(Default::default);
    let decision = SEEN
        .lock()
        .ok()
        .and_then(|mut seen| throttle_log(&mut seen, &line.key(), std::time::Instant::now()));
    match decision {
        Some(0) => warn!("{}", line.text()),
        Some(left_out) => warn!("{} (另有 {} 次同类未记录)", line.text(), left_out),
        None => {}
    }
}

fn answer_offline(
    is_ai_api: bool,
    is_api: bool,
    error_kind: &str,
    failure: &ProxyFailure,
    context: &OfflineContext,
) -> Response {
    // an API call gets its JSON error and the AI entry its own answer; the offline page is the answer to a page request
    if !is_api && !is_ai_api {
        log_offline_page(&crate::proxy_failure::OfflineLine {
            kind: failure.kind,
            target: &context.target,
            path: &context.path,
            elapsed_ms: Some(context.started.elapsed().as_millis() as u64),
            http_fallback: failure.http_fallback,
            since_refusal_s: None,
        });
    }
    connection_failure_response(is_ai_api, is_api, error_kind, &failure.text)
}

fn connection_failure_response(
    is_ai_api: bool,
    is_api: bool,
    error_kind: &str,
    error: &str,
) -> Response {
    if is_ai_api {
        ai_proxy_error_response(error_kind, error)
    } else {
        // only a host that refuses the connection is marked away; a timeout or a reset says nothing about the next request
        if host_is_gone(error) {
            mark_unavailable();
        }
        service_unavailable_response(is_api)
    }
}

fn proxy_limit_response(status: axum::http::StatusCode, message: &'static str) -> Response {
    let mut response = (status, message).into_response();
    let headers = response.headers_mut();
    headers.insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    response
}

async fn read_proxy_request_body(req: Request) -> Result<Bytes, Response> {
    read_proxy_request_body_with_timeout(
        req,
        std::time::Duration::from_secs(PROXY_REQUEST_BODY_TIMEOUT_SECS),
    )
    .await
}

async fn read_proxy_request_body_with_timeout(
    req: Request,
    timeout: std::time::Duration,
) -> Result<Bytes, Response> {
    match tokio::time::timeout(
        timeout,
        axum::body::to_bytes(req.into_body(), MAX_PROXY_REQUEST_BODY_BYTES),
    )
    .await
    {
        Ok(Ok(bytes)) => Ok(bytes),
        Ok(Err(_)) => Err(proxy_limit_response(
            axum::http::StatusCode::PAYLOAD_TOO_LARGE,
            "Proxy request body exceeds 16 MiB",
        )),
        Err(_) => Err(proxy_limit_response(
            axum::http::StatusCode::REQUEST_TIMEOUT,
            "Proxy request body timed out",
        )),
    }
}

fn limited_response_body(response: reqwest::Response, max_bytes: usize) -> Result<Body, String> {
    if response
        .content_length()
        .is_some_and(|size| size > max_bytes as u64)
    {
        return Err(format!("Proxy response body exceeds {max_bytes} bytes"));
    }

    let stream = response
        .bytes_stream()
        .scan((0usize, false), move |(received, stopped), item| {
            let next = if *stopped {
                None
            } else {
                match item {
                    Ok(chunk) => {
                        if (*received).saturating_add(chunk.len()) > max_bytes {
                            *stopped = true;
                            Some(Err(std::io::Error::other(format!(
                                "Proxy response body exceeds {max_bytes} bytes"
                            ))))
                        } else {
                            *received += chunk.len();
                            Some(Ok(chunk))
                        }
                    }
                    Err(error) => {
                        *stopped = true;
                        Some(Err(std::io::Error::other(error)))
                    }
                }
            };
            futures_util::future::ready(next)
        });
    Ok(Body::from_stream(stream))
}

fn streamed_response_body(
    response: reqwest::Response,
    max_bytes: Option<usize>,
) -> Result<Body, String> {
    match max_bytes {
        Some(max_bytes) => limited_response_body(response, max_bytes),
        None => Ok(Body::from_stream(
            response
                .bytes_stream()
                .map(|item| item.map_err(std::io::Error::other)),
        )),
    }
}

/// How long a long poll of the Sunshine web UI may wait: the `wait` it asks for (seconds, at most 60) and five seconds more. The pairing list is polled as
/// `/api/pairing/pending?wait=25&since=<generation>` and Sunshine holds the request until the list changes, so the plain 5 s limit of the proxy ended every
/// poll as a failure, marked the service unavailable and refreshed the target again and again.
fn long_poll_timeout(method: &axum::http::Method, url: &str) -> Option<std::time::Duration> {
    if method != axum::http::Method::GET {
        return None;
    }
    let url = url::Url::parse(url).ok()?;
    if url.path() != "/api/pairing/pending" {
        return None;
    }
    let wait = url
        .query_pairs()
        .find(|(key, _)| key == "wait")?
        .1
        .parse::<u64>()
        .ok()?;
    Some(std::time::Duration::from_secs(wait.min(60) + 5))
}

fn slow_api_timeout(method: &axum::http::Method, url: &str) -> Option<std::time::Duration> {
    if method != axum::http::Method::GET {
        return None;
    }
    let path = url::Url::parse(url).ok()?.path().to_string();
    match path.as_str() {
        "/api/doctor" => Some(std::time::Duration::from_secs(DOCTOR_PROXY_TIMEOUT_SECS)),
        "/api/runtime/sessions" => Some(std::time::Duration::from_secs(SLOW_API_PROXY_TIMEOUT_SECS)),
        _ => None,
    }
}

const ERROR_LOG_WINDOW: std::time::Duration = std::time::Duration::from_secs(60);

/// `None` when a failure of the same kind on the same path was written less than a window ago (it is counted instead); otherwise the number of
/// failures that were left out since the last line.
fn throttle_log(
    seen: &mut std::collections::HashMap<String, (std::time::Instant, u32)>,
    key: &str,
    now: std::time::Instant,
) -> Option<u32> {
    match seen.get_mut(key) {
        Some((at, left_out)) if now.duration_since(*at) < ERROR_LOG_WINDOW => {
            *left_out += 1;
            None
        }
        Some((at, left_out)) => {
            let n = *left_out;
            *at = now;
            *left_out = 0;
            Some(n)
        }
        None => {
            seen.insert(key.to_string(), (now, 0));
            Some(0)
        }
    }
}

/// A failure of the proxy is written once a minute per path and kind, with the number of those left out; a page that polls does not fill the log.
fn log_proxy_failure(path: &str, kind: &str, error: &str) {
    use std::sync::{LazyLock, Mutex};
    static SEEN: LazyLock<Mutex<std::collections::HashMap<String, (std::time::Instant, u32)>>> =
        LazyLock::new(Default::default);
    let decision = SEEN.lock().ok().and_then(|mut seen| {
        throttle_log(
            &mut seen,
            &format!("{path}|{kind}"),
            std::time::Instant::now(),
        )
    });
    if let Some(left_out) = decision {
        if left_out == 0 {
            error!("❌ 代理错误 [{}] ({}): {}", path, kind, error);
        } else {
            error!(
                "❌ 代理错误 [{}] ({}): {} (另有 {} 次同类错误未记录)",
                path, kind, error, left_out
            );
        }
    }
}

fn proxy_response_body_limit(
    url: &str,
    method: &axum::http::Method,
    headers: &axum::http::HeaderMap,
) -> Option<usize> {
    let path = url::Url::parse(url).ok().map(|url| url.path().to_string());
    let is_allowlisted_stream = path.as_deref().is_some_and(|path| {
        UNBOUNDED_STREAM_RULES.iter().any(|rule| {
            method.as_str() == rule.method
                && path == rule.path
                && !rule
                    .bounded_when_header_present
                    .is_some_and(|header| headers.contains_key(header))
        })
    });
    (!is_allowlisted_stream).then_some(MAX_PROXY_RESPONSE_BODY_BYTES)
}

async fn read_limited_response_bytes(
    mut response: reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    if response
        .content_length()
        .is_some_and(|size| size > max_bytes as u64)
    {
        return Err(format!("Proxy response body exceeds {max_bytes} bytes"));
    }

    let mut body = Vec::with_capacity(
        response
            .content_length()
            .unwrap_or_default()
            .min(max_bytes as u64) as usize,
    );
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| format!("Failed to read proxy response: {error}"))?
    {
        if body.len().saturating_add(chunk.len()) > max_bytes {
            return Err(format!("Proxy response body exceeds {max_bytes} bytes"));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// 代理处理器
async fn proxy_handler(req: Request) -> Response {
    let method = req.method().clone();
    if crate::test_isolation::active()
        && !matches!(method, axum::http::Method::GET | axum::http::Method::HEAD | axum::http::Method::OPTIONS)
    {
        return axum::http::StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let uri = req.uri().clone();
    let path = uri.path().to_string();
    let query = uri.query().unwrap_or("").to_string();
    let mut headers = req.headers().clone();

    // 检查是否是外部代理请求（用于绕过 CORS）
    if is_external_proxy_request(&path) {
        return handle_external_proxy(&path, &query, &method, &headers, req).await;
    }

    // 检查是否是 Steam API 请求（需要特殊处理）
    if is_steam_api_request(&path) {
        return handle_steam_api(&path, &query, &method, &headers, req).await;
    }

    strip_forwarding_headers_for_own_webview(&mut headers);

    // 判断是否是 API 请求
    let is_api = is_api_request(&path);
    let is_ai_api = is_ai_api_request(&path);

    // a hashed asset the host already gave once is answered from here, whatever the host is doing now
    let cacheable_asset = method == axum::http::Method::GET && is_hashed_asset(&path);
    if cacheable_asset {
        if let Some(response) = asset_cache_get(&path) {
            return response;
        }
    }

    // 构建目标 URL
    let sunshine_base = get_sunshine_target();

    let target_url = if query.is_empty() {
        format!("{}{}", sunshine_base, path)
    } else {
        format!("{}{}?{}", sunshine_base, path, query)
    };

    // Native Panel commands manage shared folders directly on the local host.
    if url::Url::parse(&target_url).is_ok_and(|target| is_mapping_management(target.path())) {
        return axum::http::StatusCode::FORBIDDEN.into_response();
    }

    let body = match read_proxy_request_body(req).await {
        Ok(bytes) => bytes,
        Err(response) => return response,
    };

    #[cfg(debug_assertions)]
    if path == "/" || path.ends_with(".html") || path.starts_with("/api/") {
        debug!("📡 代理请求: {} {}", method, path);
    }

    // the Web UI's restart or quit button: the stop that follows is asked for, the panel must not call it a crash (host_facts.rs)
    if crate::host_facts_math::is_stop_request(method.as_str(), &path) {
        crate::host_facts::expect_stop(180_000);
    }

    // 快速失败检查：在冷却时间内直接返回错误，避免大量无效请求。
    // AI 入口除外：它是用户显式触发的共享代理能力，需要真实尝试一次，
    // 否则会因为旧的全局不可用状态误报 "Sunshine service is unavailable"。
    if !is_ai_api && should_fast_fail() {
        if !is_api {
            log_offline_page(&crate::proxy_failure::OfflineLine {
                kind: crate::proxy_failure::ProxyFailureKind::FastFail,
                target: &crate::proxy_failure::origin_of(&target_url),
                path: &crate::proxy_failure::path_of(&target_url),
                elapsed_ms: None,
                http_fallback: false,
                since_refusal_s: Some(current_timestamp().saturating_sub(LAST_CHECK_TIME.load(Ordering::Relaxed))),
            });
        }
        return service_unavailable_response(is_api);
    }

    // 请求 Sunshine
    let offline = OfflineContext {
        target: crate::proxy_failure::origin_of(&target_url),
        path: crate::proxy_failure::path_of(&target_url),
        started: std::time::Instant::now(),
    };
    match fetch_and_proxy(&target_url, &method, &headers, &body, is_ai_api).await {
        Ok(response) => {
            mark_available();
            let response = if cacheable_asset && response.status() == axum::http::StatusCode::OK {
                cache_asset_response(&path, response).await
            } else {
                response
            };
            if method == axum::http::Method::POST
                && path == "/api/restart"
                && response.status().is_success()
            {
                tauri::async_runtime::spawn(async {
                    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
                    if let Err(e) = refresh_sunshine_target_internal().await {
                        warn!(
                            "Failed to refresh Sunshine target after restart request: {}",
                            e
                        );
                    }
                });
            }
            let status = response.status();
            if status.is_client_error() || status.is_server_error() {
                warn!("⚠️ 代理响应异常 [{}]: HTTP {}", path, status.as_u16());
            }
            response
        }
        Err(e) => {
            let failure = ProxyFailure::of(&*e);
            let error_str = failure.text.clone();
            let error_kind = proxy_error_kind(&error_str);
            if long_poll_timeout(&method, &target_url).is_some() && is_timeout_error(&error_str) {
                // Sunshine did not answer within the wait it was given: the page asks again; the service is not marked unavailable and the target is not refreshed
                debug!("long poll [{}] ended without an answer", path);
                return (
                    axum::http::StatusCode::GATEWAY_TIMEOUT,
                    "long poll timed out",
                )
                    .into_response();
            }
            log_proxy_failure(&path, error_kind, &error_str);

            if matches!(failure.kind, crate::proxy_failure::ProxyFailureKind::Credential(_)) {
                // The credential cannot be read: the request never reached the host, so the host is not proven away (no cooldown, no new target). The readiness handshake asks again.
                // A page request is answered with the offline page, which the panel reloads as soon as the host answers (the log line names the credential failure); an API call keeps its
                // JSON error with the detail.
                host_not_ready();
                if !is_api && !is_ai_api {
                    return answer_offline(is_ai_api, is_api, error_kind, &failure, &offline);
                }
            }

            if is_connection_error(&error_str) {
                match refresh_sunshine_target_internal().await {
                    Ok(refreshed_base) if refreshed_base != sunshine_base => {
                        let refreshed_url = if query.is_empty() {
                            format!("{}{}", refreshed_base, path)
                        } else {
                            format!("{}{}?{}", refreshed_base, path, query)
                        };

                        match fetch_and_proxy(&refreshed_url, &method, &headers, &body, is_ai_api)
                            .await
                        {
                            Ok(response) => {
                                mark_available();
                                response
                            }
                            Err(retry_err) => {
                                let retry_failure = ProxyFailure::of(&*retry_err);
                                let retry_kind = proxy_error_kind(&retry_failure.text);
                                error!(
                                    "Proxy retry failed [{}] ({}): {}",
                                    path, retry_kind, retry_failure.text
                                );
                                let retry_context = OfflineContext {
                                    target: crate::proxy_failure::origin_of(&refreshed_url),
                                    path: offline.path.clone(),
                                    started: offline.started,
                                };
                                answer_offline(is_ai_api, is_api, retry_kind, &retry_failure, &retry_context)
                            }
                        }
                    }
                    Ok(_) => answer_offline(is_ai_api, is_api, error_kind, &failure, &offline),
                    Err(refresh_err) => {
                        warn!(
                            "Failed to refresh Sunshine target after proxy error: {}",
                            refresh_err
                        );
                        answer_offline(is_ai_api, is_api, error_kind, &failure, &offline)
                    }
                }
            } else {
                proxy_error_response(
                    is_api,
                    axum::http::StatusCode::BAD_GATEWAY,
                    format!("代理错误：{}", error_kind),
                    Some(&error_str),
                )
            }
        }
    }
}

/// 处理 Steam API 请求（直接转发到 Steam API）
async fn handle_steam_api(
    path: &str,
    query: &str,
    method: &axum::http::Method,
    headers: &axum::http::HeaderMap,
    req: Request,
) -> Response {
    // 获取请求体
    let body = match read_proxy_request_body(req).await {
        Ok(bytes) => bytes,
        Err(response) => return response,
    };

    // 构建目标 URL
    let target_url = if path.starts_with("/steam-store/") {
        let api_path = path.strip_prefix("/steam-store").unwrap_or(path);
        let params = if query.is_empty() {
            "l=schinese&cc=CN"
        } else {
            query
        };
        format!("https://store.steampowered.com{}?{}", api_path, params)
    } else if path.starts_with("/steamgriddb/") {
        let api_path = path.strip_prefix("/steamgriddb").unwrap_or(path);
        format!("https://www.steamgriddb.com/api/v2{}?{}", api_path, query)
    } else {
        return (
            axum::http::StatusCode::BAD_REQUEST,
            [(
                axum::http::header::CONTENT_TYPE,
                "application/json; charset=utf-8",
            )],
            r#"{"success":false,"error":"Unknown Steam API path"}"#,
        )
            .into_response();
    };

    debug!("🎮 Steam API 代理请求: {} -> {}", path, target_url);

    // 发送请求并构建响应
    let client = get_external_http_client();
    match send_request(client, &target_url, method, headers, &body, None, None).await {
        Ok(response) => build_filtered_proxy_response(response).await,
        Err(e) => {
            error!("❌ Steam API 请求失败: {}", e);
            (
                axum::http::StatusCode::BAD_GATEWAY,
                [(
                    axum::http::header::CONTENT_TYPE,
                    "application/json; charset=utf-8",
                )],
                format!(
                    r#"{{"success":false,"error":"Steam API request failed: {}"}}"#,
                    e
                ),
            )
                .into_response()
        }
    }
}

/// The panel shows the host's pages in a frame on its own trusted local origin (loopback only, every request source-checked, the local token upstream). A frame refusal that names
/// the host's web origin (`X-Frame-Options`, a CSP `frame-ancestors`) therefore arrives in that frame as a pane the WebView refuses to draw: the sign-in page sets one, and
/// opening it from 安全与登录 blanked the whole frame. The proxy is the boundary the header stood for, so the frame guards are stripped here and the CSP keeps its other directives.
fn frame_guard_header_value(key_str: &str, value: &axum::http::HeaderValue) -> Option<axum::http::HeaderValue> {
    if key_str == "x-frame-options" {
        return None;
    }
    if key_str != "content-security-policy" {
        return Some(value.clone());
    }
    let text = value.to_str().ok()?;
    // One header value may carry several policies joined by commas; frame-ancestors is removed per policy, the rest survive.
    let kept: Vec<String> = text
        .split(',')
        .filter_map(|policy| {
            let directives: Vec<&str> = policy
                .split(';')
                .map(str::trim)
                .filter(|directive| !directive.is_empty())
                .filter(|directive| {
                    let name = directive
                        .split_once(char::is_whitespace)
                        .map_or(*directive, |(name, _)| name);
                    !name.eq_ignore_ascii_case("frame-ancestors")
                })
                .collect();
            (!directives.is_empty()).then(|| directives.join("; "))
        })
        .collect();
    if kept.is_empty() {
        return None;
    }
    axum::http::HeaderValue::from_str(&kept.join(", ")).ok()
}

/// 构建经过响应头过滤的代理响应
async fn build_filtered_proxy_response(response: reqwest::Response) -> Response {
    let status = response.status();
    let resp_headers = response.headers().clone();
    let body = match limited_response_body(response, MAX_PROXY_RESPONSE_BODY_BYTES) {
        Ok(body) => body,
        Err(error) => {
            warn!("拒绝过大的代理响应: {}", error);
            return proxy_limit_response(
                axum::http::StatusCode::BAD_GATEWAY,
                "Proxy response body exceeds 64 MiB",
            );
        }
    };
    let mut builder = axum::http::Response::builder().status(status.as_u16());

    // 复制响应头（排除 CORS、长度与传输编码）
    for (key, value) in resp_headers.iter() {
        let key_str = key.as_str().to_lowercase();
        if key_str.starts_with("access-control-") || key_str == "transfer-encoding" {
            continue;
        }
        let Some(filtered) = frame_guard_header_value(&key_str, value) else {
            continue;
        };
        builder = builder.header(key.as_str(), filtered);
    }

    builder.body(body).unwrap_or_else(|_| {
        (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            "构建响应失败",
        )
            .into_response()
    })
}

/// 处理外部代理请求（绕过 CORS 限制）
async fn handle_external_proxy(
    path: &str,
    query: &str,
    method: &axum::http::Method,
    headers: &axum::http::HeaderMap,
    req: Request,
) -> Response {
    // 解析目标 URL
    let target_url = match parse_external_proxy_url(path, query) {
        Some(url) => url,
        None => {
            return (
                axum::http::StatusCode::BAD_REQUEST,
                [(
                    axum::http::header::CONTENT_TYPE,
                    "application/json; charset=utf-8",
                )],
                r#"{"success":false,"error":"Missing or invalid URL parameter"}"#,
            )
                .into_response();
        }
    };

    // 安全检查：只允许 HTTPS 请求到白名单域名
    let allowed_domains = [
        "github.io",
        "raw.githubusercontent.com",
        "github.com",
        "api.github.com",
    ];

    let is_allowed = url::Url::parse(&target_url)
        .ok()
        .map(|u| {
            u.scheme() == "https"
                && u.host_str()
                    .map(|host| {
                        allowed_domains
                            .iter()
                            .any(|d| host == *d || host.ends_with(&format!(".{}", d)))
                    })
                    .unwrap_or(false)
        })
        .unwrap_or(false);

    if !is_allowed {
        warn!("⚠️ 外部代理请求被拒绝（域名不在白名单）: {}", target_url);
        return (
            axum::http::StatusCode::FORBIDDEN,
            [(
                axum::http::header::CONTENT_TYPE,
                "application/json; charset=utf-8",
            )],
            r#"{"success":false,"error":"Domain not allowed"}"#,
        )
            .into_response();
    }

    debug!("🌐 外部代理请求: {}", target_url);

    // 获取请求体
    let body = match read_proxy_request_body(req).await {
        Ok(bytes) => bytes,
        Err(response) => return response,
    };

    // 发送请求
    let client = get_external_http_client();
    match send_request(client, &target_url, method, headers, &body, None, None).await {
        Ok(response) => build_filtered_proxy_response(response).await,
        Err(e) => {
            error!("❌ 外部代理请求失败: {}", e);
            (
                axum::http::StatusCode::BAD_GATEWAY,
                [(
                    axum::http::header::CONTENT_TYPE,
                    "application/json; charset=utf-8",
                )],
                format!(
                    r#"{{"success":false,"error":"External request failed: {}"}}"#,
                    e
                ),
            )
                .into_response()
        }
    }
}

fn read_local_auth_token_from(path: &Path) -> Result<String, crate::local_credential::CredentialError> {
    // The host publishes this file with an explicit Windows DACL or owner-only
    // POSIX mode. Read it for each upstream request so a host restart rotates
    // the credential without retaining an old value
    // [panel-rust-read-to-string] [panel-reqwest-request-builder].
    // A refusal that comes from the host's own replace of the file is read again at once, and every other failure is named (local_credential.rs).
    crate::local_credential::read(path)
}

fn read_local_auth_token() -> Result<String, crate::local_credential::CredentialError> {
    #[cfg(test)]
    if let Some(token) = TEST_LOCAL_AUTH_TOKEN.lock().unwrap().clone() {
        return Ok(token);
    }

    read_local_auth_token_from(&crate::sunshine::config_dir().join("local-auth.token"))
}

/// 创建共享的 HTTP 客户端（连接复用，性能优化）
fn get_http_client() -> &'static reqwest::Client {
    use std::sync::OnceLock;
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| build_http_client(DEFAULT_PROXY_TIMEOUT_SECS))
}

/// AI 共享入口使用更长响应超时，避免日志诊断/对话被普通代理的 5 秒超时截断。
fn get_ai_http_client() -> &'static reqwest::Client {
    use std::sync::OnceLock;
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| build_http_client(AI_PROXY_TIMEOUT_SECS))
}

fn get_long_poll_http_client() -> &'static reqwest::Client {
    use std::sync::OnceLock;
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| build_http_client(LONG_POLL_CLIENT_TIMEOUT_SECS))
}

fn get_slow_api_http_client() -> &'static reqwest::Client {
    use std::sync::OnceLock;
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| build_http_client(SLOW_API_PROXY_TIMEOUT_SECS))
}

fn get_doctor_http_client() -> &'static reqwest::Client {
    use std::sync::OnceLock;
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    // read_timeout is taken from the client, not from RequestBuilder::timeout.
    // The doctor client therefore carries the 100 s budget on both.
    CLIENT.get_or_init(|| build_http_client(DOCTOR_PROXY_TIMEOUT_SECS))
}

fn get_streaming_http_client() -> &'static reqwest::Client {
    use std::sync::OnceLock;
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .danger_accept_invalid_certs(true)
            // Host traffic stays on this computer: an environment/system proxy in the path adds
            // forwarding headers the host treats as untrusted and can otherwise substitute its own
            // answers for the host's.
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .pool_max_idle_per_host(3)
            .connect_timeout(std::time::Duration::from_millis(PROXY_CONNECT_TIMEOUT_MS))
            .read_timeout(std::time::Duration::from_secs(
                PROXY_STREAM_IDLE_TIMEOUT_SECS,
            ))
            .build()
            .expect("Failed to create streaming HTTP client")
    })
}

fn build_http_client(timeout_secs: u64) -> reqwest::Client {
    // reqwest keeps the connect phase separate from the bounded request/read
    // budget, so a busy local host can be given more response time without
    // making a missing listener slow every ordinary request
    // [panel-reqwest-client-builder].
    // Host traffic stays on this computer: an environment proxy in the path adds forwarding headers
    // the host treats as untrusted and can otherwise substitute its own answers for the host's.
    client_builder(timeout_secs)
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .build()
        .expect("Failed to create HTTP client")
}

/// Steam and the shared external proxy leave this computer: those requests keep the user's proxy
/// configuration, which the host clients do not need.
fn get_external_http_client() -> &'static reqwest::Client {
    use std::sync::OnceLock;
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        client_builder(DEFAULT_PROXY_TIMEOUT_SECS)
            .build()
            .expect("Failed to create external HTTP client")
    })
}

fn client_builder(timeout_secs: u64) -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .danger_accept_invalid_certs(true)
        .pool_max_idle_per_host(20)
        .timeout(std::time::Duration::from_secs(timeout_secs))
        .read_timeout(std::time::Duration::from_secs(timeout_secs))
        .connect_timeout(std::time::Duration::from_millis(PROXY_CONNECT_TIMEOUT_MS))
}

/// 发送 HTTP 请求的辅助函数
async fn send_request(
    client: &reqwest::Client,
    url: &str,
    method: &axum::http::Method,
    headers: &axum::http::HeaderMap,
    body: &Bytes,
    timeout: Option<std::time::Duration>,
    local_token: Option<&str>,
) -> Result<reqwest::Response, reqwest::Error> {
    let mut req_builder = match method.as_str() {
        "GET" => client.get(url),
        "POST" => client.post(url),
        "PUT" => client.put(url),
        "DELETE" => client.delete(url),
        "PATCH" => client.patch(url),
        "HEAD" => client.head(url),
        _ => client.get(url),
    };

    // 复制请求头（排除特殊头部）。accept-encoding 也不转发：主机按它选择压缩副本，而只有 reqwest 自己声明的
    // 编码是代理一定能解码的（浏览器的列表可能带 zstd 这类代理不认的编码）；不带时 reqwest 填上它支持的列表，
    // Range 请求则不声明压缩。
    for (key, value) in headers.iter() {
        let key_str = key.as_str();
        if !matches!(
            key_str,
            "host"
                | "connection"
                | "content-length"
                | "transfer-encoding"
                | "x-sunshine-local-token"
                | "accept-encoding"
        ) {
            if let Ok(value_str) = value.to_str() {
                req_builder = req_builder.header(key_str, value_str);
            }
        }
    }
    if let Some(token) = local_token {
        req_builder = req_builder.header("X-Sunshine-Local-Token", token);
    }

    if !body.is_empty() {
        req_builder = req_builder.body(body.clone());
    }
    if let Some(timeout) = timeout {
        req_builder = req_builder.timeout(timeout);
    }

    req_builder.send().await
}

#[cfg(test)]
tokio::task_local! { static TEST_CREDENTIAL_PORT: u16; }

fn proxy_credential_port() -> Option<u16> {
    #[cfg(test)]
    if let Ok(port) = TEST_CREDENTIAL_PORT.try_with(|port| *port) { return Some(port); }
    crate::sunshine::configured_web_ui_port()
}

async fn send_local_authenticated_request(
    client: &reqwest::Client,
    url: &str,
    method: &axum::http::Method,
    headers: &axum::http::HeaderMap,
    body: &Bytes,
    timeout: Option<std::time::Duration>,
) -> Result<reqwest::Response, Box<dyn std::error::Error + Send + Sync>> {
    let target = url::Url::parse(url)?;
    let port = proxy_credential_port();
    if !crate::sunshine::is_local_host_endpoint(&target, port) {
        return Ok(send_request(client, url, method, headers, body, timeout, None).await?);
    }
    let token = read_local_auth_token()?;
    let response = send_request(client, url, method, headers, body, timeout, Some(&token)).await?;
    if response.status() != reqwest::StatusCode::UNAUTHORIZED {
        return Ok(response);
    }

    // The host rotates this credential when the active console user changes.
    // Re-read once so an in-flight request does not strand the Panel on a
    // stale value; a second 401 is returned to the normal error path.
    let refreshed = read_local_auth_token()?;
    Ok(send_request(
        client,
        url,
        method,
        headers,
        body,
        timeout,
        Some(&refreshed),
    )
    .await?)
}

#[derive(Clone, Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HostLaunchResult {
    pub status: String,
    #[allow(dead_code)] // the full host response shape, kept for the callers that follow
    pub app_id: Option<String>,
    #[allow(dead_code)]
    pub app_name: Option<String>,
    pub pid: Option<String>,
}

pub(crate) async fn launch_host_app(app_id: i32) -> Result<HostLaunchResult, String> {
    let body = Bytes::from(serde_json::json!({ "appId": app_id }).to_string());
    let mut headers = axum::http::HeaderMap::new();
    headers.insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("application/json"),
    );
    let url = format!(
        "{}/api/apps/launch",
        get_sunshine_target().trim_end_matches('/')
    );
    let response = send_local_authenticated_request(
        get_http_client(),
        &url,
        &axum::http::Method::POST,
        &headers,
        &body,
        Some(std::time::Duration::from_secs(15)),
    )
    .await
    .map_err(|error| error.to_string())?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Err("host-api-unavailable".to_string());
    }
    let status = response.status();
    let payload = response.bytes().await.map_err(|error| error.to_string())?;
    let result: HostLaunchResult = serde_json::from_slice(&payload)
        .map_err(|error| format!("Invalid host launch response (HTTP {}): {}", status, error))?;
    if !status.is_success() || result.status != "true" {
        return Err(serde_json::from_slice::<serde_json::Value>(&payload)
            .ok()
            .and_then(|value| {
                value
                    .get("error")
                    .and_then(|error| error.as_str())
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| format!("Host rejected application launch (HTTP {})", status)));
    }
    Ok(result)
}

pub(crate) async fn close_host_app() -> Result<(), String> {
    let url = format!(
        "{}/api/apps/close",
        get_sunshine_target().trim_end_matches('/')
    );
    let response = send_local_authenticated_request(
        get_http_client(),
        &url,
        &axum::http::Method::POST,
        &axum::http::HeaderMap::new(),
        &Bytes::new(),
        Some(std::time::Duration::from_secs(15)),
    )
    .await
    .map_err(|error| error.to_string())?;
    if response.status().is_success() {
        Ok(())
    } else {
        Err(format!(
            "Host app close failed (HTTP {})",
            response.status()
        ))
    }
}

/// 获取并代理内容
async fn fetch_and_proxy(
    url: &str,
    method: &axum::http::Method,
    headers: &axum::http::HeaderMap,
    body: &Bytes,
    is_ai_api: bool,
) -> Result<Response, Box<dyn std::error::Error + Send + Sync>> {
    let response_body_limit = proxy_response_body_limit(url, method, headers);
    let slow_api = slow_api_timeout(method, url);
    let client = if response_body_limit.is_none() {
        get_streaming_http_client()
    } else if is_ai_api {
        get_ai_http_client()
    } else if slow_api == Some(std::time::Duration::from_secs(DOCTOR_PROXY_TIMEOUT_SECS)) {
        get_doctor_http_client()
    } else if slow_api.is_some() {
        get_slow_api_http_client()
    } else if long_poll_timeout(method, url).is_some() {
        get_long_poll_http_client()
    } else {
        get_http_client()
    };

    // 尝试请求，HTTPS 失败时降级到 HTTP（仅限非连接错误）
    let long_poll = long_poll_timeout(method, url);
    let upstream_timeout = long_poll.or(slow_api);
    let response = match send_local_authenticated_request(
        client,
        url,
        method,
        headers,
        body,
        upstream_timeout,
    )
    .await
    {
        Ok(resp) => resp,
        // the fallback is for a host that does not speak TLS: a credential that cannot be read is not that, and the HTTP request would read the same file again
        Err(e)
            if url.starts_with("https://")
                && !is_connection_error(&e.to_string())
                && credential_failure_of(&*e).is_none() =>
        {
            let http_url = url.replace("https://", "http://");
            warn!("⚠️  HTTPS 连接失败，尝试 HTTP: {}", http_url);
            send_local_authenticated_request(
                client,
                &http_url,
                method,
                headers,
                body,
                upstream_timeout,
            )
            .await
            .map_err(|source| -> Box<dyn std::error::Error + Send + Sync> { Box::new(HttpFallbackFailed { source }) })?
        }
        Err(e) => return Err(e.into()),
    };

    let status = response.status();
    let resp_headers = response.headers().clone();
    let content_type = resp_headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("text/html");

    // 判断是否需要注入脚本
    let needs_injection = should_inject_script(url, content_type);
    let final_body = if needs_injection {
        let body_bytes = read_limited_response_bytes(response, MAX_INJECTABLE_HTML_BYTES)
            .await
            .map_err(std::io::Error::other)?;
        Body::from(inject_if_needed(body_bytes))
    } else {
        streamed_response_body(response, response_body_limit).map_err(std::io::Error::other)?
    };

    // 构建响应
    let mut res = axum::http::Response::builder().status(status.as_u16());

    for (key, value) in resp_headers.iter() {
        let key_str = key.as_str().to_lowercase();
        // 排除内容长度、传输编码、内容编码，以及需要注入时排除缓存相关头部
        if key_str.starts_with("access-control-")
            || matches!(
                key_str.as_str(),
                "content-length" | "transfer-encoding" | "content-encoding"
            )
        {
            continue;
        }
        if needs_injection
            && matches!(
                key_str.as_str(),
                "cache-control" | "etag" | "last-modified" | "expires"
            )
        {
            continue;
        }
        let Some(filtered) = frame_guard_header_value(&key_str, value) else {
            continue;
        };
        res = res.header(key, filtered);
    }

    // 需要注入脚本的页面添加无缓存头部
    if needs_injection {
        res = res.header("Cache-Control", "no-cache, no-store, must-revalidate");
        res = res.header("Pragma", "no-cache");
        res = res.header("Expires", "0");
        // 内嵌页面按面板语言解析界面语言（cookie 供 WebUI 的 i18n 回退链读取）
        if let Some(locale) = current_panel_locale() {
            res = res.header(
                axum::http::header::SET_COOKIE,
                format!("sunshine_panel_locale={locale}; Path=/; SameSite=Lax"),
            );
        }
    }

    Ok(res.body(final_body)?)
}


// ---- hashed static assets of the Web UI ------------------------------------------------------------------------------------------
// The Web UI is loaded from the host in pieces (a chunk per page and per tab). Each piece used to be fetched from the host every time, through
// a request budget of its own, so a page was as slow and as fragile as the busiest moment of the host (a VM that has just started, a stream in
// progress): the first entry of a page waited on, or failed with, a request to the host. A file whose name carries a content hash never changes:
// it is kept in memory here, told to the WebView as immutable (the WebView keeps it on disk across starts), and the whole set is fetched once in the
// background as soon as the host answers (`prewarm_assets`), so entering any page is served from this computer.
const ASSET_CACHE_MAX_BYTES: usize = 96 * 1024 * 1024;
const ASSET_CACHE_MAX_ONE_BYTES: usize = 12 * 1024 * 1024;
const PREWARM_MAX_FILES: usize = 800;

struct CachedAsset {
    content_type: String,
    body: Bytes,
}

#[derive(Default)]
struct AssetCache {
    files: std::collections::HashMap<String, CachedAsset>,
    bytes: usize,
}

static ASSET_CACHE: LazyLock<Mutex<AssetCache>> = LazyLock::new(Default::default);
static PREWARMED_TARGET: LazyLock<Mutex<String>> = LazyLock::new(Default::default);
static ASSET_NAME: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"[A-Za-z0-9_.\-]+-[A-Za-z0-9_\-]{8}\.(?:js|css)").expect("asset name pattern"));
static ASSET_PATH: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"/assets/[A-Za-z0-9_.\-/]+\.(?:js|css)").expect("asset path pattern"));

/// `/assets/<name>-<8 characters of hash>.<ext>`: a file whose content decides its name.
fn is_hashed_asset(path: &str) -> bool {
    if !path.starts_with("/assets/") || path.contains("..") {
        return false;
    }
    let file = path.rsplit('/').next().unwrap_or("");
    let Some((stem, ext)) = file.rsplit_once('.') else {
        return false;
    };
    if !matches!(ext, "js" | "css" | "woff2" | "woff" | "svg" | "png" | "webp" | "jpg" | "jpeg" | "gif") {
        return false;
    }
    let hash = stem.rsplit('-').next().unwrap_or("");
    stem.contains('-') && hash.len() >= 8 && hash.len() <= 12 && hash.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn asset_response(content_type: &str, body: Bytes) -> Response {
    axum::http::Response::builder()
        .status(axum::http::StatusCode::OK)
        .header(axum::http::header::CONTENT_TYPE, content_type)
        .header(axum::http::header::CACHE_CONTROL, "public, max-age=31536000, immutable")
        .body(Body::from(body))
        .unwrap_or_else(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

fn asset_cache_get(path: &str) -> Option<Response> {
    let cache = ASSET_CACHE.lock().ok()?;
    let asset = cache.files.get(path)?;
    Some(asset_response(&asset.content_type, asset.body.clone()))
}

fn asset_cache_put(path: &str, content_type: &str, body: Bytes) {
    if body.len() > ASSET_CACHE_MAX_ONE_BYTES {
        return;
    }
    if let Ok(mut cache) = ASSET_CACHE.lock() {
        if cache.files.contains_key(path) {
            return;
        }
        if cache.bytes + body.len() > ASSET_CACHE_MAX_BYTES {
            cache.files.clear();
            cache.bytes = 0;
        }
        cache.bytes += body.len();
        cache.files.insert(path.to_string(), CachedAsset { content_type: content_type.to_string(), body });
    }
}

/// A fetched hashed asset is kept, and answered with the immutable headers.
async fn cache_asset_response(path: &str, response: Response) -> Response {
    let (parts, body) = response.into_parts();
    match axum::body::to_bytes(body, MAX_PROXY_RESPONSE_BODY_BYTES).await {
        Ok(bytes) => {
            let content_type = parts
                .headers
                .get(axum::http::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("application/octet-stream")
                .to_string();
            asset_cache_put(path, &content_type, bytes.clone());
            asset_response(&content_type, bytes)
        }
        Err(error) => (axum::http::StatusCode::BAD_GATEWAY, format!("asset read failed: {error}")).into_response(),
    }
}

/// Fetches every hashed asset the Web UI can ask for, once per host address, in the background: the page, its scripts and styles, and the files those name
/// (the chunk of each page and tab). Quiet by design: one request at a time, the host is a program that is also streaming.
pub async fn prewarm_assets() {
    let base = get_sunshine_target().trim_end_matches('/').to_string();
    {
        let Ok(mut done) = PREWARMED_TARGET.lock() else { return };
        if *done == base {
            return;
        }
        *done = base.clone();
    }
    let get = |url: String| async move {
        let response = send_local_authenticated_request(
            get_http_client(),
            &url,
            &axum::http::Method::GET,
            &axum::http::HeaderMap::new(),
            &Bytes::new(),
            Some(std::time::Duration::from_secs(30)),
        )
        .await
        .ok()?;
        if response.status() != reqwest::StatusCode::OK {
            return None;
        }
        let content_type = response.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("application/octet-stream").to_string();
        let bytes = response.bytes().await.ok()?;
        Some((content_type, bytes))
    };
    let Some((_, page)) = get(format!("{base}/")).await else {
        if let Ok(mut done) = PREWARMED_TARGET.lock() {
            done.clear();
        }
        return;
    };
    let mut queue: std::collections::VecDeque<(String, u8)> = std::collections::VecDeque::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for found in ASSET_PATH.find_iter(&String::from_utf8_lossy(&page)) {
        if seen.insert(found.as_str().to_string()) {
            queue.push_back((found.as_str().to_string(), 0));
        }
    }
    let started = std::time::Instant::now();
    let mut fetched = 0usize;
    while let Some((path, depth)) = queue.pop_front() {
        if fetched >= PREWARM_MAX_FILES {
            break;
        }
        if !is_hashed_asset(&path) {
            continue;
        }
        let have = ASSET_CACHE.lock().map(|cache| cache.files.contains_key(&path)).unwrap_or(false);
        let Some((content_type, bytes)) = (if have { None } else { get(format!("{base}{path}")).await }) else { continue };
        fetched += 1;
        if path.ends_with(".js") || path.ends_with(".css") {
            if depth < 4 {
                let dir = path.rsplit_once('/').map(|(dir, _)| dir.to_string()).unwrap_or_default();
                for found in ASSET_NAME.find_iter(&String::from_utf8_lossy(&bytes)) {
                    let next = format!("{dir}/{}", found.as_str());
                    if seen.insert(next.clone()) {
                        queue.push_back((next, depth + 1));
                    }
                }
            }
        }
        asset_cache_put(&path, &content_type, bytes);
        tokio::time::sleep(std::time::Duration::from_millis(4)).await;
    }
    info!("Web UI assets kept: {} files in {} ms", fetched, started.elapsed().as_millis());
}

/// 判断是否应该注入脚本
fn should_inject_script(url: &str, content_type: &str) -> bool {
    if !content_type.contains("text/html") {
        return false;
    }

    let url = url.split(['?', '#']).next().unwrap_or(url);
    let path = url.rsplit('/').next().unwrap_or("");
    matches!(
        path,
        "" | "apps" | "downloads" | "config" | "password" | "pin" | "troubleshooting" | "welcome"
    ) || url.ends_with(".html")
        || url.ends_with(".htm")
}

/// 如果需要则注入脚本
fn inject_if_needed(body: Vec<u8>) -> Vec<u8> {
    match String::from_utf8(body) {
        Ok(html)
            if !html.contains("主题同步脚本已加载")
                && (html.contains("<html") || html.contains("<!DOCTYPE")) =>
        {
            inject_theme_script(html).into_bytes()
        }
        Ok(html) => html.into_bytes(),
        Err(e) => e.into_bytes(),
    }
}

/// 注入主题同步脚本到 HTML
fn inject_theme_script(html: String) -> String {
    let Some(pos) = html.find("</head>") else {
        return html;
    };

    // 根据编译配置决定是否是生产环境
    let is_production = cfg!(not(debug_assertions));
    let production_flag = if is_production {
        "window.TAURI_PRODUCTION = true;"
    } else {
        "window.TAURI_PRODUCTION = false;"
    };

    let inject_size = INJECT_STYLES.len()
        + INJECT_TRACES.len()
        + INJECT_SCRIPT.len()
        + INJECT_VIEWSTATE.len()
        + production_flag.len()
        + 150;
    let mut result = String::with_capacity(html.len() + inject_size);

    result.push_str(&html[..pos]);
    result.push_str("\n<!-- Tauri 样式优化 -->\n<style id=\"tauri-scrollbar-theme\">\n");
    result.push_str(INJECT_STYLES);
    result.push_str("\n</style>\n<!-- Tauri 功能脚本 -->\n<script>\n");
    result.push_str(production_flag);
    result.push_str("\n");
    result.push_str(INJECT_TRACES);
    result.push_str("\n");
    result.push_str(INJECT_SCRIPT);
    result.push_str("\n");
    result.push_str(INJECT_VIEWSTATE);
    result.push_str("\n</script>\n");
    result.push_str(&html[pos..]);

    result
}

#[cfg(test)]
mod tests {
    #[test]
    fn proxy_accepts_its_bound_authority_and_localhost_alias() {
        let port = super::get_proxy_port();
        for (name, accepted) in [("127.0.0.1", true), ("localhost", true), ("unrelated.invalid", false)] {
            let request = axum::http::Request::builder()
                .header("host", format!("{name}:{port}"))
                .body(axum::body::Body::empty()).unwrap();
            assert_eq!(super::proxy_authority_allowed(&request), accepted);
        }
    }

    #[test]
    fn dev_server_origin_is_only_allowed_in_tauri_dev_mode() {
        let dev_url = "http://localhost:8080";
        assert!(super::browser_url_allowed(dev_url, true));
        assert!(!super::browser_url_allowed(dev_url, false));
        assert_eq!(super::is_trusted_local_browser_url(dev_url), tauri::is_dev());
        assert!(!super::browser_url_allowed("http://localhost:8081", true));
    }

    #[test]
    fn proxy_browser_sources_are_limited_to_the_panel_and_bound_port() {
        assert!(super::is_trusted_local_browser_url(&super::get_proxy_url()));
        assert!(super::is_trusted_local_browser_url("http://tauri.localhost/index.html"));
        assert!(!super::is_trusted_local_browser_url("http://127.0.0.1:1/"));
        assert!(!super::is_trusted_local_browser_url("https://other.localhost/"));
    }

    #[test]
    fn webui_ipc_is_limited_to_the_bound_main_frame_origin_and_explicit_commands() {
        let app = tauri::test::mock_builder()
            .invoke_handler(|invoke| {
                invoke.resolver.resolve("ok");
                true
            })
            .build(tauri::generate_context!())
            .unwrap();
        app.add_capability(super::webui_capability(48090)).unwrap();
        let main = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();
        let desktop = tauri::WebviewWindowBuilder::new(&app, "desktop", Default::default())
            .build()
            .unwrap();
        let invoke =
            |window: &tauri::WebviewWindow<tauri::test::MockRuntime>, url: &str, cmd: &str| {
                tauri::test::get_ipc_response(
                    window,
                    tauri::webview::InvokeRequest {
                        cmd: cmd.into(),
                        callback: tauri::ipc::CallbackFn(0),
                        error: tauri::ipc::CallbackFn(1),
                        url: url.parse().unwrap(),
                        body: Default::default(),
                        headers: Default::default(),
                        invoke_key: tauri::test::INVOKE_KEY.into(),
                    },
                )
            };
        let origin = "http://127.0.0.1:48090/config";
        assert!(invoke(&main, origin, "get_vdd_status").is_ok());
        // what the Web UI itself invokes in the frame (src_assets/common/assets/web): each is granted to the bound origin, none by accident of a wildcard
        for web_command in [
            "check_foundation_star",
            "list_display_modes",
            "set_display_mode",
            "get_current_dpi",
            "set_desktop_dpi",
            "launch_windows_hdr_calibration",
            "set_vdd_keep_enabled",
            "set_vdd_headless_create_enabled",
        ] {
            assert!(invoke(&main, origin, web_command).is_ok(), "{web_command}");
        }
        for wrong in [
            "http://127.0.0.1:48081/config",
            "https://github.com/",
            "http://localhost:48090/config",
        ] {
            assert!(invoke(&main, wrong, "check_foundation_star").is_err());
            assert!(invoke(&main, wrong, "get_vdd_status").is_err(), "{wrong}");
        }
        for denied in [
            "launch_game",
            "install_update",
            "capture_screenshot",
            "restart_as_admin",
        ] {
            assert!(invoke(&main, origin, denied).is_err(), "{denied}");
        }
        assert!(invoke(&desktop, origin, "get_vdd_status").is_err());
        assert!(invoke(&main, "http://tauri.localhost/", "get_vdd_status").is_ok());
    }

    use super::*;
    use axum::body::Body;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    static TEST_LOCK: LazyLock<tokio::sync::Mutex<()>> =
        LazyLock::new(|| tokio::sync::Mutex::new(()));

    async fn unused_local_port() -> u16 {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        listener.local_addr().unwrap().port()
    }

    async fn spawn_one_shot_http_server(body: &'static str) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request_buf = [0_u8; 1024];
            let _ = stream.read(&mut request_buf).await;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        });

        format!("http://{}", addr)
    }

    async fn spawn_one_shot_unknown_length_server(body: &'static str) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request_buf = [0_u8; 1024];
            let _ = stream.read(&mut request_buf).await;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\n{body}"
            );
            stream.write_all(response.as_bytes()).await.unwrap();
            stream.shutdown().await.unwrap();
        });

        format!("http://{}", addr)
    }

    #[test]
    fn local_auth_token_file_requires_a_fixed_length_hex_value() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("local-auth.token");
        let valid = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        std::fs::write(&path, format!("{valid}\n")).unwrap();
        assert_eq!(read_local_auth_token_from(&path).unwrap(), valid);

        std::fs::write(&path, "not-a-token").unwrap();
        assert!(read_local_auth_token_from(&path).is_err());
    }

    #[tokio::test]
    async fn the_sign_in_pages_frame_refusal_is_stripped_from_the_proxied_answer() {
        // The host sends the sign-in page with X-Frame-Options: DENY. Inside the panel the page opens in the frame of 安全与登录: an unstripped refusal is a pane the WebView
        // refuses to draw, and the frame went blank when the page was opened (regression 2026-11-28).
        let upstream = axum::http::Response::builder()
            .status(200)
            .header("Content-Type", "text/html; charset=utf-8")
            .header("X-Frame-Options", "DENY")
            .header("Content-Security-Policy", "default-src 'self'; frame-ancestors 'none'")
            .body(Bytes::from_static(b"ok"))
            .unwrap();
        let response = build_filtered_proxy_response(reqwest::Response::from(upstream)).await;
        assert_eq!(response.status(), axum::http::StatusCode::OK);
        assert!(response.headers().get("x-frame-options").is_none());
        assert_eq!(
            response.headers()["content-security-policy"],
            "default-src 'self'"
        );
        let body = axum::body::to_bytes(response.into_body(), 1024).await.unwrap();
        assert_eq!(&body[..], b"ok");
    }

    #[test]
    fn frame_guards_are_stripped_but_other_directives_survive() {
        let deny = axum::http::HeaderValue::from_static("DENY");
        assert_eq!(frame_guard_header_value("x-frame-options", &deny), None);
        let nosniff = axum::http::HeaderValue::from_static("nosniff");
        assert_eq!(frame_guard_header_value("x-content-type-options", &nosniff), Some(nosniff));
        let csp = axum::http::HeaderValue::from_static("default-src 'self'; frame-ancestors 'none'; script-src 'self'");
        let filtered = frame_guard_header_value("content-security-policy", &csp).unwrap();
        assert_eq!(filtered, "default-src 'self'; script-src 'self'");
        let joined = axum::http::HeaderValue::from_static("frame-ancestors 'none', script-src 'none'");
        let filtered = frame_guard_header_value("content-security-policy", &joined).unwrap();
        assert_eq!(filtered, "script-src 'none'");
        let reverse = axum::http::HeaderValue::from_static("default-src 'self', frame-ancestors 'none'");
        let filtered = frame_guard_header_value("content-security-policy", &reverse).unwrap();
        assert_eq!(filtered, "default-src 'self'");
        let only = axum::http::HeaderValue::from_static("frame-ancestors 'self'");
        assert_eq!(frame_guard_header_value("content-security-policy", &only), None);
    }

    #[tokio::test]
    async fn upstream_local_token_replaces_a_forwarded_header() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (request_seen, request_received) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut chunk = [0_u8; 1024];
            loop {
                let count = stream.read(&mut chunk).await.unwrap();
                if count == 0 {
                    break;
                }
                request.extend_from_slice(&chunk[..count]);
                if request.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            let _ = request_seen.send(String::from_utf8_lossy(&request).into_owned());
            stream
                .write_all(
                    b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await
                .unwrap();
        });

        let mut headers = axum::http::HeaderMap::new();
        headers.insert(
            "X-Sunshine-Local-Token",
            axum::http::HeaderValue::from_static("attacker-value"),
        );
        let client = build_http_client(DEFAULT_PROXY_TIMEOUT_SECS);
        let response = send_request(
            &client,
            &format!("http://{address}/api/config"),
            &axum::http::Method::GET,
            &headers,
            &Bytes::new(),
            None,
            Some("expected-value"),
        )
        .await
        .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::NO_CONTENT);
        let request = request_received.await.unwrap().to_ascii_lowercase();
        assert!(request.contains("x-sunshine-local-token: expected-value"));
        assert!(!request.contains("attacker-value"));
    }

    /// A host that answers 200 and hands back the request it received.
    async fn spawn_request_capturing_host() -> (std::net::SocketAddr, tokio::sync::oneshot::Receiver<String>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (request_seen, request_received) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut chunk = [0_u8; 1024];
            loop {
                let count = stream.read(&mut chunk).await.unwrap();
                if count == 0 {
                    break;
                }
                request.extend_from_slice(&chunk[..count]);
                if request.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            let _ = request_seen.send(String::from_utf8_lossy(&request).into_owned());
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{}",
                )
                .await
                .unwrap();
        });
        (address, request_received)
    }

    #[tokio::test]
    async fn forwarding_headers_are_dropped_for_the_own_webview_before_the_host_sees_them() {
        // A proxy on the loopback hop between the WebView and the panel adds forwarding headers to the
        // WebView's own requests. The host treats a loopback request that carries one as an unknown
        // origin and ignores the local token, so the panel drops them for the requests it vouches for.
        let _guard = TEST_LOCK.lock().await;
        *TEST_LOCAL_AUTH_TOKEN.lock().unwrap() = Some("test-token".to_string());
        reset_fast_fail();
        let (address, request_received) = spawn_request_capturing_host().await;
        set_sunshine_target(format!("http://{address}"));

        let request = axum::http::Request::builder()
            .method(axum::http::Method::GET)
            .uri("/api/config")
            .header("Sec-Fetch-Site", "same-origin")
            .header("Referer", "http://127.0.0.1:48081/")
            .header("X-Forwarded-For", "192.168.1.50")
            .header("Forwarded", "for=192.168.1.50")
            .header("X-Real-IP", "192.168.1.50")
            .body(Body::empty())
            .unwrap();
        let response = TEST_CREDENTIAL_PORT.scope(address.port(), proxy_handler(request)).await;

        *TEST_LOCAL_AUTH_TOKEN.lock().unwrap() = None;
        assert!(response.status().is_success(), "status: {}", response.status());
        let request = request_received.await.unwrap().to_ascii_lowercase();
        assert!(request.contains("x-sunshine-local-token: test-token"));
        assert!(request.contains("referer: http://127.0.0.1:48081/"));
        assert!(!request.contains("x-forwarded-for"));
        assert!(!request.contains("forwarded:"));
        assert!(!request.contains("x-real-ip"));
    }

    #[tokio::test]
    async fn forwarding_headers_are_kept_for_requests_without_browser_provenance() {
        // A client that reached this proxy through a reverse proxy in front of the panel carries the
        // forwarding headers that proxy added and no browser provenance. The host must still see
        // them, so its own rule keeps withholding the local token's trust from that request.
        let _guard = TEST_LOCK.lock().await;
        *TEST_LOCAL_AUTH_TOKEN.lock().unwrap() = Some("test-token".to_string());
        reset_fast_fail();
        let (address, request_received) = spawn_request_capturing_host().await;
        set_sunshine_target(format!("http://{address}"));

        let request = axum::http::Request::builder()
            .method(axum::http::Method::GET)
            .uri("/api/config")
            .header("X-Forwarded-For", "203.0.113.7")
            .body(Body::empty())
            .unwrap();
        let response = TEST_CREDENTIAL_PORT.scope(address.port(), proxy_handler(request)).await;

        *TEST_LOCAL_AUTH_TOKEN.lock().unwrap() = None;
        assert!(response.status().is_success(), "status: {}", response.status());
        let request = request_received.await.unwrap().to_ascii_lowercase();
        assert!(request.contains("x-forwarded-for: 203.0.113.7"));
    }

    #[tokio::test]
    async fn brotli_from_the_host_is_decoded_and_the_browser_accept_encoding_is_not_forwarded() {
        // The host answers a request that accepts br with the Brotli copy of an asset. The proxy must hand the
        // WebView plain bytes (reqwest decodes them) and must ask the host only for what reqwest can decode.
        const BROTLI: &[u8] = &[
            0x8b, 0x0e, 0x80, 0x65, 0x78, 0x70, 0x6f, 0x72, 0x74, 0x20, 0x63, 0x6f, 0x6e, 0x73, 0x74, 0x20, 0x68, 0x65, 0x6c,
            0x6c, 0x6f, 0x20, 0x3d, 0x20, 0x27, 0x77, 0x6f, 0x72, 0x6c, 0x64, 0x27, 0x3b, 0x0a, 0x03,
        ];
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (request_seen, request_received) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut chunk = [0_u8; 1024];
            loop {
                let count = stream.read(&mut chunk).await.unwrap();
                if count == 0 {
                    break;
                }
                request.extend_from_slice(&chunk[..count]);
                if request.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            let _ = request_seen.send(String::from_utf8_lossy(&request).into_owned());
            let mut response = Vec::new();
            response.extend_from_slice(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/javascript\r\nContent-Encoding: br\r\nVary: Accept-Encoding\r\nContent-Length: 34\r\nConnection: close\r\n\r\n",
            );
            response.extend_from_slice(BROTLI);
            stream.write_all(&response).await.unwrap();
        });

        let mut headers = axum::http::HeaderMap::new();
        // what the WebView sends
        headers.insert(
            "Accept-Encoding",
            axum::http::HeaderValue::from_static("gzip, deflate, br, zstd"),
        );
        let client = build_http_client(DEFAULT_PROXY_TIMEOUT_SECS);
        let response = send_request(
            &client,
            &format!("http://{address}/assets/locale-zh-1a2b3c4d.js"),
            &axum::http::Method::GET,
            &headers,
            &Bytes::new(),
            None,
            None,
        )
        .await
        .unwrap();
        let request = request_received.await.unwrap().to_ascii_lowercase();
        let accept_encoding = request
            .lines()
            .find(|line| line.starts_with("accept-encoding:"))
            .unwrap_or_default()
            .to_string();
        assert!(accept_encoding.contains("br"), "the host is asked for its Brotli copy: {accept_encoding}");
        assert!(!accept_encoding.contains("zstd"), "an encoding reqwest cannot decode is never promised to the host: {accept_encoding}");
        assert!(response.headers().get(reqwest::header::CONTENT_ENCODING).is_none());
        let body = response.text().await.unwrap();
        assert_eq!(body, "export const hello = 'world';\n");
    }

    #[tokio::test]
    async fn other_loopback_port_receives_no_host_credential() {
        let (address, request_received) = spawn_request_capturing_host().await;
        let url = format!("http://{address}/api/config");
        let headers = axum::http::HeaderMap::from_iter([(axum::http::HeaderName::from_static("x-sunshine-local-token"), axum::http::HeaderValue::from_static("caller"))]);
        let response = TEST_CREDENTIAL_PORT.scope(0, send_local_authenticated_request(get_http_client(), &url, &axum::http::Method::GET, &headers, &Bytes::new(), None)).await.unwrap();
        assert!(response.status().is_success());
        assert!(!request_received.await.unwrap().to_ascii_lowercase().contains("x-sunshine-local-token"));
    }

    #[tokio::test]
    async fn web_proxy_rejects_folder_management_for_all_web_clients() {
        use axum::http::Method;

        let _guard = TEST_LOCK.lock().await;
        let (address, mut upstream) = spawn_request_capturing_host().await;
        set_sunshine_target(format!("http://{address}"));
        reset_fast_fail();
        for (method, path) in [
            (Method::GET, "/api/v1/file-mapping/mappings?list=1"),
            (Method::POST, "/api/v1/file-mapping/mappings"),
            (Method::PATCH, "/api/v1/file-mapping/mappings/example"),
            (Method::DELETE, "/api/v1/file-mapping/mappings/example"),
        ] {
            for embedded in [false, true] {
                let mut request = axum::http::Request::builder().method(method.clone()).uri(path);
                if embedded {
                    request = request
                        .header("Origin", get_proxy_url())
                        .header("x-foundation-panel-frame", PROXY_HEALTH_TOKEN.as_str());
                }
                let response = proxy_handler(request.body(Body::empty()).unwrap()).await;
                assert_eq!(response.status(), axum::http::StatusCode::FORBIDDEN);
            }
        }
        assert!(matches!(upstream.try_recv(), Err(tokio::sync::oneshot::error::TryRecvError::Empty)));
    }

    #[tokio::test]
    async fn local_request_retries_once_after_unauthorized() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            for response in [
                b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    .as_slice(),
                b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    .as_slice(),
            ] {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = [0_u8; 1024];
                let _ = stream.read(&mut request).await;
                stream.write_all(response).await.unwrap();
            }
        });

        let _guard = TEST_LOCK.lock().await;
        *TEST_LOCAL_AUTH_TOKEN.lock().unwrap() = Some("local-token".into());
        let response = TEST_CREDENTIAL_PORT.scope(address.port(), send_local_authenticated_request(
            &build_http_client(DEFAULT_PROXY_TIMEOUT_SECS),
            &format!("http://{address}/api/config"),
            &axum::http::Method::GET,
            &axum::http::HeaderMap::new(),
            &Bytes::new(),
            None,
        ))
        .await
        .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::NO_CONTENT);
    }

    #[tokio::test]
    async fn proxy_health_requires_the_current_process_challenge() {
        let check = get_proxy_health_check();
        let valid_request = axum::http::Request::builder()
            .uri(check.url)
            .body(Body::empty())
            .unwrap();
        let valid_response = proxy_health_handler(valid_request).await;
        assert_eq!(valid_response.status(), axum::http::StatusCode::OK);
        assert_eq!(
            valid_response.headers()[axum::http::header::CACHE_CONTROL],
            "no-store"
        );
        let valid_body = axum::body::to_bytes(valid_response.into_body(), usize::MAX)
            .await
            .unwrap();
        assert_eq!(valid_body.as_ref(), check.token.as_bytes());

        for uri in [PROXY_HEALTH_PATH, "/__foundation_proxy_health?token=wrong"] {
            let invalid_request = axum::http::Request::builder()
                .uri(uri)
                .body(Body::empty())
                .unwrap();
            assert_eq!(
                proxy_health_handler(invalid_request).await.status(),
                axum::http::StatusCode::NOT_FOUND
            );
        }
    }

    #[tokio::test]
    async fn proxy_rejects_oversized_request_body() {
        let request = axum::http::Request::builder()
            .method(axum::http::Method::POST)
            .uri("/api/config")
            .body(Body::from(vec![0_u8; MAX_PROXY_REQUEST_BODY_BYTES + 1]))
            .unwrap();

        let response = read_proxy_request_body(request).await.unwrap_err();
        assert_eq!(response.status(), axum::http::StatusCode::PAYLOAD_TOO_LARGE);
    }

    #[tokio::test]
    async fn proxy_permit_lives_until_response_body_is_dropped() {
        let semaphore = Arc::new(Semaphore::new(1));
        let permit = semaphore.clone().try_acquire_owned().unwrap();
        let body =
            Body::from_stream(futures_util::stream::pending::<Result<Bytes, std::io::Error>>());
        let response = hold_proxy_permit_with_timeout(
            Response::new(body),
            permit,
            std::time::Duration::from_secs(1),
        );

        assert_eq!(semaphore.available_permits(), 0);
        drop(response);
        tokio::time::timeout(std::time::Duration::from_secs(1), async {
            while semaphore.available_permits() == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(semaphore.available_permits(), 1);
    }

    #[tokio::test]
    async fn proxy_admission_waits_for_a_short_normal_burst() {
        let active = Arc::new(Semaphore::new(1));
        let pending = Arc::new(Semaphore::new(1));
        let held = active.clone().acquire_owned().await.unwrap();
        let release = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            drop(held);
        });

        let permit = acquire_proxy_permit_with_wait(
            active.clone(),
            pending.clone(),
            std::time::Duration::from_secs(1),
        )
        .await
        .expect("request should enter after the active slot is released");
        release.await.unwrap();

        assert_eq!(pending.available_permits(), 1);
        drop(permit);
        assert_eq!(active.available_permits(), 1);
    }

    #[tokio::test]
    async fn proxy_admission_rejects_when_the_wait_queue_is_full() {
        let active = Arc::new(Semaphore::new(1));
        let pending = Arc::new(Semaphore::new(1));
        let _active_permit = active.clone().acquire_owned().await.unwrap();
        let _pending_permit = pending.clone().acquire_owned().await.unwrap();

        let permit =
            acquire_proxy_permit_with_wait(active, pending, std::time::Duration::from_secs(1))
                .await;
        assert!(permit.is_none());
    }

    #[test]
    fn a_pairing_long_poll_may_wait_as_long_as_it_asks_plus_five_seconds() {
        let get = axum::http::Method::GET;
        let secs = |url: &str| long_poll_timeout(&get, url).map(|d| d.as_secs());
        assert_eq!(
            secs("https://127.0.0.1:57990/api/pairing/pending?wait=25&since=7"),
            Some(30)
        );
        assert_eq!(
            secs("https://127.0.0.1:57990/api/pairing/pending?wait=600"),
            Some(65)
        );
        assert_eq!(secs("https://127.0.0.1:57990/api/pairing/pending"), None);
        assert_eq!(secs("https://127.0.0.1:57990/api/config?wait=25"), None);
        assert_eq!(
            long_poll_timeout(
                &axum::http::Method::POST,
                "https://x/api/pairing/pending?wait=25"
            ),
            None
        );
    }

    #[test]
    fn slow_health_routes_have_a_separate_upstream_budget() {
        let get = axum::http::Method::GET;
        assert_eq!(
            slow_api_timeout(&get, "https://127.0.0.1:57990/api/doctor?only=vdd&lang=zh")
                .map(|duration| duration.as_secs()),
            Some(DOCTOR_PROXY_TIMEOUT_SECS)
        );
        assert_eq!(
            slow_api_timeout(&get, "https://127.0.0.1:57990/api/runtime/sessions")
                .map(|duration| duration.as_secs()),
            Some(SLOW_API_PROXY_TIMEOUT_SECS)
        );
        assert_eq!(
            slow_api_timeout(&get, "https://127.0.0.1:57990/api/config"),
            None
        );
        assert_eq!(
            slow_api_timeout(
                &axum::http::Method::POST,
                "https://127.0.0.1:57990/api/doctor"
            ),
            None
        );
    }

    #[test]
    fn a_failure_is_written_once_a_minute_and_the_left_out_ones_are_counted() {
        let mut seen = std::collections::HashMap::new();
        let start = std::time::Instant::now();
        assert_eq!(throttle_log(&mut seen, "a", start), Some(0));
        assert_eq!(
            throttle_log(&mut seen, "a", start + std::time::Duration::from_secs(10)),
            None
        );
        assert_eq!(
            throttle_log(&mut seen, "a", start + std::time::Duration::from_secs(20)),
            None
        );
        assert_eq!(
            throttle_log(&mut seen, "b", start + std::time::Duration::from_secs(20)),
            Some(0)
        );
        assert_eq!(
            throttle_log(&mut seen, "a", start + std::time::Duration::from_secs(61)),
            Some(2)
        );
    }

    #[tokio::test]
    async fn proxy_admission_timeout_releases_the_wait_slot() {
        let active = Arc::new(Semaphore::new(1));
        let pending = Arc::new(Semaphore::new(1));
        let _active_permit = active.clone().acquire_owned().await.unwrap();

        let permit = acquire_proxy_permit_with_wait(
            active,
            pending.clone(),
            std::time::Duration::from_millis(10),
        )
        .await;
        assert!(permit.is_none());
        assert_eq!(pending.available_permits(), 1);
    }

    #[tokio::test]
    async fn proxy_releases_permit_after_response_idle_timeout() {
        let semaphore = Arc::new(Semaphore::new(1));
        let permit = semaphore.clone().try_acquire_owned().unwrap();
        let body =
            Body::from_stream(futures_util::stream::pending::<Result<Bytes, std::io::Error>>());
        let response = hold_proxy_permit_with_timeout(
            Response::new(body),
            permit,
            std::time::Duration::from_millis(10),
        );

        tokio::time::timeout(std::time::Duration::from_secs(1), async {
            while semaphore.available_permits() == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(semaphore.available_permits(), 1);
        drop(response);
    }

    #[tokio::test]
    async fn proxy_releases_permit_when_source_errors_with_full_queue() {
        let semaphore = Arc::new(Semaphore::new(1));
        let permit = semaphore.clone().try_acquire_owned().unwrap();
        let source = futures_util::stream::iter(vec![
            Ok(Bytes::from(vec![0_u8; PROXY_STREAM_CHUNK_BYTES * 2])),
            Err(std::io::Error::other("upstream failed")),
        ]);
        let response = hold_proxy_permit_with_timeout(
            Response::new(Body::from_stream(source)),
            permit,
            std::time::Duration::from_millis(10),
        );

        tokio::time::timeout(std::time::Duration::from_secs(1), async {
            while semaphore.available_permits() == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(semaphore.available_permits(), 1);
        drop(response);
    }

    #[tokio::test]
    async fn proxy_times_out_a_stalled_request_body() {
        let body =
            Body::from_stream(futures_util::stream::pending::<Result<Bytes, std::io::Error>>());
        let request = axum::http::Request::builder()
            .method(axum::http::Method::POST)
            .uri("/api/config")
            .body(body)
            .unwrap();

        let response =
            read_proxy_request_body_with_timeout(request, std::time::Duration::from_millis(10))
                .await
                .unwrap_err();
        assert_eq!(response.status(), axum::http::StatusCode::REQUEST_TIMEOUT);
    }

    #[tokio::test]
    async fn proxy_rejects_oversized_buffered_response() {
        let url = spawn_one_shot_unknown_length_server("response-too-large").await;
        let response = reqwest::get(url).await.unwrap();

        let error = read_limited_response_bytes(response, 8).await.unwrap_err();
        assert!(error.contains("exceeds 8 bytes"));
    }

    #[tokio::test]
    async fn proxy_stops_oversized_streamed_response() {
        let url = spawn_one_shot_unknown_length_server("response-too-large").await;
        let response = reqwest::get(url).await.unwrap();
        let body = limited_response_body(response, 8).unwrap();

        assert!(axum::body::to_bytes(body, usize::MAX).await.is_err());
    }

    #[tokio::test]
    async fn full_log_download_streams_without_a_total_size_limit() {
        let url = spawn_one_shot_unknown_length_server("response-larger-than-test-limit").await;
        let response = reqwest::get(url).await.unwrap();
        let body = streamed_response_body(response, None).unwrap();
        let bytes = axum::body::to_bytes(body, usize::MAX).await.unwrap();

        assert_eq!(bytes.as_ref(), b"response-larger-than-test-limit");
    }

    #[test]
    fn only_full_log_download_bypasses_the_response_limit() {
        let empty_headers = axum::http::HeaderMap::new();
        assert_eq!(
            proxy_response_body_limit(
                "https://127.0.0.1:47990/api/logs",
                &axum::http::Method::GET,
                &empty_headers,
            ),
            None
        );

        let mut incremental_headers = axum::http::HeaderMap::new();
        incremental_headers.insert("X-Log-Offset", axum::http::HeaderValue::from_static("0"));
        assert_eq!(
            proxy_response_body_limit(
                "https://127.0.0.1:47990/api/logs",
                &axum::http::Method::GET,
                &incremental_headers,
            ),
            Some(MAX_PROXY_RESPONSE_BODY_BYTES)
        );
        assert_eq!(
            proxy_response_body_limit(
                "https://127.0.0.1:47990/api/config",
                &axum::http::Method::GET,
                &empty_headers,
            ),
            Some(MAX_PROXY_RESPONSE_BODY_BYTES)
        );
        for (method, url) in [
            (axum::http::Method::POST, "https://127.0.0.1:47990/api/logs"),
            (axum::http::Method::HEAD, "https://127.0.0.1:47990/api/logs"),
            (axum::http::Method::GET, "https://127.0.0.1:47990/api/logs/"),
        ] {
            assert_eq!(
                proxy_response_body_limit(url, &method, &empty_headers),
                Some(MAX_PROXY_RESPONSE_BODY_BYTES)
            );
        }
    }

    #[tokio::test]
    async fn proxy_retries_with_refreshed_target_when_port_changes() {
        let _guard = TEST_LOCK.lock().await;
        let marker = "proxy-refresh-target-ok";
        let old_port = unused_local_port().await;
        let new_target = spawn_one_shot_http_server(marker).await;

        set_sunshine_target(format!("http://127.0.0.1:{}", old_port));
        *TEST_REFRESH_TARGET.lock().unwrap() = Some(new_target);

        let request = axum::http::Request::builder()
            .method(axum::http::Method::GET)
            .uri("/")
            .body(Body::empty())
            .unwrap();

        let response = proxy_handler(request).await;
        let status = response.status();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let text = String::from_utf8_lossy(&body);

        *TEST_REFRESH_TARGET.lock().unwrap() = None;

        assert!(status.is_success(), "unexpected status: {status}");
        assert!(
            text.contains(marker),
            "proxy did not retry against refreshed target: {text}"
        );
    }

    #[tokio::test]
    async fn ai_api_bypasses_fast_fail_cache() {
        let _guard = TEST_LOCK.lock().await;
        let marker = "ai-fast-fail-bypass-ok";
        let new_target = spawn_one_shot_http_server(marker).await;

        set_sunshine_target(new_target);
        mark_unavailable();

        let request = axum::http::Request::builder()
            .method(axum::http::Method::GET)
            .uri("/api/ai/config")
            .body(Body::empty())
            .unwrap();

        let response = proxy_handler(request).await;
        let status = response.status();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let text = String::from_utf8_lossy(&body);

        reset_fast_fail();

        assert!(
            status.is_success(),
            "unexpected status: {status}, body: {text}"
        );
        assert!(
            text.contains(marker),
            "AI API request was short-circuited instead of proxied: {text}"
        );
    }

    #[tokio::test]
    async fn ai_api_connection_failure_does_not_mark_sunshine_unavailable() {
        let _guard = TEST_LOCK.lock().await;
        let old_port = unused_local_port().await;
        let target = format!("http://127.0.0.1:{}", old_port);

        set_sunshine_target(target.clone());
        *TEST_REFRESH_TARGET.lock().unwrap() = Some(target);
        mark_available();

        let request = axum::http::Request::builder()
            .method(axum::http::Method::GET)
            .uri("/api/ai/config")
            .body(Body::empty())
            .unwrap();

        let response = proxy_handler(request).await;
        let status = response.status();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let text = String::from_utf8_lossy(&body);

        *TEST_REFRESH_TARGET.lock().unwrap() = None;
        reset_fast_fail();

        assert_eq!(
            status,
            axum::http::StatusCode::BAD_GATEWAY,
            "unexpected status/body: {text}"
        );
        assert!(
            !text.contains("Sunshine service is unavailable"),
            "AI proxy failure should not reuse Sunshine unavailable wording: {text}"
        );
        assert!(
            SUNSHINE_AVAILABLE.load(std::sync::atomic::Ordering::Relaxed),
            "AI proxy failure should not poison the Sunshine fast-fail cache"
        );
    }
}

#[cfg(test)]
mod robustness_tests {
    use super::*;

    #[test]
    fn a_timeout_or_a_reset_never_starts_the_fast_fail_cooldown_only_a_refused_connection_does() {
        assert!(host_is_gone("error sending request: client error (Connect): tcp connect error: Connection refused (os error 10061)"));
        assert!(host_is_gone("No route to host"));
        assert!(!host_is_gone("error sending request for url (https://127.0.0.1:57990/api/pairing/pending?wait=25): operation timed out"));
        // `)` is a character of an address: the word after it is part of the address, not the cause
        assert!(!host_is_gone("error sending request for url (https://localhost:47990/config?next=x)refused): operation timed out"));
        assert!(!host_is_gone("error sending request for url (https://localhost:47990/config?next=x)10061): operation timed out"));
        assert!(!host_is_gone("connection reset by peer"));
        assert_eq!(FAST_FAIL_COOLDOWN_SECS, 1);
    }

    #[test]
    fn the_whole_error_chain_is_read_so_a_timeout_is_known_as_one() {
        #[derive(Debug)]
        struct Outer(std::io::Error);
        impl std::fmt::Display for Outer {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(f, "error sending request for url (https://127.0.0.1:57990/x)")
            }
        }
        impl std::error::Error for Outer {
            fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
                Some(&self.0)
            }
        }
        let error = Outer(std::io::Error::new(std::io::ErrorKind::TimedOut, "operation timed out"));
        assert!(!is_timeout_error(&error.to_string()), "the top message alone hides the reason");
        assert!(is_timeout_error(&error_chain(&error)));
    }

    #[test]
    fn the_long_poll_has_a_client_that_outlasts_its_wait() {
        assert!(LONG_POLL_CLIENT_TIMEOUT_SECS >= 60 + 5, "the pairing wait is up to 60 s and the proxy adds 5");
        assert!(DEFAULT_PROXY_TIMEOUT_SECS >= 15);
        assert!(PROXY_CONNECT_TIMEOUT_MS >= 2000);
    }

    #[test]
    fn only_files_named_by_their_content_are_kept() {
        assert!(is_hashed_asset("/assets/WebShell-DsnvJrX5.js"));
        assert!(is_hashed_asset("/assets/vue.esm-bundler-DrhpLnnP.js"));
        assert!(is_hashed_asset("/assets/init-CQlPeCxF.css"));
        assert!(!is_hashed_asset("/assets/css/sunshine.css"));
        assert!(!is_hashed_asset("/assets/index.js"));
        assert!(!is_hashed_asset("/api/config"));
        assert!(!is_hashed_asset("/assets/../secret-AbCdEfGh.js"));
    }

    #[test]
    fn a_kept_asset_is_answered_as_immutable() {
        asset_cache_put("/assets/Test-AbCdEfGh.js", "text/javascript", Bytes::from_static(b"export default 1"));
        let response = asset_cache_get("/assets/Test-AbCdEfGh.js").expect("kept");
        assert_eq!(response.status(), axum::http::StatusCode::OK);
        assert_eq!(
            response.headers().get(axum::http::header::CACHE_CONTROL).and_then(|v| v.to_str().ok()),
            Some("public, max-age=31536000, immutable")
        );
        assert!(asset_cache_get("/assets/Other-AbCdEfGh.js").is_none());
    }
}

#[cfg(test)]
mod offline_cause_tests {
    use super::*;
    use crate::local_credential::{CredentialError, CredentialFailure};
    use crate::proxy_failure::ProxyFailureKind;
    use tokio::io::AsyncReadExt;

    fn client() -> reqwest::Client {
        reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(5))
            .build()
            .unwrap()
    }

    #[tokio::test]
    async fn a_port_nothing_listens_at_is_a_refused_connection() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let error = client().get(format!("http://{address}/")).send().await.unwrap_err();
        let failure = ProxyFailure::of(&error);
        assert_eq!(failure.kind, ProxyFailureKind::Refused, "{}", failure.text);
        assert!(!failure.http_fallback);
        assert!(host_is_gone(&failure.text), "the refusal still starts the cooldown: {}", failure.text);
    }

    #[tokio::test]
    async fn a_host_that_accepts_and_does_not_answer_is_a_request_timeout() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut chunk = [0_u8; 256];
            while stream.read(&mut chunk).await.unwrap_or(0) > 0 {}
        });
        let error = client()
            .get(format!("http://{address}/"))
            .timeout(std::time::Duration::from_millis(300))
            .send()
            .await
            .unwrap_err();
        let failure = ProxyFailure::of(&error);
        assert_eq!(failure.kind, ProxyFailureKind::RequestTimeout, "{}", failure.text);
        assert!(!host_is_gone(&failure.text));
    }

    #[tokio::test]
    async fn a_host_that_closes_the_connection_under_the_request_is_a_reset() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut chunk = [0_u8; 256];
            let _ = stream.read(&mut chunk).await;
            drop(stream);
        });
        let error = client().get(format!("http://{address}/")).send().await.unwrap_err();
        let failure = ProxyFailure::of(&error);
        assert_eq!(failure.kind, ProxyFailureKind::Reset, "{}", failure.text);
    }

    #[tokio::test]
    async fn the_failure_of_the_http_fallback_is_marked_and_keeps_the_cause_of_the_request() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let error = client().get(format!("http://{address}/")).send().await.unwrap_err();
        let wrapped: Box<dyn std::error::Error + Send + Sync> = Box::new(HttpFallbackFailed { source: Box::new(error) });
        let failure = ProxyFailure::of(&*wrapped);
        assert!(failure.http_fallback);
        assert_eq!(failure.kind, ProxyFailureKind::Refused, "{}", failure.text);
    }

    #[test]
    fn an_unreadable_credential_is_named_through_every_wrapper_and_is_not_a_host_that_is_away() {
        let credential = CredentialError { failure: CredentialFailure::Denied, os_code: Some(5) };
        let plain: Box<dyn std::error::Error + Send + Sync> = Box::new(credential.clone());
        assert_eq!(credential_failure_of(&*plain), Some(CredentialFailure::Denied));
        let wrapped: Box<dyn std::error::Error + Send + Sync> = Box::new(HttpFallbackFailed { source: plain });
        assert_eq!(credential_failure_of(&*wrapped), Some(CredentialFailure::Denied));
        let failure = ProxyFailure::of(&*wrapped);
        assert_eq!(failure.kind, ProxyFailureKind::Credential(CredentialFailure::Denied));
        assert!(!host_is_gone(&failure.text), "no cooldown for a file that could not be read: {}", failure.text);
        assert!(!is_connection_error(&failure.text), "and it is not the connection error that refreshes the target: {}", failure.text);
        let io: Box<dyn std::error::Error + Send + Sync> = Box::new(std::io::Error::other("something else"));
        assert_eq!(credential_failure_of(&*io), None);
    }

    #[tokio::test]
    async fn a_page_request_is_answered_with_the_offline_page_and_an_api_request_with_json() {
        let credential: Box<dyn std::error::Error + Send + Sync> =
            Box::new(CredentialError { failure: CredentialFailure::Missing, os_code: Some(2) });
        let failure = ProxyFailure::of(&*credential);
        let context = OfflineContext {
            target: "https://localhost:47990".to_string(),
            path: "/config".to_string(),
            started: std::time::Instant::now(),
        };
        let page = answer_offline(false, false, "请求失败", &failure, &context);
        assert_eq!(page.status(), axum::http::StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(page.headers()[axum::http::header::CONTENT_TYPE], "text/html; charset=utf-8");
        let body = axum::body::to_bytes(page.into_body(), 4 * 1024 * 1024).await.unwrap();
        assert!(String::from_utf8_lossy(&body).contains("wait-head"), "the offline page itself");
        let api = answer_offline(false, true, "请求失败", &failure, &context);
        assert_eq!(api.status(), axum::http::StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(api.headers()[axum::http::header::CONTENT_TYPE], "application/json; charset=utf-8");
    }
}
