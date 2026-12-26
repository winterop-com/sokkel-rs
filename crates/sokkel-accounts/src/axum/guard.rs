//! The guard against requests another site causes: a tower layer, and the
//! header checks it is made of.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use axum::extract::Request;
use axum::http::header::{
    ACCESS_CONTROL_ALLOW_CREDENTIALS, ACCESS_CONTROL_REQUEST_METHOD, HOST, ORIGIN, UPGRADE,
};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use sokkel_problems::Problem;
use thiserror::Error;
use tower::{Layer, Service};

use super::bearer_token;

/// `Cross-Origin-Resource-Policy`, which `http` has no constant for.
const CORP: HeaderName = HeaderName::from_static("cross-origin-resource-policy");
const SEC_FETCH_SITE: HeaderName = HeaderName::from_static("sec-fetch-site");
const SEC_FETCH_MODE: HeaderName = HeaderName::from_static("sec-fetch-mode");
const SEC_FETCH_DEST: HeaderName = HeaderName::from_static("sec-fetch-dest");

/// A tower layer that refuses what a page on another site makes a browser
/// send. It is a guard for a server that keeps its session in a cookie.
/// The browser sends the cookie whatever page caused the request.
///
/// [`from_another_site`] says whether a request came from another site:
///
/// - If the browser sends `Sec-Fetch-Site`, only `same-origin` and `none`
///   pass. `same-site`, a sibling under the same domain, does not pass.
/// - If not, an `Origin` that is not the request's own host shows another
///   site.
/// - A request with neither did not come from a browser, and passes.
/// - A request whose `Origin` is on
///   [`allowed_origins`](CrossSiteGuard::allowed_origins) (empty by
///   default) counts as from this site, whatever `Sec-Fetch-Site` says.
///
/// By default ([`new`](CrossSiteGuard::new)) it refuses these, with
/// `403 cross_site` as a [`Problem`]:
///
/// - A request from another site that may change something (any method but
///   `GET`, `HEAD`, `OPTIONS` and `TRACE`) and carries no bearer token.
///   Such a request can use a session cookie or open one (sign-in). A
///   forged sign-in would sign a victim into the attacker's account. A
///   browser does not send a bearer token by itself, so a request with one
///   is not guarded.
/// - A CORS preflight from another site. A server behind the guard never
///   consents to the script of another site. Thus that site cannot send a
///   custom header, such as the client header of
///   [`SessionCookie`](super::SessionCookie).
/// - An answer to a request of another site that grants it credentials
///   (`Access-Control-Allow-Credentials: true`). Such an answer would give
///   that site what the cookie reads.
/// - A WebSocket handshake whose `Origin` is not its `Host`, or that
///   `Sec-Fetch-Site` says another site started. A proxy in front must
///   pass `Host` on as the browser sent it.
///
/// Each part has its own setting:
///
/// - [`writes`](CrossSiteGuard::writes)
/// - [`websockets`](CrossSiteGuard::websockets)
/// - [`strict`](CrossSiteGuard::strict): every request from another site,
///   reads included, except a link followed to a page
/// - [`allowed_hosts`](CrossSiteGuard::allowed_hosts) or
///   [`only_hosts`](CrossSiteGuard::only_hosts): `421` for any other
///   `Host`, against DNS rebinding
/// - [`same_origin_resources`](CrossSiteGuard::same_origin_resources):
///   `Cross-Origin-Resource-Policy: same-origin` on every answer
///
/// Add it after any CORS layer (`.layer` wraps what is before it), so that
/// it gets preflights first.
///
/// ```
/// use axum::{Router, routing::post};
/// use sokkel_accounts::axum::CrossSiteGuard;
///
/// let api: Router = Router::new()
///     .route("/notes", post(|| async { "written" }))
///     .layer(CrossSiteGuard::new().same_origin_resources(true));
/// let app: Router = Router::new().nest("/api", api);
/// # drop(app);
/// ```
#[derive(Clone, Debug)]
pub struct CrossSiteGuard {
    rules: Arc<Rules>,
}

#[derive(Clone, Debug)]
struct Rules {
    writes: bool,
    websockets: bool,
    strict: bool,
    /// The `Host`s served; `None` serves any.
    hosts: Option<Vec<String>>,
    /// The origins of other sites counted as this site's own.
    origins: Vec<Origin>,
    corp: bool,
}

