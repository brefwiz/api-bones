// SPDX-License-Identifier: MIT
//! The one target of a server-only transport, and what it refuses to send
//! there. Native only: a Node host hands out neither its platform roots nor the
//! chain it verified, so no `wasm32` build can hold a peer to the rule.

use connectrpc::ConnectError;
use http::uri::Authority;
use http::{Extensions, HeaderMap, Uri};

use crate::anchor;
use crate::client_identity::{ClientPresentation, PeerPin};
use crate::cookies::CookieJar;
use crate::identity::Refusal;
use crate::{CSRF_HEADER, RELAYED_HEADER};

/// The port of an `https` URL that states none.
const HTTPS: u16 = 443;

/// The host and port bound at construction; `None` when the authority given
/// named none, and nothing is sent.
pub(crate) struct Target(Option<(String, u16)>);

impl Target {
    pub(crate) fn new(authority: &str) -> Self {
        Self(place_of(authority))
    }

    /// Refuses a URI that is not `https`, without userinfo, at the bound host
    /// and port.
    pub(crate) fn refuse_url(&self, uri: &Uri) -> Option<ConnectError> {
        let authority = uri.authority().map_or("", Authority::as_str);
        if let Err(refusal) = anchor::check_anchored_url(uri.scheme_str().unwrap_or(""), authority)
        {
            return Some(
                refusal.into_error("a server-only peer is reached over https without userinfo"),
            );
        }
        let bound = self.0.as_ref().is_some_and(|(host, port)| {
            uri.host().is_some_and(|to| to.eq_ignore_ascii_case(host))
                && crate::dialed_port(uri, HTTPS) == Some(*port)
        });
        (!bound).then(|| {
            Refusal::PeerDestinationRefused
                .into_error("a server-only transport reaches the server it was built for alone")
        })
    }

    /// [`refuse_url`](Self::refuse_url), then the refusal of a request that
    /// identifies its caller by anything but `authorization` and the jar of
    /// this very origin.
    pub(crate) fn refuse_request(
        &self,
        uri: &Uri,
        headers: &HeaderMap,
        extensions: &Extensions,
    ) -> Option<ConnectError> {
        self.refuse_url(uri).or_else(|| {
            let carried = ["cookie", RELAYED_HEADER, CSRF_HEADER]
                .iter()
                .any(|name| headers.contains_key(*name))
                || extensions.get::<ClientPresentation>().is_some()
                || extensions.get::<PeerPin>().is_some()
                || extensions
                    .get::<CookieJar>()
                    .is_some_and(|jar| jar.admit(uri).is_err());
            carried.then(|| {
                ConnectError::failed_precondition(
                    "a server-only transport sends no credential but authorization and its own origin's cookies: the request carries another",
                )
                .with_source(api_bones::connect::LocalPeerRefusal::new())
            })
        })
    }
}

/// The host and port `authority` names, when it is a host with no port or one
/// in 1 to 65535 and nothing else.
fn place_of(authority: &str) -> Option<(String, u16)> {
    let parsed: Authority = authority.parse().ok()?;
    let uri = Uri::builder()
        .scheme("https")
        .authority(parsed.clone())
        .path_and_query("/")
        .build()
        .ok()?;
    let port = crate::dialed_port(&uri, HTTPS).filter(|port| *port != 0)?;
    let host = parsed.host();
    (!authority.contains('@') && !host.is_empty()).then(|| (host.to_owned(), port))
}
