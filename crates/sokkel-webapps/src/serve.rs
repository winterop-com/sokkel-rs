//! Serving: [`WebApp`], one build and how its files are answered, and
//! [`WebApps`], which app answers which host and path.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use http::header::{
    CACHE_CONTROL, CONTENT_LENGTH, CONTENT_SECURITY_POLICY, CONTENT_TYPE, ETAG, HOST,
    IF_NONE_MATCH, LOCATION, REFERRER_POLICY, X_CONTENT_TYPE_OPTIONS, X_FRAME_OPTIONS,
};
use http::{HeaderMap, HeaderName, HeaderValue, Method, Request, Response, StatusCode};

use crate::files::{File, Files};
use crate::policy::Policy;

/// The body of an answer: a file's bytes, or nothing. The bytes are
/// borrowed from the binary if the file was compiled in.
pub type Body = Cow<'static, [u8]>;

/// How long a browser keeps a content-hashed file: a year. It never asks
/// for the file again, because a new build gives a changed file a new
/// name.
pub const IMMUTABLE: &str = "public, max-age=31536000, immutable";
/// How a browser keeps any other file: it asks for it again on every load,
/// and gets `304` when it did not change. `index.html` names the build's
/// hashed files, so an old copy would load the files of the last build.
pub const REVALIDATE: &str = "no-cache";

const CORP: HeaderName = HeaderName::from_static("cross-origin-resource-policy");
const COOP: HeaderName = HeaderName::from_static("cross-origin-opener-policy");

/// One web app's build and how its files are answered.
///
/// A path that the build has gives that file. For a path that it does not
/// have:
///
/// - A route of the app gets the app's `index.html`, and the app routes on
///   the client.
/// - A path that asks for a file gets `404`. This is anything under a
///   folder of hashed files (`assets/`), such as an old chunk that an open
///   tab asks for after an upgrade. It is also a name with an extension
///   (`favicon.ico`) outside the [client routes](WebApp::client_routes).
///
/// A path that ends in `/` is that folder's `index.html`.
///
/// Every file has these headers:
///
/// - its `Content-Type`
/// - `Cache-Control` ([`IMMUTABLE`] for hashed files, [`REVALIDATE`] for
///   the rest)
/// - an `ETag` (and `304` for `If-None-Match`)
/// - `X-Content-Type-Options: nosniff`
/// - `Cross-Origin-Resource-Policy: same-origin`
///
/// A page (an HTML file) also has these headers:
///
/// - its [`Policy`] as `Content-Security-Policy`, which lets in its inline
///   scripts by their hash
/// - `Referrer-Policy: same-origin`
/// - `Cross-Origin-Opener-Policy: same-origin`
/// - `X-Frame-Options: DENY`, while no page may frame it
///
/// ```
/// use sokkel_webapps::{MemoryFiles, Policy, WebApp};
///
/// let app = WebApp::new(MemoryFiles::new().with("index.html", "<!doctype html>"))
///     .policy(Policy::new().connect("https://tiles.example.org"))
///     .client_routes(["notes"]);
/// # drop(app);
/// ```
pub struct WebApp {
    files: Box<dyn Files>,
    policy: Policy,
    hashed: Vec<String>,
    routes: Vec<String>,
    referrer: Option<HeaderValue>,
    resources: Option<HeaderValue>,
    opener: Option<HeaderValue>,
    /// Each page's policy header, by the page's SHA-256: worked out once
    /// per version of a page, and still right after a rebuild.
    policies: Mutex<HashMap<[u8; 32], HeaderValue>>,
}

impl std::fmt::Debug for WebApp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebApp")
            .field("policy", &self.policy)
            .field("hashed", &self.hashed)
            .field("routes", &self.routes)
            .finish_non_exhaustive()
    }
}