impl Default for CrossSiteGuard {
    fn default() -> Self {
        CrossSiteGuard::new()
    }
}

impl CrossSiteGuard {
    /// The guard with its defaults. It refuses writes and WebSocket
    /// handshakes from another site. It serves any host, and sets no
    /// resource policy.
    ///
    /// ```
    /// use sokkel_accounts::axum::CrossSiteGuard;
    ///
    /// let guard = CrossSiteGuard::new();
    /// # drop(guard);
    /// ```
    pub fn new() -> CrossSiteGuard {
        CrossSiteGuard {
            rules: Arc::new(Rules {
                writes: true,
                websockets: true,
                strict: false,
                hosts: None,
                origins: Vec::new(),
                corp: false,
            }),
        }
    }

    fn with(self, change: impl FnOnce(&mut Rules)) -> CrossSiteGuard {
        let mut rules = Arc::unwrap_or_clone(self.rules);
        change(&mut rules);
        CrossSiteGuard {
            rules: Arc::new(rules),
        }
    }

    /// Whether to refuse a request from another site that may change
    /// something and carries no bearer token. This includes CORS
    /// preflights and answers that grant credentials. On by default.
    ///
    /// ```
    /// use sokkel_accounts::axum::CrossSiteGuard;
    ///
    /// // Only the host allowlist.
    /// let guard = CrossSiteGuard::new().writes(false).websockets(false).allowed_hosts(["localhost"]);
    /// # drop(guard);
    /// ```
    pub fn writes(self, on: bool) -> CrossSiteGuard {
        self.with(|r| r.writes = on)
    }

    /// Whether to refuse a WebSocket handshake from another origin. On by
    /// default.
    ///
    /// ```
    /// use sokkel_accounts::axum::CrossSiteGuard;
    ///
    /// let guard = CrossSiteGuard::new().websockets(false);
    /// # drop(guard);
    /// ```
    pub fn websockets(self, on: bool) -> CrossSiteGuard {
        self.with(|r| r.websockets = on)
    }

    /// Whether to refuse every request from another site, reads and bearer
    /// tokens included. Off by default. It is for a server that adds a
    /// credential of its own to what it passes on (a local proxy that
    /// holds a token). There, a read from another site would use that
    /// credential.
    ///
    /// A link from another site can still open one of the server's pages.
    /// Such a link is a top-level navigation by `GET` or `HEAD`
    /// (`Sec-Fetch-Mode: navigate` and `Sec-Fetch-Dest: document`). The
    /// browser shows the answer in a tab of its own, and the page that
    /// started it cannot read it.
    ///
    /// These are still refused:
    ///
    /// - a frame (`Sec-Fetch-Dest: iframe`, `frame`, `object`, `embed`)
    /// - a posted form
    /// - a request from a script or an `<img>`
    ///
    /// As with [`writes`](CrossSiteGuard::writes), a `GET` must not change
    /// anything.
    ///
    /// To be strict about the API alone, layer a strict guard on the
    /// router of the API and a plain guard on the rest.
    ///
    /// ```
    /// use axum::{Router, routing::get};
    /// use sokkel_accounts::axum::CrossSiteGuard;
    ///
    /// let guard = CrossSiteGuard::new().allowed_hosts(["127.0.0.1", "localhost"]);
    /// let api: Router = Router::new()
    ///     .route("/token", get(|| async { "read with the proxy's token" }))
    ///     .layer(guard.clone().strict(true));
    /// let app: Router = Router::new()
    ///     .route("/", get(|| async { "a page" }))
    ///     .nest("/api", api)
    ///     .layer(guard);
    /// # drop(app);
    /// ```
    pub fn strict(self, on: bool) -> CrossSiteGuard {
        self.with(|r| r.strict = on)
    }

