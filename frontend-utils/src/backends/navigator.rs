mod fetch;

use crate::backends::navigator::fetch::{Response, ResponseBody};
use crate::content::PlayingContent;
use async_channel::{Receiver, Sender, TryRecvError};
use async_io::Timer;
use futures_lite::FutureExt;
use reqwest::{Proxy, cookie, header};
use ruffle_core::backend::navigator::{
    ErrorResponse, NavigationMethod, NavigatorBackend, OwnedFuture, Request, SocketMode,
    SuccessResponse, async_return, create_fetch_error, get_encoding,
};
use ruffle_core::indexmap::IndexMap;
use ruffle_core::loader::Error;
use ruffle_core::socket::{ConnectionState, SocketAction, SocketHandle};
use std::collections::HashSet;
use std::fs::File;
use std::future::Future;
use std::io;
use std::io::ErrorKind;
use std::path::Path;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tracing::warn;
use url::{ParseError, Url};

pub trait NavigatorInterface: Clone + Send + 'static {
    fn navigate_to_website(&self, url: Url);

    fn open_file(&self, path: &Path) -> impl std::future::Future<Output = io::Result<File>> + Send;

    fn confirm_socket(
        &self,
        host: &str,
        port: u16,
    ) -> impl std::future::Future<Output = bool> + Send;
}

pub trait FutureSpawner<Err> {
    fn spawn(&self, future: OwnedFuture<(), Err>);
}

/// Implementation of `NavigatorBackend` for non-web environments that can call
/// out to a web browser.
pub struct ExternalNavigatorBackend<F: FutureSpawner<Error>, I: NavigatorInterface> {
    /// Sink for tasks sent to us through `spawn_future`.
    future_spawner: F,

    /// The url to use for all relative fetches.
    base_url: Url,

    // Client to use for network requests
    client: Option<Rc<reqwest::Client>>,

    socket_allow_patterns: Vec<SocketAllowPattern>,

    socket_mode: SocketMode,

    upgrade_to_https: bool,

    content: Rc<PlayingContent>,