impl WebApp {
    /// The app whose build is `files`, with these defaults: hashed files
    /// under `assets/` (Vite's), no client routes that look like files,
    /// and [`Policy::new`].
    ///
    /// ```
    /// use sokkel_webapps::{MemoryFiles, WebApp};
    ///
    /// let app = WebApp::new(MemoryFiles::new().with("index.html", "<!doctype html>"));
    /// assert!(app.page_policy("index.html").is_some());
    /// ```
    pub fn new(files: impl Files) -> WebApp {
        WebApp {
            files: Box::new(files),
            policy: Policy::new(),
            hashed: vec!["assets/".to_owned()],
            routes: Vec::new(),
            referrer: Some(HeaderValue::from_static("same-origin")),
            resources: Some(HeaderValue::from_static("same-origin")),
            opener: Some(HeaderValue::from_static("same-origin")),
            policies: Mutex::new(HashMap::new()),
        }
        .warmed()
    }

    /// The app whose build `E` is compiled into the binary by rust-embed's
    /// derive (the `rust-embed` feature). See
    /// [`Embedded`](crate::Embedded).
    ///
    /// ```
    /// use sokkel_webapps::rust_embed::Embed;
    /// use sokkel_webapps::WebApp;
    ///
    /// #[derive(Embed)]
    /// #[folder = "examples/web"]
    /// #[crate_path = "sokkel_webapps::rust_embed"]
    /// struct Build;
    ///
    /// let app = WebApp::embedded::<Build>();
    /// assert!(app.page_policy("index.html").unwrap().contains("'sha256-"));
    /// ```
    #[cfg(feature = "rust-embed")]
    pub fn embedded<E: rust_embed::RustEmbed + 'static>() -> WebApp {
        WebApp::new(crate::files::Embedded::<E>::new())
    }

    /// The app with `policy` on its pages, in place of [`Policy::new`].
    ///
    /// ```
    /// use sokkel_webapps::{MemoryFiles, Policy, WebApp};
    ///
    /// let app = WebApp::new(MemoryFiles::new().with("index.html", "<!doctype html>"))
    ///     .policy(Policy::new().image("https://tiles.example.org"));
    /// assert!(app.page_policy("index.html").unwrap().contains("https://tiles.example.org"));
    /// ```
    pub fn policy(mut self, policy: Policy) -> WebApp {
        self.policy = policy;
        self.forget_policies().warmed()
    }

    /// The folders whose files are named after their contents, in place of
    /// `assets/`. A browser keeps these files for a year ([`IMMUTABLE`]),
    /// and they are never answered with `index.html`. Each folder is a
    /// path in the build, such as `static/js`.
    ///
    /// ```
    /// use sokkel_webapps::{MemoryFiles, WebApp};
    ///
    /// let app = WebApp::new(MemoryFiles::new()).hashed_under(["static", "build/chunks"]);
    /// # drop(app);
    /// ```
    pub fn hashed_under<I, P>(mut self, folders: I) -> WebApp
    where
        I: IntoIterator<Item = P>,
        P: Into<String>,
    {
        self.hashed = folders
            .into_iter()
            .map(|folder| {
                let folder = folder.into();
                format!("{}/", folder.trim_matches('/'))
            })
            .filter(|folder| folder != "/")
            .collect();
        self
    }

    /// The first parts of the app's own routes whose paths can end in what
    /// looks like a file's name. With `pages`, `pages/notes/a.md` is a
    /// route and gets `index.html`. For other paths, a missing name with
    /// an extension is `404`. A path under a folder of hashed files is
    /// always a file, whatever this says.
    ///
    /// ```
    /// use sokkel_webapps::{MemoryFiles, WebApp};
    ///
    /// let app = WebApp::new(MemoryFiles::new()).client_routes(["pages", "files"]);
    /// # drop(app);
    /// ```
    pub fn client_routes<I, R>(mut self, routes: I) -> WebApp
    where
        I: IntoIterator<Item = R>,
        R: Into<String>,
    {
        self.routes = routes
            .into_iter()
            .map(|route| route.into().trim_matches('/').to_owned())
            .filter(|route| !route.is_empty())
            .collect();
        self
    }

    /// `Referrer-Policy` on pages: `same-origin` by default. If a person
    /// follows a link to another site, that site then does not know which
    /// page the link was on. `None` sends no header, and the browser's
    /// default applies.
    ///
    /// ```
    /// use http::HeaderValue;
    /// use sokkel_webapps::{MemoryFiles, WebApp};
    ///
    /// let app = WebApp::new(MemoryFiles::new())
    ///     .referrer_policy(Some(HeaderValue::from_static("strict-origin-when-cross-origin")));
    /// # drop(app);
    /// ```
    pub fn referrer_policy(mut self, value: Option<HeaderValue>) -> WebApp {
        self.referrer = value;
        self
    }

    /// `Cross-Origin-Resource-Policy` on every file: `same-origin` by
    /// default. A page on another site then cannot load the app's files
    /// into its own (an `<img>` or `<script>` sends no `Origin`).
    ///
    /// [`CrossSiteGuard`]'s `same_origin_resources` sends the same header
    /// on every answer. A guard around the app that sends it replaces this
    /// one. `None` sends no header. Use it for files that other sites
    /// embed, such as an icon.
    ///
    /// [`CrossSiteGuard`]: https://github.com/winterop-com/sokkel-rs/tree/main/crates/sokkel-accounts
    ///
    /// ```
    /// use http::HeaderValue;
    /// use sokkel_webapps::{MemoryFiles, WebApp};
    ///
    /// let app = WebApp::new(MemoryFiles::new())
    ///     .resource_policy(Some(HeaderValue::from_static("same-site")));
    /// # drop(app);
    /// ```
    pub fn resource_policy(mut self, value: Option<HeaderValue>) -> WebApp {
        self.resources = value;
        self
    }

    /// `Cross-Origin-Opener-Policy` on pages: `same-origin` by default. If
    /// a page on another site opened the app in a window, it then has no
    /// handle to that window. `None` sends no header. Use it for an app
    /// that signs in through another site's popup, which must reach back
    /// to the app.
    ///
    /// ```
    /// use sokkel_webapps::{MemoryFiles, WebApp};
    ///
    /// let app = WebApp::new(MemoryFiles::new()).opener_policy(None);
    /// # drop(app);
    /// ```
    pub fn opener_policy(mut self, value: Option<HeaderValue>) -> WebApp {
        self.opener = value;
        self
    }

    /// The `Content-Security-Policy` that the page at `path` in the build
    /// is served with. It is the app's [`Policy`] with the hashes of the
    /// page's inline scripts. `None` when the build has no such file.
    ///
    /// ```
    /// use sokkel_webapps::{MemoryFiles, WebApp, script_hash};
    ///
    /// let app = WebApp::new(MemoryFiles::new().with("index.html", "<script>go()</script>"));
    /// assert!(app.page_policy("index.html").unwrap().contains(&script_hash("go()")));
    /// assert!(app.page_policy("missing.html").is_none());
    /// ```
    pub fn page_policy(&self, path: &str) -> Option<String> {
        let file = self.files.file(path)?;
        Some(
            self.policy_of(&file)
                .to_str()
                .unwrap_or_default()
                .to_owned(),
        )
    }

    /// Work out `index.html`'s policy now, at start-up, rather than at
    /// its first request.
    fn warmed(self) -> WebApp {
        if let Some(index) = self.files.file("index.html") {
            self.policy_of(&index);
        }
        self
    }

    fn forget_policies(self) -> WebApp {
        if let Ok(mut policies) = self.policies.lock() {
            policies.clear();
        }
        self
    }

    /// The policy header of the page `file`, from the cache when the page
    /// was seen before. Its sources are printable ASCII, and a script's
    /// hash is base64, so it always makes a header; were it ever not to,
    /// `default-src 'none'` stands in, refusing everything.
    fn policy_of(&self, file: &File) -> HeaderValue {
        if let Ok(policies) = self.policies.lock()
            && let Some(header) = policies.get(&file.sha256)
        {
            return header.clone();
        }
        let header =
            HeaderValue::from_str(&self.policy.header(&String::from_utf8_lossy(&file.data)))
                .unwrap_or_else(|_| HeaderValue::from_static("default-src 'none'"));
        if let Ok(mut policies) = self.policies.lock() {
            policies.insert(file.sha256, header.clone());
        }
        header
    }

    /// Whether a path the build lacks asks for a file rather than a route
    /// of the app.
    fn wants_a_file(&self, path: &str) -> bool {
        if self
            .hashed
            .iter()
            .any(|folder| path.starts_with(folder.as_str()))
        {
            return true;
        }
        let first = path.split('/').next().unwrap_or_default();
        let last = path.rsplit('/').next().unwrap_or_default();
        !self.routes.iter().any(|route| route == first) && last.contains('.')
    }

    /// The answer for `path` in the build (no leading `/`, decoded).
    fn answer(&self, asked: &str, headers: &HeaderMap) -> Response<Body> {
        let path = if asked.is_empty() || asked.ends_with('/') {
            format!("{asked}index.html")
        } else {
            asked.to_owned()
        };
        let (path, file) = match self.files.file(&path) {
            Some(file) => (path, file),
            None if self.wants_a_file(asked) => return not_found(),
            None => match self.files.file("index.html") {
                Some(file) => ("index.html".to_owned(), file),
                None => return not_found(),
            },
        };
        let kind = content_type(&path);
        let etag = etag(&file.sha256);
        let fresh = headers
            .get(IF_NONE_MATCH)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|tags| {
                tags.split(',')
                    .map(|t| t.trim().trim_start_matches("W/"))
                    .any(|t| t == etag || t == "*")
            });
        let hashed = self.hashed.iter().any(|f| path.starts_with(f.as_str()));
        let page = kind.starts_with("text/html").then(|| self.policy_of(&file));
        let mut response = if fresh {
            status(StatusCode::NOT_MODIFIED)
        } else {
            let mut response = Response::new(file.data);
            response
                .headers_mut()
                .insert(CONTENT_TYPE, HeaderValue::from_static(kind));
            response
        };
        let out = response.headers_mut();
        out.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
        out.insert(
            CACHE_CONTROL,
            HeaderValue::from_static(if hashed { IMMUTABLE } else { REVALIDATE }),
        );
        if let Ok(etag) = HeaderValue::from_str(&etag) {
            out.insert(ETAG, etag);
        }
        if let Some(value) = &self.resources {
            out.insert(CORP, value.clone());
        }
        if let Some(policy) = page {
            out.insert(CONTENT_SECURITY_POLICY, policy);
            if self.policy.forbids_framing() {
                out.insert(X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
            }
            if let Some(value) = &self.referrer {
                out.insert(REFERRER_POLICY, value.clone());
            }
            if let Some(value) = &self.opener {
                out.insert(COOP, value.clone());
            }
        }
        response
    }
}

