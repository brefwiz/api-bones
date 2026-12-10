# SDKSpec — browser-host (host capabilities and the browser host, G6)

Contract for the `sdk-host-capability` and `sdk-browser-host` SDK surfaces.

- An export that needs a host capability the host does not provide is refused
  in Rust, with one typed error on every target, before anything is sent.
- In a browser, the TypeScript host provides each capability: storage, the
  BFF cookie session, credentials per call, and cross-tab session signals.
- Every policy is decided in the Rust core. The host supplies raw I/O only.

This lock is implementation input for the ImplementationSpec. It does not own
the implementation, the architecture or the QA verdict.

## Sources

- **Locked ADO.** api-bones epic #242 (one Rust Layer 2; every other language
  is a generated wrapper) and these issues:
  - #352 (G6): the browser host provides storage partitioned by origin, a
    cookie session scoped to the page origin, credentials mode per call, and
    BroadcastChannel and visibility signals. Each is injectable with a default
    browser implementation, proven against the real stack, with no credential
    leaking across principals or origins.
  - #350: the TS lane host gets a cookie jar, a page origin and a virtual
    authenticator.
  - Related: #273 (transport), #319 (per-call credential), #302 (`browserHost`
    moves here: language-scoped C4).
- **Governing locks.** Every rule of these applies unless a section below names
  a difference.
  - `docs/sdkspec-sdk-call.md` (sdk-call) owns the targets, packages, binding
    per target (C13), Dart over Pigeon (C11), the typed error and formatter per
    target (C12), the evidence program (C15), the drift gate (C14), S78 (no page
    origin is refused `VALIDATION_FAILED`) and R1 to R3.
  - `docs/sdkspec-language-scoped-features.md` C4 and C5 name this lock's
    seven-target feature and its scope.
  - `docs/sdkspec-error-localization.md` C3 owns the key chain that renders the
    new code.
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
- **Code read** at api-bones@d592b12b56e230e0351c15fb8f0dd603bdb28e26
  (feat/lane-typescript, PR #353, parent
  fe4087fab269bd5dbea873eba9b495e7ba7ade2e = rc):
  - `api-bones-transport/src/fetch.rs`: the lane per request, where a
    first path segment of `public` gets credentials `omit` and every other path
    gets `include`; and the CSRF tokens on
    `globalThis[Symbol.for("brefwiz.api-bones.page-shared")]`.
  - `api-bones-transport/src/identity.rs`: `is_browser_host`.
  - `api-bones-sdk-runtime-ts/src/session.ts`: `SdkSession`, `SdkHost`,
    `hostOf`, and `pageOrigin()` refusing "no page origin; pass baseUrl".
  - `api-bones-connect-ts/src/web.ts`: a hand-written `sessionStorage` CSRF
    copy.
  - `api-bones-sdk/src/error.rs`: `Error::local`, emitter `bones`, and the
    platform to Connect map.
  - `api-bones-i18n/catalogs/errors/{en,fr}.json`:
    `bones.errors.PRECONDITION_FAILED.*`.
  - `tests/l2/proto/contract/v1/widgets.proto`.
  - `mk/sdk-call.mk`: no browser target, and no Chromium in the repository.

## SDKSpec

Status: locked

