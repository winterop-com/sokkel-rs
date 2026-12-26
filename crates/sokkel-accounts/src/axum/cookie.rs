//! The session in a cookie: which cookie a request's session is in, and the
//! `Set-Cookie` headers that keep and end it.

use std::convert::Infallible;
use std::time::Duration;

use axum::http::header::{ORIGIN, SET_COOKIE};
use axum::http::{HeaderMap, HeaderName, HeaderValue};
use axum::response::{IntoResponseParts, ResponseParts};

use super::cookie_token;
use super::guard::same_origin;
use crate::SessionToken;

/// How long a browser keeps the cookie by default: 400 days, the most
/// browsers allow. The server decides when the session itself ends.
const KEEP_FOR: Duration = Duration::from_secs(400 * 24 * 60 * 60);

/// The longest client name a request may give.
const CLIENT_NAME_MAX: usize = 32;

/// When a browser sends the cookie with a request that another site
/// started.
///
/// ```
/// use sokkel_accounts::axum::SameSite;
///
/// assert_eq!(SameSite::default(), SameSite::Lax);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SameSite {
    /// Sent when a person follows a link from another site (a top-level
    /// `GET`), but not with the forms, frames or scripts of that site.
    #[default]
    Lax,
    /// Never sent with a request that another site started. This includes
    /// a followed link.
    Strict,
}

impl SameSite {
    fn as_str(self) -> &'static str {
        match self {
            SameSite::Lax => "Lax",
            SameSite::Strict => "Strict",
        }
    }
}

/// Whether the cookie carries `Secure`, which a browser keeps only over
/// HTTPS.
///
/// ```
/// use sokkel_accounts::axum::Secure;
///
/// assert_eq!(Secure::default(), Secure::FromRequest);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Secure {
    /// Always: for a server that is reached only over HTTPS.
    Always,
    /// Never: for plain HTTP, such as development by IP address.
    Never,
    /// When the request came over HTTPS: its `Origin` is `https://`, or a
    /// proxy in front says so in `X-Forwarded-Proto`.
    #[default]
    FromRequest,
}

/// The cookie that keeps the session of a browser: its name, its
/// attributes, and which requests it counts on.
///
/// By default, a cookie counts only on a request that names its client in
/// a header ([`CLIENT_HEADER`](SessionCookie::CLIENT_HEADER), `X-Client`).
/// That name picks the cookie: `session_web` for `X-Client: web`. Thus
/// each app in one browser keeps its own session.
///
/// A page on another site cannot send that header unless the server
/// consents (a CORS preflight that it grants). Thus a request that such a
/// page forges never carries a session, as long as the server grants no
/// such consent. See the [crate
/// guide](crate#cookies-and-cross-site-requests).
///
/// [`without_client_header`](SessionCookie::without_client_header) makes
/// it one cookie that counts on every request. Use it for a server that
/// relies on [`CrossSiteGuard`](super::CrossSiteGuard) alone.
///
/// The cookie has these attributes:
///
/// - `HttpOnly`, so no script reads it
/// - `SameSite=Lax` by default
/// - `Path=/` by default
/// - `Secure` when the request came over HTTPS, by default
/// - a `Max-Age` of 400 days by default (the server's
///   [`SessionPolicy`](crate::SessionPolicy) decides when the session
///   ends)
///
/// ```
/// use axum::http::{HeaderMap, HeaderValue, header::COOKIE};
/// use sokkel_accounts::axum::{SameSite, SessionCookie};
///
/// let cookie = SessionCookie::new("session").path("/api").same_site(SameSite::Strict);
///
/// let mut headers = HeaderMap::new();
/// headers.insert(COOKIE, HeaderValue::from_static("session_web=abc123"));
/// assert_eq!(cookie.token(&headers), None, "no client named, no session");
/// headers.insert("x-client", HeaderValue::from_static("web"));
/// assert_eq!(cookie.token(&headers), Some("abc123"));
///
/// let set = cookie.set(&headers, "abc123");
/// assert_eq!(
///     set.header().unwrap(),
///     "session_web=abc123; Path=/api; Max-Age=34560000; HttpOnly; SameSite=Strict"
/// );
/// ```
#[derive(Clone, Debug)]
pub struct SessionCookie {
    name: String,
    client_header: Option<HeaderName>,
    clients: Vec<String>,
    path: String,
    same_site: SameSite,
    secure: Secure,
    max_age: Duration,
}