    /// The only `Host`s served. Any other is refused with
    /// `421 unknown_host`. An empty list, the default, serves any host. To
    /// serve none when the list is empty, use
    /// [`only_hosts`](CrossSiteGuard::only_hosts).
    ///
    /// A name written without a port allows it on any port. A `Host` sent
    /// without a port is read as port 80 or 443 ([`host_allowed`]).
    ///
    /// A server on loopback or a private network must name its hosts. A
    /// page can point its own name at the address of the server (DNS
    /// rebinding). That page is then refused, because its `Host` is its
    /// own name.
    ///
    /// ```
    /// use sokkel_accounts::axum::CrossSiteGuard;
    ///
    /// let guard = CrossSiteGuard::new().allowed_hosts(["localhost", "127.0.0.1:8080", "[::1]"]);
    /// # drop(guard);
    /// ```
    pub fn allowed_hosts<I, H>(self, hosts: I) -> CrossSiteGuard
    where
        I: IntoIterator<Item = H>,
        H: Into<String>,
    {
        let hosts = lowercase(hosts);
        self.with(|r| r.hosts = (!hosts.is_empty()).then_some(hosts))
    }

    /// The only `Host`s served, as
    /// [`allowed_hosts`](CrossSiteGuard::allowed_hosts). The difference is
    /// that an empty list serves none: every request is refused with
    /// `421 unknown_host`. Use it for a list read from settings that must
    /// fail closed. An empty list then does not open the server to any
    /// host.
    ///
    /// ```
    /// use sokkel_accounts::axum::CrossSiteGuard;
    ///
    /// let from_settings: Vec<String> = Vec::new();
    /// // Serves no host until the settings name one.
    /// let guard = CrossSiteGuard::new().only_hosts(&from_settings);
    /// # drop(guard);
    /// ```
    pub fn only_hosts<I, H>(self, hosts: I) -> CrossSiteGuard
    where
        I: IntoIterator<Item = H>,
        H: Into<String>,
    {
        let hosts = lowercase(hosts);
        self.with(|r| r.hosts = Some(hosts))
    }

