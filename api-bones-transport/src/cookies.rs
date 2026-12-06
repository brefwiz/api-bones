// SPDX-License-Identifier: MIT
//! A browser session held by a host that is not a browser.
//!
//! A browser keeps the cookies a product's backend-for-frontend sets, sends
//! them back, states the page's origin and echoes the backend's CSRF token.
//! [`HttpTransport`](crate::HttpTransport) does the same, on every lane that
//! is not a browser's, for a request that carries a [`CookieJar`] in its
//! extensions:
//!
//! - **Origin.** Only a request to exactly the jar's scheme, host and port is
//!   touched. It states that origin in `origin`; a request to any other passes
//!   through as it came, and nothing its response sets is kept.
//! - **Lane.** The jar never touches a request under a `public` first path
//!   segment, nor one to an anchored peer.
//! - **Cookies.** Every `Set-Cookie` is kept by name and sent back; an empty
//!   value or `Max-Age=0` drops the cookie.
//! - **CSRF.** The latest `x-csrf-token` a response hands out is sent on every
//!   request that is not a `GET`, `HEAD` or `OPTIONS`, and forgotten when the
//!   session ends (401). A 403 handing over a token different from the one
//!   sent refused the call before it ran: it is replayed once with that token.
//!   That replay and the replay of a request that never ran share one
//!   allowance: a request is sent at most twice.
//!
//! A jar holds its own contents, or reads and writes them through the
//! [`JarHolder`] a host language supplies, so that several instances of the
//! core act as one session.
//!
//! The browser's lane keeps its own cookies and refuses a jar with
//! `failed_precondition`.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use api_bones_rt::{MaybeSend, MaybeSync};
use connectrpc::ConnectError;
use http::header::{COOKIE, ORIGIN, SET_COOKIE};
use http::{Extensions, HeaderMap, HeaderValue, Method, StatusCode, Uri};

use crate::{CSRF_HEADER, takes_session_path};

/// One cookie a session holds.
#[derive(Clone, PartialEq, Eq)]
pub struct SessionCookie {
    /// The cookie's name.
    pub name: String,
    /// The cookie's value. It authenticates the session.
    pub value: String,
}

/// Names the cookie; its value is a credential and is never shown.
impl fmt::Debug for SessionCookie {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionCookie")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// What a jar holds.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct JarContents {
    /// The cookies, value by name. The values are credentials.
    pub cookies: BTreeMap<String, String>,
    /// The CSRF token the backend handed out last. A credential.
    pub token: Option<String>,
}

/// Names the cookies; no value and no token is shown.
impl fmt::Debug for JarContents {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JarContents")
            .field("cookies", &self.cookies.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

/// Where the contents of a jar are kept.
pub trait JarHolder: MaybeSend + MaybeSync {
    /// Reads the contents, runs `change` on them once and keeps what it left,
    /// as one step: nothing else reads or writes them in between.
    fn update(&self, change: &mut dyn FnMut(&mut JarContents));
}

/// The holder of a jar that keeps its own contents.
#[derive(Default)]
struct Own(Mutex<JarContents>);

impl JarHolder for Own {
    fn update(&self, change: &mut dyn FnMut(&mut JarContents)) {
        change(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner));
    }
}

#[cfg(not(target_arch = "wasm32"))]
type Holder = Arc<dyn JarHolder>;
/// A request extension is `Send + Sync`; wasm has the one thread the holder
/// came from.
#[cfg(target_arch = "wasm32")]
type Holder = Arc<send_wrapper::SendWrapper<Box<dyn JarHolder>>>;

/// The cookies and CSRF token of one session at one page origin, as a request
/// extension. Clones share them.
#[derive(Clone)]
pub struct CookieJar {
    origin: HeaderValue,
    place: Place,
    held: Holder,
}

/// The scheme, host and port an origin names.
#[derive(Clone, PartialEq, Eq)]
struct Place {
    scheme: String,
    host: String,
    port: u16,
}

/// The origin as a page spells it: no default port.
impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}://{}", self.scheme, self.host)?;
        match (self.scheme.as_str(), self.port) {
            ("http", 80) | ("https", 443) => Ok(()),
            (_, port) => write!(f, ":{port}"),
        }
    }
}