impl SessionCookie {
    /// The header in which a client names itself by default: `x-client`.
    ///
    /// ```
    /// use sokkel_accounts::axum::SessionCookie;
    ///
    /// assert_eq!(SessionCookie::CLIENT_HEADER, "x-client");
    /// ```
    pub const CLIENT_HEADER: &'static str = "x-client";

    /// A session cookie named `name`, with the defaults above. The cookie
    /// of each client is `name_<client>`. A name has letters, digits, `_`
    /// and `-`. With any other character, no cookie is read or set.
    ///
    /// ```
    /// use axum::http::HeaderMap;
    /// use sokkel_accounts::axum::SessionCookie;
    ///
    /// let cookie = SessionCookie::new("session");
    /// let mut headers = HeaderMap::new();
    /// headers.insert("x-client", "admin".parse().unwrap());
    /// assert_eq!(cookie.cookie_name(&headers).as_deref(), Some("session_admin"));
    /// ```
    pub fn new(name: impl Into<String>) -> SessionCookie {
        SessionCookie {
            name: name.into(),
            client_header: Some(HeaderName::from_static(Self::CLIENT_HEADER)),
            clients: Vec::new(),
            path: "/".to_owned(),
            same_site: SameSite::default(),
            secure: Secure::default(),
            max_age: KEEP_FOR,
        }
    }

    /// The header in which a client names itself, instead of `X-Client`.
    ///
    /// ```
    /// use axum::http::{HeaderMap, HeaderName};
    /// use sokkel_accounts::axum::SessionCookie;
    ///
    /// let cookie = SessionCookie::new("session").client_header(HeaderName::from_static("x-app"));
    /// let mut headers = HeaderMap::new();
    /// headers.insert("x-app", "web".parse().unwrap());
    /// assert_eq!(cookie.client(&headers), Some("web"));
    /// ```
    pub fn client_header(mut self, name: HeaderName) -> SessionCookie {
        self.client_header = Some(name);
        self
    }

    /// One cookie, `name`, that counts on every request. No header picks
    /// it. A forged request from another site then carries the session, so
    /// guard the routes with [`CrossSiteGuard`](super::CrossSiteGuard).
    ///
    /// ```
    /// use axum::http::{HeaderMap, HeaderValue, header::COOKIE};
    /// use sokkel_accounts::axum::SessionCookie;
    ///
    /// let cookie = SessionCookie::new("session").without_client_header();
    /// let mut headers = HeaderMap::new();
    /// headers.insert(COOKIE, HeaderValue::from_static("session=abc123"));
    /// assert_eq!(cookie.token(&headers), Some("abc123"));
    /// ```
    pub fn without_client_header(mut self) -> SessionCookie {
        self.client_header = None;
        self
    }

    /// The only client names that count. By default, any well-formed name
    /// counts (letters, digits, `_` and `-`, at most 32).
    ///
    /// ```
    /// use axum::http::HeaderMap;
    /// use sokkel_accounts::axum::SessionCookie;
    ///
    /// let cookie = SessionCookie::new("session").clients(["web", "admin"]);
    /// let mut headers = HeaderMap::new();
    /// headers.insert("x-client", "other".parse().unwrap());
    /// assert_eq!(cookie.client(&headers), None);
    /// ```
    pub fn clients<I, C>(mut self, clients: I) -> SessionCookie
    where
        I: IntoIterator<Item = C>,
        C: Into<String>,
    {
        self.clients = clients.into_iter().map(Into::into).collect();
        self
    }

    /// The paths that the browser sends the cookie to: `/` by default. For
    /// an API under `/api`, set that path. The browser then does not send
    /// the cookie to other paths of the host.
    ///
    /// ```
    /// use sokkel_accounts::axum::SessionCookie;
    ///
    /// let cookie = SessionCookie::new("session").without_client_header().path("/api");
    /// let set = cookie.set(&Default::default(), "t");
    /// assert!(set.header().unwrap().to_str().unwrap().contains("; Path=/api;"));
    /// ```
    pub fn path(mut self, path: impl Into<String>) -> SessionCookie {
        self.path = path.into();
        self
    }

    /// When the browser sends it with a request that another site started:
    /// [`SameSite::Lax`] by default.
    ///
    /// ```
    /// use sokkel_accounts::axum::{SameSite, SessionCookie};
    ///
    /// let cookie = SessionCookie::new("session").without_client_header().same_site(SameSite::Strict);
    /// let set = cookie.set(&Default::default(), "t");
    /// assert!(set.header().unwrap().to_str().unwrap().contains("SameSite=Strict"));
    /// ```
    pub fn same_site(mut self, same_site: SameSite) -> SessionCookie {
        self.same_site = same_site;
        self
    }