SPEC revision: the #353 commit that adds this file, whose parent is
fe4087fab269bd5dbea873eba9b495e7ba7ade2e (rc).
- `SPEC.md` blob 17937349fc152f34ed2b61f7b6c5475d90524e8b (`git hash-object
  SPEC.md` in the #353 worktree). That is blob
  3bead9e7059d87ccb3de7827362f86573a765ab6 of d592b12b plus the A1
  `internal_behavior_owners` path entries of the push-2 ruling, the surface stanzas and testkit path entries of the sibling C9 sections, and the `l2_methods` stated per surface by the sdk-architect ruling on per-export surfaces (re-pin).
- The lock is valid only while `git rev-parse <reviewed commit>:SPEC.md`
  equals that blob. The exceptions are the two surface stanzas of C9, the
  `l2_methods` and the path entries C9 names, which the implementing change
  adds.
- Any other `SPEC.md` change needs a re-pin by sdk-architect before the lock is
  used.

SDK targets: [rust, typescript, kotlin, swift, dart, python, go]
SDK surfaces:
  - id: sdk-host-capability
    contract: tests/sdk-call/features/sdk_host_capability.feature
    targets: [rust, typescript, kotlin, swift, dart, python, go]
    packages: {rust: [api-bones-test-service-l2], typescript: ["@brefwiz/api-bones-test-service-sdk"], kotlin: [com.brefwiz.apibones.testservice], swift: [ApiBonesTestService], dart: [api_bones_test_service_sdk], python: [brefwiz_apibones_testservice], go: [github.com/brefwiz/apibones/testservice]}
    canonical_endpoints: []
    canonical_scenarios: [H01]
  - id: sdk-browser-host
    contract: tests/sdk-browser/features/sdk_browser_host.feature
    targets: [typescript]
    packages: {typescript: ["@brefwiz/api-bones-test-service-sdk"]}
    canonical_endpoints: []
    canonical_scenarios: [B01 … B09]

Normalized by `spec-load --sdk-surfaces` at that blob:
- `languages: [rust, typescript]`. Neither surface is present yet; C9 adds
  them.
- No surface owns an RPC endpoint (a library with no image), so the matrix has
  scenario rows only: 1 × 7 + 9 × 1 = 16 cells, each once.
- Scope of `sdk_host_capability.feature` (language-scoped C1, C5): `SPEC.md`
  rust and typescript, members file typescript, kotlin and swift. Dart, Python
  and Go enter with their wrapper PRs (sdk-call C15).
- `sdk_browser_host.feature` lies outside `tests/sdk-call/features/`, so
  `SPEC.md` alone scopes it: typescript.
- No mobile pilot allowlist, no deferred endpoint, no deferred cell, no
  partial cell.

### C1. API

Rust core (`api-bones-sdk`). A host capability is reached only through the
call environment of the client or object (`CallEnv`):

```rust
pub enum StoreScope { Durable, Tab }
impl CallEnv {
    /// The host's key/value store of that scope, partitioned by the service origin
    /// of this client and the Layer 2 surface. No store: HOST_CAPABILITY_UNAVAILABLE.
    pub fn store(&self, scope: StoreScope) -> Result<Store, Error>;
}
impl Store {
    pub fn get(&self, key: &str) -> Result<Option<String>, Error>;
    pub fn put(&self, key: &str, value: &str) -> Result<(), Error>;
    pub fn remove(&self, key: &str) -> Result<(), Error>;
}
impl Error { pub fn host_capability_unavailable(capability: &str) -> Self; }
```

Rules, all decided in Rust:

- **Which hosts have storage.** A store exists only when the host supplies one.
  - The Rust direct backend supplies none.
  - The UniFFI `FfiHost` of Kotlin, Swift, Python and Go has no storage member,
    so it supplies none.
  - Dart supplies none, because it forwards to that host.
  - The TypeScript host supplies the C2 default in a browser (Window), or the
    store the caller passes, and none otherwise.
  - The browser test is `is_browser_host` in `api-bones-transport`, never the
    presence of a `localStorage` global. A Node with Web Storage enabled
    therefore has no default store.
- **When the refusal is raised.** `store()` refuses before the export sends
  anything. An export that needs a store asks for it first.
- **Failed access.** A host store whose access throws refuses the same way.
  Examples are a `SecurityError` in an opaque origin and a quota refusal on
  `put`.
- **Partitioning.** The host stores the key
  `brefwiz.api-bones/v1/<service origin>/<surface>/<key>`.
  - `<service origin>` is the scheme, host and port of the client's base
    address.
  - `<surface>` is the L2 crate's client surface name.
  - Two services on one page therefore never see each other's entries, and the
    host never chooses a key.
- **Credentials mode.** Rust derives it per request and offers no per-call
  option.
  - A `public` first path segment of the base address gets `omit`, and every
    header that identifies the caller is removed.
  - Any other path gets `include`. The browser then sends only the target
    origin's cookies.
  - This is the `fetch.rs` rule unchanged.
- **The BFF cookie session.** The browser's own cookie jar holds it. The SDK
  never reads or writes a cookie.
- **Default base address.** In a Window, it is the page origin. Outside a page
  it stays the S78 refusal.
- **Cross-tab session signals.**
  - When a session ends, Rust posts a `bones.sdk.v1.HostSignal
    {session_ended {epoch}}` on the channel `brefwiz.api-bones/v1/<service
    origin>`. A session ends when the server refuses UNAUTHENTICATED and a
    renewed credential does not cure it (the existing `onUnauthenticated`
    path).
  - Rust also writes the epoch to the durable store, under the reserved key
    `session-epoch`.
  - **Scope of the epoch: the service origin, never the surface.** The ended
    thing is the cookie session, and the browser's jar holds one per origin
    for every L2 surface on it.
    - The host key is `brefwiz.api-bones/v1/<service origin>/session-epoch`,
      with no `<surface>` segment, the same scope as the channel.
    - Rust reads and writes it directly through the host's durable store. It is
      not reachable through `CallEnv::store`, so no L2 surface can read, forge
      or erase it, and an L2 key named `session-epoch` stays the surface's own
      (`<origin>/<surface>/session-epoch`).
  - **Trust boundary.** The channel and the durable store are writable by any
    script of the origin, so every epoch read from them is untrusted input. A
    poisoned value may at worst stop the propagation to other tabs; it never
    suppresses, delays or duplicates what an instance does on its own end.
  - **What an epoch is.** A counter per origin (`uint64 epoch` in
    `HostSignal.session_ended`), stored as its decimal string. A valid epoch
    lies in `1..=EPOCH_MAX`, `EPOCH_MAX = 2^53 − 1` (exact in JavaScript too).
    - A stored value that is absent, not plain decimal, 0 or above `EPOCH_MAX`
      is corrupt and reads as 0.
    - A received signal whose epoch is 0 or above `EPOCH_MAX` (or that does not
      decode) is dropped: nothing is released, nothing is told.
    - No epoch arithmetic saturates or wraps; every bound is checked.
  - **Instance state.** Each SDK instance holds:
    - `applied`, the last epoch it applied; on construction, the stored epoch
      (0 without a durable store), so a tab opened after an end never applies
      that past end;
    - `told`, whether `onUnauthenticated` was called for the current end;
      false on construction, set true by each call, and reset to false only
      when a call this instance sent with credentials `include` succeeds (the
      session is live again). A call under `omit` never resets it.
  - **Ending, the same steps from every source.** "End" means: forget the CSRF
    token of that origin, drop the pages held for the session, then call
    `onUnauthenticated` if and only if `told` is false, and set `told`.
    Forgetting and dropping are idempotent and always run.
  - **Own end** (this instance's call is refused UNAUTHENTICATED after the
    renewal path): fail-closed, never gated on any epoch.
    - It always ends (so it tells unless the same end was already told here).
    - Propagation, only when `told` was false before this end: if the stored
      epoch is greater than `applied`, another tab already published this end:
      set `applied` to it and post nothing. Otherwise let `next =
      max(stored, applied) + 1`; if `next ≤ EPOCH_MAX`, set `applied = next`,
      write it to the store, then post it; if not (only a poisoned value gets
      there), write and post nothing.
    - Two tabs that see the same end at once may mint the same number; each
      tab still tells once, because of `told`.
  - **Received end** (a valid epoch from the channel, or a valid stored epoch
    found on becoming visible or resuming): it applies only when it is greater
    than `applied`, by any distance (a frozen tab or one without a durable
    store may be many epochs behind). Applying sets `applied` to it and ends.
  - **Once per end.** `told` is the single guard for telling: the same end
    arriving by signal, catch-up and own 401 tells once per instance (B07,
    B08); a new end after the session was live again tells again. `applied`
    only decides whether a received epoch is news.
  - **Without a durable store** (a Worker, Node, `durableStore: null`) the
    stored epoch reads as 0, catch-up is skipped, signals still flow on the
    channel, and nothing refuses `HOST_CAPABILITY_UNAVAILABLE`. A missing
    channel likewise only skips the post.
  - Unit proof (`api-bones-sdk`, `call/signals.rs`):
    - a received or stored `u64::MAX`, `EPOCH_MAX + 1`, 0 or non-decimal
      value is dropped or reads 0, and the instance's next own 401 still
      forgets the CSRF token, drops the pages and tells exactly once;
    - with `applied = EPOCH_MAX` (poisoned with a valid maximum), an own 401
      ends and tells once, writes nothing, posts nothing, and does not panic;
    - signal applied, then an own 401 for the same end: released again, told
      0 more times (once in total);
    - own 401, then a credentialed success, then an own 401: told twice;
    - a received epoch `applied + 1000` applies and tells once;
    - the same epoch by signal and by catch-up tells once;
    - two instances minting the same epoch each tell once.

Fixture (test service only, `tests/l2`; not a product surface):

- `contract.v1.SessionService` is added to `tests/l2/proto`:
  - `OpenSession(OpenSessionRequest {}) returns (OpenSessionResponse {string
    session})`. The fixture answers with `Set-Cookie: bw_session=<session>;
    HttpOnly; SameSite=Lax; Path=/`.
  - `WhoAmI(WhoAmIRequest {}) returns (WhoAmIResponse {string session})`.
    `session` is the `bw_session` the request carried, or `""`.
  - The fixture serves every service at `/` and again under `/public/`.
  - A session the scenario revoked is refused UNAUTHENTICATED.
- The L2 exports on `WidgetsClient` and `SessionClient`:

```rust
#[export]       pub async fn remember_widget(&self, id: String) -> Result<Widget, Error>; // store(Durable)?, then one GetWidget, then put("widget/<id>", name)
#[export(sync)] pub fn recalled_widget_name(&self, id: String) -> Result<String, Error>;  // store(Durable)?.get, "" when absent; sends nothing
#[export(sync)] pub fn remember_draft(&self, text: String) -> Result<(), Error>;          // store(Tab)?.put("draft", text)
#[export(sync)] pub fn draft(&self) -> Result<String, Error>;                             // store(Tab)?.get, "" when absent
#[export]       pub async fn open_session(&self) -> Result<String, Error>;                // one OpenSession
#[export]       pub async fn who_am_i(&self) -> Result<String, Error>;                    // one WhoAmI
```

TypeScript host surface (`api-bones-sdk-runtime-ts`, exported from the package
root):

```ts
interface KeyValueStore { getItem(key: string): string | null; setItem(key: string, value: string): void; removeItem(key: string): void }
interface SdkChannel { postMessage(message: Uint8Array): void; onmessage: ((message: Uint8Array) => void) | null; close(): void }
interface SdkHostIo {
  readonly durableStore?: KeyValueStore | null;                          // default in a Window: localStorage
  readonly tabStore?: KeyValueStore | null;                              // default in a Window: sessionStorage
  readonly channel?: ((name: string) => SdkChannel) | null;              // default in a Window or Worker: BroadcastChannel
  readonly onResume?: ((listener: () => void) => () => void) | null;     // default in a Window: visibilitychange to visible, resume, pageshow
  readonly navigate?: ((href: string) => void) | null;                    // default in a Window: location.assign
}
interface SdkSession { /* sdk-call fields unchanged */ readonly hostIo?: SdkHostIo }
```

Rules for the host surface:

- `hostIo` is optional. An omitted member takes its default. `null` removes the
  capability.
- `hostOf` passes these members to the core as raw I/O and adds no policy.
- The hand-written `sessionStorage` CSRF copy in `api-bones-connect-ts/web.ts`
  is not used by the SDK runtime. Tokens stay on the page-shared global, and
  durability across tabs comes from the signals above.

Per target, through the generated wrapper with no hand-written member:

| Target | Store-needing export | Host with no store |
|---|---|---|
| Rust | `widgets.remember_widget(id).await?` | the direct backend `CallEnv` (no store) |
| TypeScript | `rememberWidget(id: string): Promise<Widget>` | `openSdk(session)` under Node with no `hostIo` |
| Kotlin | `suspend fun rememberWidget(id: String): Widget` | `FfiHost` (no storage member) |
| Swift | `func rememberWidget(id: String) async throws -> Widget` | `FfiHost` (no storage member) |
| Dart | `Future<Widget> rememberWidget(String id)` | the platform `FfiHost` behind Pigeon |
| Python | `async def remember_widget(self, id: str) -> Widget` | `FfiHost` (no storage member) |
| Go | `RememberWidget(ctx, id) (*Widget, error)` | `FfiHost` (no storage member) |

TypeScript, browser host only:

- `recalledWidgetName(id: string): string`
- `rememberDraft(text: string): void`
- `draft(): string`
- `openSession(): Promise<string>`
- `whoAmI(): Promise<string>`
- `hostIo?: SdkHostIo`

### C2. Browser defaults

| Capability | Default in a Window | Default in a Worker | Elsewhere |
|---|---|---|---|
| durable store | `localStorage`; access that throws is no store | none | none |
| tab store | `sessionStorage`; access that throws is no store | none | none |
| channel | `BroadcastChannel` | `BroadcastChannel` | none |
| resume | `visibilitychange` to `visible`, `resume`, `pageshow` with `persisted` | none | none |
| navigation | `location.assign` | none | none |
| cookie session | the browser's jar under credentials `include` | same | n/a |
| base address | the page origin | `self.location.origin` | S78 refusal |

### C3. Async shape

These follow sdk-call C1 per target. `rememberWidget`, `openSession` and
`whoAmI` are async. The store exports are sync, except on Dart, where every
HostApi call is a `Future`. Signals are delivered on the host's event loop and
never block a call.

### C4. Typed errors

Error types per target are those of sdk-call C12. One new code is added, an
`Error::local`-style refusal with one argument, in
`api-bones-sdk/src/error.rs`, emitter `bones`:

| Code | Connect | Platform (catalog key) | Args | Raised when |
|---|---|---|---|---|
| `HOST_CAPABILITY_UNAVAILABLE` | `FAILED_PRECONDITION` | `PRECONDITION_FAILED` | `capability` string (`storage`) | an export asks for a store the host does not supply or whose access throws, before anything is sent |

It renders from the existing `bones.errors.PRECONDITION_FAILED.*` keys:
- `en`: "Out of date" / "The resource has changed since you loaded it. Please
  refresh and try again."
- `fr`: "Données obsolètes" / "La ressource a changé depuis le chargement.
  Veuillez actualiser et réessayer."

No catalog string and no `/translate-locales` run is added. This follows the
sdk-object `HANDLE_RELEASED` precedent. A session that ends refuses
`UNAUTHENTICATED` as in sdk-call C12.

### C5. Naming

As sdk-call C10: Rust snake_case, TypeScript camelCase, Kotlin and Swift
lowerCamelCase, Dart lowerCamelCase, Python snake_case, Go MixedCaps. Channel
and key prefixes are fixed strings owned by Rust.

### C6. Pagination, retry, streaming

No surface pages or streams. Each async export sends one request under the
sdk-call budget (30 s per send, sdk-call C3) and the sdk-call retry
classification. A refusal of C4 sends nothing, so nothing is retried. A store
or signal operation sends nothing.

### C7. Layer boundary and packaging

- Layer 1 per target is that of sdk-call C13.
- Layer 2 is the Rust crate: `CallEnv::store`, the key partition, the
  credentials rule and the signal protocol all live in Rust.
- The TypeScript runtime supplies the C2 defaults as raw I/O through `hostOf`.
  The browser defaults are in the runtime's browser entry, so Node bundles
  never reference `localStorage`.
- No wrapper holds a key, channel name or credentials decision.

### C8. Construction guards (not applicable by construction)

`sdk-browser-host` targets TypeScript only. Every other target has no browser
host:

- Rust and UniFFI run natively.
- Dart reaches native through Pigeon.

The refusal those hosts give is H01, which runs on all seven targets.

No target is skipped. The native wrapper goldens (`api-surface.<lang>.txt`)
contain no `hostIo` or store-injection member, and the drift check (C10)
compares them.

### C9. SPEC.md entries the implementing change adds

These go under `sdk_surfaces`, after the sdk-error-catalogs stanzas:

```yaml
  sdk-host-capability:
    contract: tests/sdk-call/features/sdk_host_capability.feature
    targets:
      rust: {delivery: package, packages: [api-bones-test-service-l2]}
      typescript: {delivery: package, packages: ["@brefwiz/api-bones-test-service-sdk"]}
  sdk-browser-host:
    contract: tests/sdk-browser/features/sdk_browser_host.feature
    targets:
      typescript: {delivery: package, packages: ["@brefwiz/api-bones-test-service-sdk"]}
```

`l2_methods` go under the stanza of the surface that owns the export; each
export names its surface in `tests/l2/src/lib.rs` (`#[export(surface = "...")]`
or the surface of its `#[client]`):
- `sdk-host-capability`: `contract.v1.WidgetsService/GetWidget` with `rust:
  [remember_widget]` and `typescript: [rememberWidget]`.
- `sdk-browser-host`: `contract.v1.SessionService/OpenSession` (`rust:
  [open_session]`, `typescript: [openSession]`) and
  `contract.v1.SessionService/WhoAmI` (`rust: [who_am_i]`, `typescript:
  [whoAmI]`). The `rust` lists name the exports the wrapper generator matches
  to the endpoint.

The exports of `sdk-browser-host` are `recalled_widget_name`, `remember_draft`,
`draft`, `open_session`, `who_am_i` and the `SessionClient` that holds the last
two. They belong to the TypeScript wrapper alone: `SessionClient` and the three
sync exports appear in no Kotlin, Swift, Dart, Python or Go wrapper, ffi lane or
census, and the generators leave an export whose surface does not list the
target out of the wrapper, and a client left with no export out of the
`ApiBonesSdk` aggregate. The raw uniffi `SessionClientFfi` stays in the ffi
output; the wrapper goldens `api-surface.<lang>.txt` are the contract. A lane's
census requires only the exports whose surface contract the lane ran, so the
TypeScript browser lane requires these and no other lane does.

Path entries under the testkit `internal_behavior_owners`:
- the op builders `host.*` and `browser.*`;
- the browser lane runner `tests/sdk-browser/`.

### C10. Drift and codegen failure

sdk-call C14 applies to both features. In addition, a lane fails when any of
these holds:

- a `host.*` or `browser.*` op renders for a target with no members row
  (`unsupported`);
- the native wrapper goldens gain a C8 member;
- `make sdk-call-typescript-browser` finds no Chromium, does not start its
  page origin or its second service origin, or loads a bundle whose scenario
  set differs from B01-B09;
- a scenario reports pending or skipped;
- the executed scenario set of a feature differs from its declared set (H01,
  B01-B09);
- the key or channel prefix in the runtime bundle differs from Rust's.
  The runtime goldens contain no `brefwiz.api-bones/v1/` literal; only the wasm
  module may.

Unit proof (`make ci-coverage`):
- the partition key;
- the epoch deduplication;
- the credentials rule per lane;
- a throwing store refuses `HOST_CAPABILITY_UNAVAILABLE`.

### C11. Evidence

`sdk-host-capability` follows sdk-call C15 (generated native suites,
Rust-recorded goldens, census):

- Kotlin runs on a JVM host and on the Android emulator (API 26, 36).
- Swift runs on a Linux host and on the iOS Simulator (iOS 16, 26). It is
  `unproven` until bw-m-1-host is in `mobile_custody_runners`.
- Dart runs on the Android emulator and the iOS Simulator only.
- Python and Go run on the Linux host lane only.
- Every canonical flow has separate Android evidence (Kotlin, Dart) and iOS
  evidence (Swift, Dart).

`sdk-browser-host` runs on `make sdk-call-typescript-browser`, a new target in
`mk/sdk-call.mk`:

- `api-bones-sdk-call-gen tests typescript --host browser` compiles
  `tests/sdk-browser/features/*.feature` into one browser bundle of the
  generated TypeScript suite against the packaged artifact.
- The lane host is Node. It drives headless Chromium through Playwright's
  `chromium` (the `playwright` package pinned in the lane's lockfile). The
  browser comes from the CI image, not a download at run time.
- The real `sdk-call-fixture` runs on two origins:
  - the page origin `http://localhost:<p1>` also serves the bundle, which is
    the BFF shape;
  - a second service origin `http://localhost:<p2>` allows the page origin by
    CORS, with credentials.
- Each tab is a page of one browser context.
- Census and evidence go to `$(SDK_CALL_EVIDENCE)/typescript-browser`.

#350's cookie jar and page origin are this lane: the browser's own jar and the
fixture-served page. Its virtual authenticator is handed off (R3).

Members: `docs/sdkspec-browser-host.members.toml` (schema
`bones.sdk.members.v1`, with `[[surfaces]]` per language-scoped C1, authored
from C1 only).

### C12. Scenarios

`sdk_host_capability.feature` (surface `sdk-host-capability`), tagged
`@library @sdk-call`:

- **H01. An export that needs storage on a host that provides none is refused
  before anything is sent.**
  - Given the caller is anonymous on a host with no store.
  - When the caller remembers the widget "w1" through the SDK.
  - Then the call is refused `HOST_CAPABILITY_UNAVAILABLE`: emitter `bones`,
    Connect `failed_precondition`, platform `PRECONDITION_FAILED`, argument
    `capability` "storage".
  - The refusal renders as in C4, en and fr.
  - The server served 0 requests.

`sdk_browser_host.feature` (surface `sdk-browser-host`), tagged `@library
@sdk-browser`. Each scenario starts from a new browser context, and the
caller is anonymous:

- **B01. An SDK opened on a page without a base address reaches the page
  origin.** Opened with no base address, `getWidget("w1")` answers "Anvil". The
  page-origin fixture served 1 request. This complements S78.
- **B02. A remembered value outlives a reload of the page.**
  `rememberWidget("w1")`, then the page reloads.
  `recalledWidgetName("w1")` is "Anvil", and the server served 1 request.
- **B03. Storage is partitioned by service origin.** An SDK for the page
  origin remembers "w1". An SDK for the second origin, on the same page,
  recalls "" for "w1". Each origin's fixture served only its own requests.
- **B04. A tab store is seen by a reload of its tab and by no other tab.**
  - Tab A calls `rememberDraft("hello")`.
  - Tab B, opened afterwards, reads `draft()` as "".
  - Tab A, after a reload, reads `draft()` as "hello".
- **B05. A BFF cookie set by one call goes with the next call to the page
  origin.**
  - `openSession()` answers a session id `<s>`.
  - `whoAmI()` then answers `<s>`.
  - The second request carried the `bw_session` cookie and no `Authorization`
    header.
- **B06. A call on the public path carries no cookie and no caller header.**
  - A cookie session is open.
  - An SDK opened at `<page origin>/public` calls `whoAmI()` and gets "".
  - The server saw no `Cookie` header and no caller header.
- **B07. A session that ends in one tab ends in every tab of the origin.**
  - Tabs A and B each hold an SDK on the same cookie session, and the server
    revoked that session.
  - Tab A's `whoAmI()` is refused `UNAUTHENTICATED`.
  - Tab A's and tab B's `onUnauthenticated` were each called once.
  - Tab B's next `whoAmI()` sent no CSRF token of the old session.
- **B08. A tab that was frozen when the session ended learns it once on
  resuming.**
  - Tab B is frozen (CDP `Page.setWebLifecycleState` `frozen`).
  - Tab A's session ends as in B07.
  - Tab B is set `active` and made visible.
  - Tab B's `onUnauthenticated` was called exactly once.
- **B09. A store the caller passes replaces the browser's.**
  - The session's `hostIo.durableStore` is an in-memory store.
  - `rememberWidget("w1")` leaves `localStorage` without a
    `brefwiz.api-bones/v1/` key.
  - After a reload with the same option, `recalledWidgetName("w1")` is "".

### Resolved contradictions

- **R1. Credentials mode per call.** #352 asks for a per-call `credentials`
  mode (`include` or `same-origin`) on the transport. The mode is per call, but
  it is derived in Rust from the request lane (C1), with no caller option:
  - E9 forbids a knob whose value the platform already knows.
  - A caller-chosen mode could send a session cookie on a public read.
  - `include` and `same-origin` send the same cookies to the page origin.
- **R2. "Each capability is host-injectable."** #352 asks for this. The
  cookie session and the credentials mode are the browser's own fetch
  behavior, and the SDK performs no I/O for them, so there is nothing to
  inject. The four I/O capabilities (durable store, tab store, channel,
  resume) are injectable through `SdkSession.hostIo` (C1, B09).
- **R3. The #350 virtual authenticator.** #350 asks for one for WebAuthn.
  api-bones has no WebAuthn surface, so no api-bones scenario can exercise it.
  It is handed to the quorumauth browser lane: that lane runs on this lane host
  and enables the CDP WebAuthn virtual authenticator there for its passkey
  features. #350 stays open for that item only. The cookie jar and page origin
  items are closed by C11 and B01, B05 and B06.
- **R4. Key partitioning.** #352 says storage is "partitioned by origin". The
  page origin already partitions `localStorage`, so the SDK partitions further
  by service origin and surface (C1, B03). This prevents two services on one
  page from sharing a credential or value, which is #352's leak criterion. Leaks
  across principals stay with #319.
- **R5. The capability text.** `HOST_CAPABILITY_UNAVAILABLE` renders the
  generic `PRECONDITION_FAILED` text rather than its own string. The refusal is
  a fault of host integration, not a user action, and the platform-code
  fallback is the C3 chain. A dedicated string would need a
  `/translate-locales` run across 29 locales for a developer-facing case.
- **R6. Mobile target set against `SPEC.md` `sdk_targets`.** As in sdk-call R3
  and C15.

### Parity matrix

Proof commands are those of sdk-call:

| Target | Command |
|---|---|
| rust | `cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_host_capability` |
| typescript | `make ci-e2e-typescript-lane` + `make sdk-call-typescript` |
| kotlin | `make sdk-call-kotlin sdk-call-kotlin-android` |
| swift | `make sdk-call-swift sdk-call-swift-ios` |
| dart | `make sdk-call-dart-android sdk-call-dart-ios` |
| python | `make sdk-call-python` |
| go | `make sdk-call-go` |

- B01-B09 run on `make sdk-call-typescript-browser` (headless Chromium).
- The Dart, Python and Go cells of H01 run from their wrapper PRs. They are
  never skipped.
- Contract IDs number the scenarios of each feature in file order.

| Surface | Target | Kind | Contract ID | Complete | Deferred | Partial | Behavior | Typed errors | Auth | Async | Pagination | Retry/timeout | Streaming | Naming | L1 root | L2 surface | Host evidence | Android evidence | iOS evidence | Proof |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| sdk-host-capability | rust | scenario | H01 An export that needs storage on a host that provides none is refused before anything is sent | true | false | false | C1/C4: store() refuses before any send, server served 0 requests | `api_bones_sdk::Error` code HOST_CAPABILITY_UNAVAILABLE (FAILED_PRECONDITION, platform PRECONDITION_FAILED, emitter bones, capability storage) | CallEnv credential source | async fn | n/a | n/a: refused before any send | n/a | snake_case, Result | contract.v1 prost (buf) + api-bones-sdk-macros | `api_bones_test_service_l2` `remember_widget` on the direct backend (no store) | n/a: native Rust | n/a: not a mobile target | n/a: not a mobile target | `cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_host_capability` |
| sdk-host-capability | typescript | scenario | H01 An export that needs storage on a host that provides none is refused before anything is sent | true | false | false | C1/C4: store() refuses before any send, server served 0 requests | `BonesError` code HOST_CAPABILITY_UNAVAILABLE (FAILED_PRECONDITION, platform PRECONDITION_FAILED, emitter bones, capability storage) | SdkSession | Promise | n/a | n/a: refused before any send | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` `rememberWidget` under Node, no `hostIo` | `make ci-e2e-typescript-lane` (Node) | n/a: not a mobile target | n/a: not a mobile target | `make ci-e2e-typescript-lane` + `make sdk-call-typescript` |
| sdk-host-capability | kotlin | scenario | H01 An export that needs storage on a host that provides none is refused before anything is sent | true | false | false | C1/C4: store() refuses before any send, server served 0 requests | `ApiBonesError.Call` code HOST_CAPABILITY_UNAVAILABLE (FAILED_PRECONDITION, platform PRECONDITION_FAILED, emitter bones, capability storage) | FfiHost credential/anonymous/unauthenticated | suspend | n/a | n/a: refused before any send | n/a | lowerCamelCase, throws ApiBonesError | protobuf-kotlin-lite (buf.gen.yaml) + uniffi.api_bones_test_service_l2 | `com.brefwiz.apibones.testservice` `rememberWidget` on `FfiHost` (no storage member) | `make sdk-call-kotlin` (JVM) | `make sdk-call-kotlin-android` (emulator API 26, 36) | n/a: Kotlin cell is Android | `make sdk-call-kotlin sdk-call-kotlin-android` |
| sdk-host-capability | swift | scenario | H01 An export that needs storage on a host that provides none is refused before anything is sent | true | false | false | C1/C4: store() refuses before any send, server served 0 requests | `ApiBonesError.call` code HOST_CAPABILITY_UNAVAILABLE (FAILED_PRECONDITION, platform PRECONDITION_FAILED, emitter bones, capability storage) | FfiHost credential/anonymous/unauthenticated | async throws | n/a | n/a: refused before any send | n/a | lowerCamelCase labels, throws ApiBonesError | swift-protobuf (buf.gen.yaml) + uniffi api_bones_test_service_l2.swift | `ApiBonesTestService` `rememberWidget(id:)` on `FfiHost` (no storage member) | `make sdk-call-swift` (Linux) | n/a: Swift cell is iOS | `make sdk-call-swift-ios` (Simulator iOS 16, 26), unproven until bw-m-1-host is in mobile_custody_runners | `make sdk-call-swift sdk-call-swift-ios` |
| sdk-host-capability | dart | scenario | H01 An export that needs storage on a host that provides none is refused before anything is sent | true | false | false | C1/C4: store() refuses before any send, server served 0 requests; runs (wrapper PR) | `ApiBonesError (CallFailed)` code HOST_CAPABILITY_UNAVAILABLE (FAILED_PRECONDITION, platform PRECONDITION_FAILED, emitter bones, capability storage) | native FfiHost on the platform side; Dart passes no credential (C11) | Future (Pigeon HostApi) | n/a | n/a: refused before any send | n/a | lowerCamelCase, named params, throws ApiBonesError | protoc_plugin lib/src/generated/ + pigeons/api_bones_test_service.dart | `api_bones_test_service_sdk` `rememberWidget` via Pigeon to the platform `FfiHost` | n/a: Pigeon needs a Flutter host; device lanes only | `make sdk-call-dart-android` (emulator API 26, 36) | `make sdk-call-dart-ios` (Simulator iOS 16, 26), unproven until bw-m-1-host is in mobile_custody_runners | `make sdk-call-dart-android sdk-call-dart-ios` |
| sdk-host-capability | python | scenario | H01 An export that needs storage on a host that provides none is refused before anything is sent | true | false | false | C1/C4: store() refuses before any send, server served 0 requests; runs (wrapper PR) | `ApiBonesError` code HOST_CAPABILITY_UNAVAILABLE (FAILED_PRECONDITION, platform PRECONDITION_FAILED, emitter bones, capability storage) | FfiHost credential/anonymous/unauthenticated | async def (asyncio) | n/a | n/a: refused before any send | n/a | snake_case, raises ApiBonesError | protobuf python (buf.gen.yaml) + uniffi api_bones_test_service_l2.py | `brefwiz_apibones_testservice` `remember_widget` on `FfiHost` | `make sdk-call-python` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-python` |
| sdk-host-capability | go | scenario | H01 An export that needs storage on a host that provides none is refused before anything is sent | true | false | false | C1/C4: store() refuses before any send, server served 0 requests; runs (wrapper PR) | `*Error` (errors.As) code HOST_CAPABILITY_UNAVAILABLE (FAILED_PRECONDITION, platform PRECONDITION_FAILED, emitter bones, capability storage) | FfiHost credential/anonymous/unauthenticated | blocking call bound to ctx | n/a | n/a: refused before any send | n/a | MixedCaps, Go initialisms, returns *Error | protoc-gen-go (buf.gen.yaml) + uniffi-bindgen-go fork api_bones_test_service_l2.go | `github.com/brefwiz/apibones/testservice` `RememberWidget` on `FfiHost` | `make sdk-call-go` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-go` |
| sdk-browser-host | typescript | scenario | B01 An SDK opened on a page without a base address reaches the page origin | true | false | false | C1/C2: default base address = page origin | `BonesError`: none (call succeeds) | SdkSession (anonymous), browser cookie jar | Promise | n/a | Rust: 30 s budget per send | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` `getWidget` with no base address | `make sdk-call-typescript-browser` (headless Chromium) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-typescript-browser` |
| sdk-browser-host | typescript | scenario | B02 A remembered value outlives a reload of the page | true | false | false | C1/C2: durable store = localStorage, partitioned key | `BonesError`: none (call succeeds) | SdkSession (anonymous), browser cookie jar | Promise | n/a | Rust: 30 s budget per send | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` `rememberWidget`, reload, `recalledWidgetName` | `make sdk-call-typescript-browser` (headless Chromium) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-typescript-browser` |
| sdk-browser-host | typescript | scenario | B03 Storage is partitioned by service origin | true | false | false | C1: key brefwiz.api-bones/v1/<service origin>/<surface>/<key> | `BonesError`: none (call succeeds) | SdkSession (anonymous), browser cookie jar | Promise | n/a | Rust: 30 s budget per send | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` `rememberWidget` (origin 1), `recalledWidgetName` (origin 2) | `make sdk-call-typescript-browser` (headless Chromium) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-typescript-browser` |
| sdk-browser-host | typescript | scenario | B04 A tab store is seen by a reload of its tab and by no other tab | true | false | false | C2: tab store = sessionStorage | `BonesError`: none (call succeeds) | SdkSession (anonymous), browser cookie jar | sync function | n/a | n/a: sends nothing | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` `rememberDraft`, `draft` | `make sdk-call-typescript-browser` (headless Chromium) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-typescript-browser` |
| sdk-browser-host | typescript | scenario | B05 A BFF cookie set by one call goes with the next call to the page origin | true | false | false | C1: credentials include, browser jar | `BonesError`: none (call succeeds) | SdkSession (anonymous), browser cookie jar | Promise | n/a | Rust: 30 s budget per send | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` `openSession`, `whoAmI` | `make sdk-call-typescript-browser` (headless Chromium) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-typescript-browser` |
| sdk-browser-host | typescript | scenario | B06 A call on the public path carries no cookie and no caller header | true | false | false | C1: public lane credentials omit, caller headers removed | `BonesError`: none (call succeeds) | SdkSession (anonymous), browser cookie jar | Promise | n/a | Rust: 30 s budget per send | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` `whoAmI` at `<page origin>/public` | `make sdk-call-typescript-browser` (headless Chromium) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-typescript-browser` |
| sdk-browser-host | typescript | scenario | B07 A session that ends in one tab ends in every tab of the origin | true | false | false | C1: HostSignal session_ended on BroadcastChannel, epoch once | `BonesError` code UNAUTHENTICATED (sdk-call C12) | SdkSession (anonymous), browser cookie jar | Promise | n/a | Rust: 30 s budget per send | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` `whoAmI`, `onUnauthenticated` | `make sdk-call-typescript-browser` (headless Chromium) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-typescript-browser` |
| sdk-browser-host | typescript | scenario | B08 A tab that was frozen when the session ended learns it once on resuming | true | false | false | C1/C2: epoch catch-up on resume, deduplicated with the signal | `BonesError`: none (call succeeds) | SdkSession (anonymous), browser cookie jar | Promise | n/a | Rust: 30 s budget per send | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` `onUnauthenticated` after CDP freeze/resume | `make sdk-call-typescript-browser` (headless Chromium) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-typescript-browser` |
| sdk-browser-host | typescript | scenario | B09 A store the caller passes replaces the browser's | true | false | false | C1: SdkSession.hostIo.durableStore injected | `BonesError`: none (call succeeds) | SdkSession (anonymous), browser cookie jar | Promise | n/a | Rust: 30 s budget per send | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` `hostIo.durableStore`, `rememberWidget`, `recalledWidgetName` | `make sdk-call-typescript-browser` (headless Chromium) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-typescript-browser` |

Cells: 16 (1 scenario × 7 targets + 9 scenarios × 1 target), each once.
Open questions: 0
Contradictions: 0
Deferred cells: 0
Partial cells: 0