    interface: I,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum SocketHostPattern {
    Exact(String),
    SubdomainSuffix(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum SocketPortPattern {
    Single(u16),
    Range(u16, u16),
    Any,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SocketAllowPattern {
    host: SocketHostPattern,
    ports: SocketPortPattern,
}

fn parse_socket_port_pattern(text: &str) -> Option<SocketPortPattern> {
    if text == "*" {
        return Some(SocketPortPattern::Any);
    }
    if let Some((start_text, end_text)) = text.split_once('-') {
        let start: u16 = start_text.parse().ok()?;
        let end: u16 = end_text.parse().ok()?;
        if start == 0 || start > end {
            return None;
        }
        return Some(SocketPortPattern::Range(start, end));
    }
    let port: u16 = text.parse().ok()?;
    if port == 0 {
        return None;
    }
    Some(SocketPortPattern::Single(port))
}

fn parse_socket_allow_pattern(entry: &str) -> Option<SocketAllowPattern> {
    let entry = entry.trim();
    if entry.is_empty() {
        return None;
    }
    let (host_part, port_part) = if let Some(rest) = entry.strip_prefix('[') {
        let close = rest.find(']')?;
        let host = &rest[..close];
        let port = rest[close + 1..].strip_prefix(':')?;
        (host, port)
    } else {
        entry.rsplit_once(':')?
    };
    let host_lower = host_part.to_ascii_lowercase();
    let host = if let Some(suffix) = host_lower.strip_prefix("*.") {
        if suffix.is_empty() || suffix.contains('*') {
            return None;
        }
        SocketHostPattern::SubdomainSuffix(suffix.to_string())
    } else {
        if host_lower.contains('*') {
            return None;
        }
        SocketHostPattern::Exact(host_lower)
    };
    let ports = parse_socket_port_pattern(port_part)?;
    Some(SocketAllowPattern { host, ports })
}

fn parse_socket_allow_patterns(entries: &HashSet<String>) -> Vec<SocketAllowPattern> {
    let mut patterns = Vec::new();
    for entry in entries {
        match parse_socket_allow_pattern(entry) {
            Some(pattern) => patterns.push(pattern),
            None => tracing::warn!(
                "Ignoring invalid socket-allow entry: {}",
                entry.split('?').next().unwrap_or("")
            ),
        }
    }
    patterns
}

fn socket_allow_matches(patterns: &[SocketAllowPattern], host: &str, port: u16) -> bool {
    let host_lower = host.to_ascii_lowercase();
    patterns.iter().any(|pattern| {
        let host_ok = match &pattern.host {
            SocketHostPattern::Exact(exact) => host_lower == *exact,
            SocketHostPattern::SubdomainSuffix(suffix) => {
                host_lower.len() > suffix.len() + 1
                    && host_lower.ends_with(suffix.as_str())
                    && host_lower.as_bytes()[host_lower.len() - suffix.len() - 1] == b'.'
            }
        };
        host_ok
            && match pattern.ports {
                SocketPortPattern::Any => true,
                SocketPortPattern::Single(single) => port == single,
                SocketPortPattern::Range(start, end) => port >= start && port <= end,
            }
    })
}
/// Whether a single cookie string carries `Set-Cookie` attribute keywords.
fn looks_like_set_cookie(value: &str) -> bool {
    const SET_COOKIE_ATTRIBUTES: [&str; 7] = [
        "path=",
        "domain=",
        "expires=",
        "max-age=",
        "httponly",
        "secure",
        "samesite=",
    ];
    let lower = value.to_ascii_lowercase();
    SET_COOKIE_ATTRIBUTES
        .iter()
        .any(|attribute| lower.contains(attribute))
}

/// The origin root URL (`<scheme>://<host>[:port]/`) used as an anchor.
/// Cookies anchored here get the RFC 6265 default path `/` instead of
/// being confined to the directory of the movie or base URL.
fn origin_root_url(url: &Url) -> Url {
    Url::parse(&format!("{}/", url.origin().ascii_serialization())).unwrap_or_else(|_| url.clone())
}

/// Strip an optional leading `Set-Cookie:` header prefix (case-insensitive).
fn strip_set_cookie_prefix(line: &str) -> &str {
    const PREFIX: &str = "set-cookie:";
    if line.len() >= PREFIX.len() && line[..PREFIX.len()].eq_ignore_ascii_case(PREFIX) {
        line[PREFIX.len()..].trim_start()
    } else {
        line
    }
}

/// Extract the `Domain` attribute (if any) from a Set-Cookie line and
/// build an anchor URL on that domain itself. Anchoring on the domain
/// makes the cookie store accept the cookie and later send it to hosts
/// matching the domain (the domain and its subdomains for a parent
/// domain, only the exact host for a subdomain). The anchor is https
/// when the cookie is `Secure` or the base URL is https, http otherwise.
fn set_cookie_domain_anchor(line: &str, url: &Url) -> Option<Url> {
    let mut domain = None;
    let mut secure = false;
    for attribute in line.split(';').skip(1) {
        let attribute = attribute.trim();
        if attribute.eq_ignore_ascii_case("secure") {
            secure = true;
        } else if let Some((name, value)) = attribute.split_once('=') {
            if name.trim().eq_ignore_ascii_case("domain") {
                domain = Some(value.trim().trim_start_matches('.').trim().to_owned());
            }
        }
    }
    let domain = domain.filter(|domain| !domain.is_empty())?;
    let scheme = if secure || url.scheme() == "https" {
        "https"
    } else {
        "http"
    };
    Url::parse(&format!("{scheme}://{domain}/")).ok()
}

/// Add one `Set-Cookie` line to the jar, anchored at its `Domain` when
/// present and at the origin root otherwise.
fn add_set_cookie_line(jar: &cookie::Jar, line: &str, url: &Url, origin_root: &Url) -> bool {
    if !cookie_candidate_accepted(line) {
        return false;
    }
    let anchor = set_cookie_domain_anchor(line, url).unwrap_or_else(|| origin_root.clone());
    jar.add_cookie_str(line, &anchor);
    true
}

/// Whether a single cookie candidate passes the cookie parser's only
/// rejection rules (a present name=value pair with a non-empty name;
/// see the cookie crate's parse errors MissingPair/EmptyName). Attribute
/// problems are ignored by the parser, never fatal.
fn cookie_candidate_accepted(candidate: &str) -> bool {
    let first = candidate.split(';').next().unwrap_or("");
    match first.split_once('=') {
        Some((name, _value)) => !name.trim().is_empty(),
        None => false,
    }
}

/// Format a URL for diagnostic logs with all credential-bearing and
/// request-specific parts removed: scheme, host, and path only. This
/// strips userinfo, query string, and fragment by construction.
fn sanitize_url_for_log(url: &Url) -> String {
    format!(
        "{}://{}{}",
        url.scheme(),
        url.host_str().unwrap_or(""),
        url.path()
    )
}

/// Whether verbose HTTP diagnostics are enabled via RUFFLE_LOG_HTTP
/// (accepts 1 or true, case-insensitive, surrounding space ignored).
fn http_log_enabled() -> bool {
    match std::env::var("RUFFLE_LOG_HTTP") {
        Ok(value) => {
            let value = value.trim();
            value.eq_ignore_ascii_case("1") || value.eq_ignore_ascii_case("true")
        }
        Err(_) => false,
    }
}

/// Add a host-supplied cookie value to a cookie jar. Never logs the value.
///
/// Supported forms:
/// - Multi-line: one `Set-Cookie` string per line (optional `Set-Cookie:`
///   prefix). Each line keeps its `Domain`/`Path`/`Secure` semantics.
/// - Single `Set-Cookie` string: same per-line handling.
/// - Bare `Cookie` header (`a=1; b=2`): each pair is anchored at the
///   origin root so it is sent on the whole origin, at any path.
///
/// `Jar::add_cookie_str` parses exactly one `Set-Cookie` string, so a
/// multi-pair header fed to it wholesale would keep only the first pair.
/// Returns (loaded, skipped) counts: candidates submitted to the jar
/// after passing the parser's acceptance rules, and candidates rejected
/// outright. Counts only - never the cookie material itself.
fn add_cookie_header_to_jar(jar: &cookie::Jar, value: &str, url: &Url) -> (usize, usize) {
    let origin_root = origin_root_url(url);
    let mut loaded = 0usize;
    let mut skipped = 0usize;
    if value.contains('\n') || value.contains('\r') {
        for line in value.lines() {
            let line = strip_set_cookie_prefix(line.trim());
            if !line.is_empty() {
                if add_set_cookie_line(jar, line, url, &origin_root) {
                    loaded += 1;
                } else {
                    skipped += 1;
                }
            }
        }
        return (loaded, skipped);
    }
    let value = value.trim();
    if value.is_empty() {
        return (loaded, skipped);
    }
    if looks_like_set_cookie(value) {
        if add_set_cookie_line(jar, value, url, &origin_root) {
            loaded += 1;
        } else {
            skipped += 1;
        }
    } else {
        for segment in value.split(';').map(str::trim).filter(|s| !s.is_empty()) {
            if cookie_candidate_accepted(segment) {
                jar.add_cookie_str(segment, &origin_root);
                loaded += 1;
            } else {
                skipped += 1;
            }
        }
    }
    (loaded, skipped)
}

impl<F: FutureSpawner<Error>, I: NavigatorInterface> ExternalNavigatorBackend<F, I> {
    /// Construct a navigator backend with fetch and async capability.
    #[expect(clippy::too_many_arguments)]
    pub fn new(
        mut base_url: Url,
        referer: Option<Url>,
        cookie: Option<String>,
        user_agent: Option<String>,
        future_spawner: F,
        proxy: Option<Url>,
        upgrade_to_https: bool,
        socket_allowed: HashSet<String>,
        socket_mode: SocketMode,
        content: Rc<PlayingContent>,
        interface: I,
    ) -> Self {
        let user_agent = user_agent
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| {
                concat!("Ruffle/", env!("CARGO_PKG_VERSION"), " (https://ruffle.rs)").to_owned()
            });
        let mut builder = reqwest::ClientBuilder::new()
            .cookie_store(true)
            .user_agent(user_agent);

        if let Some(referer) = referer {
            let mut headers = header::HeaderMap::new();
            headers.insert(header::REFERER, referer.to_string().parse().unwrap());
            builder = builder.default_headers(headers);
        }

        if let Some(cookie) = cookie {
            let cookie_jar = cookie::Jar::default();
            let (loaded, skipped) = add_cookie_header_to_jar(&cookie_jar, &cookie, &base_url);
            tracing::info!("Loaded {loaded} host cookie(s) into navigator jar (skipped={skipped})");
            let cookie_store = std::sync::Arc::new(cookie_jar);
            builder = builder.cookie_provider(cookie_store)
        }

        if let Some(proxy) = proxy {
            match Proxy::all(proxy.clone()) {
                Ok(proxy) => {
                    builder = builder.proxy(proxy);
                }
                Err(e) => {
                    tracing::error!("Couldn't configure proxy {proxy}: {e}")
                }
            }
        }

        let client = builder.build().ok().map(Rc::new);

        // Force replace the last segment with empty. //

        if let Ok(mut base_url) = base_url.path_segments_mut() {
            base_url.pop().pop_if_empty().push("");
        }

        Self {
            future_spawner,
            client,
            base_url,
            upgrade_to_https,
            socket_allow_patterns: parse_socket_allow_patterns(&socket_allowed),
            socket_mode,
            content,
            interface,
        }
    }
}

impl<F: FutureSpawner<Error> + 'static, I: NavigatorInterface> NavigatorBackend
    for ExternalNavigatorBackend<F, I>
{
    fn navigate_to_url(
        &self,
        url: &str,
        _target: &str,
        vars_method: Option<(NavigationMethod, IndexMap<String, String>)>,
    ) {
        //TODO: Should we return a result for failed opens? Does Flash care?

        //NOTE: Flash desktop players / projectors ignore the window parameter,
        //      unless it's a `_layer`, and we shouldn't handle that anyway.
        let mut parsed_url = match self.resolve_url(url) {
            Ok(parsed_url) => parsed_url,
            Err(e) => {
                tracing::error!(
                    "Could not parse URL because of {}, the corrupt URL was: {}",
                    e,
                    url
                );
                return;
            }
        };

        let modified_url = match vars_method {
            Some((_, query_pairs)) if !query_pairs.is_empty() => {
                {
                    //lifetime limiter because we don't have NLL yet
                    let mut modifier = parsed_url.query_pairs_mut();

                    for (k, v) in query_pairs.iter() {
                        modifier.append_pair(k, v);
                    }
                }

                parsed_url
            }
            _ => parsed_url,
        };

        if modified_url.scheme() == "javascript" {
            tracing::warn!(
                "SWF tried to run a script on desktop, but javascript calls are not allowed"
            );
            return;
        }

        self.interface.navigate_to_website(modified_url);
    }

    fn fetch(&self, request: Request) -> OwnedFuture<Box<dyn SuccessResponse>, ErrorResponse> {
        // TODO: honor sandbox type (local-with-filesystem, local-with-network, remote, ...)
        let mut processed_url = match self.resolve_url(request.url()) {
            Ok(url) => url,
            Err(e) => {
                return async_return(Err(create_fetch_error(request.url(), e)));
            }
        };

        let client = self.client.clone();
        let method_label = match request.method() {
            NavigationMethod::Get => "GET",
            NavigationMethod::Post => "POST",
        };
        let sanitized_url = sanitize_url_for_log(&processed_url);

        match processed_url.scheme() {
            "file" => {
                let content = self.content.clone();
                let interface = self.interface.clone();
                Box::pin(async move {
                    // We send the original url (including query parameters)
                    // back to ruffle_core in the `Response`
                    let response_url = processed_url.clone();
                    // Flash supports query parameters with local urls.
                    // SwfMovie takes care of exposing those to ActionScript -
                    // when we actually load a filesystem url, strip them out.
                    processed_url.set_query(None);

                    let contents = content.get_local_file(&processed_url, interface).await;

                    let response: Box<dyn SuccessResponse> = Box::new(Response {
                        url: response_url.to_string(),
                        response_body: ResponseBody::File(contents),
                        text_encoding: None,
                        status: 0,
                        redirected: false,
                    });

                    Ok(response)
                })
            }
            _ => Box::pin(async move {
                let client = client.ok_or_else(|| ErrorResponse {
                    url: processed_url.to_string(),
                    error: Error::FetchError("Network unavailable".to_string()),
                })?;

                let mut request_builder = match request.method() {
                    NavigationMethod::Get => client.get(processed_url.clone()),
                    NavigationMethod::Post => client.post(processed_url.clone()),
                };
                let (body_data, mime) = request.body().clone().unwrap_or_default();
                for (name, val) in request.headers().iter() {
                    request_builder = request_builder.header(name, val);
                }
                if !mime.is_empty() {
                    request_builder = request_builder.header("Content-Type", &mime);
                }

                request_builder = request_builder.body(body_data);

                let response = spawn_tokio(request_builder.send()).await.map_err(|e| {
                    let inner = if e.is_connect() {
                        Error::InvalidDomain(processed_url.to_string())
                    } else {
                        Error::FetchError(e.to_string())
                    };
                    // Sanitized diagnostics only: never the raw reqwest
                    // error, whose Display may embed the full URL.
                    let err_kind = if e.is_connect() {
                        "connect"
                    } else if e.is_timeout() {
                        "timeout"
                    } else if e.is_redirect() {
                        "redirect"
                    } else if e.is_body() {
                        "body"
                    } else if e.is_decode() {
                        "decode"
                    } else {
                        "request"
                    };
                    tracing::warn!(
                        "HTTP fetch failed: method={method_label} url={sanitized_url} err={err_kind}"
                    );
                    ErrorResponse {
                        url: processed_url.to_string(),
                        error: inner,
                    }
                })?;

                let url = response.url().to_string();
                let text_encoding = response
                    .headers()
                    .get("Content-Type")
                    .and_then(|content_type| content_type.to_str().ok())
                    .and_then(get_encoding);
                let status = response.status().as_u16();
                let redirected = *response.url() != processed_url;
                if !response.status().is_success() {
                    tracing::warn!(
                        "HTTP fetch non-2xx: method={method_label} status={status} url={}",
                        sanitize_url_for_log(response.url())
                    );
                    let error = Error::HttpNotOk(
                        format!("Got {}", response.status()),
                        status,
                        redirected,
                        response.content_length().unwrap_or_default(),
                    );
                    return Err(ErrorResponse { url, error });
                }

                if http_log_enabled() {
                    tracing::info!(
                        "HTTP fetch ok: method={method_label} status={status} url={} bytes={:?}",
                        sanitize_url_for_log(response.url()),
                        response.content_length()
                    );
                }

                let response: Box<dyn SuccessResponse> = Box::new(Response {
                    url,
                    response_body: ResponseBody::Network(Arc::new(Mutex::new(Some(response)))),
                    text_encoding,
                    status,
                    redirected,
                });
                Ok(response)
            }),
        }
    }

    fn resolve_url(&self, url: &str) -> Result<Url, ParseError> {
        match self.base_url.join(url) {
            Ok(url) => Ok(self.pre_process_url(url)),
            Err(error) => Err(error),
        }
    }

    fn spawn_future(&mut self, future: OwnedFuture<(), Error>) {
        self.future_spawner.spawn(future);
    }

    fn pre_process_url(&self, mut url: Url) -> Url {
        if self.upgrade_to_https && url.scheme() == "http" && url.set_scheme("https").is_err() {
            tracing::error!("Url::set_scheme failed on: {}", url);
        }
        url
    }

    fn connect_socket(
        &mut self,
        host: String,
        port: u16,
        timeout: Duration,
        handle: SocketHandle,
        receiver: Receiver<Vec<u8>>,
        sender: Sender<SocketAction>,
    ) {
        /// Tries to send the given action properly handling failures.
        ///
        /// Returns `true` when the action has been sent properly,
        /// `false` when the channel is closed.
        async fn send_action(sender: &Sender<SocketAction>, action: SocketAction) -> bool {
            sender
                .send(action)
                .await
                .inspect_err(|err| tracing::warn!("Failed to send SocketAction: {}", err))
                .is_ok()
        }

        let is_allowed =
            socket_allow_matches(&self.socket_allow_patterns, &host, port);
        let socket_mode = self.socket_mode;
        let interface = self.interface.clone();

        let future = Box::pin(async move {
            match (is_allowed, socket_mode) {
                (false, SocketMode::Allow) | (true, _) => {} // the process is allowed to continue. just dont do anything.
                (false, SocketMode::Deny) => {
                    // Just fail the connection.
                    let action = SocketAction::Connect(handle, ConnectionState::Failed);
                    let _ = send_action(&sender, action).await;

                    tracing::warn!("TCP socket connection denied by policy: {host}:{port}");

                    return;
                }
                (false, SocketMode::Ask) => {
                    let attempt_sandbox_connect = interface.confirm_socket(&host, port).await;

                    if !attempt_sandbox_connect {
                        // fail the connection.
                        let action = SocketAction::Connect(handle, ConnectionState::Failed);
                        let _ = send_action(&sender, action).await;
                        return;
                    }
                }
            }

            let host2 = host.clone();

            let timeout = async {
                Timer::after(timeout).await;
                Result::<TcpStream, io::Error>::Err(io::Error::new(ErrorKind::TimedOut, ""))
            };

            if http_log_enabled() {
                tracing::info!("TCP socket connecting: {host}:{port}");
            }

            let mut stream = match TcpStream::connect((host, port)).or(timeout).await {
                Err(e) if e.kind() == ErrorKind::TimedOut => {
                    warn!("Connection to {}:{} timed out", host2, port);
                    let action = SocketAction::Connect(handle, ConnectionState::TimedOut);
                    let _ = send_action(&sender, action).await;
                    return;
                }
                Ok(stream) => {
                    let action = SocketAction::Connect(handle, ConnectionState::Connected);
                    if !send_action(&sender, action).await {
                        return;
                    }
                    if http_log_enabled() {
                        tracing::info!("TCP socket connected: {host2}:{port}");
                    }
                    stream
                }
                Err(err) => {
                    warn!("Failed to connect to {}:{}, error: {}", host2, port, err);
                    let action = SocketAction::Connect(handle, ConnectionState::Failed);
                    let _ = send_action(&sender, action).await;
                    return;
                }
            };

            let sender = sender;
            //NOTE: We clone the sender here as we cant share it between async tasks.
            let sender2 = sender.clone();
            let (mut read, mut write) = stream.split();

            let read = async move {
                loop {
                    let mut buffer = [0; 4096];

                    match read.read(&mut buffer).await {
                        Err(e) if e.kind() == ErrorKind::TimedOut => {} // try again later.
                        Err(_) | Ok(0) => {
                            let _ = send_action(&sender, SocketAction::Close(handle)).await;
                            break;
                        }
                        Ok(read) => {
                            let buffer = buffer.into_iter().take(read).collect::<Vec<_>>();

                            let action = SocketAction::Data(handle, buffer);
                            if !send_action(&sender, action).await {
                                return;
                            }
                        }
                    };
                }
            };

            let write = async move {
                let mut pending_write = vec![];

                loop {
                    let close_connection = loop {
                        match receiver.try_recv() {
                            Ok(val) => {
                                pending_write.extend(val);
                            }
                            Err(TryRecvError::Empty) => break false,
                            Err(TryRecvError::Closed) => {
                                //NOTE: Channel sender has been dropped.
                                //      This means we have to close the connection,
                                //      but not here, as we might have a pending write.
                                break true;
                            }
                        }
                    };

                    if !pending_write.is_empty() {
                        match write.write(&pending_write).await {
                            Err(e) if e.kind() == ErrorKind::TimedOut => {} // try again later.
                            Err(_) => {
                                let _ = send_action(&sender2, SocketAction::Close(handle)).await;
                                return;
                            }
                            Ok(written) => {
                                let _ = pending_write.drain(..written);
                            }
                        }
                    } else if close_connection {
                        return;
                    } else {
                        // Receiver is empty and there's no pending data,
                        // we may block here and wait for new data.
                        match receiver.recv().await {
                            Ok(val) => {
                                pending_write.extend(val);
                            }
                            Err(_) => {
                                // Ignore the error here, it will be
                                // reported again in try_recv.
                            }
                        }
                    }
                }
            };

            //NOTE: If one future exits, this will take the other one down too.
            tokio::select! {
               _ = read => {},
               _ = write => {},
            }

            if let Err(e) = stream.shutdown().await {
                tracing::warn!("Failed to shutdown write half of TcpStream: {e}");
            }
        });

        tokio::spawn(future);
    }
}

/// Spawns a new asynchronous task in a tokio runtime, without the current executor needing to belong to tokio
pub async fn spawn_tokio<F>(future: F) -> F::Output
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    let (mut sender, receiver) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        // If the caller drops the receiver, stop the pending operation as well.
        tokio::select! {
            biased;
            _ = sender.closed() => {},
            value = future => { let _ = sender.send(value); },
        }
    });
    tokio::task::unconstrained(receiver)
        .await
        .expect("Oneshot should succeed")
}