    /// Origins on other sites whose requests count as this site's own. It
    /// is for a server whose own apps have pages on other origins, which
    /// call the API and which CORS lets in. An empty list, the default,
    /// counts none. The list replaces any list set before.
    ///
    /// The pages of other sites usually send a bearer token, and the guard
    /// lets such a request through. A page there that is not signed in has
    /// no token to send. It posts without one, and the guard refuses it as
    /// from another site. A request whose `Origin` is on this list passes
    /// as one from this site does. This is true for:
    ///
    /// - its writes and CORS preflights
    /// - answers that grant it credentials
    /// - WebSocket handshakes
    /// - [`strict`](CrossSiteGuard::strict)
    ///
    /// The browser sets `Origin`, and a page cannot forge it. A request
    /// without an `Origin` is judged as before (the guard does not read
    /// `Referer`). The same is true of any `Host` that
    /// [`allowed_hosts`](CrossSiteGuard::allowed_hosts) refuses.
    ///
    /// Each entry is an origin as a browser sends it: `http://` or
    /// `https://`, a host, and a port if it is not the default. Examples
    /// are `https://app.example.com`, `http://localhost:5173` and
    /// `http://[::1]:8080`.
    ///
    /// The match is exact on scheme, host and port. It ignores case, and
    /// the default port (80 for `http`, 443 for `https`) is the same as no
    /// port. Thus `https://app.example.com` does not let in
    /// `http://app.example.com`, `https://app.example.com:8443` or
    /// `https://www.app.example.com`. An entry that is not an origin (a
    /// path, a wildcard, another scheme, `null`) is refused with a
    /// [`BadOrigin`] that names it.
    ///
    /// **List only origins that you trust like your own pages.** A browser
    /// may also send this server's cookies with their requests, as
    /// `SameSite` allows. A sibling under the same domain gets a
    /// `SameSite=Lax` or `Strict` cookie. Another site gets only a
    /// `SameSite=None` cookie. A script injected into a listed page could
    /// then act with them.
    /// [`SessionCookie::handshake_token`](super::SessionCookie::handshake_token)
    /// still takes a cookie only from the server's own origin.
    ///
    /// ```
    /// use sokkel_accounts::axum::CrossSiteGuard;
    ///
    /// let guard = CrossSiteGuard::new()
    ///     .allowed_origins(["https://app.example.com", "http://localhost:5173"])?;
    /// assert!(CrossSiteGuard::new().allowed_origins(["https://*.example.com"]).is_err());
    /// # drop(guard);
    /// # Ok::<(), sokkel_accounts::axum::BadOrigin>(())
    /// ```
    pub fn allowed_origins<I, O>(self, origins: I) -> Result<CrossSiteGuard, BadOrigin>
    where
        I: IntoIterator<Item = O>,
        O: Into<String>,
    {
        let origins = origins
            .into_iter()
            .map(|origin| {
                let origin = origin.into();
                Origin::parse(&origin).map_err(|reason| BadOrigin { origin, reason })
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(self.with(|r| r.origins = origins))
    }

    /// Whether every answer carries
    /// `Cross-Origin-Resource-Policy: same-origin`. Off by default.
    ///
    /// A browser sends no `Origin` for an `<img>`, `<script>` or `<link>`.
    /// Thus such a request from a page on another site passes the other
    /// checks. With this header, the browser does not give that page the
    /// answer. The page also cannot learn whether the answer loaded.
    ///
    /// ```
    /// use sokkel_accounts::axum::CrossSiteGuard;
    ///
    /// let guard = CrossSiteGuard::new().same_origin_resources(true);
    /// # drop(guard);
    /// ```
    pub fn same_origin_resources(self, on: bool) -> CrossSiteGuard {
        self.with(|r| r.corp = on)
    }
}

impl Rules {
    /// The refusal for a request, if any, and whether it came from
    /// another site (to look at its answer).
    fn check(&self, request: &Request) -> (Option<Problem>, bool) {
        let headers = request.headers();
        let host = host_of(request);
        if let Some(hosts) = &self.hosts
            && !host.is_some_and(|h| hosts.iter().any(|ok| host_allowed(ok, h)))
        {
            return (Some(unknown_host()), false);
        }
        let listed = self.listed(headers);
        let elsewhere = !listed && elsewhere(headers, host);
        if self.websockets && is_websocket(headers) {
            let foreign_origin =
                !listed && headers.contains_key(ORIGIN) && !origin_names(headers, host);
            if elsewhere || foreign_origin {
                return (Some(cross_site()), true);
            }
        }
        if !elsewhere {
            return (None, false);
        }
        let refused = (self.strict && !opens_a_page(request))
            || (self.writes
                && (is_preflight(request)
                    || changes(request.method()) && bearer_token(headers).is_none()));
        (refused.then(cross_site), true)
    }

    /// Whether the request's `Origin` is on the list of other sites'
    /// origins counted as this site's own.
    fn listed(&self, headers: &HeaderMap) -> bool {
        !self.origins.is_empty()
            && header_str(headers, &ORIGIN)
                .and_then(|origin| Origin::parse(origin).ok())
                .is_some_and(|origin| self.origins.contains(&origin))
    }
}

/// An entry of [`CrossSiteGuard::allowed_origins`] that is not an origin.
/// It has the text of the entry, and the reason.
///
/// ```
/// use sokkel_accounts::axum::CrossSiteGuard;
///
/// let bad = CrossSiteGuard::new()
///     .allowed_origins(["https://app.example.com/"])
///     .unwrap_err();
/// assert_eq!(bad.origin(), "https://app.example.com/");
/// assert_eq!(
///     bad.to_string(),
///     "\"https://app.example.com/\" is not an origin: an origin has no path, query or fragment"
/// );
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[error("{origin:?} is not an origin: {reason}")]
pub struct BadOrigin {
    origin: String,
    reason: &'static str,
}

impl BadOrigin {
    /// The entry as it was written.
    ///
    /// ```
    /// use sokkel_accounts::axum::CrossSiteGuard;
    ///
    /// let bad = CrossSiteGuard::new().allowed_origins(["app.example.com"]).unwrap_err();
    /// assert_eq!(bad.origin(), "app.example.com");
    /// ```
    pub fn origin(&self) -> &str {
        &self.origin
    }

    /// Why it is not an origin.
    ///
    /// ```
    /// use sokkel_accounts::axum::CrossSiteGuard;
    ///
    /// let bad = CrossSiteGuard::new().allowed_origins(["ftp://files.example.com"]).unwrap_err();
    /// assert_eq!(bad.reason(), "the scheme is not http or https");
    /// ```
    pub fn reason(&self) -> &str {
        self.reason
    }
}

/// An `http` or `https` origin, lowercase, with the scheme's default port
/// left out.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Origin {
    https: bool,
    host: String,
    port: Option<u16>,
}

impl Origin {
    /// An origin as a browser sends it in `Origin`, or why the text is
    /// not one.
    fn parse(text: &str) -> Result<Origin, &'static str> {
        let text = text.to_ascii_lowercase();
        let (scheme, rest) = text
            .split_once("://")
            .ok_or("it has no scheme (write https://app.example.com)")?;
        let https = match scheme {
            "https" => true,
            "http" => false,
            _ => return Err("the scheme is not http or https"),
        };
        if rest.contains(['/', '?', '#']) {
            return Err("an origin has no path, query or fragment");
        }
        if rest.contains('@') {
            return Err("an origin has no user or password");
        }
        if rest.contains('*') {
            return Err("an origin has no wildcard: list each one");
        }
        let (host, port) = match rest.strip_prefix('[') {
            Some(inside) => {
                let (address, after) = inside
                    .split_once(']')
                    .ok_or("an IPv6 address is not closed with ]")?;
                let ipv6 = |b: u8| b.is_ascii_hexdigit() || b == b':' || b == b'.';
                if address.is_empty() || !address.bytes().all(ipv6) {
                    return Err("the host is not an IPv6 address");
                }
                let port = match after {
                    "" => None,
                    after => Some(
                        after
                            .strip_prefix(':')
                            .ok_or("only a port may follow the host")?,
                    ),
                };
                (&rest[..address.len() + 2], port)
            }
            None => match rest.split_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (rest, None),
            },
        };
        let name = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_');
        if host.is_empty() {
            return Err("it has no host");
        }
        if !host.starts_with('[') && !host.bytes().all(name) {
            return Err(
                "the host is not a host name or address (write a name that is not ASCII in its xn-- form)",
            );
        }
        let port = match port {
            None => None,
            Some(port) => {
                let number = port
                    .bytes()
                    .all(|b| b.is_ascii_digit())
                    .then(|| port.parse::<u16>().ok())
                    .flatten()
                    .filter(|p| *p != 0)
                    .ok_or("the port is not a number from 1 to 65535")?;
                let default = if https { 443 } else { 80 };
                (number != default).then_some(number)
            }
        };
        Ok(Origin {
            https,
            host: host.to_owned(),
            port,
        })
    }
}