/// Where an app is served: a host of its own or any other, and a path.
#[derive(Debug)]
struct Mount {
    /// The host name, lowercase, without a port; `None` for any host no
    /// app claims.
    host: Option<String>,
    /// `/`, or a path ending in `/` such as `/admin/`.
    prefix: String,
    app: WebApp,
}

/// The web apps that a server serves. Each is under a path (`/`,
/// `/admin/`) and, if it has one, on a host of its own. Some paths are not
/// answered by any app: `/api` by default.
///
/// A request is answered by one of the apps of its host. If
/// [`on_host`](WebApps::on_host) names the host, these are the apps on
/// that host. If not, they are the apps mounted only [`at`](WebApps::at) a
/// path. Among them, the app with the longest path that holds the
/// request's path answers.
///
/// Thus a host of its own serves only its apps, and no other host serves
/// them. Pages on one host share the browser's cookies and storage, so a
/// script injected into one app could act with the sign-in of another.
///
/// - A request for an app's path without its `/` (`/admin`) is redirected
///   there (`308`).
/// - What no app answers is `404`.
/// - Anything under a [reserved](WebApps::reserve) path is also `404`,
///   never an app's `index.html`. Thus a mistyped API path does not get a
///   page.
/// - Only `GET` and `HEAD` are answered. Anything else is `405`.
/// - A path is decoded before it is looked up. One with a `.` or `..`
///   part, a backslash or a NUL is `404`.
///
/// With the `axum` feature, `WebApps` is a tower service.
/// `Router::fallback_service` mounts it beside the API, and
/// [`router`](WebApps::router) makes a `Router` of it.
///
/// ```
/// use sokkel_webapps::{MemoryFiles, WebApp, WebApps};
///
/// let app = WebApp::new(MemoryFiles::new().with("index.html", "<!doctype html><p>App</p>"));
/// let admin = WebApp::new(MemoryFiles::new().with("index.html", "<!doctype html><p>Admin</p>"));
/// let apps = WebApps::new().at("/", app).on_host("admin.example.org", "/", admin);
///
/// let get = |host: &str, path: &str| {
///     let request = http::Request::get(path).header("host", host).body(()).unwrap();
///     apps.answer(&request)
/// };
/// assert_eq!(&*get("example.org", "/notes/7").into_body(), b"<!doctype html><p>App</p>");
/// assert_eq!(&*get("admin.example.org:8443", "/").into_body(), b"<!doctype html><p>Admin</p>");
/// assert_eq!(get("example.org", "/api/nope").status(), 404);
/// ```
#[derive(Clone, Debug)]
pub struct WebApps {
    mounts: Arc<[Arc<Mount>]>,
    reserved: Arc<[String]>,
}