#[cfg(test)]
#[expect(clippy::unwrap_used)]
mod tests {
    use ruffle_core::socket::SocketAction::{Close, Connect, Data};
    use std::net::SocketAddr;
    use std::str::FromStr;
    use tokio::net::TcpListener;
    use tokio::task;

    use crate::content::ContentDescriptor;

    use super::*;

    impl NavigatorInterface for () {
        fn navigate_to_website(&self, _url: Url) {}

        async fn open_file(&self, path: &Path) -> io::Result<File> {
            File::open(path)
        }

        async fn confirm_socket(&self, _host: &str, _port: u16) -> bool {
            true
        }
    }

    const TIMEOUT_ZERO: Duration = Duration::ZERO;
    // The timeout has to be large enough to allow "instantaneous" actions
    // and local IO to execute, but small enough to fail tests quickly.
    const TIMEOUT: Duration = Duration::from_secs(1);

    struct TestFutureSpawner;

    impl<E: 'static> FutureSpawner<E> for TestFutureSpawner {
        fn spawn(&self, future: OwnedFuture<(), E>) {
            task::spawn_local(future);
        }
    }

    macro_rules! async_timeout {
        () => {
            async {
                Timer::after(TIMEOUT).await;
                panic!("An action which should complete timed out")
            }
        };
    }

    macro_rules! async_test {
        (
            async fn $test_name:ident() $content:block
        ) => {
            #[tokio::test(flavor = "current_thread")]
            async fn $test_name() {
                task::LocalSet::new().run_until(async move $content).await;
            }
        }
    }

    macro_rules! dummy_handle {
        () => {
            SocketHandle::default()
        };
    }

    macro_rules! assert_next_socket_actions {
        ($receiver:expr;) => {
            // no more actions
        };
        ($receiver:expr; $action:expr, $($more:expr,)*) => {
            assert_eq!($receiver.recv().or(async_timeout!()).await.expect("receive action"), $action);
            assert_next_socket_actions!($receiver; $($more,)*);
        };
    }

    fn new_test_backend(socket_allow: bool) -> ExternalNavigatorBackend<TestFutureSpawner, ()> {
        let url = Url::parse("https://example.com/path/").unwrap();
        ExternalNavigatorBackend::new(
            url.clone(),
            None,
            None,
            None,
            TestFutureSpawner,
            None,
            false,
            Default::default(),
            if socket_allow {
                SocketMode::Allow
            } else {
                SocketMode::Deny
            },
            Rc::new(PlayingContent::DirectFile(ContentDescriptor {
                url,
                root_content_path: None,
            })),
            (),
        )
    }

    async fn start_test_server() -> (task::JoinHandle<TcpStream>, SocketAddr) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let accept_task = task::spawn_local(async move {
            let (socket, _) = listener.accept().or(async_timeout!()).await.unwrap();
            socket
        });
        (accept_task, addr)
    }

    fn connect_test_socket(
        addr: SocketAddr,
        timeout: Duration,
        socket_allow: bool,
    ) -> (Sender<Vec<u8>>, Receiver<SocketAction>) {
        let mut backend = new_test_backend(socket_allow);

        let (write, receiver) = async_channel::unbounded();
        let (sender, read) = async_channel::unbounded();

        backend.connect_socket(
            addr.ip().to_string(),
            addr.port(),
            timeout,
            dummy_handle!(),
            receiver,
            sender,
        );

        (write, read)
    }

    async fn write_server(server_socket: &mut TcpStream, data: &str) {
        server_socket
            .write(data.as_bytes())
            .or(async_timeout!())
            .await
            .expect("server write");
    }

    async fn read_server(server_socket: &mut TcpStream) -> String {
        let mut buffer = [0; 4096];

        let read = match server_socket.read(&mut buffer).await {
            Err(e) => panic!("server read error: {e}"),
            Ok(read) => read,
        };

        let buffer = buffer.into_iter().take(read).collect::<Vec<_>>();
        String::from_utf8(buffer).unwrap()
    }

    async fn write_client(client_write: &Sender<Vec<u8>>, data: &str) {
        client_write
            .send(data.as_bytes().to_vec())
            .or(async_timeout!())
            .await
            .expect("client write");
    }

    #[macro_rules_attribute::apply(async_test)]
    async fn test_socket_timeout() {
        let (_accept_task, addr) = start_test_server().await;
        let (_client_write, client_read) = connect_test_socket(addr, TIMEOUT_ZERO, true);
        assert_next_socket_actions!(
            client_read;
            Connect(dummy_handle!(), ConnectionState::TimedOut),
        );
    }

    #[macro_rules_attribute::apply(async_test)]
    async fn test_socket_connect() {
        let (accept_task, addr) = start_test_server().await;
        let (_client_write, client_read) = connect_test_socket(addr, TIMEOUT, true);
        let _server_socket = accept_task.await.unwrap();
        assert_next_socket_actions!(
            client_read;
            Connect(dummy_handle!(), ConnectionState::Connected),
        );
    }

    #[macro_rules_attribute::apply(async_test)]
    async fn test_socket_deny() {
        let (_accept_task, addr) = start_test_server().await;
        let (_client_write, client_read) = connect_test_socket(addr, TIMEOUT, false);

        assert_next_socket_actions!(
            client_read;
            Connect(dummy_handle!(), ConnectionState::Failed),
        );
    }

    #[macro_rules_attribute::apply(async_test)]
    async fn test_socket_fail() {
        // We want to use here an address that will cause the connection to fail instantly.
        // On Windows and macOS we use an IPv6 black hole address,
        // as connections to 127.0.0.42:226 do not fail instantly.
        // On Linux we try to use a loopback address with an unused port,
        // because some hosts try connecting to the black hole address.
        let addr = if cfg!(target_os = "linux") {
            SocketAddr::from_str("127.0.0.42:226")
        } else {
            SocketAddr::from_str("[100::]:42")
        }
        .expect("test address");
        let (_client_write, client_read) = connect_test_socket(addr, TIMEOUT, true);

        assert_next_socket_actions!(
            client_read;
            Connect(dummy_handle!(), ConnectionState::Failed),
        );
    }

    #[macro_rules_attribute::apply(async_test)]
    async fn test_socket_server_close() {
        let (accept_task, addr) = start_test_server().await;
        let (_client_write, client_read) = connect_test_socket(addr, TIMEOUT, true);

        let server_socket = accept_task.await.unwrap();
        assert_next_socket_actions!(
            client_read;
            Connect(dummy_handle!(), ConnectionState::Connected),
        );

        drop(server_socket);

        assert_next_socket_actions!(
            client_read;
            Close(dummy_handle!()),
        );
    }

    #[macro_rules_attribute::apply(async_test)]
    async fn test_socket_client_close() {
        let (accept_task, addr) = start_test_server().await;
        let (client_write, client_read) = connect_test_socket(addr, TIMEOUT, true);

        let mut server_socket = accept_task.await.unwrap();
        assert_next_socket_actions!(
            client_read;
            Connect(dummy_handle!(), ConnectionState::Connected),
        );

        drop(client_write);

        assert_eq!(read_server(&mut server_socket).await, "");
    }

    #[macro_rules_attribute::apply(async_test)]
    async fn test_socket_basic_communication() {
        let (accept_task, addr) = start_test_server().await;
        let (client_write, client_read) = connect_test_socket(addr, TIMEOUT, true);

        let mut server_socket = accept_task.await.unwrap();
        assert_next_socket_actions!(
            client_read;
            Connect(dummy_handle!(), ConnectionState::Connected),
        );

        write_server(&mut server_socket, "Hello World!").await;

        assert_next_socket_actions!(
            client_read;
            Data(dummy_handle!(), "Hello World!".as_bytes().to_vec()),
        );

        write_client(&client_write, "Hello from client").await;

        assert_eq!(read_server(&mut server_socket).await, "Hello from client");

        write_server(&mut server_socket, "from server 2").await;
        write_client(&client_write, "from client 2").await;

        assert_next_socket_actions!(
            client_read;
            Data(dummy_handle!(), "from server 2".as_bytes().to_vec()),
        );
        assert_eq!(read_server(&mut server_socket).await, "from client 2");
    }

    #[macro_rules_attribute::apply(async_test)]
    async fn test_socket_flush_before_close() {
        let (accept_task, addr) = start_test_server().await;
        let (client_write, client_read) = connect_test_socket(addr, TIMEOUT, true);

        let mut server_socket = accept_task.await.unwrap();
        assert_next_socket_actions!(
            client_read;
            Connect(dummy_handle!(), ConnectionState::Connected),
        );

        write_client(&client_write, "Sending some data").await;
        client_write.close();

        assert_eq!(read_server(&mut server_socket).await, "Sending some data");
    }
}