impl Place {
    fn of(uri: &Uri) -> Option<Self> {
        let scheme = uri.scheme_str()?.to_ascii_lowercase();
        let default_port = match scheme.as_str() {
            "http" => 80,
            "https" => 443,
            _ => return None,
        };
        Some(Self {
            host: uri.host()?.to_ascii_lowercase(),
            port: uri.port_u16().unwrap_or(default_port),
            scheme,
        })
    }
}

/// Names the origin and the cookies held; no value and no token is shown.
impl fmt::Debug for CookieJar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<String> = self.read(|held| held.cookies.keys().cloned().collect());
        f.debug_struct("CookieJar")
            .field("origin", &self.origin)
            .field("cookies", &names)
            .finish_non_exhaustive()
    }
}

impl CookieJar {
    /// An empty jar of the session a page at `page_origin` would hold.
    ///
    /// # Errors
    /// `invalid_argument` when `page_origin` is not an `http` or `https`
    /// origin: a scheme and an authority, with no path, query or user.
    pub fn new(page_origin: &str) -> Result<Self, ConnectError> {
        Self::held_by(page_origin, Own::default())
    }

    /// A jar of the session at `page_origin` whose contents `holder` keeps.
    ///
    /// # Errors
    /// As [`CookieJar::new`].
    pub fn held_by(
        page_origin: &str,
        holder: impl JarHolder + 'static,
    ) -> Result<Self, ConnectError> {
        #[cfg(not(target_arch = "wasm32"))]
        let held: Holder = Arc::new(holder);
        #[cfg(target_arch = "wasm32")]
        let held: Holder = Arc::new(send_wrapper::SendWrapper::new(Box::new(holder)));
        let refused =
            || ConnectError::invalid_argument("page_origin is not an http or https origin");
        let uri: Uri = page_origin.parse().map_err(|_| refused())?;
        let place = Place::of(&uri).ok_or_else(refused)?;
        let authority = uri.authority().ok_or_else(refused)?.as_str();
        if !matches!(uri.path(), "" | "/") || uri.query().is_some() || authority.contains('@') {
            return Err(refused());
        }
        let origin = format!("{}://{}", place.scheme, authority.to_ascii_lowercase());
        Ok(Self {
            origin: HeaderValue::from_str(&origin).map_err(|_| refused())?,
            place,
            held,
        })
    }

    /// The page origin of the session: lowercase scheme and authority.
    #[must_use]
    pub fn origin(&self) -> &str {
        self.origin.to_str().unwrap_or_default()
    }

    /// Whether `other` is at the same scheme, host and port.
    #[must_use]
    pub fn same_origin(&self, other: &Self) -> bool {
        self.place == other.place
    }

    /// Admits a client of the server at `base` as one of this session: a jar
    /// serves only a server at its own page origin. Every lane that is not a
    /// browser's states this before anything is sent.
    ///
    /// # Errors
    /// `invalid_argument`, naming only origins, when `base` names no `http` or
    /// `https` origin or one at another scheme, host or port.
    pub fn admit(&self, base: &Uri) -> Result<(), ConnectError> {
        match Place::of(base) {
            Some(place) if place == self.place => Ok(()),
            Some(place) => Err(ConnectError::invalid_argument(format!(
                "base_url origin {place} is not the cookie jar's origin {}",
                self.origin()
            ))),
            None => Err(ConnectError::invalid_argument(format!(
                "base_url names no origin; the cookie jar's origin is {}",
                self.origin()
            ))),
        }
    }

    /// The cookies held, ordered by name, with their values: what another
    /// client of the same page, such as a test's browser, loads to act as this
    /// session. The values are credentials.
    #[must_use]
    pub fn cookies(&self) -> Vec<SessionCookie> {
        self.read(|held| {
            held.cookies
                .iter()
                .map(|(name, value)| SessionCookie {
                    name: name.clone(),
                    value: value.clone(),
                })
                .collect()
        })
    }