impl<S> Layer<S> for CrossSiteGuard {
    type Service = CrossSiteService<S>;

    fn layer(&self, inner: S) -> CrossSiteService<S> {
        CrossSiteService {
            inner,
            rules: Arc::clone(&self.rules),
        }
    }
}

/// The service that [`CrossSiteGuard`] wraps around what it guards. Do not
/// make it directly.
///
/// ```
/// use axum::{Router, routing::get};
/// use sokkel_accounts::axum::CrossSiteGuard;
///
/// // A Router with the layer holds a CrossSiteService around each route.
/// let app: Router = Router::new().route("/", get(|| async { "hello" })).layer(CrossSiteGuard::new());
/// # drop(app);
/// ```
#[derive(Clone, Debug)]
pub struct CrossSiteService<S> {
    inner: S,
    rules: Arc<Rules>,
}

impl<S> Service<Request> for CrossSiteService<S>
where
    S: Service<Request, Response = Response> + Clone + Send + 'static,
    S::Future: Send + 'static,
{
    type Response = Response;
    type Error = S::Error;
    type Future = Pin<Box<dyn Future<Output = Result<Response, S::Error>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, request: Request) -> Self::Future {
        let rules = Arc::clone(&self.rules);
        let (refusal, elsewhere) = rules.check(&request);
        let answer = match refusal {
            Some(problem) => Err(problem),
            None => {
                // The clone is the service made ready by poll_ready; the
                // original stays for the next call.
                let clone = self.inner.clone();
                let mut inner = std::mem::replace(&mut self.inner, clone);
                Ok(inner.call(request))
            }
        };
        Box::pin(async move {
            let mut response = match answer {
                Err(problem) => problem.into_response(),
                Ok(future) => {
                    let response = future.await?;
                    if elsewhere && rules.writes && grants_credentials(&response) {
                        cross_site().into_response()
                    } else {
                        response
                    }
                }
            };
            if rules.corp {
                response
                    .headers_mut()
                    .insert(CORP, HeaderValue::from_static("same-origin"));
            }
            Ok(response)
        })
    }
}

