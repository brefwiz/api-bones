# SDKSpec — node-transport (fleet identity and the Node host exchange, #273, #314)

Contract for the `sdk-fleet-identity`, `sdk-node-transport`
and `sdk-node-bare-host` SDK surfaces.

- A call to an in-fleet host is made over https with the caller's workload
  identity, or not at all. Every target refuses the two local faults (plain
  http, no workload identity) in Rust with one typed error before anything is
  sent.
- Under Node, the TypeScript SDK reaches the fleet through a host exchange that
  holds the sockets while the Rust core decides identity, peer, trust and
  rotation. A real SPIRE Workload API proves it.
- Every policy is decided in the Rust core. The host supplies raw I/O only. No
  public option is added.

This lock is implementation input for the ImplementationSpec. It does not own
the implementation, the architecture or the QA verdict.

## Sources

- **Locked ADO.** api-bones epic #242 (one Rust Layer 2; every other language
  is a generated wrapper) and these issues:
  - #273: Node host exchange with Rust-owned workload identity. Its decision
    text and these comments bind:
    - 456939 (emitter `bones`, keys `bones.errors.<CODE>` in all 29 locales);
    - 456942 (peer-admissible callback is a per-transport Rust `Closure`
      carried in the exchange request, never a global);
    - 456986 (i18n review records in the 28 non-en locales);
    - 457136 (PE verdicts (a) to (g): owner per module, `node-exchange`
      feature, bare Node host `failed_precondition`, Deno and Bun, emitter,
      placement, real SPIRE lane);
    - 457478 (#315 merge decisions (a) to (d): random source, retry
      eligibility, `call_wasm` exchange harness, h2 and h2c only).
  - #314: the real Workload API lane and its four SPIRE scenarios.
  - Related: #275 (anchored peers), #276 (native peer pin), #315 (merged).
- **Governing locks.** Every rule of these applies unless a section below names
  a difference.
  - `docs/sdkspec-sdk-call.md` (sdk-call) owns the targets, packages, binding
    per target (C13), Dart over Pigeon (C11), the typed error and formatter per
    target (C12), the evidence program (C15), the drift gate (C14) and R1 to
    R3.
  - `docs/sdkspec-language-scoped-features.md` C1, C4 and C5 own feature scope
    and the hand-lane handoff.
  - `docs/sdkspec-error-localization.md` C3 owns the key chain that renders the
    new codes.
  - `docs/sdkspec-browser-host.md` C1 owns the browser profile, which this
    lock leaves unchanged.
- **Mobile architecture.**
  brefwiz-architecture@a7597443428f8504ca5366c4ecfd49d8f627b017:
  - `atlas/adr/keys-substrate-plumbing.md` § sdk-surfaces-and-gherkin-closure,
    decision 17 (wasm for TypeScript; UniFFI for Kotlin and Swift; Pigeon over
    the native cores for Dart) and decision 7 (closure per declared target);
  - `atlas/adr/delivery-products-engineering.md` § new:mobile-app-factory,
    decisions 1 and 2.
  - Dart is declared, so the mobile gate applies.
- **Rulings.**
  - CTO 2026-11-22: "everything goes to the Rust core".
  - User 2026-11-29: "generated for all languages, never TS-only or a
    hand-written per-language layer".
  - E9 configuration ergonomics: no configuration knob.
- **Environment owner.** quorumauth `workload.attestation` closure, descriptor
  `~/git/quorumauth/charts/quorumauth-spiffe/environment-descriptor.yaml`,
  started by `brefwiz env up` (PE (g)).
- **Code read** at api-bones@d592b12b56e230e0351c15fb8f0dd603bdb28e26
  (feat/lane-typescript, PR #353, parent
  fe4087fab269bd5dbea873eba9b495e7ba7ade2e = rc):
  - `tests/sdk-wasm/features/sdk_node_transport.feature` (12 scenarios, the
    Outline counted once) and `sdk_node_bare_host.feature` (1 scenario);
  - `tests/sdk-wasm/typescript/package.json` (`test`, `test:bare-host`) and
    `Makefile` `ts-test`, which runs both for `tests/sdk-wasm/typescript`;
  - `tests/sdk-wasm/typescript/steps/sdk_object.ts:303-319`: a second module
    instance of the package loaded in one process through a module hook;
  - `api-bones-i18n/catalogs/errors/*.json`: 29 locales, none yet holds an
    `INSECURE_IN_FLEET` key.

## SDKSpec

Status: locked

