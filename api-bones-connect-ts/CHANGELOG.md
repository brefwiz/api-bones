# Changelog

## [Unreleased]

### Fixed

- A shared read refused for rate limiting rejects each caller with a `RateLimitedError` carrying `retryAfterMs`, not a plain `ConnectError`.
- Every JavaScript entry point can be required from CommonJS: the `exports` map names a `default` condition, so a CommonJS loader no longer fails with `ERR_PACKAGE_PATH_NOT_EXPORTED`. Requiring the package needs a Node version with `require(esm)` (20.19, 22.12 or later).
- The Node transport no longer replays a call whose connection wrote the request and then failed with `EPIPE`. A destroyed TLS socket read as never handshaken, which marked the request as not delivered and replayed it whatever its declared idempotency; the handshake is now recorded while the socket lives.
- `PagedClient` types a method as a list only when it takes a `PageRequest` and answers a `PageResponse` with exactly one repeated field, so a write that returns a list keeps its own signature.
- `createPublicWriteTransport` returns a prepared platform transport bound to the anonymous session, so `createPlatformClient` and the generated platform clients accept it instead of throwing `platform client requires a prepared platform transport`.
- A `RateLimitedError` keeps the refusal's details, so `findDetails` reads them from the rejection, and `RetryEvent.error` hands `onRetry` the failed attempt's `ConnectError`.
- The error renderer (`localize`, `violationsOf` and the catalog functions) loads nothing from `@connectrpc/connect` or `@bufbuild/protobuf` at run time, so a page that only renders errors bundles neither. A `ConnectError` from any copy of Connect is recognised as before.
- A call refused for rate limiting (`resource_exhausted` with `Retry-After`) no longer gives up on a burst or holds for a whole window. Any call, whatever its idempotency, waits the server's pushback plus up to 25% jitter and is replayed without drawing on the retry budget, since a throttle is refused before the handler runs; a refusal without `Retry-After` is never replayed. Calls to the same origin queue behind one refusal instead of each being refused, and calls through a relative or absent base URL share one gate per transport. A pushback longer than `MAX_THROTTLE_WAIT_MS` (5 s) fails fast. Once attempts are spent the call rejects with the exported `RateLimitedError` (a `resource_exhausted` error carrying `retryAfterMs`), never `unauthenticated`. No configuration is required.
- The web transport keeps the last CSRF synchronizer the server named in `sessionStorage` per origin, so a cold page load's first unsafe call carries it instead of being refused and replayed. `forgetCsrfSynchronizer(baseUrl)` (from `/web`) drops it on logout; an Unauthenticated answer drops it too.
- Share CSRF synchronizers and not-delivered evidence across bundled package copies on one page, preserving BFF origin isolation.

### Changed

- **BREAKING** `operatorPeer` with a `serverId` admits only a server whose leaf carries exactly that SPIFFE ID, signed directly by a root of the bundle. A certificate that names the host of the base URL without that ID is `PEER_IDENTITY_REFUSED`. Omit `serverId` to admit a server by its host name.
- **BREAKING** The `@connectrpc/connect` peer floor rises from `^2.0.0` to `^2.3.0`, and `@connectrpc/connect-node` and `@connectrpc/connect-web` are declared as optional peers at `^2.3.0`: a consumer on an older Connect must upgrade.
- **BREAKING** `@brefwiz/spiffe-client` (`>=0.46.0`, unchanged) is an optional peer, so it is no longer installed automatically. Only the `./node` entry imports it: a `./node` consumer that relied on the automatic install must declare `@brefwiz/spiffe-client` in its own `package.json`. The `.`, `./retry`, `./web` and `./core` entries install and run without it.
- The error decoders no longer import the encoders: argument bounds live in their own module and the wire writers apart from the wire reader, and the argument-free `ErrorInfo` encoder a third module, so a client that only decodes errors carries none of them, and a page whose eager chunk stamps a batch error shares no module with the lazily loaded error renderer. The package exports are unchanged.
- The platform error catalogs' loader table is fetched on the first non-English `loadErrorCatalog` instead of with the barrel, so only the English catalog is in a page's eager graph. `loadErrorCatalog` was already asynchronous; `localize` is unchanged.
- `listCall` sends `bones-list-cache: 1` only when a revision cache is configured; without one the header is never sent, and a per-call `cache: "bypass"` never sends it.
- **BREAKING** Require `@brefwiz/spiffe-client` `^0.46.0` and take the peer path rule from the caller: `clientTlsIdentityFor`, `workloadClientTlsIdentity`, `workloadPeerFor` and `workloadPeer` gain a required `pathRule: PeerPathRule` parameter, and an in-fleet `configureNodeConnectTransport` needs `pathRule` (a `pinnedPeer` carries its own). The caller injects the peer path rule; api-bones never defaults it. The identity `clientTlsIdentityFor` returns carries the SPIFFE client's server verification (`checkServerIdentity`, `rejectUnauthorized`, `allowPartialTrustChain`), so on both HTTP versions an in-fleet handshake refuses a server whose path the rule refuses or whose SPIFFE ID is outside the caller's trust domain.
- Refuse generated List and declared finite-list stream methods without a paging policy entry, naming the method in `PagingPolicyError`.
- **BREAKING** Change `bones.v1.Total.Kind` proto3 JSON names from `ESTIMATE` and `EXACT` to `KIND_ESTIMATE` and `KIND_EXACT`, and map page total kinds through the generated enum. Wire numbers 1 and 2 remain unchanged.