impl Default for WebApps {
    fn default() -> Self {
        WebApps::new()
    }
}

impl WebApps {
    /// No apps. `/api` is reserved.
    ///
    /// ```
    /// use sokkel_webapps::WebApps;
    ///
    /// let apps = WebApps::new();
    /// let request = http::Request::get("/").body(()).unwrap();
    /// assert_eq!(apps.answer(&request).status(), 404);
    /// ```
    pub fn new() -> WebApps {
        WebApps {
            mounts: Arc::new([]),
            reserved: Arc::new(["/api".to_owned()]),
        }
    }

    /// These apps with `app` at `prefix` (`/`, or `/admin`) on any host
    /// that no app claims. Its files are under the prefix
    /// (`/admin/assets/...`). Thus a build for a path other than `/` must
    /// load them by relative paths (Vite's `base: './'`) or name its path
    /// (`base: '/admin/'`).
    ///
    /// ```
    /// use sokkel_webapps::{MemoryFiles, WebApp, WebApps};
    ///
    /// let apps = WebApps::new()
    ///     .at("/", WebApp::new(MemoryFiles::new().with("index.html", "app")))
    ///     .at("/admin", WebApp::new(MemoryFiles::new().with("index.html", "admin")));
    /// let request = http::Request::get("/admin/users/3").body(()).unwrap();
    /// assert_eq!(&*apps.answer(&request).into_body(), b"admin");
    /// ```
    pub fn at(self, prefix: &str, app: WebApp) -> WebApps {
        self.mount(None, prefix, app)
    }