/// Whether a browser says that a page on another site caused the request.
///
/// - If `Sec-Fetch-Site` is sent, only `same-origin` and `none` (a request
///   that the user started) pass.
/// - If not, an `Origin` that is not `http://` or `https://` and the
///   `Host` shows another site.
/// - A request with neither did not come from a browser, and is not from
///   another site.
///
/// ```
/// use axum::http::{HeaderMap, HeaderValue};
/// use sokkel_accounts::axum::from_another_site;
///
/// let mut headers = HeaderMap::new();
/// assert!(!from_another_site(&headers), "not a browser");
/// headers.insert("sec-fetch-site", HeaderValue::from_static("same-site"));
/// assert!(from_another_site(&headers), "a sibling under the same domain");
/// headers.insert("sec-fetch-site", HeaderValue::from_static("same-origin"));
/// assert!(!from_another_site(&headers));
/// ```
pub fn from_another_site(headers: &HeaderMap) -> bool {
    elsewhere(headers, header_str(headers, &HOST))
}

/// Whether the `Origin` of a request names its `Host`. A WebSocket
/// handshake from a page on this host has such an `Origin`. A browser sets
/// both, and a page cannot forge them. A handshake without an `Origin` is
/// not one.
///
/// ```
/// use axum::http::{HeaderMap, HeaderValue, header::{HOST, ORIGIN}};
/// use sokkel_accounts::axum::same_origin;
///
/// let mut headers = HeaderMap::new();
/// headers.insert(HOST, HeaderValue::from_static("app.example"));
/// assert!(!same_origin(&headers));
/// headers.insert(ORIGIN, HeaderValue::from_static("https://app.example"));
/// assert!(same_origin(&headers));
/// headers.insert(HOST, HeaderValue::from_static("ops.app.example"));
/// assert!(!same_origin(&headers));
/// ```
pub fn same_origin(headers: &HeaderMap) -> bool {
    origin_names(headers, header_str(headers, &HOST))
}

/// Whether `allowed` lets a `Host` in. It must match exactly, or, for an
/// allowed name written without a port, be that name on any port. A `Host`
/// sent without a port is also read as on port 80 or 443, because a
/// browser leaves out its default port. Case does not matter.
///
/// ```
/// use sokkel_accounts::axum::host_allowed;
///
/// assert!(host_allowed("localhost", "localhost:5173"));
/// assert!(host_allowed("localhost:8080", "LOCALHOST:8080"));
/// assert!(!host_allowed("localhost:8080", "localhost:8081"));
/// assert!(host_allowed("127.0.0.1:80", "127.0.0.1"));
/// assert!(!host_allowed("localhost", "evil.example"));
/// ```
pub fn host_allowed(allowed: &str, host: &str) -> bool {
    let allowed = allowed.to_ascii_lowercase();
    let host = host.to_ascii_lowercase();
    let has_port = host
        .rsplit_once(':')
        .is_some_and(|(_, port)| !port.contains(']'));
    host_matches(&allowed, &host)
        || (!has_port
            && [":80", ":443"]
                .iter()
                .any(|port| host_matches(&allowed, &format!("{host}{port}"))))
}

/// Whether `host` is `allowed` exactly, or, for an allowed name written
/// without a port, that name with any port.
fn host_matches(allowed: &str, host: &str) -> bool {
    let is_port = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
    let names_a_port = (allowed.starts_with('[') && allowed.contains("]:"))
        || (!allowed.starts_with('[') && allowed.rsplit_once(':').is_some_and(|(_, p)| is_port(p)));
    allowed == host
        || (!names_a_port
            && host
                .rsplit_once(':')
                .is_some_and(|(name, port)| name == allowed && is_port(port)))
}

/// The host a request was sent to: its `Host`, or, over HTTP/2, its
/// authority.
fn host_of(request: &Request) -> Option<&str> {
    header_str(request.headers(), &HOST).or_else(|| request.uri().authority().map(|a| a.as_str()))
}

fn lowercase<I, H>(hosts: I) -> Vec<String>
where
    I: IntoIterator<Item = H>,
    H: Into<String>,
{
    hosts
        .into_iter()
        .map(|h| h.into().to_ascii_lowercase())
        .collect()
}