    /// Runs `change` on the contents the jar holds, as one step: how a test
    /// lane reads and writes the jar for a client in another process. The
    /// values are credentials.
    #[cfg(feature = "testkit")]
    pub fn update_contents(&self, change: &mut dyn FnMut(&mut JarContents)) {
        self.held.update(change);
    }

    fn read<T: Default>(&self, of: impl Fn(&JarContents) -> T) -> T {
        let mut found = T::default();
        self.held.update(&mut |held| found = of(held));
        found
    }
}

/// The use one request makes of the jar it carries: what every lane that is
/// not a browser's states before a send and keeps from its response.
pub(crate) struct Visit {
    jar: CookieJar,
    method: Method,
    /// The CSRF token of the latest send.
    sent: Option<String>,
}

impl Visit {
    /// The visit of a request, or `None` when it carries no jar or the jar
    /// does not apply to it: another scheme, host or port, the public lane, or
    /// an anchored peer.
    pub(crate) fn of(
        extensions: &Extensions,
        method: &Method,
        uri: &Uri,
        anchored: bool,
    ) -> Option<Self> {
        let jar = extensions.get::<CookieJar>()?;
        if anchored || !takes_session_path(uri) || Place::of(uri).as_ref() != Some(&jar.place) {
            return None;
        }
        Some(Self {
            jar: jar.clone(),
            method: method.clone(),
            sent: None,
        })
    }

    /// States on `headers` what the session sends, in place of any cookie or
    /// token they came with.
    pub(crate) fn state(&mut self, headers: &mut HeaderMap) {
        headers.insert(ORIGIN, self.jar.origin.clone());
        headers.remove(COOKIE);
        headers.remove(CSRF_HEADER);
        let held = self.jar.read(JarContents::clone);
        let joined = held
            .cookies
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join("; ");
        if !joined.is_empty()
            && let Ok(mut cookie) = HeaderValue::from_str(&joined)
        {
            cookie.set_sensitive(true);
            headers.insert(COOKIE, cookie);
        }
        let reads = matches!(self.method, Method::GET | Method::HEAD | Method::OPTIONS);
        self.sent = held.token.clone().filter(|_| !reads);
        if let Some(mut token) = self
            .sent
            .as_deref()
            .and_then(|token| HeaderValue::from_str(token).ok())
        {
            token.set_sensitive(true);
            headers.insert(CSRF_HEADER, token);
        }
    }

    /// Keeps what a response sets, and answers whether it refused the request
    /// before it ran, handing over the token to replay it with.
    pub(crate) fn keep(&self, status: StatusCode, headers: &HeaderMap) -> bool {
        let handed = token_of(headers);
        self.jar.held.update(&mut |held| {
            if status == StatusCode::UNAUTHORIZED {
                held.token = None;
            } else if let Some(token) = handed {
                held.token = Some(token.to_owned());
            }
            keep_cookies(held, headers);
        });
        status == StatusCode::FORBIDDEN
            && handed.is_some_and(|token| Some(token) != self.sent.as_deref())
    }
}

/// Keeps and drops the cookies `headers` set.
fn keep_cookies(held: &mut JarContents, headers: &HeaderMap) {
    for value in headers.get_all(SET_COOKIE) {
        let Ok(line) = value.to_str() else { continue };
        let mut parts = line.split(';');
        let Some((name, value)) = parts.next().and_then(|pair| pair.split_once('=')) else {
            continue;
        };
        let (name, value) = (name.trim(), value.trim());
        if name.is_empty() {
            continue;
        }
        let expired = parts.any(|attribute| {
            attribute
                .trim()
                .split_once('=')
                .is_some_and(|(key, age)| key.eq_ignore_ascii_case("max-age") && age.trim() == "0")
        });
        if expired || value.is_empty() {
            held.cookies.remove(name);
        } else {
            held.cookies.insert(name.to_owned(), value.to_owned());
        }
    }
}