SPEC revision: the #353 commit that adds this file, whose parent is
fe4087fab269bd5dbea873eba9b495e7ba7ade2e (rc).
- `SPEC.md` blob 1be73c612ef368a0fe791a6fcb938ceaeeee9509 (`git hash-object
  SPEC.md` in the #353 worktree at the time of writing).
- The lock is valid only while `git rev-parse <reviewed commit>:SPEC.md`
  equals that blob. The exceptions are the two surface stanzas of C9 and the
  path entries C9 names, which the implementing change adds.
- Any other `SPEC.md` change needs a re-pin by sdk-architect before the lock is
  used.

SDK targets: [rust, typescript, kotlin, swift, dart, python, go]
SDK surfaces:
  - id: sdk-fleet-identity
    contract: tests/sdk-call/features/sdk_fleet_identity.feature
    targets: [rust, typescript, kotlin, swift, dart, python, go]
    packages: {rust: [api-bones-test-service-l2], typescript: ["@brefwiz/api-bones-test-service-sdk"], kotlin: [com.brefwiz.apibones.testservice], swift: [ApiBonesTestService], dart: [api_bones_test_service_sdk], python: [brefwiz_apibones_testservice], go: [github.com/brefwiz/apibones/testservice]}
    canonical_endpoints: []
    canonical_scenarios: [F01, F02]
  - id: sdk-node-transport
    contract: tests/sdk-wasm/features/sdk_node_transport.feature
    targets: [typescript]
    packages: {typescript: ["@brefwiz/api-bones-test-service-sdk"]}
    canonical_endpoints: []
    canonical_scenarios: [T01 … T10]
  - id: sdk-node-bare-host
    contract: tests/sdk-wasm/features/sdk_node_bare_host.feature
    targets: [typescript]
    packages: {typescript: ["@brefwiz/api-bones-test-service-sdk"]}
    canonical_endpoints: []
    canonical_scenarios: [X01]

Normalized by `spec-load --sdk-surfaces` at that blob:
- `sdk-node-transport` and `sdk-node-bare-host` are present (typescript).
  `sdk-fleet-identity` is not present yet; C9 adds it.
- No surface owns an RPC endpoint (a library with no image), so the matrix has
  scenario rows only: 2 × 7 + 10 × 1 + 1 × 1 = 25 cells, each once.
- Scope of `sdk_fleet_identity.feature` (language-scoped C1, C5): `SPEC.md`
  rust and typescript, members file typescript, kotlin and swift. Dart, Python
  and Go enter with their wrapper PRs (sdk-call C15).
- The two `tests/sdk-wasm/features/` files lie outside the generated lanes, so
  `SPEC.md` alone scopes them: typescript.
- No mobile pilot allowlist, no deferred endpoint, no deferred cell, no
  partial cell.

### C1. API

No public member is added on any target. `ClientOptions`, `SdkSession` and
every wrapper keep their surface; there is no CA path, no `with_tls_ca*`, no
`with_bearer_token` and no TypeScript `workload-identity.ts` twin. The
`api-surface.d.ts` of the test service package shows no new option.

Rust core (`api-bones-transport`, `workload_identity` made target-neutral; one
rule and one test corpus for native and wasm):

- **In-fleet.** The base address host is a single DNS label,
  `<label>.<ns>.svc` or `<label>.<ns>.svc.cluster.local`. Then:
  - the scheme must be https, else `INSECURE_IN_FLEET`;
  - a client certificate is mandatory (the current X509-SVID from the Workload API, an identity the env presents, or one the platform transport holds), else `WORKLOAD_IDENTITY_UNAVAILABLE`; in native Rust only `HttpTransport` I/O reaches the fleet, and `WithCall` refuses any other before sending;
  - mTLS uses that certificate;
  - the trust is the bundle of the caller's own trust domain;
  - the peer must be `<own prefix>/svc/<label>` (`peerSpiffeId`, unchanged),
    else `PEER_IDENTITY_REFUSED`;
  - an SVID with no `/svc/<w>` is `UNUSABLE_PEER_IDENTITY`.
- **Public.** Any other host: TLS with the host's default roots (Node honours
  the platform's `NODE_EXTRA_CA_CERTS`) and no client certificate, so an SVID
  is never presented outside the fleet.
- **Order of checks.** The in-fleet test runs before every other base-address
  rule, including the loopback rule of the FFI transport's `check_base_url`.
  An in-fleet host over http is therefore `INSECURE_IN_FLEET` on every target,
  never the generic plain-http refusal.
- **Fail closed.** None of these refusals falls back to another lane. Each is
  raised before any request is sent, except `PEER_IDENTITY_REFUSED`, which is
  raised at the handshake before the request.
- **Hosts with no workload identity.** The UniFFI `FfiHost` of Kotlin, Swift,
  Python and Go carries no SVID, and Dart forwards to it. A native Rust
  direct backend whose env presents no identity and whose transport holds no
  client certificate (no Workload API at the platform socket, no TLS client
  certificate, no anchored identity), a Node host with none, a
  Deno or Bun host, a Window and a Worker have none either. All of them refuse
  an in-fleet call `WORKLOAD_IDENTITY_UNAVAILABLE` before sending (PE (d)).
- **Host profile.** Rust picks it from host globals: Window or Worker is the
  browser fetch (browser-host C1, unchanged); Deno and Bun use fetch for public
  URLs; Node uses the exchange.

Node host exchange (`@brefwiz/api-bones-sdk-runtime`, `exports["."].node`
only, so browser bundles never see `node:http2`):

- `init.ts` under Node installs
  `globalThis[Symbol.for("brefwiz.api-bones.node-exchange")]`. A Node host
  without the slot refuses the call `failed_precondition` and never falls back
  to fetch (PE (c), X01).
- The exchange is a byte pipe over `node:http2` (h2 and h2c only), driven by
  Rust, with two connection forms: TCP with TLS material that Rust supplies,
  and a Unix socket. The request carries `owner` (random per wasm module),
  `connect`, `generation`, `method`, `path`, `headers`, `body`, `signal` and
  the peer-admissible callback.
- The peer-admissible callback is a wasm-bindgen `Closure` created in Rust per
  transport and generation and carried in the request. JS never builds or
  chooses it. Node verifies the chain against `ca`; `checkServerIdentity`
  hands the presented chain to the Closure, which checks the URI SAN of the
  leaf.
- The host's chain is trusted for its leaf only: its issuer walk goes by name
  and key identifier, so the certificates after the leaf need not be the ones
  whose signatures verified. On a policed call Rust takes them as candidates
  and proves the leaf again, for server authentication and within the root's
  path length, to the anchor Rust set as `ca` (an anchored call) or to the
  trust bundle of the identity (an ambient one). The policy is shown that
  proven path alone; a chain that does not prove is `PEER_IDENTITY_REFUSED`.
- The proof verifies Ed25519 and ECDSA P-256 with SHA-256 certificate
  signatures only. A policed call over a chain signed any other way (RSA,
  P-384) is refused, and the refusal says so. A bundle that is not a usable
  anchor is `UNUSABLE_ANCHOR`.
- Sessions are pooled per (owner, connect, generation). A newer generation
  closes the idle sessions of older ones of the same owner; generations are
  compared only within an owner. Each pooled session keeps its own
  generation's Closure, dropped when those sessions close.
- A transport with a peer policy has an owner of its own. Dropping its last
  holder calls `release(owner)` on the exchange, which closes that owner's
  sessions once the calls on them finished.
- Abort resets the stream with CANCEL. A dropped body or an idle session holds
  no handle that keeps the host process alive.
- Who reset a stream is only stated where the Node lane can know it.
- Rust speaks the SPIFFE Workload API itself over the Unix form (gRPC frames,
  prost messages, at the platform socket), keeps the
  X509-SVID stream open and bumps `generation` on each update. In-flight calls
  finish on their own generation.
- Each time that stream opens, Rust asks `readText(path)` of the exchange for
  the token the platform projects at
  `/var/run/brefwiz/workload-api/default/token/token` and sends the trimmed text
  as `x-brefwiz-workload-token`, on the Unix form only. `readText` resolves to
  `null` for a missing or unreadable file and never throws, logs or caches. No
  token, no header. The token is in no error text, detail or socket fact.
- Bearer credentials stay `SessionSource.snapshot().token` (sdk-call C12); no
  knob replaces `with_bearer_token`.
- `node-exchange` is a cargo feature that `api-bones-sdk` enables; it is off
  only for the size-probe floor (PE (b)).

Per target, through the generated wrapper with no hand-written member. The
fleet call is the sdk-call `get_widget` member at an in-fleet base address:

| Target | Fleet call | Host with no workload identity |
|---|---|---|
| Rust | `widgets.get_widget(id).await?` | the direct backend with no Workload API at the platform socket |
| TypeScript | `getWidget(id: string): Promise<Widget>` | `openSdk(session)` under Node with no Workload API at the platform socket |
| Kotlin | `suspend fun getWidget(id: String): Widget` | `FfiHost` (no workload identity) |
| Swift | `func getWidget(id: String) async throws -> Widget` | `FfiHost` (no workload identity) |
| Dart | `Future<Widget> getWidget(String id)` | the platform `FfiHost` behind Pigeon |
| Python | `async def get_widget(self, id: str) -> Widget` | `FfiHost` (no workload identity) |
| Go | `GetWidget(ctx, id) (*Widget, error)` | `FfiHost` (no workload identity) |

### C2. Host profiles

| Host | Public URL | In-fleet https | In-fleet http |
|---|---|---|---|
| Node with the exchange and a Workload API | exchange, default roots, no client certificate | exchange, mTLS, peer pinned | `INSECURE_IN_FLEET` |
| Node with the exchange, no Workload API | exchange, default roots | `WORKLOAD_IDENTITY_UNAVAILABLE` | `INSECURE_IN_FLEET` |
| Node without the exchange | `failed_precondition` (X01) | `failed_precondition` | `INSECURE_IN_FLEET` |
| Deno, Bun, Window, Worker | fetch | `WORKLOAD_IDENTITY_UNAVAILABLE` | `INSECURE_IN_FLEET` |
| Rust direct backend, no socket | native transport | `WORKLOAD_IDENTITY_UNAVAILABLE` | `INSECURE_IN_FLEET` |
| `FfiHost` (Kotlin, Swift, Python, Go; Dart through Pigeon) | FFI transport | `WORKLOAD_IDENTITY_UNAVAILABLE` | `INSECURE_IN_FLEET` |

### C3. Async shape

These follow sdk-call C1 per target. Every fleet call is async: `async fn`,
`Promise`, `suspend`, `async throws`, `Future`, `async def`, and a blocking
call bound to `ctx` on Go. The exchange is async on the Node event loop; the
Closure is sync.

### C4. Typed errors

Error types per target are those of sdk-call C12. Four codes are added next to
`CANCELED` and `HANDLE_BUSY` in `api-bones-sdk/src/error.rs`, re-exported from
`lib.rs`, emitter `bones` (comment 456939):

| Code | Connect | Platform (catalog fallback) | Raised when |
|---|---|---|---|
| `INSECURE_IN_FLEET` | `FAILED_PRECONDITION` | `PRECONDITION_FAILED` | an in-fleet host is named over http, before anything is sent |
| `WORKLOAD_IDENTITY_UNAVAILABLE` | `UNAVAILABLE` | `SERVICE_UNAVAILABLE` | an in-fleet https call on a host with no workload identity, before anything is sent |
| `UNUSABLE_PEER_IDENTITY` | `FAILED_PRECONDITION` | `PRECONDITION_FAILED` | the caller's SVID has no `/svc/<w>`, before anything is sent |
| `PEER_IDENTITY_REFUSED` | `UNAVAILABLE` | `SERVICE_UNAVAILABLE` | the peer's SAN is not `<own prefix>/svc/<label>`, at the handshake |

Catalog: keys `bones.errors.<CODE>.title` and `.description` for the four
codes in all 29 `api-bones-i18n/catalogs/errors/<locale>.json`, the matching
source-hash entries in every `<locale>.sources.json` (en has none), and the
review record `i18n/reviews/<locale>/catalog__api-bones-i18n__catalogs__errors__en.json`
in each of the 28 non-en locales (`fr`: `review: human-required`), created
by the first change that touches the catalog. Strings go through
`/translate-locales`.

The local refusals of #315 (no secure random source) and of a Node host with
no exchange keep their sdk-call form: Connect `failed_precondition`, platform
`PRECONDITION_FAILED`, emitter `""`.

### C5. Naming

As sdk-call C10: Rust snake_case, TypeScript camelCase, Kotlin and Swift
lowerCamelCase, Dart lowerCamelCase, Python snake_case, Go MixedCaps. The
exchange slot symbol and the code names are fixed strings owned by Rust and
the runtime.

### C6. Pagination, retry, streaming

- No new surface pages or streams. T08 and T09 use the sdk-call list and its
  cancel.
- Each async call sends under the sdk-call budget (30 s per send, sdk-call C3)
  and the sdk-call retry classification.
- A refusal of C4 raised before sending sends nothing, so nothing is retried.
  `PEER_IDENTITY_REFUSED` is never replayed and never falls back.
- A call whose host lost its secure random source is not replayed (#315 (b),
  T06).

### C7. Layer boundary and packaging

- Layer 1 per target is that of sdk-call C13.
- Layer 2 is the Rust crate: the in-fleet test, the check order, the Workload
  API client, trust, peer pin, rotation and the Closure all live in Rust.
- The TypeScript runtime's `node` condition supplies the exchange as raw I/O.
  It depends on no `@brefwiz/spiffe-client` and no `undici`; `engines.node` is
  `>=22.15.0`.
- One wasm per package. The `node-identity` wasm-size-probe variant reports
  its delta to ARB-keys-184 and creates no option.
- No wrapper holds an in-fleet rule, a trust decision or a peer identity.

### C8. Construction guards (not applicable by construction)

`sdk-node-transport` and `sdk-node-bare-host` target
TypeScript only:

- The Node exchange exists only in wasm under Node.
- `FfiHost` carries no SVID, so no native wrapper can present one; its fleet
  behavior is F02, which runs on all seven targets.
- Native Rust's peer pin is #276's surface (R2).

No target is skipped. The native wrapper goldens (`api-surface.<lang>.txt`)
contain no exchange, CA or workload-identity member, and the drift check (C10)
compares them.

### C9. SPEC.md entries the implementing change adds

These go under `sdk_surfaces`, after the `sdk-node-bare-host` stanza:

```yaml
  sdk-fleet-identity:
    contract: tests/sdk-call/features/sdk_fleet_identity.feature
    targets:
      rust: {delivery: package, packages: [api-bones-test-service-l2]}
      typescript: {delivery: package, packages: ["@brefwiz/api-bones-test-service-sdk"]}
```

No `l2_methods`: the sdk-call surface owns `get_widget`.

Path entries under the testkit `internal_behavior_owners`:
- the op builders `fleet.*`;

`sdk-node-transport` and `sdk-node-bare-host` keep their stanzas. The
language-scoped C5 table gains the rows `sdk_fleet_identity.feature`
(sdk-fleet-identity; `SPEC.md` rust, typescript; members typescript, kotlin,
swift).

### C10. Drift and codegen failure

sdk-call C14 applies to both generated features. In addition, a lane fails
when any of these holds:

- a `fleet.*` op renders for a target with no members row (`unsupported`);
- the native wrapper goldens or the TS `api-surface.d.ts` gain a C1 option;
- a scenario reports pending or skipped;
- the executed scenario set of a feature differs from its declared set (F01,
  F02; T01-T10; X01);
- a catalog locale lacks one of the four keys, or a non-en locale lacks its
  sidecar entry or review record.

Unit proof (`make ci-coverage`):
- the in-fleet host test and the check order against the loopback rule;
- the Workload API frame encoding and decoding;
- the SAN check of the leaf, and `UNUSABLE_PEER_IDENTITY`;
- the path proof of a policed call: only the proven path reaches the policy,
  and its `wasm32` signature algorithms agree with the native verifier;
- the generation bump and the per-owner pool;
- two module instances with crossed generations each admit only their own peer
  (runtime unit tests).

### C11. Evidence

`sdk-fleet-identity` follows sdk-call C15 (generated native suites,
Rust-recorded goldens, census):

- Kotlin runs on a JVM host and on the Android emulator (API 26, 36).
- Swift runs on a Linux host and on the iOS Simulator (iOS 16, 26). It is
  `unproven` until bw-m-1-host is in `mobile_custody_runners`.
- Dart runs on the Android emulator and the iOS Simulator only.
- Python and Go run on the Linux host lane only.
- Every canonical flow has separate Android evidence (Kotlin, Dart) and iOS
  evidence (Swift, Dart).

`sdk-node-transport` and `sdk-node-bare-host` stay on the hand lane:
`make ts-test` runs `npm run test` and `npm run test:bare-host` (cucumber
profile `bare_host`) in `tests/sdk-wasm/typescript`, with the `call_wasm`
exchange harness to the real `api-bones-wasm-test-server` (#315 (c)).

Members: `docs/sdkspec-node-transport.members.toml` (schema
`bones.sdk.members.v1`, with `[[surfaces]]` per language-scoped C1, authored
from C1 only).

### C12. Scenarios

`sdk_fleet_identity.feature` (surface `sdk-fleet-identity`), tagged `@library
@sdk-call`. The caller is anonymous:

- **F01. A call to an in-fleet host over plain http is refused before it is
  sent.**
  - Given the SDK is opened at "http://billing.prod.svc".
  - When the caller gets the widget "w1" through the SDK.
  - Then the call is refused `INSECURE_IN_FLEET`: emitter `bones`, Connect
    `failed_precondition`, platform `PRECONDITION_FAILED`.
  - The server served 0 requests.
- **F02. A call to an in-fleet host from a host with no workload identity is
  refused before it is sent.**
  - Given the host has no workload identity (C1 table).
  - And the SDK is opened at "https://billing.prod.svc".
  - When the caller gets the widget "w1" through the SDK.
  - Then the call is refused `WORKLOAD_IDENTITY_UNAVAILABLE`: emitter `bones`,
    Connect `unavailable`, platform `SERVICE_UNAVAILABLE`.
  - The server served 0 requests.

F01 and F02 replace the first two scenarios of
`tests/sdk-wasm/features/sdk_node_transport.feature`, which are removed there.

`sdk_node_transport.feature` (surface `sdk-node-transport`, hand lane), after
the move, in file order, the Outline counted once: T01 to T10 as in the
parity matrix. `sdk_node_bare_host.feature` (surface `sdk-node-bare-host`):
X01.

### Resolved contradictions

- **R1. Placement.** PE (f) placed `sdk-node-transport` TS-only under
  `tests/sdk-call/features/`; language-scoped C4 hands the
  `tests/sdk-wasm/features/` hand lane to brefwiz e8 unchanged. Resolution: the
  for are not part of this change (a later one adds a generated TS-only
  surface under `tests/sdk-call/features/`, precedent
  `sdk-error-catalogs-loading`); F01 and F02, which every target can run, move to the seven-target
  `sdk-fleet-identity`.
- **R2. Native Rust peer pin.** #273's proof names a Rust lane for the peer
  scenarios, but the native transport does not pin the peer label today.
  The peer scenarios are TypeScript only; the native pin and its scenarios belong to
  #276, which reuses `PEER_IDENTITY_REFUSED`.
- **R3. FFI hosts have no SVID.** `FfiHost` has no workload identity member.
  Kotlin, Swift, Python, Go and Dart prove the fleet rule through F02 (and
  F01), not through a pinned call. The FFI `check_base_url` must test in-fleet
  hosts before the loopback rule so F01 gives `INSECURE_IN_FLEET` there.
- **R4. Emitter.** #273 named emitter `api-bones` and keys `api-bones.errors.*`.
  Comment 456939 and PE (e) supersede both: emitter `bones`, keys
  `bones.errors.<CODE>`.
- **R5. Bearer knob.** #273 retires `with_bearer_token` with no replacement;
  E9 forbids a new option. The session source stays the only path.
- **R6. Catalog keys.** Unlike browser-host R5, comment 456939 requires
  dedicated keys for all four codes in all 29 locales with sidecars and review
  records (C4). None exists at d592b12b; the implementing change adds them.
- **R7. `UNUSABLE_PEER_IDENTITY` has no scenario.** The attestation closure
  registers every workload under `/svc/<w>`, so no real-SPIRE scenario can
  produce it without a fake. It is proven by the Rust unit corpus (C10).
- **R8. Mobile target set against `SPEC.md` `sdk_targets`.** As in sdk-call R3
  and C15.

### Parity matrix

Proof commands are those of sdk-call:

| Target | Command |
|---|---|
| rust | `cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_fleet_identity` |
| typescript | `make ci-e2e-typescript-lane` + `make sdk-call-typescript` |
| kotlin | `make sdk-call-kotlin sdk-call-kotlin-android` |
| swift | `make sdk-call-swift sdk-call-swift-ios` |
| dart | `make sdk-call-dart-android sdk-call-dart-ios` |
| python | `make sdk-call-python` |
| go | `make sdk-call-go` |

- T01-T10 and X01 run on `make ts-test` (hand lane).
- The Dart, Python and Go cells of F01 and F02 run from their wrapper PRs. They
  are never skipped.
- Contract IDs number the scenarios of each feature in file order.

| Surface | Target | Kind | Contract ID | Complete | Deferred | Partial | Behavior | Typed errors | Auth | Async | Pagination | Retry/timeout | Streaming | Naming | L1 root | L2 surface | Host evidence | Android evidence | iOS evidence | Proof |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| sdk-fleet-identity | rust | scenario | F01 A call to an in-fleet host over plain http is refused before it is sent | true | false | false | C1/C4: in-fleet check before the loopback rule, refused before any send, server served 0 requests | `api_bones_sdk::Error` code INSECURE_IN_FLEET (FAILED_PRECONDITION, platform PRECONDITION_FAILED, emitter bones) | CallEnv credential source | async fn | n/a | n/a: refused before any send | n/a | snake_case, Result | contract.v1 prost (buf) + api-bones-sdk-macros | `api_bones_test_service_l2` `get_widget` at an in-fleet base address on the direct backend | n/a: native Rust | n/a: not a mobile target | n/a: not a mobile target | `cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_fleet_identity` |
| sdk-fleet-identity | typescript | scenario | F01 A call to an in-fleet host over plain http is refused before it is sent | true | false | false | C1/C4: in-fleet check before the loopback rule, refused before any send, server served 0 requests | `BonesError` code INSECURE_IN_FLEET (FAILED_PRECONDITION, platform PRECONDITION_FAILED, emitter bones) | SdkSession | Promise | n/a | n/a: refused before any send | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` `getWidget` under Node at an in-fleet base address | `make ci-e2e-typescript-lane` (Node) | n/a: not a mobile target | n/a: not a mobile target | `make ci-e2e-typescript-lane` + `make sdk-call-typescript` |
| sdk-fleet-identity | kotlin | scenario | F01 A call to an in-fleet host over plain http is refused before it is sent | true | false | false | C1/C4: in-fleet check before the loopback rule, refused before any send, server served 0 requests | `ApiBonesError.Call` code INSECURE_IN_FLEET (FAILED_PRECONDITION, platform PRECONDITION_FAILED, emitter bones) | FfiHost credential/anonymous/unauthenticated | suspend | n/a | n/a: refused before any send | n/a | lowerCamelCase, throws ApiBonesError | protobuf-kotlin-lite (buf.gen.yaml) + uniffi.api_bones_test_service_l2 | `com.brefwiz.apibones.testservice` `getWidget` on `FfiHost` (no workload identity) | `make sdk-call-kotlin` (JVM) | `make sdk-call-kotlin-android` (emulator API 26, 36) | n/a: Kotlin cell is Android | `make sdk-call-kotlin sdk-call-kotlin-android` |
| sdk-fleet-identity | swift | scenario | F01 A call to an in-fleet host over plain http is refused before it is sent | true | false | false | C1/C4: in-fleet check before the loopback rule, refused before any send, server served 0 requests | `ApiBonesError.call` code INSECURE_IN_FLEET (FAILED_PRECONDITION, platform PRECONDITION_FAILED, emitter bones) | FfiHost credential/anonymous/unauthenticated | async throws | n/a | n/a: refused before any send | n/a | lowerCamelCase labels, throws ApiBonesError | swift-protobuf (buf.gen.yaml) + uniffi api_bones_test_service_l2.swift | `ApiBonesTestService` `getWidget(id:)` on `FfiHost` (no workload identity) | `make sdk-call-swift` (Linux) | n/a: Swift cell is iOS | `make sdk-call-swift-ios` (Simulator iOS 16, 26), unproven until bw-m-1-host is in mobile_custody_runners | `make sdk-call-swift sdk-call-swift-ios` |
| sdk-fleet-identity | dart | scenario | F01 A call to an in-fleet host over plain http is refused before it is sent | true | false | false | C1/C4: in-fleet check before the loopback rule, refused before any send, server served 0 requests; runs (wrapper PR) | `ApiBonesError (CallFailed)` code INSECURE_IN_FLEET (FAILED_PRECONDITION, platform PRECONDITION_FAILED, emitter bones) | native FfiHost on the platform side; Dart passes no credential (C11) | Future (Pigeon HostApi) | n/a | n/a: refused before any send | n/a | lowerCamelCase, named params, throws ApiBonesError | protoc_plugin lib/src/generated/ + pigeons/api_bones_test_service.dart | `api_bones_test_service_sdk` `getWidget` via Pigeon to the platform `FfiHost` | n/a: Pigeon needs a Flutter host; device lanes only | `make sdk-call-dart-android` (emulator API 26, 36) | `make sdk-call-dart-ios` (Simulator iOS 16, 26), unproven until bw-m-1-host is in mobile_custody_runners | `make sdk-call-dart-android sdk-call-dart-ios` |
| sdk-fleet-identity | python | scenario | F01 A call to an in-fleet host over plain http is refused before it is sent | true | false | false | C1/C4: in-fleet check before the loopback rule, refused before any send, server served 0 requests; runs (wrapper PR) | `ApiBonesError` code INSECURE_IN_FLEET (FAILED_PRECONDITION, platform PRECONDITION_FAILED, emitter bones) | FfiHost credential/anonymous/unauthenticated | async def (asyncio) | n/a | n/a: refused before any send | n/a | snake_case, raises ApiBonesError | protobuf python (buf.gen.yaml) + uniffi api_bones_test_service_l2.py | `brefwiz_apibones_testservice` `get_widget` on `FfiHost` (no workload identity) | `make sdk-call-python` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-python` |
| sdk-fleet-identity | go | scenario | F01 A call to an in-fleet host over plain http is refused before it is sent | true | false | false | C1/C4: in-fleet check before the loopback rule, refused before any send, server served 0 requests; runs (wrapper PR) | `*Error` (errors.As) code INSECURE_IN_FLEET (FAILED_PRECONDITION, platform PRECONDITION_FAILED, emitter bones) | FfiHost credential/anonymous/unauthenticated | blocking call bound to ctx | n/a | n/a: refused before any send | n/a | MixedCaps, Go initialisms, returns *Error | protoc-gen-go (buf.gen.yaml) + uniffi-bindgen-go fork api_bones_test_service_l2.go | `github.com/brefwiz/apibones/testservice` `GetWidget` on `FfiHost` (no workload identity) | `make sdk-call-go` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-go` |
| sdk-fleet-identity | rust | scenario | F02 A call to an in-fleet host from a host with no workload identity, over a transport holding no client certificate, is refused before it is sent | true | false | false | C1/C4: in-fleet https with no workload identity refused before any send, server served 0 requests | `api_bones_sdk::Error` code WORKLOAD_IDENTITY_UNAVAILABLE (UNAVAILABLE, platform SERVICE_UNAVAILABLE, emitter bones) | CallEnv credential source | async fn | n/a | n/a: refused before any send | n/a | snake_case, Result | contract.v1 prost (buf) + api-bones-sdk-macros | `api_bones_test_service_l2` `get_widget` at an in-fleet base address on the direct backend | n/a: native Rust | n/a: not a mobile target | n/a: not a mobile target | `cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_fleet_identity` |
| sdk-fleet-identity | typescript | scenario | F02 A call to an in-fleet host from a host with no workload identity, over a transport holding no client certificate, is refused before it is sent | true | false | false | C1/C4: in-fleet https with no workload identity refused before any send, server served 0 requests | `BonesError` code WORKLOAD_IDENTITY_UNAVAILABLE (UNAVAILABLE, platform SERVICE_UNAVAILABLE, emitter bones) | SdkSession | Promise | n/a | n/a: refused before any send | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` `getWidget` under Node at an in-fleet base address | `make ci-e2e-typescript-lane` (Node) | n/a: not a mobile target | n/a: not a mobile target | `make ci-e2e-typescript-lane` + `make sdk-call-typescript` |
| sdk-fleet-identity | kotlin | scenario | F02 A call to an in-fleet host from a host with no workload identity, over a transport holding no client certificate, is refused before it is sent | true | false | false | C1/C4: in-fleet https with no workload identity refused before any send, server served 0 requests | `ApiBonesError.Call` code WORKLOAD_IDENTITY_UNAVAILABLE (UNAVAILABLE, platform SERVICE_UNAVAILABLE, emitter bones) | FfiHost credential/anonymous/unauthenticated | suspend | n/a | n/a: refused before any send | n/a | lowerCamelCase, throws ApiBonesError | protobuf-kotlin-lite (buf.gen.yaml) + uniffi.api_bones_test_service_l2 | `com.brefwiz.apibones.testservice` `getWidget` on `FfiHost` (no workload identity) | `make sdk-call-kotlin` (JVM) | `make sdk-call-kotlin-android` (emulator API 26, 36) | n/a: Kotlin cell is Android | `make sdk-call-kotlin sdk-call-kotlin-android` |
| sdk-fleet-identity | swift | scenario | F02 A call to an in-fleet host from a host with no workload identity, over a transport holding no client certificate, is refused before it is sent | true | false | false | C1/C4: in-fleet https with no workload identity refused before any send, server served 0 requests | `ApiBonesError.call` code WORKLOAD_IDENTITY_UNAVAILABLE (UNAVAILABLE, platform SERVICE_UNAVAILABLE, emitter bones) | FfiHost credential/anonymous/unauthenticated | async throws | n/a | n/a: refused before any send | n/a | lowerCamelCase labels, throws ApiBonesError | swift-protobuf (buf.gen.yaml) + uniffi api_bones_test_service_l2.swift | `ApiBonesTestService` `getWidget(id:)` on `FfiHost` (no workload identity) | `make sdk-call-swift` (Linux) | n/a: Swift cell is iOS | `make sdk-call-swift-ios` (Simulator iOS 16, 26), unproven until bw-m-1-host is in mobile_custody_runners | `make sdk-call-swift sdk-call-swift-ios` |
| sdk-fleet-identity | dart | scenario | F02 A call to an in-fleet host from a host with no workload identity, over a transport holding no client certificate, is refused before it is sent | true | false | false | C1/C4: in-fleet https with no workload identity refused before any send, server served 0 requests; runs (wrapper PR) | `ApiBonesError (CallFailed)` code WORKLOAD_IDENTITY_UNAVAILABLE (UNAVAILABLE, platform SERVICE_UNAVAILABLE, emitter bones) | native FfiHost on the platform side; Dart passes no credential (C11) | Future (Pigeon HostApi) | n/a | n/a: refused before any send | n/a | lowerCamelCase, named params, throws ApiBonesError | protoc_plugin lib/src/generated/ + pigeons/api_bones_test_service.dart | `api_bones_test_service_sdk` `getWidget` via Pigeon to the platform `FfiHost` | n/a: Pigeon needs a Flutter host; device lanes only | `make sdk-call-dart-android` (emulator API 26, 36) | `make sdk-call-dart-ios` (Simulator iOS 16, 26), unproven until bw-m-1-host is in mobile_custody_runners | `make sdk-call-dart-android sdk-call-dart-ios` |
| sdk-fleet-identity | python | scenario | F02 A call to an in-fleet host from a host with no workload identity, over a transport holding no client certificate, is refused before it is sent | true | false | false | C1/C4: in-fleet https with no workload identity refused before any send, server served 0 requests; runs (wrapper PR) | `ApiBonesError` code WORKLOAD_IDENTITY_UNAVAILABLE (UNAVAILABLE, platform SERVICE_UNAVAILABLE, emitter bones) | FfiHost credential/anonymous/unauthenticated | async def (asyncio) | n/a | n/a: refused before any send | n/a | snake_case, raises ApiBonesError | protobuf python (buf.gen.yaml) + uniffi api_bones_test_service_l2.py | `brefwiz_apibones_testservice` `get_widget` on `FfiHost` (no workload identity) | `make sdk-call-python` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-python` |
| sdk-fleet-identity | go | scenario | F02 A call to an in-fleet host from a host with no workload identity, over a transport holding no client certificate, is refused before it is sent | true | false | false | C1/C4: in-fleet https with no workload identity refused before any send, server served 0 requests; runs (wrapper PR) | `*Error` (errors.As) code WORKLOAD_IDENTITY_UNAVAILABLE (UNAVAILABLE, platform SERVICE_UNAVAILABLE, emitter bones) | FfiHost credential/anonymous/unauthenticated | blocking call bound to ctx | n/a | n/a: refused before any send | n/a | MixedCaps, Go initialisms, returns *Error | protoc-gen-go (buf.gen.yaml) + uniffi-bindgen-go fork api_bones_test_service_l2.go | `github.com/brefwiz/apibones/testservice` `GetWidget` on `FfiHost` (no workload identity) | `make sdk-call-go` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-go` |
| sdk-node-transport | typescript | scenario | T01 A call to the fleet whose Workload API socket nothing listens on is refused | true | false | false | C1: socket named, nothing listens | `BonesError` code WORKLOAD_IDENTITY_UNAVAILABLE (UNAVAILABLE, platform SERVICE_UNAVAILABLE, emitter bones) | SdkSession (anonymous) | Promise | n/a | n/a: refused before any send | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` `getWidget` at `https://billing.prod.svc` | `make ts-test` (Node, hand lane `tests/sdk-wasm/typescript`) | n/a: not a mobile target | n/a: not a mobile target | `make ts-test` |
| sdk-node-transport | typescript | scenario | T02 A host that is not Node refuses a call to the fleet (Outline, counted once: Deno, Bun, window, WorkerGlobalScope) | true | false | false | C1: non-Node host, in-fleet refused (PE (d)) | `BonesError` code WORKLOAD_IDENTITY_UNAVAILABLE (UNAVAILABLE, platform SERVICE_UNAVAILABLE, emitter bones) | SdkSession (anonymous) | Promise | n/a | n/a: refused before any send | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` `getWidget` at `https://billing.prod.svc` | `make ts-test` (Node, hand lane `tests/sdk-wasm/typescript`) | n/a: not a mobile target | n/a: not a mobile target | `make ts-test` |
| sdk-node-transport | typescript | scenario | T03 A host that is not Node refuses a call to the fleet over plain http | true | false | false | C1: non-Node host, in-fleet over http | `BonesError` code INSECURE_IN_FLEET (FAILED_PRECONDITION, platform PRECONDITION_FAILED, emitter bones) | SdkSession (anonymous) | Promise | n/a | n/a: refused before any send | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` `getWidget` at `http://billing.prod.svc` | `make ts-test` (Node, hand lane `tests/sdk-wasm/typescript`) | n/a: not a mobile target | n/a: not a mobile target | `make ts-test` |
| sdk-node-transport | typescript | scenario | T04 A host that is not Node still reaches the public net | true | false | false | C1: non-Node host, public URL over fetch (PE (d)) | `BonesError` code Connect `unimplemented` from the peer's 404 | SdkSession (anonymous) | Promise | n/a | Rust: 30 s budget per send | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` `getWidget` at a public HTTP/1.1 peer | `make ts-test` (Node, hand lane `tests/sdk-wasm/typescript`) | n/a: not a mobile target | n/a: not a mobile target | `make ts-test` |
| sdk-node-transport | typescript | scenario | T05 A Node host without crypto.getRandomValues refuses a call to the fleet | true | false | false | #315 (a): no secure random source, no fallback | `BonesError` code local FAILED_PRECONDITION (platform PRECONDITION_FAILED, emitter "") | SdkSession (anonymous) | Promise | n/a | n/a: refused before any send | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` `getWidget` with `crypto.getRandomValues` removed | `make ts-test` (Node, hand lane `tests/sdk-wasm/typescript`) | n/a: not a mobile target | n/a: not a mobile target | `make ts-test` |
| sdk-node-transport | typescript | scenario | T06 A host that loses its secure random source mid-call does not replay the call | true | false | false | #315 (b): retry eligibility needs a random source; peer served 1 request | `BonesError` code local FAILED_PRECONDITION (platform PRECONDITION_FAILED, emitter "") | SdkSession (anonymous) | Promise | n/a | not replayed: random source lost | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` `getWidget` at a peer that answers unavailable once | `make ts-test` (Node, hand lane `tests/sdk-wasm/typescript`) | n/a: not a mobile target | n/a: not a mobile target | `make ts-test` |
| sdk-node-transport | typescript | scenario | T07 A call to the public net presents no client certificate | true | false | false | C1: public URL, default roots, no client certificate | `BonesError` code Connect `unimplemented` from the peer's 404 | SdkSession (anonymous) | Promise | n/a | Rust: 30 s budget per send | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` `getWidget` at a public https peer asking for a certificate | `make ts-test` (Node, hand lane `tests/sdk-wasm/typescript`) | n/a: not a mobile target | n/a: not a mobile target | `make ts-test` |
| sdk-node-transport | typescript | scenario | T08 Aborting a call resets its stream with CANCEL | true | false | false | C1: abort resets the h2 stream with CANCEL | `BonesError`: none (call succeeds) | SdkSession (anonymous) | Promise | list (sdk-call), cancel | Rust: 30 s budget per send | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` list cancel at a peer that never answers | `make ts-test` (Node, hand lane `tests/sdk-wasm/typescript`) | n/a: not a mobile target | n/a: not a mobile target | `make ts-test` |
| sdk-node-transport | typescript | scenario | T09 A response body dropped unread leaves the SDK holding no handle that keeps the host process alive | true | false | false | C1: dropped body holds no host handle | `BonesError`: none (call succeeds) | SdkSession (anonymous) | Promise | list (sdk-call), cancel | Rust: 30 s budget per send | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` list cancel at a peer whose body never ends | `make ts-test` (Node, hand lane `tests/sdk-wasm/typescript`) | n/a: not a mobile target | n/a: not a mobile target | `make ts-test` |
| sdk-node-transport | typescript | scenario | T10 A session left idle after the last call leaves the SDK holding no handle that keeps the host process alive | true | false | false | C1: idle pooled session holds no host handle | `BonesError` code Connect `unimplemented` from the peer's 404 | SdkSession (anonymous) | Promise | n/a | Rust: 30 s budget per send | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` `getWidget` at a public 404 peer | `make ts-test` (Node, hand lane `tests/sdk-wasm/typescript`) | n/a: not a mobile target | n/a: not a mobile target | `make ts-test` |
| sdk-node-bare-host | typescript | scenario | X01 A Node host without the api-bones exchange refuses the call and does not fall back | true | false | false | PE (c): no exchange slot, no fetch fallback, peer served 0 requests | `BonesError` code local FAILED_PRECONDITION (platform PRECONDITION_FAILED, emitter "") | SdkSession (anonymous) | Promise | n/a | n/a: refused before any send | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` `getWidget` with no exchange installed | `make ts-test` (Node, `npm run test:bare-host`, cucumber profile `bare_host`) | n/a: not a mobile target | n/a: not a mobile target | `make ts-test` |

Cells: 25 (2 scenarios × 7 targets + 10 + 1 scenarios × 1 target), each once.
Open questions: 0
Contradictions: 0
Deferred cells: 0
Partial cells: 0