### Added

- `configureNodeConnectTransport({ operatorPeer: { bundle, serverId } })` (from `/node`): a caller holding a credential and no workload identity reaches one fleet peer and sends it `authorization` alone, as `HttpTransport::operator` does in Rust. `serverId` is optional: omitted, the URL host name and its path decide alone. The rule is the Rust one, shipped as WASM in the package: a bundle that is no anchor is `UNUSABLE_ANCHOR`, the URL is judged as written, and no refusal of the client is retried. Exclusive of `tls` and `pinnedPeer`.
- `retireReads()` (from `/web`): a read made after it never joins an identical read already on the wire, which may have been answered before the change the caller just learned of. Callers already waiting keep their answer. A finished call through a `configureConnectTransport` transport to any unary method not declared `NO_SIDE_EFFECTS`, answered or failed, does the same by itself, so only a change learned of another way needs the call.
- The web transport (`configureConnectTransport`) sends concurrent identical reads once. A unary call to a method the generated policy declares `NO_SIDE_EFFECTS` that matches one still on the wire -- same method, same encoded request, same caller headers and timeout, same caller identity (the session's `identityKey`, the `getToken` bearer, or in BFF mode the session-bound CSRF synchronizer) -- waits for that call's answer and gets its own copy of it, or of the error when the call fails. A call made with no credential known (an empty or missing `getToken` bearer, or in BFF mode no CSRF synchronizer yet) is never shared and goes out on its own; a session with an empty identity key is refused `unauthenticated` by the session binding before any request is sent. A caller that aborts leaves with `canceled` while the others keep waiting; the request is aborted only once every caller has left. Nothing is held once the call settles, so a later read still goes out (and a GET read can still be answered `304` by the browser cache). Writes (`IDEMPOTENT`, `NON_IDEMPOTENT`, `UNSPECIFIED`), methods the policy does not name, streams and calls carrying context values are never shared. No configuration is required.
- The browser bundle of `configureConnectTransport` alone (from `/web`, minified, peers external) grows from 16015 to 17994 bytes with read sharing; the tree-shaking ceiling moves from 16016 to 17995 bytes.
- Add `createPublicWriteTransport` (from `/web`): a browser Connect transport for `public_write` methods. It posts anonymously to the product's public lane (derived from `baseUrl` like public reads) with no session cookie and no authorization header, mints the idempotency key, solves the lane's proof of work and answers the lane's one demand for a fresh proof; a refusal is a `ConnectError`. The key, the proof and the demand come from the Rust core (`publicWriteKey`, `publicWriteProof`, `publicWriteProofDemand`), and the proof is solved synchronously on the calling thread. The methods a generated policy declares `publicWrite` are read by the Rust core (`publicWritePolicy`), which applies the default work and the 24-bit cap and grants no method when a declaration cannot be trusted; a `TOKEN_READ` is sent with no idempotency key and no proof. Of the caller's headers only protocol negotiation, `accept-language`, `origin` and `x-client-sdk` are sent. A policy of an unsupported `schemaVersion` fails each call with `invalid_argument`. The shared anonymous fetch also strips `proxy-authorization`, and the `anonymousSession` platform client's main transport uses it, not only the public read lane, so no credential header leaves on that transport.
- Add the `@brefwiz/api-bones-connect/retry` entry: the retry interceptor, `RetryThrottle`, `serverPushbackMs`, `rpcIdentity` and the delivery-evidence helpers, importing nothing from the rest of the package, so a page that needs only the retry schedule no longer bundles the barrel. The root export keeps all of them.
- Every `createPlatformClient` client sends the page's active locale as `Accept-Language`, public reads included. Publish it with `setLocaleSource(() => tag)`, which returns the function that withdraws it; with no published locale the header is left to the browser, and a value set on a call is kept. `localeInterceptor()` does the same for a client built another way. Cached list pages are held per published locale.
- **BREAKING** `listCall`, `pagedClient` lists, `mapListCall` and `BatchGroup.call` are typed `PagedList<T>` of `@brefwiz/api-bones-sdk-runtime`, which this package re-exports in place of `ListCall<T>`. Code that names `ListCall<T>` for these lists names `PagedList<T>`. `ListCall<T>` now extends `PagedList<T>` with `cancel()` and is the list a generated wrapper returns.
- Add `mapListCall(call, f)`: a lazy `PagedList<T>` to `PagedList<U>` adapter so SDK wrappers return domain types from `pagedClient` lists. Page metadata, cache flags and `span` pass through; nothing is buffered.
- Add `createPlatformClient(service, transport, policy)` and `PlatformClient` for generated SDK composition: batching, paging and one identity-bound revision cache per client. Preserve the two-argument raw constructor.
- Export the generated `bones.v1.Total` schema as `TotalSchema`, `Total_Kind` and `TotalMessage` from the package root.

## [0.3.2](https://git.brefwiz.com/brefwiz/api-bones/releases/tag/sdk/v0.3.2) - 2026-09-14

### ❤️ Thanks to all contributors! ❤️

@gsalingu, @release-bot

### Misc

- chore: release [[#33](https://git.brefwiz.com/brefwiz/api-bones/pulls/33)]
- fix/connect-node-records-tls-state [[#34](https://git.brefwiz.com/brefwiz/api-bones/pulls/34)]
- feat(bones): a service declares the capabilities it serves and requires [[#32](https://git.brefwiz.com/brefwiz/api-bones/pulls/32)]
- fix/publish-to-brefwiz-registry [[#30](https://git.brefwiz.com/brefwiz/api-bones/pulls/30)]

## [0.3.1](https://git.brefwiz.com/brefwiz/api-bones/releases/tag/sdk/v0.3.1) - 2026-09-08

### ❤️ Thanks to all contributors! ❤️

@gsalingu, @release-bot

### Misc

- chore: release [[#29](https://git.brefwiz.com/brefwiz/api-bones/pulls/29)]
- gherkin-library-surface [[#27](https://git.brefwiz.com/brefwiz/api-bones/pulls/27)]
- npm-axis-ready-release-go [[#26](https://git.brefwiz.com/brefwiz/api-bones/pulls/26)]
- library-parity-enrolment [[#25](https://git.brefwiz.com/brefwiz/api-bones/pulls/25)]
- fix-connection-failure-unavailable [[#24](https://git.brefwiz.com/brefwiz/api-bones/pulls/24)]
- chore/dependency-consolidation [[#23](https://git.brefwiz.com/brefwiz/api-bones/pulls/23)]
- feat(connect): acquire client TLS from the Workload API by default [[#22](https://git.brefwiz.com/brefwiz/api-bones/pulls/22)]
- chore: release [[#15](https://git.brefwiz.com/brefwiz/api-bones/pulls/15)]
- fix(protos): keep capability examples generic [[#18](https://git.brefwiz.com/brefwiz/api-bones/pulls/18)]
- feat(protos): declare provider capabilities on services [[#17](https://git.brefwiz.com/brefwiz/api-bones/pulls/17)]