    /// Whether it carries `Secure`: [`Secure::FromRequest`] by default.
    ///
    /// ```
    /// use sokkel_accounts::axum::{Secure, SessionCookie};
    ///
    /// let cookie = SessionCookie::new("session").without_client_header().secure(Secure::Always);
    /// let set = cookie.set(&Default::default(), "t");
    /// assert!(set.header().unwrap().to_str().unwrap().ends_with("; Secure"));
    /// ```
    pub fn secure(mut self, secure: Secure) -> SessionCookie {
        self.secure = secure;
        self
    }

    /// How long the browser keeps it (`Max-Age`, in whole seconds): 400
    /// days by default. The session can end sooner, by the server's policy
    /// or by sign-out. A cookie for an ended session is answered `401`.
    ///
    /// ```
    /// use std::time::Duration;
    /// use sokkel_accounts::axum::SessionCookie;
    ///
    /// let cookie = SessionCookie::new("session").without_client_header().max_age(Duration::from_secs(3600));
    /// let set = cookie.set(&Default::default(), "t");
    /// assert!(set.header().unwrap().to_str().unwrap().contains("Max-Age=3600"));
    /// ```
    pub fn max_age(mut self, max_age: Duration) -> SessionCookie {
        self.max_age = max_age;
        self
    }

