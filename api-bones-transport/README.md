# api-bones-transport

The one Connect client transport of the brefwiz fleet. Every Rust Connect
client is built from `HttpTransport`, a `connectrpc::client::ClientTransport`
with no options. Inside and outside the fleet:

| Constructor | For | Establishment bound |
|---|---|---|
| `HttpTransport::fleet(tls)` | mutual TLS to a fleet peer | `FLEET_CONNECT_BOUND` (250 ms) for TCP and for DNS + TCP + TLS |
| `HttpTransport::tls(tls)` | TLS to a public endpoint | connectrpc's defaults: 5 s TCP, 20 s overall |
| `HttpTransport::h2c()` | cleartext HTTP/2, loopback and contract tests | connectrpc's defaults |

```rust,no_run
use api_bones_transport::HttpTransport;
use connectrpc::client::ClientConfig;

let transport = HttpTransport::h2c();
let config = ClientConfig::new("http://127.0.0.1:8080".parse().unwrap());
```

A peer outside the host's root store is reached through
`HttpTransport::anchored(anchor)`, where the caller's anchor is the only trust,
or `HttpTransport::presenting(anchor, identity)`, which also presents a client
certificate.

A workload of the fleet is called only with a client certificate, with three
exceptions. The first is `HttpTransport::bootstrap(anchor, server_id)`, for the call a caller
makes before it has an identity. It admits only the server whose leaf carries
exactly the SPIFFE ID `server_id` and chains to `anchor`, serves `https` alone,
refuses a request carrying `authorization`, a cookie, a relayed credential, a
CSRF token, a cookie jar, a client presentation or a pinned peer set, and shares
no connection with any other transport. A browser refuses it.
`HttpTransport::bootstrap_with(anchor, policy)` keeps all of that and admits the
server by a `PeerPolicy` in place of the exact SPIFFE ID.

The second is `HttpTransport::operator(anchor, server_id)`, behind the
`operator-credential` feature, for a native operator tool that holds a
credential and no workload identity. It is the only constructor that sends the
request's `authorization` under a caller's anchor, marked sensitive. It serves
`https` to a workload of the fleet alone and admits a server whose chain leads
to `anchor` and

- where `server_id` is `Some`, whose leaf carries exactly that SPIFFE ID and is
  signed by a self-signed certificate of `anchor` directly or through
  intermediates that each name the bare trust domain or the organization holding
  the ID (origin's reserved names pass none, the edge's only trust domain ones);
  the URL host names nothing;
- where it is `None`, whose leaf names the URL host, on a path with no
  intermediate that names a SPIFFE ID.

A chain not proven to the anchor is `PEER_ANCHOR_REFUSED`; a proven peer that is
not the one named is `PEER_IDENTITY_REFUSED`. A request carrying a cookie, a
relayed credential, a CSRF token, a cookie jar, a client presentation or a
pinned peer set is refused before it is sent. It offers no client certificate,
never resumes a TLS session and shares no connection with any other transport.

The third is `HttpTransport::server_only(authority)`, native only, for a caller
that presents no client certificate. It is bound to one `host:port` and refuses
every other target, and it sends the caller's `authorization`, marked
sensitive. It sends no other credential but a cookie jar of its own origin.
Its trust is `api_bones::connect::root_store()`, so `SSL_CERT_FILE`
and `SSL_CERT_DIR` apply and `NODE_EXTRA_CA_CERTS` does not. The server's leaf
names the host, and neither the leaf nor an intermediate names a SPIFFE ID. It
presents no client certificate, never resumes a TLS session and shares no
connection with any other transport.

### A caller's peer policy

`anchored_with(anchor, policy)` and `presenting_with(anchor, identity, policy)`
admit a server by a `PeerPolicy`: its leaf presents exactly one URI
subjectAltName, `accepted` names it, in place of a name of the URL host, and
`admit_chain` passes the verified chain (DER, leaf first).
`ambient_with(policy)` applies a policy over the workload identity. The
transport's own checks run first, an empty accepted set refuses every peer and a
transport with a policy shares no connection with any other.

### The workload identity

`ambient_with(policy)` is mutual TLS between workloads of the fleet. On native
targets it needs the `ambient` feature; under Node, `node-exchange`. It takes
the SVID and trust bundle from the Workload API at the socket the platform
projects into the workload, first asked by the first connection, and a rotated
SVID opens new connections.
Only `https` to a workload of the fleet is dialed. Without a Workload API the
call is `WORKLOAD_IDENTITY_UNAVAILABLE`; there is no fallback trust. A native
connection is refused the same way once the Workload API has delivered nothing
for three quarters of the held SVID's lifetime. Native and Node refuse an SVID
whose certificate expired. A request presenting a client identity of its own is
refused. With the `testkit` feature, `ambient_at(socket, policy)` reads the
Workload API at `socket` instead; no release build has it.