fn header_str<'h>(headers: &'h HeaderMap, name: &HeaderName) -> Option<&'h str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

/// [`from_another_site`], with the host the request was sent to.
fn elsewhere(headers: &HeaderMap, host: Option<&str>) -> bool {
    if let Some(site) = headers.get(SEC_FETCH_SITE) {
        return !matches!(site.as_bytes(), b"same-origin" | b"none");
    }
    headers.contains_key(ORIGIN) && !origin_names(headers, host)
}

/// Whether the request's `Origin` is `http://` or `https://` and `host`.
fn origin_names(headers: &HeaderMap, host: Option<&str>) -> bool {
    let (Some(origin), Some(host)) = (header_str(headers, &ORIGIN), host) else {
        return false;
    };
    let Some((scheme, rest)) = origin.split_once("://") else {
        return false;
    };
    (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        && rest.eq_ignore_ascii_case(host)
}

/// Whether a method may change something.
fn changes(method: &Method) -> bool {
    !matches!(
        *method,
        Method::GET | Method::HEAD | Method::OPTIONS | Method::TRACE
    )
}

/// Whether a request is a top-level navigation by a method that changes
/// nothing: a link followed, or an address typed. Its answer is shown in
/// the browser's own tab, and the page that started it cannot read it.
///
/// Both fetch-metadata headers must say so: `Sec-Fetch-Dest: document` is
/// what tells a top-level navigation from a frame (`iframe`, `frame`,
/// `object`, `embed`, all `Sec-Fetch-Mode: navigate` too), whose answer
/// another site's page shows inside its own; `Sec-Fetch-Mode: navigate`
/// is what says the browser hands the answer to no script. Every browser
/// that sends fetch metadata sends the two together, so asking for both
/// costs nothing and fails closed.
fn opens_a_page(request: &Request) -> bool {
    let headers = request.headers();
    matches!(*request.method(), Method::GET | Method::HEAD)
        && headers
            .get(SEC_FETCH_MODE)
            .is_some_and(|m| m.as_bytes() == b"navigate")
        && headers
            .get(SEC_FETCH_DEST)
            .is_some_and(|d| d.as_bytes() == b"document")
}

fn is_preflight(request: &Request) -> bool {
    request.method() == Method::OPTIONS
        && request
            .headers()
            .contains_key(ACCESS_CONTROL_REQUEST_METHOD)
}

fn is_websocket(headers: &HeaderMap) -> bool {
    header_str(headers, &UPGRADE).is_some_and(|u| u.eq_ignore_ascii_case("websocket"))
}

fn grants_credentials(response: &Response) -> bool {
    response
        .headers()
        .get(ACCESS_CONTROL_ALLOW_CREDENTIALS)
        .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"true"))
}

fn cross_site() -> Problem {
    Problem::new(
        StatusCode::FORBIDDEN,
        "cross_site",
        "Requests another site caused are refused.",
    )
}