    /// The client that a request names in the client header, if that
    /// client counts. None without a client header.
    ///
    /// ```
    /// use axum::http::HeaderMap;
    /// use sokkel_accounts::axum::SessionCookie;
    ///
    /// let cookie = SessionCookie::new("session");
    /// let mut headers = HeaderMap::new();
    /// assert_eq!(cookie.client(&headers), None);
    /// headers.insert("x-client", "web".parse().unwrap());
    /// assert_eq!(cookie.client(&headers), Some("web"));
    /// headers.insert("x-client", "not a name".parse().unwrap());
    /// assert_eq!(cookie.client(&headers), None);
    /// ```
    pub fn client<'h>(&self, headers: &'h HeaderMap) -> Option<&'h str> {
        let header = self.client_header.as_ref()?;
        let client = headers.get(header)?.to_str().ok()?.trim();
        self.counts(client).then_some(client)
    }

    /// The name of the cookie that has the session of a request. It is the
    /// cookie of the named client, or the one cookie without a client
    /// header. None for a request that names no client that counts.
    ///
    /// ```
    /// use axum::http::HeaderMap;
    /// use sokkel_accounts::axum::SessionCookie;
    ///
    /// let headers = HeaderMap::new();
    /// assert_eq!(SessionCookie::new("session").cookie_name(&headers), None);
    /// let one = SessionCookie::new("session").without_client_header();
    /// assert_eq!(one.cookie_name(&headers).as_deref(), Some("session"));
    /// ```
    pub fn cookie_name(&self, headers: &HeaderMap) -> Option<String> {
        if self.client_header.is_some() {
            self.name_for(self.client(headers)?)
        } else {
            self.named()
        }
    }

    /// The session token in the cookie of a request. The cookie is the one
    /// that [`cookie_name`](SessionCookie::cookie_name) names. None when
    /// it is not there or is empty.
    ///
    /// ```
    /// use axum::http::{HeaderMap, HeaderValue, header::COOKIE};
    /// use sokkel_accounts::axum::SessionCookie;
    ///
    /// let cookie = SessionCookie::new("session");
    /// let mut headers = HeaderMap::new();
    /// headers.insert("x-client", HeaderValue::from_static("web"));
    /// headers.insert(COOKIE, HeaderValue::from_static("session_admin=a; session_web=w"));
    /// assert_eq!(cookie.token(&headers), Some("w"));
    /// ```
    pub fn token<'h>(&self, headers: &'h HeaderMap) -> Option<&'h str> {
        cookie_token(headers, &self.cookie_name(headers)?)
    }

    /// The session token in the cookie of a WebSocket handshake. It is
    /// taken only when the handshake's `Origin` names its `Host`
    /// ([`same_origin`]). Thus a page on another host cannot open a socket
    /// with the session. This includes a sibling under the same domain.
    ///
    /// A page cannot make a browser set a header on a handshake. Thus the
    /// client is named some other way, such as in the query (`client`).
    /// Without a client header, `client` is ignored.
    ///
    /// A proxy in front must pass `Host` on as the browser sent it. If it
    /// does not, no handshake gets its cookie.
    ///
    /// ```
    /// use axum::http::{HeaderMap, HeaderValue, header::{COOKIE, HOST, ORIGIN}};
    /// use sokkel_accounts::axum::SessionCookie;
    ///
    /// let cookie = SessionCookie::new("session");
    /// let mut headers = HeaderMap::new();
    /// headers.insert(COOKIE, HeaderValue::from_static("session_web=w"));
    /// headers.insert(HOST, HeaderValue::from_static("example.org"));
    /// headers.insert(ORIGIN, HeaderValue::from_static("https://example.org"));
    /// assert_eq!(cookie.handshake_token(&headers, Some("web")), Some("w"));
    /// headers.insert(ORIGIN, HeaderValue::from_static("https://elsewhere.example"));
    /// assert_eq!(cookie.handshake_token(&headers, Some("web")), None);
    /// ```
    pub fn handshake_token<'h>(
        &self,
        headers: &'h HeaderMap,
        client: Option<&str>,
    ) -> Option<&'h str> {
        if !same_origin(headers) {
            return None;
        }
        let name = if self.client_header.is_some() {
            let client = client.map(str::trim).filter(|c| self.counts(c))?;
            self.name_for(client)?
        } else {
            self.named()?
        };
        cookie_token(headers, &name)
    }

    /// Hands a new session to the client. If the cookie of the request is
    /// known (it names a client, or there is no client header), the token
    /// goes into the cookie. None is then left for the answer. For any
    /// other request (a script, an app that keeps its own token), the
    /// token stays for the answer and no cookie is set.
    ///
    /// ```
    /// use axum::http::{HeaderMap, HeaderValue};
    /// use sokkel_accounts::SessionToken;
    /// use sokkel_accounts::axum::SessionCookie;
    ///
    /// let cookie = SessionCookie::new("session");
    /// let (set, token) = cookie.hand_over(&HeaderMap::new(), SessionToken::from("t"));
    /// assert!(set.header().is_none());
    /// assert_eq!(token.unwrap().as_str(), "t");
    ///
    /// let mut headers = HeaderMap::new();
    /// headers.insert("x-client", HeaderValue::from_static("web"));
    /// let (set, token) = cookie.hand_over(&headers, SessionToken::from("t"));
    /// assert!(set.header().is_some());
    /// assert!(token.is_none());
    /// ```
    pub fn hand_over(
        &self,
        headers: &HeaderMap,
        token: SessionToken,
    ) -> (SetCookie, Option<SessionToken>) {
        let set = self.set(headers, token.as_str());
        if set.header().is_some() {
            (set, None)
        } else {
            (set, Some(token))
        }
    }

    /// The `Set-Cookie` that keeps `token` in the cookie of the request.
    /// None for a request whose cookie is not known. As a part of an axum
    /// answer, it adds the header, or nothing.
    ///
    /// ```
    /// use axum::http::{HeaderMap, HeaderValue, header::ORIGIN};
    /// use sokkel_accounts::axum::SessionCookie;
    ///
    /// let cookie = SessionCookie::new("session").without_client_header();
    /// let mut headers = HeaderMap::new();
    /// headers.insert(ORIGIN, HeaderValue::from_static("https://example.org"));
    /// assert_eq!(
    ///     cookie.set(&headers, "abc123").header().unwrap(),
    ///     "session=abc123; Path=/; Max-Age=34560000; HttpOnly; SameSite=Lax; Secure"
    /// );
    /// ```
    pub fn set(&self, headers: &HeaderMap, token: &str) -> SetCookie {
        self.header(headers, token, self.max_age.as_secs())
    }

    /// The `Set-Cookie` that ends the cookie of the request, for sign-out
    /// (which also ends the session). None for a request whose cookie is
    /// not known.
    ///
    /// ```
    /// use axum::http::{HeaderMap, HeaderValue};
    /// use sokkel_accounts::axum::{Secure, SessionCookie};
    ///
    /// let cookie = SessionCookie::new("session").secure(Secure::Never);
    /// let mut headers = HeaderMap::new();
    /// headers.insert("x-client", HeaderValue::from_static("web"));
    /// assert_eq!(
    ///     cookie.clear(&headers).header().unwrap(),
    ///     "session_web=; Path=/; Max-Age=0; HttpOnly; SameSite=Lax"
    /// );
    /// ```
    pub fn clear(&self, headers: &HeaderMap) -> SetCookie {
        self.header(headers, "", 0)
    }

    fn header(&self, headers: &HeaderMap, value: &str, max_age: u64) -> SetCookie {
        let Some(name) = self.cookie_name(headers) else {
            return SetCookie(None);
        };
        let secure = match self.secure {
            Secure::Always => true,
            Secure::Never => false,
            Secure::FromRequest => over_https(headers),
        };
        let text = format!(
            "{name}={value}; Path={path}; Max-Age={max_age}; HttpOnly; SameSite={same_site}{secure}",
            path = self.path,
            same_site = self.same_site.as_str(),
            secure = if secure { "; Secure" } else { "" },
        );
        // A path or token with `;` or a control character would make the
        // header mean something else: no cookie rather than that one.
        let safe = !value.contains(';') && !self.path.contains(';');
        SetCookie(safe.then(|| HeaderValue::from_str(&text).ok()).flatten())
    }

    /// Whether `client` is a client whose cookie counts.
    fn counts(&self, client: &str) -> bool {
        is_token(client)
            && client.len() <= CLIENT_NAME_MAX
            && (self.clients.is_empty() || self.clients.iter().any(|c| c == client))
    }

    /// The cookie's name for `client`.
    fn name_for(&self, client: &str) -> Option<String> {
        is_token(&self.name).then(|| format!("{}_{client}", self.name))
    }

    /// The one cookie's name, without a client header.
    fn named(&self) -> Option<String> {
        is_token(&self.name).then(|| self.name.clone())
    }
}