/// The CSRF token `headers` hand out, if they hand one out.
fn token_of(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(CSRF_HEADER)
        .and_then(|value| value.to_str().ok())
        .filter(|token| !token.is_empty())
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    const PAGE: &str = "https://app.example.com";
    const CALL: &str = "https://app.example.com/pkg.Service/Method";

    fn jar() -> CookieJar {
        CookieJar::new(PAGE).expect("origin")
    }

    fn visit(jar: &CookieJar, method: &Method, url: &str, anchored: bool) -> Option<Visit> {
        let mut extensions = Extensions::new();
        extensions.insert(jar.clone());
        Visit::of(&extensions, method, &url.parse().expect("uri"), anchored)
    }

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        pairs
            .iter()
            .map(|(name, value)| {
                (
                    http::HeaderName::from_static(name),
                    HeaderValue::from_str(value).expect("value"),
                )
            })
            .collect()
    }

    /// One `POST` of the session: what was sent, and whether the answer asks
    /// for a replay.
    fn post(jar: &CookieJar, status: u16, answer: &[(&'static str, &str)]) -> (HeaderMap, bool) {
        let mut visit = visit(jar, &Method::POST, CALL, false).expect("applies");
        let mut sent = HeaderMap::new();
        visit.state(&mut sent);
        let status = StatusCode::from_u16(status).expect("status");
        let replay = visit.keep(status, &headers(answer));
        (sent, replay)
    }

    fn text(headers: &HeaderMap, name: &str) -> Option<String> {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(ToOwned::to_owned)
    }

    #[test]
    fn only_an_origin_makes_a_jar() {
        assert!(CookieJar::new("http://127.0.0.1:8080").is_ok());
        assert!(CookieJar::new("https://app.example.com/").is_ok());
        for refused in [
            "app.example.com",
            "ftp://app.example.com",
            "https://app.example.com/auth",
            "https://app.example.com/?a=1",
            "https://user@app.example.com",
            "",
        ] {
            assert!(CookieJar::new(refused).is_err(), "{refused}");
        }
    }

    #[test]
    fn a_cookie_set_comes_back_with_the_origin_until_it_expires() {
        let jar = jar();
        let (first, _) = post(&jar, 200, &[("set-cookie", "sid=abc; Path=/; HttpOnly")]);
        let (second, _) = post(&jar, 200, &[("set-cookie", "sid=abc; Max-Age=0")]);
        let (third, _) = post(&jar, 200, &[]);
        let cookies = [&first, &second, &third].map(|sent| text(sent, "cookie"));
        assert_eq!(cookies, [None, Some("sid=abc".to_owned()), None]);
        for sent in [first, second, third] {
            assert_eq!(text(&sent, "origin").as_deref(), Some(PAGE));
        }
    }

    #[test]
    fn the_cookies_are_read_with_their_values_and_never_shown() {
        let jar = jar();
        post(&jar, 200, &[("set-cookie", "sid=s3cret")]);
        let cookies = jar.cookies();
        assert_eq!(cookies.len(), 1);
        assert_eq!(cookies[0].name, "sid");
        assert_eq!(cookies[0].value, "s3cret");
        let shown = format!("{jar:?}{cookies:?}");
        assert!(
            shown.contains("sid") && !shown.contains("s3cret"),
            "{shown}"
        );
    }

    #[test]
    fn only_a_refusal_handing_over_a_new_token_asks_for_a_replay() {
        let jar = jar();
        assert!(post(&jar, 403, &[(CSRF_HEADER, "one")]).1);
        let (sent, replay) = post(&jar, 403, &[(CSRF_HEADER, "one")]);
        assert_eq!(text(&sent, CSRF_HEADER).as_deref(), Some("one"));
        assert!(!replay);
        assert!(!post(&jar, 403, &[]).1);
        assert!(!post(&jar, 401, &[(CSRF_HEADER, "two")]).1);
        assert_eq!(text(&post(&jar, 200, &[]).0, CSRF_HEADER), None);
    }

    #[test]
    fn a_read_states_no_token_and_a_callers_own_is_dropped() {
        let jar = jar();
        post(&jar, 200, &[(CSRF_HEADER, "one")]);
        let mut read = visit(&jar, &Method::GET, CALL, false).expect("applies");
        let mut sent = headers(&[(CSRF_HEADER, "mine"), ("cookie", "mine=1")]);
        read.state(&mut sent);
        assert_eq!(text(&sent, CSRF_HEADER), None);
        assert_eq!(text(&sent, "cookie"), None);
    }

    #[derive(Clone, Default)]
    struct Shared(Arc<Mutex<JarContents>>);

    impl JarHolder for Shared {
        fn update(&self, change: &mut dyn FnMut(&mut JarContents)) {
            change(&mut self.0.lock().expect("held"));
        }
    }

    #[test]
    fn jars_over_one_holder_are_one_session() {
        let holder = Shared::default();
        let first = CookieJar::held_by(PAGE, holder.clone()).expect("origin");
        let second = CookieJar::held_by(PAGE, holder.clone()).expect("origin");
        post(
            &first,
            200,
            &[("set-cookie", "sid=abc"), (CSRF_HEADER, "one")],
        );
        let (sent, _) = post(&second, 200, &[]);
        assert_eq!(text(&sent, "cookie").as_deref(), Some("sid=abc"));
        assert_eq!(text(&sent, CSRF_HEADER).as_deref(), Some("one"));
        let shown = format!("{:?}", holder.0.lock().expect("held"));
        assert!(shown.contains("sid"), "{shown}");
        assert!(!shown.contains("abc") && !shown.contains("one"), "{shown}");
    }

    #[test]
    fn an_origin_is_compared_by_scheme_host_and_port() {
        let spelled = CookieJar::new("HTTPS://APP.example.com:443").expect("origin");
        assert!(jar().same_origin(&spelled));
        assert_eq!(jar().origin(), PAGE);
        let cleartext = CookieJar::new("http://app.example.com").expect("origin");
        assert!(!jar().same_origin(&cleartext));
    }

    #[test]
    fn a_base_off_the_jars_origin_is_refused_naming_only_origins() {
        let jar = jar();
        let at = |base: &'static str| jar.admit(&Uri::from_static(base));
        assert!(at("https://APP.example.com:443/auth").is_ok());
        let off = at("http://user:secret@app.example.com:8080/auth?token=t").expect_err("refused");
        assert_eq!(
            off.message.as_deref(),
            Some(
                "base_url origin http://app.example.com:8080 is not the cookie jar's origin \
                 https://app.example.com"
            )
        );
        let relative = at("/auth").expect_err("refused");
        assert_eq!(
            relative.message.as_deref(),
            Some("base_url names no origin; the cookie jar's origin is https://app.example.com")
        );
    }

    #[test]
    fn an_https_jar_never_sends_its_cookie_over_http() {
        let jar = jar();
        post(
            &jar,
            200,
            &[("set-cookie", "sid=abc"), (CSRF_HEADER, "one")],
        );
        let cleartext = "http://app.example.com/pkg.Service/Method";
        assert!(visit(&jar, &Method::POST, cleartext, false).is_none());
        let on_its_port = "http://app.example.com:443/pkg.Service/Method";
        assert!(visit(&jar, &Method::POST, on_its_port, false).is_none());
    }

    #[test]
    fn the_jar_touches_only_its_own_place_on_the_session_lane() {
        let jar = jar();
        for (url, anchored) in [
            ("http://app.example.com/pkg.Service/Method", false),
            ("http://app.example.com:443/pkg.Service/Method", false),
            ("https://app.example.com:8443/pkg.Service/Method", false),
            ("https://elsewhere.example.com/pkg.Service/Method", false),
            ("https://app.example.com/public/pkg.Service/Method", false),
            (CALL, true),
        ] {
            assert!(visit(&jar, &Method::POST, url, anchored).is_none(), "{url}");
        }
        let spelled = "HTTPS://APP.example.com:443/pkg.Service/Method";
        assert!(visit(&jar, &Method::POST, spelled, false).is_some());
        let bare = Visit::of(
            &Extensions::new(),
            &Method::POST,
            &CALL.parse().expect("uri"),
            false,
        );
        assert!(bare.is_none());
    }
}