`own_spiffe_id()` reads the SPIFFE ID the transport calls with now, never key
material. An ambient transport follows each rotation and is
`WORKLOAD_IDENTITY_UNAVAILABLE` where a call would be for lack of an identity,
a browser included. A presenting transport names its client identity, and a
native transport built from a TLS configuration names the leaf its certificate
resolver answers with; neither needs `ambient`. It is `None` without a client
certificate, and for a leaf without exactly one `spiffe://` URI.

## What every constructor does

- **HTTP/2 only, one connection per peer.** ALPN offers `h2` alone, so a burst
  of calls to one peer waits on one connect and multiplexes as streams.
- **A request that never ran is replayed once.** The connection refused it
  before opening a stream, a GOAWAY with `NO_ERROR` excluded its stream, the
  peer refused the stream with `REFUSED_STREAM` (RFC 9113 section 8.7), or TCP
  connect was refused or timed out. A TLS or peer-identity failure is never
  replayed.
  The verdict is taken where the failure arose: a GOAWAY counts only when it
  reached the request's own stream. The replay goes to a fresh
  connection, inside the caller's deadline, with `connect-timeout-ms` or
  `grpc-timeout` rewritten to the time remaining. An error-coded GOAWAY, an
  I/O error, a reset of any other kind or a streaming request body is never
  replayed. The replay sits below the call-level retry policy and is not one
  of its attempts.
- **A cookie jar is a request's session.** A request carrying a `CookieJar` in
  its extensions is sent as the browser session the jar holds, to exactly the
  jar's scheme, host and port, outside the `/public/` path and never to an
  anchored peer: cookies, `origin` and the CSRF token. A 403 handing over a new
  token is replayed once with it, and that is the same single replay as the one
  of a request that never ran. The Node lane of `fetch()` does the same; a
  browser refuses a jar with `failed_precondition`.
- **Connections run on one process runtime.** Started on first construction
  and never dropped, it runs connection tasks, the connector (DNS, TCP, TLS)
  and the HTTP/2 timers, so a connection outlives the runtime of the call
  that opened it.
- **Built on `h2::client`.** One stream is opened at a time per connection, so
  a request the connection never opened can move to a fresh one without being
  a replay. The response body is `ResponseBody`.
- **A fleet connection is replaced before it ends.** `HttpTransport::fleet`
  never closes a connection for want of use. When the server sends a GOAWAY, or
  the connection reaches 390 s (the longest a fleet server keeps one, 360 s,
  plus its 30 s grace), the successor is dialed at once, off the request path,
  and swapped in when ready; the old connection finishes its requests and
  closes. At most one successor per peer is in flight, and a request that
  arrives meanwhile waits for it, for at most twice the connect bound, instead
  of dialing. The successor's handshake reads the current client certificate,
  so it presents rotated material, and fleet TLS sessions are never resumed. The first connection to a peer is dialed by
  the first request, and a successor that fails is left to the next request,
  which dials for itself under the 250 ms connect bound; so does a successor
  retired within 30 s of opening, and a connection ended by a GOAWAY carrying
  an error code, for which no background dial is made. `tls()`, `h2c()` and
  `anchored()` close a connection after 90 s without a request.
- **Fixed timings.** Pool idle timeout 90 s (every constructor but `fleet()`);
  fleet connection age cap 390 s; HTTP/2 keepalive PING every 30 s, idle
  included, closing the connection after 10 s unanswered.

## Events

Under the `api_bones_transport` target: `connection_opened`,
`connection_closed`, `connection_replaced` (a fleet successor took over; its
`reason` is `drain` or `age_cap`), `connection_replacement_failed` (the
successor did not open; carries the `reason` and the `error`),
`connection_replacement_suppressed` and `connection_refused_by_goaway`
(no background dial follows),
`request_failed` (with the `never_ran` classification and what the transport
did) and `retry`.

## Helpers

- `never_ran(&error)`: whether an error proves the peer never ran the request.
- `failed_to_connect(&error)`: whether an error is a failure to establish the
  connection rather than one after the request was on the wire.

The crate depends on no api-bones major, so any consumer can use it.

License: MIT