#[cfg(test)]
mod socket_allow_tests {
    use super::{HashSet, parse_socket_allow_patterns, socket_allow_matches};

    fn patterns(entries: &[&str]) -> Vec<super::SocketAllowPattern> {
        let set: HashSet<String> = entries.iter().map(|e| e.to_string()).collect();
        parse_socket_allow_patterns(&set)
    }

    #[test]
    fn exact_host_matching_is_case_insensitive() {
        let pats = patterns(&["ExAmPle.Com:12001"]);
        assert!(socket_allow_matches(&pats, "example.com", 12001));
        assert!(socket_allow_matches(&pats, "EXAMPLE.COM", 12001));
        assert!(!socket_allow_matches(&pats, "example.com", 12002));
        assert!(!socket_allow_matches(&pats, "sub.example.com", 12001));
    }

    #[test]
    fn wildcard_suffix_matches_subdomains_only() {
        let pats = patterns(&["*.example.com:12001-12020"]);
        assert!(socket_allow_matches(&pats, "a.example.com", 12001));
        assert!(socket_allow_matches(&pats, "a.b.example.com", 12020));
        assert!(!socket_allow_matches(&pats, "example.com", 12010));
        assert!(!socket_allow_matches(&pats, "evil-example.com", 12010));
        assert!(!socket_allow_matches(&pats, "a.example.com", 12000));
        assert!(!socket_allow_matches(&pats, "a.example.com", 12021));
    }