fn unknown_host() -> Problem {
    Problem::new(
        StatusCode::MISDIRECTED_REQUEST,
        "unknown_host",
        "This server does not serve that host.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (name, value) in pairs {
            h.append(*name, HeaderValue::from_str(value).unwrap());
        }
        h
    }

    #[test]
    fn only_another_site_is_elsewhere() {
        assert!(!from_another_site(&headers(&[(
            "sec-fetch-site",
            "same-origin"
        )])));
        assert!(!from_another_site(&headers(&[("sec-fetch-site", "none")])));
        assert!(from_another_site(&headers(&[(
            "sec-fetch-site",
            "cross-site"
        )])));
        assert!(from_another_site(&headers(&[(
            "sec-fetch-site",
            "same-site"
        )])));
        assert!(!from_another_site(&headers(&[])));
        assert!(!from_another_site(&headers(&[
            ("host", "a:1"),
            ("origin", "http://a:1")
        ])));
        assert!(from_another_site(&headers(&[
            ("host", "a:1"),
            ("origin", "http://b:1")
        ])));
    }

    #[test]
    fn fetch_metadata_wins_over_origin() {
        assert!(!from_another_site(&headers(&[
            ("sec-fetch-site", "same-origin"),
            ("host", "a:1"),
            ("origin", "http://b:1"),
        ])));
        assert!(from_another_site(&headers(&[
            ("sec-fetch-site", "cross-site"),
            ("host", "a:1"),
            ("origin", "http://a:1"),
        ])));
    }

    #[test]
    fn an_origin_names_its_host_in_any_case_over_http_or_https() {
        let with = |origin: &str, host: &str| headers(&[("origin", origin), ("host", host)]);
        assert!(!from_another_site(&with("HTTPS://A.example", "a.example")));
        assert!(from_another_site(&with("null", "a.example")));
        assert!(from_another_site(&with("ftp://a.example", "a.example")));
        assert!(from_another_site(&with(
            "https://a.example",
            "a.example:8443"
        )));
        assert!(from_another_site(&headers(&[(
            "origin",
            "https://a.example"
        )])));
    }

    #[test]
    fn a_feed_opens_only_from_its_own_host() {
        let own = headers(&[("origin", "https://app.example"), ("host", "app.example")]);
        assert!(same_origin(&own));
        let rewritten = headers(&[
            ("origin", "http://localhost:5173"),
            ("host", "127.0.0.1:8090"),
        ]);
        assert!(!same_origin(&rewritten));
        let sibling = headers(&[
            ("origin", "https://app.example"),
            ("host", "ops.app.example"),
        ]);
        assert!(!same_origin(&sibling));
        assert!(!same_origin(&headers(&[("host", "app.example")])));
    }

    #[test]
    fn hosts_match_by_name_and_port() {
        assert!(host_allowed("localhost", "localhost"));
        assert!(host_allowed("localhost", "localhost:3000"));
        assert!(host_allowed("localhost:3000", "localhost:3000"));
        assert!(!host_allowed("localhost:3000", "localhost:3001"));
        assert!(!host_allowed("localhost:3000", "localhost"));
        assert!(host_allowed("localhost:80", "localhost"));
        assert!(host_allowed("localhost:443", "localhost"));
        assert!(!host_allowed("localhost", "localhost.evil.example"));
        assert!(!host_allowed("localhost", "evil.example:3000"));
        assert!(!host_allowed("localhost", "localhost:"));
        assert!(host_allowed("[::1]", "[::1]"));
        assert!(host_allowed("[::1]", "[::1]:8080"));
        assert!(host_allowed("[::1]:8080", "[::1]:8080"));
        assert!(!host_allowed("[::1]:8080", "[::1]:8081"));
        assert!(host_allowed(
            "box.private.example",
            "Box.Private.example:8080"
        ));
    }

    #[test]
    fn origins_are_read_lowercase_without_the_default_port() {
        let origin = |text: &str| Origin::parse(text).unwrap();
        assert_eq!(
            origin("HTTPS://App.Example.com:443"),
            origin("https://app.example.com")
        );
        assert_eq!(origin("http://localhost:80"), origin("http://localhost"));
        assert_ne!(origin("http://localhost:443"), origin("http://localhost"));
        assert_ne!(
            origin("https://app.example.com"),
            origin("http://app.example.com")
        );
        assert_eq!(origin("http://[::1]:8080").port, Some(8080));
        assert_eq!(origin("http://[::1]").host, "[::1]");
        assert_eq!(origin("http://127.0.0.1:5173").host, "127.0.0.1");
    }

    #[test]
    fn what_is_not_an_origin_is_refused() {
        for text in [
            "",
            "null",
            "app.example.com",
            "ftp://app.example.com",
            "https://",
            "https://app.example.com/",
            "https://app.example.com/path",
            "https://app.example.com?q",
            "https://user@app.example.com",
            "https://*.example.com",
            "https://app.example.com:",
            "https://app.example.com:0",
            "https://app.example.com:65536",
            "https://app.example.com:+80",
            "https://app.example.com:80:80",
            "https://app example.com",
            " https://app.example.com",
            "https://[::1",
            "https://[]",
            "https://[::1]x",
        ] {
            assert!(Origin::parse(text).is_err(), "{text:?}");
        }
    }

    #[test]
    fn only_methods_that_may_change_something_are_writes() {
        for method in [Method::GET, Method::HEAD, Method::OPTIONS, Method::TRACE] {
            assert!(!changes(&method), "{method}");
        }
        for method in [Method::POST, Method::PUT, Method::PATCH, Method::DELETE] {
            assert!(changes(&method), "{method}");
        }
    }
}