    /// These apps with `app` at `prefix` on the host `host`, which then
    /// serves only its own apps. The host is a name, for any port, in
    /// upper or lower case.
    ///
    /// ```
    /// use sokkel_webapps::{MemoryFiles, WebApp, WebApps};
    ///
    /// let apps = WebApps::new()
    ///     .at("/", WebApp::new(MemoryFiles::new().with("index.html", "app")))
    ///     .on_host("Admin.Example.org", "/", WebApp::new(MemoryFiles::new().with("index.html", "admin")));
    /// let request = http::Request::get("/").header("host", "admin.example.org").body(()).unwrap();
    /// assert_eq!(&*apps.answer(&request).into_body(), b"admin");
    /// ```
    pub fn on_host(self, host: &str, prefix: &str, app: WebApp) -> WebApps {
        let host = host_name(host).to_ascii_lowercase();
        self.mount(Some(host), prefix, app)
    }

    fn mount(self, host: Option<String>, prefix: &str, app: WebApp) -> WebApps {
        let trimmed = prefix.trim_matches('/');
        let prefix = if trimmed.is_empty() {
            "/".to_owned()
        } else {
            format!("/{trimmed}/")
        };
        let mut mounts = self.mounts.to_vec();
        mounts.push(Arc::new(Mount { host, prefix, app }));
        WebApps {
            mounts: mounts.into(),
            reserved: self.reserved,
        }
    }