    #[test]
    fn wildcard_port_and_ipv6_bracket_entries() {
        let pats = patterns(&["*.example.com:*", "[::1]:9000"]);
        assert!(socket_allow_matches(&pats, "deep.sub.example.com", 65535));
        assert!(socket_allow_matches(&pats, "::1", 9000));
        assert!(!socket_allow_matches(&pats, "::1", 9001));
    }

    #[test]
    fn invalid_entries_are_skipped() {
        let pats = patterns(&["no-port", "host:0", "host:20000-10000", "host:notaport", ""]);
        assert!(pats.is_empty());
    }
}
#[cfg(test)]
mod cookie_header_tests {
    use super::{
        Url, add_cookie_header_to_jar, sanitize_url_for_log,
        cookie::{CookieStore, Jar},
    };

    fn jar_header(jar: &Jar, url: &Url) -> String {
        jar.cookies(url)
            .map(|value| value.to_str().unwrap_or_default().to_owned())
            .unwrap_or_default()
    }

    #[test]
    fn multi_pair_cookie_header_adds_every_pair() {
        let jar = Jar::default();
        let url = Url::parse("https://example.com/game/").unwrap();
        add_cookie_header_to_jar(&jar, "alpha=1; beta=2; gamma=3", &url);
        let header = jar_header(&jar, &url);
        assert!(header.contains("alpha=1"), "missing alpha in {header:?}");
        assert!(header.contains("beta=2"), "missing beta in {header:?}");
        assert!(header.contains("gamma=3"), "missing gamma in {header:?}");
    }