/// A `Set-Cookie` header to send, or none. It comes from
/// [`SessionCookie::set`], [`clear`](SessionCookie::clear) or
/// [`hand_over`](SessionCookie::hand_over). As a part of an axum answer,
/// it appends the header, or adds nothing.
///
/// ```
/// use axum::http::{HeaderMap, HeaderValue, StatusCode};
/// use axum::response::IntoResponse;
/// use sokkel_accounts::axum::{SessionCookie, SetCookie};
///
/// fn signed_out(cookie: &SessionCookie, headers: &HeaderMap) -> impl IntoResponse {
///     (cookie.clear(headers), StatusCode::NO_CONTENT)
/// }
///
/// let mut headers = HeaderMap::new();
/// headers.insert("x-client", HeaderValue::from_static("web"));
/// let response = signed_out(&SessionCookie::new("session"), &headers).into_response();
/// assert!(response.headers().contains_key("set-cookie"));
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SetCookie(Option<HeaderValue>);

impl SetCookie {
    /// The header's value, if there is one to send.
    ///
    /// ```
    /// use sokkel_accounts::axum::SetCookie;
    ///
    /// assert!(SetCookie::default().header().is_none());
    /// ```
    pub fn header(&self) -> Option<&HeaderValue> {
        self.0.as_ref()
    }
}

impl IntoResponseParts for SetCookie {
    type Error = Infallible;

    fn into_response_parts(self, mut parts: ResponseParts) -> Result<ResponseParts, Infallible> {
        if let Some(value) = self.0 {
            parts.headers_mut().append(SET_COOKIE, value);
        }
        Ok(parts)
    }
}

/// Whether `text` is a cookie or client name: letters, digits, `_` and
/// `-`, at least one.
fn is_token(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Whether the request came over HTTPS, as far as a browser or a proxy in
/// front says: an `https://` origin, or `X-Forwarded-Proto: https`.
fn over_https(headers: &HeaderMap) -> bool {
    let origin = headers
        .get(ORIGIN)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|o| {
            o.get(..8)
                .is_some_and(|s| s.eq_ignore_ascii_case("https://"))
        });
    let forwarded = headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .is_some_and(|proto| proto.trim().eq_ignore_ascii_case("https"));
    origin || forwarded
}

#[cfg(test)]
mod tests {
    use axum::http::header::{COOKIE, HOST};