    /// These apps with `prefix` also reserved. Anything at it or under it
    /// gets `404`, not an answer from an app.
    ///
    /// ```
    /// use sokkel_webapps::{MemoryFiles, WebApp, WebApps};
    ///
    /// let apps = WebApps::new()
    ///     .reserve("/metrics")
    ///     .at("/", WebApp::new(MemoryFiles::new().with("index.html", "app")));
    /// let request = http::Request::get("/metrics/x").body(()).unwrap();
    /// assert_eq!(apps.answer(&request).status(), 404);
    /// ```
    pub fn reserve(self, prefix: &str) -> WebApps {
        let mut reserved = self.reserved.to_vec();
        let prefix = format!("/{}", prefix.trim_matches('/'));
        if prefix != "/" && !reserved.contains(&prefix) {
            reserved.push(prefix);
        }
        WebApps {
            mounts: self.mounts,
            reserved: reserved.into(),
        }
    }

    /// These apps with no path reserved. `/api` is then also not reserved.
    ///
    /// ```
    /// use sokkel_webapps::{MemoryFiles, WebApp, WebApps};
    ///
    /// let apps = WebApps::new()
    ///     .unreserved()
    ///     .at("/", WebApp::new(MemoryFiles::new().with("index.html", "app")));
    /// let request = http::Request::get("/api").body(()).unwrap();
    /// assert_eq!(apps.answer(&request).status(), 200);
    /// ```
    pub fn unreserved(self) -> WebApps {
        WebApps {
            mounts: self.mounts,
            reserved: Arc::new([]),
        }
    }