    #[test]
    fn single_pair_and_set_cookie_strings_keep_original_parsing() {
        let url = Url::parse("https://example.com/game/").unwrap();

        let jar = Jar::default();
        add_cookie_header_to_jar(&jar, "session=abc", &url);
        assert!(jar_header(&jar, &url).contains("session=abc"));

        let jar = Jar::default();
        add_cookie_header_to_jar(&jar, "session=abc; Path=/; HttpOnly", &url);
        assert!(jar_header(&jar, &url).contains("session=abc"));
    }

    #[test]
    fn bare_pairs_anchor_at_origin_root_and_escape_movie_directory() {
        let jar = Jar::default();
        let base = Url::parse("https://sub.example.com/dir/game.swf").unwrap();
        add_cookie_header_to_jar(&jar, "a=1; b=2", &base);
        let api = Url::parse("https://sub.example.com/api/auth").unwrap();
        let header = jar_header(&jar, &api);
        assert!(header.contains("a=1"), "missing a in {header:?}");
        assert!(header.contains("b=2"), "missing b in {header:?}");
        let root = Url::parse("https://sub.example.com/").unwrap();
        assert!(jar_header(&jar, &root).contains("a=1"));
    }

    #[test]
    fn multiline_set_cookie_keeps_domain_path_and_secure_scopes() {
        let jar = Jar::default();
        let base = Url::parse("https://sub.example.com/dir/game.swf").unwrap();
        add_cookie_header_to_jar(
            &jar,
            "Set-Cookie: session=xyz; Domain=.example.com; Path=/\ntoken=abc; Domain=.example.com; Path=/; Secure",
            &base,
        );
        let sub_api = Url::parse("https://sub.example.com/api").unwrap();
        let header = jar_header(&jar, &sub_api);
        assert!(header.contains("session=xyz"), "session missing in {header:?}");
        assert!(header.contains("token=abc"), "token missing in {header:?}");
        let login = Url::parse("https://login.example.com/check").unwrap();
        let header = jar_header(&jar, &login);
        assert!(header.contains("session=xyz"), "session missing in {header:?}");
        assert!(header.contains("token=abc"), "token missing in {header:?}");
        let http_api = Url::parse("http://sub.example.com/api").unwrap();
        let header = jar_header(&jar, &http_api);
        assert!(header.contains("session=xyz"), "session missing in {header:?}");
        assert!(!header.contains("token=abc"), "secure token leaked over http: {header:?}");
    }