    use super::*;

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (name, value) in pairs {
            h.append(*name, HeaderValue::from_str(value).unwrap());
        }
        h
    }

    #[test]
    fn a_cookie_counts_only_for_the_client_a_request_names() {
        let cookie = SessionCookie::new("app");
        let named = headers(&[("x-client", "web"), ("cookie", "app_admin=a; app_web=w")]);
        assert_eq!(cookie.token(&named), Some("w"));
        let unnamed = headers(&[("cookie", "app_web=w")]);
        assert_eq!(cookie.token(&unnamed), None);
        let odd = headers(&[("x-client", "we b"), ("cookie", "app_we b=w")]);
        assert_eq!(cookie.token(&odd), None);
        let long = "a".repeat(33);
        let too_long = headers(&[("x-client", &long), ("cookie", "app_a=w")]);
        assert_eq!(cookie.token(&too_long), None);
        let cleared = headers(&[("x-client", "web"), ("cookie", "app_web=")]);
        assert_eq!(cookie.token(&cleared), None);

        let listed = SessionCookie::new("app").clients(["admin"]);
        assert_eq!(listed.token(&named), None);
        let admin = headers(&[("x-client", "admin"), ("cookie", "app_admin=a")]);
        assert_eq!(listed.token(&admin), Some("a"));
    }

    #[test]
    fn without_a_client_header_one_cookie_counts_everywhere() {
        let cookie = SessionCookie::new("app").without_client_header();
        let plain = headers(&[("cookie", "app=t")]);
        assert_eq!(cookie.token(&plain), Some("t"));
        let named = headers(&[("x-client", "web"), ("cookie", "app=t")]);
        assert_eq!(cookie.token(&named), Some("t"));
    }

    #[test]
    fn a_named_client_gets_its_cookie_and_no_token_in_the_answer() {
        let cookie = SessionCookie::new("app")
            .path("/api")
            .same_site(SameSite::Strict)
            .secure(Secure::Never);
        let (set, token) = cookie.hand_over(&headers(&[("x-client", "ops")]), "t".into());
        assert_eq!(token, None);
        assert_eq!(
            set.header().unwrap(),
            "app_ops=t; Path=/api; Max-Age=34560000; HttpOnly; SameSite=Strict"
        );
        let (set, token) = cookie.hand_over(&HeaderMap::new(), "t".into());
        assert_eq!(token.map(SessionToken::into_string).as_deref(), Some("t"));
        assert_eq!(set.header(), None);
        let cleared = cookie
            .secure(Secure::Always)
            .clear(&headers(&[("x-client", "admin")]));
        assert_eq!(
            cleared.header().unwrap(),
            "app_admin=; Path=/api; Max-Age=0; HttpOnly; SameSite=Strict; Secure"
        );
    }

    #[test]
    fn secure_follows_the_request_by_default() {
        let cookie = SessionCookie::new("app").without_client_header();
        let secure = |pairs: &[(&'static str, &str)]| {
            cookie
                .set(&headers(pairs), "t")
                .header()
                .unwrap()
                .to_str()
                .unwrap()
                .ends_with("; Secure")
        };
        assert!(!secure(&[]));
        assert!(!secure(&[("origin", "http://a.example")]));
        assert!(secure(&[("origin", "HTTPS://a.example")]));
        assert!(secure(&[("x-forwarded-proto", "https, http")]));
        assert!(!secure(&[("x-forwarded-proto", "http")]));
    }

    #[test]
    fn a_name_or_value_that_would_break_the_header_sets_nothing() {
        let bad_name = SessionCookie::new("a b").without_client_header();
        assert_eq!(bad_name.set(&HeaderMap::new(), "t").header(), None);
        assert_eq!(bad_name.token(&headers(&[("cookie", "a b=t")])), None);
        let bad_path = SessionCookie::new("a")
            .without_client_header()
            .path("/; Domain=x");
        assert_eq!(bad_path.set(&HeaderMap::new(), "t").header(), None);
        let cookie = SessionCookie::new("a").without_client_header();
        assert_eq!(cookie.set(&HeaderMap::new(), "t; Domain=x").header(), None);
    }

    #[test]
    fn a_handshake_takes_the_cookie_only_from_its_own_host() {
        let cookie = SessionCookie::new("app");
        let own = headers(&[
            ("origin", "https://app.example"),
            ("host", "app.example"),
            ("cookie", "app_web=w"),
        ]);
        assert_eq!(cookie.handshake_token(&own, Some("web")), Some("w"));
        assert_eq!(cookie.handshake_token(&own, None), None);
        assert_eq!(cookie.handshake_token(&own, Some("admin")), None);
        let mut sibling = own.clone();
        sibling.insert(HOST, HeaderValue::from_static("ops.app.example"));
        assert_eq!(cookie.handshake_token(&sibling, Some("web")), None);
        let mut no_origin = own.clone();
        no_origin.remove(ORIGIN);
        assert_eq!(cookie.handshake_token(&no_origin, Some("web")), None);

        let one = SessionCookie::new("app").without_client_header();
        let mut plain = own.clone();
        plain.insert(COOKIE, HeaderValue::from_static("app=t"));
        assert_eq!(one.handshake_token(&plain, None), Some("t"));
    }
}