    /// The answer to `request`: a file of an app, an app's `index.html`, a
    /// redirect to an app's path, or a refusal. `HEAD` gets the headers
    /// that `GET` would, with its `Content-Length`, and no body.
    ///
    /// ```
    /// use sokkel_webapps::{MemoryFiles, WebApp, WebApps};
    ///
    /// let apps = WebApps::new().at("/", WebApp::new(MemoryFiles::new().with("index.html", "<p>app</p>")));
    /// let response = apps.answer(&http::Request::get("/").body(()).unwrap());
    /// assert_eq!(response.headers()["content-type"], "text/html; charset=utf-8");
    /// assert_eq!(response.headers()["cache-control"], "no-cache");
    /// ```
    pub fn answer<B>(&self, request: &Request<B>) -> Response<Body> {
        if request.method() != Method::GET && request.method() != Method::HEAD {
            let mut response = status(StatusCode::METHOD_NOT_ALLOWED);
            response
                .headers_mut()
                .insert(http::header::ALLOW, HeaderValue::from_static("GET, HEAD"));
            return response;
        }
        let Some(path) = decode(request.uri().path()) else {
            return not_found();
        };
        if self.reserved.iter().any(|r| {
            path == *r
                || path
                    .strip_prefix(r.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
        }) {
            return not_found();
        }
        let host = request
            .headers()
            .get(HOST)
            .and_then(|h| h.to_str().ok())
            .or_else(|| request.uri().authority().map(|a| a.as_str()))
            .map(|h| host_name(h).to_ascii_lowercase());
        let claimed = host
            .as_deref()
            .is_some_and(|h| self.mounts.iter().any(|m| m.host.as_deref() == Some(h)));
        let ours = |m: &&Arc<Mount>| {
            if claimed {
                m.host.as_deref() == host.as_deref()
            } else {
                m.host.is_none()
            }
        };
        // `/admin` is sent to `/admin/`, where its relative paths resolve.
        let bare = format!("{path}/");
        if let Some(mount) = self.mounts.iter().filter(ours).find(|m| m.prefix == bare) {
            let mut response = status(StatusCode::PERMANENT_REDIRECT);
            let target = match request.uri().query() {
                Some(query) => format!("{}?{query}", mount.prefix),
                None => mount.prefix.clone(),
            };
            if let Ok(target) = HeaderValue::from_str(&target) {
                response.headers_mut().insert(LOCATION, target);
            }
            return response;
        }
        let Some(mount) = self
            .mounts
            .iter()
            .filter(ours)
            .filter(|m| path.starts_with(m.prefix.as_str()))
            .max_by_key(|m| m.prefix.len())
        else {
            return not_found();
        };
        let mut response = mount
            .app
            .answer(&path[mount.prefix.len()..], request.headers());
        if request.method() == Method::HEAD {
            let length = HeaderValue::from(response.body().len());
            *response.body_mut() = Body::Borrowed(&[]);
            if response.status() == StatusCode::OK {
                response.headers_mut().insert(CONTENT_LENGTH, length);
            }
        }
        response
    }
}

/// An answer of `status` alone, with `nosniff`.
fn status(status: StatusCode) -> Response<Body> {
    let mut response = Response::new(Body::Borrowed(&[]));
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    response
}

fn not_found() -> Response<Body> {
    status(StatusCode::NOT_FOUND)
}

/// The name in a `Host`, without its port: `[::1]` of `[::1]:8080`.
fn host_name(host: &str) -> &str {
    let host = host.trim();
    if host.starts_with('[') {
        return host.find(']').map_or(host, |end| &host[..=end]);
    }
    match host.rsplit_once(':') {
        Some((name, port)) if port.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => host,
    }
}

/// A request's path decoded, or `None` when it is not a path any app
/// holds: not UTF-8, or with a `.` or `..` part, a backslash or a NUL.
fn decode(path: &str) -> Option<String> {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                let hex = |b: u8| char::from(b).to_digit(16);
                let hi = hex(*bytes.get(i + 1)?)?;
                let lo = hex(*bytes.get(i + 2)?)?;
                out.push(u8::try_from(hi * 16 + lo).ok()?);
                i += 3;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    let path = String::from_utf8(out).ok()?;
    let fine = path.starts_with('/')
        && !path.contains(['\\', '\0'])
        && path.split('/').all(|part| part != "." && part != "..");
    fine.then_some(path)
}

/// A strong ETag of a file's SHA-256: the first 16 bytes, in hex.
fn etag(sha256: &[u8; 32]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(34);
    out.push('"');
    for b in &sha256[..16] {
        out.push(char::from(DIGITS[usize::from(b >> 4)]));
        out.push(char::from(DIGITS[usize::from(b & 0xf)]));
    }
    out.push('"');
    out
}

/// The `Content-Type` of a file by its extension, with a charset for text.
/// It knows the types that a web build holds. The rest are
/// `application/octet-stream`, which a browser does not run because of
/// `nosniff`.
///
/// ```
/// use sokkel_webapps::content_type;
///
/// assert_eq!(content_type("index.html"), "text/html; charset=utf-8");
/// assert_eq!(content_type("assets/index-4f2a1c.js"), "text/javascript; charset=utf-8");
/// assert_eq!(content_type("assets/inter.woff2"), "font/woff2");
/// assert_eq!(content_type("LICENSE"), "application/octet-stream");
/// ```
pub fn content_type(path: &str) -> &'static str {
    let name = path.rsplit('/').next().unwrap_or_default();
    let extension = match name.rsplit_once('.') {
        Some((_, extension)) => extension.to_ascii_lowercase(),
        None => return "application/octet-stream",
    };
    match extension.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" | "cjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "webmanifest" => "application/manifest+json",
        "txt" => "text/plain; charset=utf-8",
        "md" => "text/markdown; charset=utf-8",
        "csv" => "text/csv; charset=utf-8",
        "xml" => "application/xml",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "wasm" => "application/wasm",
        "pdf" => "application/pdf",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "ogg" => "audio/ogg",
        "wav" => "audio/wav",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_decoded_and_dot_parts_refused() {
        assert_eq!(decode("/a%20b/c.js").as_deref(), Some("/a b/c.js"));
        assert_eq!(decode("/caf%C3%A9").as_deref(), Some("/café"));
        for bad in [
            "/../x",
            "/a/%2e%2e/x",
            "/a/./x",
            "/a%5cb",
            "/a%00",
            "/%ff",
            "/%2",
            "x",
        ] {
            assert_eq!(decode(bad), None, "{bad}");
        }
    }

    #[test]
    fn host_names_lose_their_port() {
        assert_eq!(host_name("example.org:8080"), "example.org");
        assert_eq!(host_name("example.org"), "example.org");
        assert_eq!(host_name("[::1]:8080"), "[::1]");
        assert_eq!(host_name("[::1]"), "[::1]");
    }

    #[test]
    fn etags_are_quoted_hex() {
        let mut sha = [0u8; 32];
        sha[0] = 0xab;
        sha[15] = 0x01;
        assert_eq!(etag(&sha), "\"ab000000000000000000000000000001\"");
    }
}