    #[test]
    fn multiline_set_cookie_subdomain_domain_does_not_leak_to_siblings() {
        let jar = Jar::default();
        let base = Url::parse("https://sub.example.com/dir/game.swf").unwrap();
        add_cookie_header_to_jar(&jar, "auth=1; Domain=auth.example.com; Path=/", &base);
        let auth = Url::parse("https://auth.example.com/verify").unwrap();
        assert!(jar_header(&jar, &auth).contains("auth=1"));
        let other = Url::parse("https://other.example.com/verify").unwrap();
        assert!(!jar_header(&jar, &other).contains("auth=1"));
    }

    #[test]
    fn sanitize_url_for_log_strips_userinfo_port_query_and_fragment() {
        let url = Url::parse("https://user:pass@sub.example.com:8443/dir/page.html?token=secret#frag").unwrap();
        assert_eq!(
            sanitize_url_for_log(&url),
            "https://sub.example.com/dir/page.html"
        );
    }

    #[test]
    fn add_cookie_header_to_jar_reports_precise_loaded_and_skipped_counts() {
        let jar = Jar::default();
        let base = Url::parse("https://sub.example.com/dir/game.swf").unwrap();
        assert_eq!(
            add_cookie_header_to_jar(&jar, "a=1; bad-token; b=2", &base),
            (2, 1)
        );
        assert_eq!(
            add_cookie_header_to_jar(
                &jar,
                "x=1; Path=/\ngarbage\nSet-Cookie: y=2; Domain=.example.com; Path=/",
                &base
            ),
            (2, 1)
        );
        assert_eq!(add_cookie_header_to_jar(&jar, "   ", &base), (0, 0));
    }
}
