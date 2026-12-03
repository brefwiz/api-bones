# SDKSpec — sdk-object (object handles, G10)

Contract for the `sdk-object`, `sdk-object-release` and `sdk-object-wasm` SDK
surfaces: a Layer 2 export returns and accepts a stateful Rust object, and that
object's own exports, including those returning sub-objects, run on every target
through the generated wrapper. One Rust Layer 2 owns the object; each other
language holds a handle to it.
Implementation input for the ImplementationSpec; it owns no implementation,
architecture or QA verdict.

## Sources

- Locked ADO: api-bones epic #242 (one Rust Layer 2, every other language a
  generated wrapper) and issue #351 (G10: `#[export]` returns and accepts a
  `#[client(object)]` type; wasm `Arc` in a handle table with `free()` plus
  FinalizationRegistry; UniFFI `Arc<Object>`; Dart through Pigeon; release
  tested; use after free fails with a typed error). Related: #325 (ListCall
  handle), #19 (opaque single-dispatch handles).
- Governing lock: `docs/sdkspec-sdk-call.md` (sdk-call, 630 cells). It owns
  the targets, packages, binding per target (C13), Dart over Pigeon (C11), the
  typed error per target (C12), the evidence program and green rules (C15), the
  drift gate (C14) and the resolved contradictions R1 to R3. Every rule of that
  lock applies here unless a section below names a difference.
- Mobile architecture, brefwiz-architecture@a7597443428f8504ca5366c4ecfd49d8f627b017:
  `atlas/adr/keys-substrate-plumbing.md` § sdk-surfaces-and-gherkin-closure
  decision 17 (wasm for TypeScript, UniFFI for Kotlin and Swift, Pigeon over the
  Kotlin and Swift native cores for Dart; Dart holds handles only) and decision 7
  (closure per declared target); `atlas/adr/delivery-products-engineering.md`
  § new:mobile-app-factory decisions 1 and 2. Dart is declared, so the mobile
  gate applies.
- Rulings: CTO 2026-11-22 "everything goes to the Rust core"; user 2026-11-29
  "generated for all languages, never TS-only or a hand-written per-language
  layer"; user 2026-11-30 one public `verify(credential, context)` (the quorumauth
  `verify` lock is #349, owned elsewhere; this lock adds no `verify` and no
  quorumauth name); principal-engineer pilot verdict 2026-11-30 (streams are
  `Stream<Item>`, lists `ListCall`, one client per principal, `args = <Req>`)
  and push-2 ruling A2 (sdk-architect locks G10 before rust-dev implements it).
- Code read, api-bones@d592b12b56e230e0351c15fb8f0dd603bdb28e26
  (feat/lane-typescript, PR #353, parent fe4087fab269bd5dbea873eba9b495e7ba7ade2e
  = rc): `api-bones-sdk-model/src/attrs.rs` (`ClientArgs {surface, proto}`,
  `ExportArgs {sync, surface, args}`, no object kind), `src/l2.rs` (handle kinds
  `ListCall`, `Batch`, `Stream`), `api-bones-sdk-macros` (`error`, `client`,
  `export`; `uniffi.rs` makes the client an object),
  `api-bones-sdk/src/error.rs` (`Error::local`, `HANDLE_BUSY`, emitter `bones`),
  `api-bones-sdk-gen/src/wrapper_{ts,kotlin,swift}.rs` (no Python, Go or Pigeon
  generator on this branch), `tests/l2/proto/contract/v1/widgets.proto`
  (`Widget {id, name, kind}`, `GetWidgetRequest {id, kind}`),
  `docs/sdkspec-sdk-call.members.toml`.

## SDKSpec

Status: locked
SPEC revision: the #353 commit that adds this file, whose parent is
fe4087fab269bd5dbea873eba9b495e7ba7ade2e (rc); `SPEC.md` blob
17937349fc152f34ed2b61f7b6c5475d90524e8b (`git hash-object SPEC.md` in the
#353 worktree: blob 3bead9e7059d87ccb3de7827362f86573a765ab6 of d592b12b plus
the A1 `internal_behavior_owners` path entries of the push-2 ruling, the surface stanzas and testkit path entries of the sibling C9 sections, and the `l2_methods` stated per surface by the sdk-architect ruling on per-export surfaces (re-pin)). The lock
is valid only while `git rev-parse <reviewed commit>:SPEC.md` equals that
blob, except for the three surface stanzas of C9 and the testkit path entries
C9 names, which the implementing change adds. Any other `SPEC.md` change
needs a re-pin by sdk-architect before the lock is used.
SDK targets: [rust, typescript, kotlin, swift, dart, python, go]
SDK surfaces:
  - id: sdk-object
    contract: tests/sdk-call/features/sdk_object.feature
    targets: [rust, typescript, kotlin, swift, dart, python, go]
    packages: {rust: [api-bones-test-service-l2], typescript: ["@brefwiz/api-bones-test-service-sdk"], kotlin: [com.brefwiz.apibones.testservice], swift: [ApiBonesTestService], dart: [api_bones_test_service_sdk], python: [brefwiz_apibones_testservice], go: [github.com/brefwiz/apibones/testservice]}
    canonical_endpoints: []
    canonical_scenarios: [O01 … O08]
  - id: sdk-object-release
    contract: tests/sdk-call/features/sdk_object_release.feature
    targets: [typescript, kotlin, dart, python, go]
    packages: {typescript: ["@brefwiz/api-bones-test-service-sdk"], kotlin: [com.brefwiz.apibones.testservice], dart: [api_bones_test_service_sdk], python: [brefwiz_apibones_testservice], go: [github.com/brefwiz/apibones/testservice]}
    canonical_endpoints: []
    canonical_scenarios: [R01 … R05]
  - id: sdk-object-wasm
    contract: tests/sdk-wasm/features/sdk_object_wasm.feature
    targets: [typescript]
    packages: {typescript: ["@brefwiz/api-bones-test-service-sdk"]}
    canonical_endpoints: []
    canonical_scenarios: [W01]

Normalized by `spec-load --sdk-surfaces` at that blob: `languages: [rust,
typescript]`, none of the three surfaces present yet (C9 adds them). No
surface owns an RPC endpoint (library with no image), so the matrix has
scenario rows only: 8 × 7 + 5 × 5 + 1 × 1 = 82 cells, each once. Kotlin, Swift,
Dart, Python and Go enter `SPEC.md` per sdk-call C15 (gate interpretation of
2026-11-28: a wrapper language gets its `SPEC.md` target in the change that
ships its wrapper, generated suite and green lane). No mobile pilot allowlist,
no deferred endpoint, no deferred cell, no partial cell.

### C1. API

Rust, the Layer 2 author (crate `api-bones-sdk-model` attribute kinds,
`api-bones-sdk-macros` expansion):

```rust
#[api_bones_sdk::client(object)]           // no `from_host`, no `proto`
pub struct WidgetView { /* private state; holds the client's CallEnv */ }

#[api_bones_sdk::client(object)]
pub struct Label { /* private state */ }

#[api_bones_sdk::export]
impl WidgetsClient {
    #[export]       pub async fn open_view(&self, id: String) -> Result<WidgetView, Error>;
    #[export(sync)] pub fn same_widget(&self, a: &WidgetView, b: &WidgetView) -> bool;
    #[export(sync)] pub fn live_views(&self) -> u32;
}

#[api_bones_sdk::export]
impl WidgetView {
    #[export(sync)] pub fn name(&self) -> String;
    #[export(sync)] pub fn label(&self) -> Label;
    #[export(sync)] pub fn kind_is(&self, kind: String) -> bool;
    #[export]       pub async fn reload(&self) -> Result<WidgetView, Error>;
}

#[api_bones_sdk::export]
impl Label {
    #[export(sync)] pub fn text(&self) -> String;
}
```

Rules, all decided in the Rust model and macros:

- `#[client(object)]` takes no argument. An object type has no constructor
  export: only an export of a client or of another object makes one.
- An export may return `T`, `Result<T, Error>` for an object type `T` and may
  take `&T` for an object type `T` among its arguments. An object type is never
  a field of a message, never an item of `ListCall`, `Batch` or `Stream`, and
  never `Option<T>` or a collection (model error at expansion, C8).
- A method `&self` of an object is exported exactly like a client method:
  `sync` or async, scalars or messages under the `args = <Req>` rule of the
  pilot verdict (an export whose arguments are one request message takes that
  message; the fixture's scalar arguments follow the sdk-call `clamp` form).
- An object returned by an export of a client holds that client's call
  environment (`CallEnv`: budget, trace, credential source, identity re-check).
  Its async methods run through it exactly as the client's own exports do
  (sdk-call C2 to C4); a sub-object holds its parent's.
- Ownership: the Rust core holds every object as `Arc<T>`. A handle a target
  holds is one strong reference. A method in flight holds its own clone, so
  releasing the handle never cuts a call short (O07). A sub-object is its own
  `Arc`, independent of its parent's handle (O06).
- `live_views` counts the `WidgetView` values alive in the core (a fixture
  counter in `tests/l2`, incremented on construction and decremented in
  `Drop`); it exists to observe release and collection.

Fixture behavior (`tests/l2`, test service only, not a product surface):
`open_view(id)` sends one `GetWidget {id}` and keeps the answered `Widget`;
`name()` is its `name`; `label()` is a `Label` whose `text()` is
`"<name> (<kind>)"`; `kind_is(kind)` is `widget.kind == kind`; `reload()` sends
one `GetWidget {id}` with the view's id and answers a new view;
`same_widget(a, b)` is `a.widget.id == b.widget.id`.

Per target, the generated wrapper (no hand-written member):

| Target | Object type | Open | Sync method | Async method | Sub-object | Pass | Release | Collection |
|---|---|---|---|---|---|---|---|---|
| Rust | `WidgetView` | `widgets.open_view(id).await?` | `view.name()` | `view.reload().await?` | `view.label()` | `widgets.same_widget(&a, &b)` | `drop(view)` | `drop` of the last `Arc` |
| TypeScript | `class WidgetView` | `await sdk.widgetsClient.openView(id)` | `view.name(): string` | `await view.reload(): Promise<WidgetView>` | `view.label(): Label` | `sdk.widgetsClient.sameWidget(a, b): boolean` | `view.free(): void`, `view[Symbol.dispose]()` | `FinalizationRegistry` frees the slot |
| Kotlin | `class WidgetView : AutoCloseable` | `widgetsClient.openView(id)` (suspend) | `fun name(): String` | `suspend fun reload(): WidgetView` | `fun label(): Label` | `widgetsClient.sameWidget(a, b): Boolean` | `close()` | UniFFI `Cleaner` |
| Swift | `final class WidgetView` | `try await widgetsClient.openView(id: id)` | `func name() throws -> String` | `func reload() async throws -> WidgetView` | `func label() throws -> Label` | `try widgetsClient.sameWidget(a: a, b: b)` | none: ARC | ARC `deinit` |
| Dart | `class WidgetView` (int id) | `await widgetsClient.openView(id)` | `Future<String> name()` | `Future<WidgetView> reload()` | `Future<Label> label()` | `Future<bool> sameWidget(a, b)` | `Future<void> release()` | `Finalizer` sends `release(id)` |
| Python | `class WidgetView` | `await sdk.widgets_client.open_view(id)` | `def name(self) -> str` | `async def reload(self) -> WidgetView` | `def label(self) -> Label` | `sdk.widgets_client.same_widget(a, b) -> bool` | `close()`, `with view:` | refcount drop |
| Go | `*WidgetView` | `client.WidgetsClient.OpenView(ctx, id)` | `Name() (string, error)` | `Reload(ctx) (*WidgetView, error)` | `Label() (*Label, error)` | `SameWidget(a, b) (bool, error)` | `Close() error` (`io.Closer`) | `runtime.SetFinalizer` |

The `Label` type follows the same column per target with its one method
`text()`; `live_views` is `liveViews()` / `LiveViews()` like any sync export.

### C2. Handle per target

- Rust: the value itself; the wrapper is the type.
- TypeScript (wasm): the generated `api-bones-sdk` binding keeps a handle
  table per wasm module: slot → `Arc<dyn Any + Send + Sync>`, with a 64-bit
  owner token drawn once per module instance from the host's secure random
  source (as the node exchange's owner, `docs/sdkspec-sdk-node-transport.md`
  C3). A handle crossing to JavaScript is `(owner, slot, generation)`; the slot
  generation increments on free so a stale handle never reaches a newer object.
  `free()` removes the slot (idempotent); the `FinalizationRegistry` of the
  generated class calls the same free with the handle as held value. Every
  method, and every export that takes the object, looks the handle up in Rust:
  a freed slot or a stale generation refuses `HANDLE_RELEASED`, an owner of
  another module refuses `HANDLE_FOREIGN` (W01). No check is in TypeScript.
- Kotlin, Swift, Python, Go (UniFFI): the UniFFI object of the L2 crate
  (`Arc<T>` behind the UniFFI pointer). Kotlin `close()`, Python `close()`
  and Go `Close()` are the UniFFI destroy, idempotent; a later call on that
  wrapper refuses `HANDLE_RELEASED` from the generated binding's released-object
  check mapped to the Rust `Error::handle_released()` bytes (the generated
  binding raises no UniFFI-internal exception type to the caller). Swift has no
  explicit release (ARC): a released Swift object is unreachable by
  construction (C8).
- Dart (Pigeon, sdk-call C11): an opaque `int` handle id minted by the native
  side and never reused in the process; every method is a HostApi call on the
  id that the Kotlin or Swift host forwards to the UniFFI object.
  `release(id)` frees it (idempotent); a call on a freed or never-issued id
  refuses `HANDLE_RELEASED` (unlike a list id, sdk-call C11, an object call
  has no neutral answer). The `Finalizer` attaches when the id arrives and
  sends `release(id)`.

### C3. Async shape

Async exports of a client or an object follow sdk-call C1 per target (Rust
`async fn`, TypeScript `Promise`, Kotlin `suspend`, Swift `async throws`, Dart
`Future`, Python `async def`, Go blocking call bound to `ctx`). Sync exports
are synchronous on every target but Dart, where every HostApi call is a
`Future` (sdk-call C11, as `clamp`). Cancelling an async object method follows
sdk-call C6 (CANCELED, nothing replayed).

### C4. Typed errors

Error types per target are those of sdk-call C12. New codes, both
`Error::local` in `api-bones-sdk/src/error.rs`, emitter `bones`:

| Code | Connect | Platform (catalog key) | Raised when |
|---|---|---|---|
| `HANDLE_RELEASED` | `FAILED_PRECONDITION` | `GONE` | a method, or an export taking the object, is called on a handle that was released or never issued |
| `HANDLE_FOREIGN` | `FAILED_PRECONDITION` | `CONFLICT` | wasm only: the handle belongs to another wasm module (W01) |

Both render from existing `bones.errors.GONE.*` and `bones.errors.CONFLICT.*`
keys, so no catalog string and no `/translate-locales` run is added. An object
method that calls the server refuses with the codes of sdk-call C12.

### C5. Naming

sdk-call C10 per target: Rust snake_case, TypeScript camelCase, Kotlin and
Swift lowerCamelCase (Swift argument labels), Dart lowerCamelCase, Python
snake_case, Go MixedCaps with initialisms. Object types keep their Rust name
in every target.

### C6. Pagination, retry, streaming

No object surface pages or streams. An async object method sends one request
under the sdk-call call budget (30 s per send, sdk-call C3) and the same retry
classification; sync methods send nothing.

### C7. Layer boundary and packaging

Layer 1 per target is that of sdk-call C13. Layer 2 is the Rust crate; every
wrapper class for an object is emitted by `api-bones-sdk-gen wrapper
<lang>` from the model (`ObjectKind` added to the model next to the handle
kinds), with the UniFFI `#[uniffi::Object]` and the wasm-bindgen class emitted
by `api-bones-sdk-macros`. Python, Go and Pigeon generators do not exist on
this branch; each emits objects in the change that ships it (sdk-call C15),
and that change carries this surface's rows for its language. No wrapper holds
a hand-written member.

### C8. Construction guards (not applicable by construction)

`sdk-object-release` has no rust and no swift target because neither language
can call a released object: Rust ownership makes use after `drop` a compile
error and Swift ARC frees an object only when nothing can reach it. They are
never skipped: each is enforced by a signature golden that fails its lane once
a release member appears (sdk-call C15 Q1 precedent):

- Rust: a `trybuild` compile-fail case in `api-bones-sdk-macros/tests`
  (`object_use_after_drop.rs`) whose committed `.stderr` is the borrow error.
- Swift: the wrapper golden `api-surface.swift.txt` of `wrapper swift` has no
  `close`, `release`, `free` or `destroy` member on an object class; the drift
  check (C10) compares it.

The model refuses at expansion (compile error with the span of the type): an
object type in a message field, in `Option`, in a collection, as an item of a
handle kind, or with `from_host`.

### C9. SPEC.md entries the implementing change adds

Under `sdk_surfaces`, after `sdk-list-abort`, with `rust` and `typescript`
targets only (packages as `sdk-call`); other targets per sdk-call C15:

```yaml
  sdk-object:
    contract: tests/sdk-call/features/sdk_object.feature
    targets:
      rust: {delivery: package, packages: [api-bones-test-service-l2]}
      typescript: {delivery: package, packages: ["@brefwiz/api-bones-test-service-sdk"]}
  sdk-object-release:
    contract: tests/sdk-call/features/sdk_object_release.feature
    targets:
      typescript: {delivery: package, packages: ["@brefwiz/api-bones-test-service-sdk"]}
  sdk-object-wasm:
    contract: tests/sdk-wasm/features/sdk_object_wasm.feature
    targets:
      typescript: {delivery: package, packages: ["@brefwiz/api-bones-test-service-sdk"]}
```

The `l2_methods` go under the stanza of the surface that owns the export:
`sdk-object` states `contract.v1.WidgetsService/GetWidget` with `rust:
[open_view, reload]` and `typescript: [openView, reload]`, and `sdk-call` keeps
`rust: [get_widget]` and `typescript: [getWidget]`. The exports of `sdk-object`
are `open_view`, `same_widget`, `live_views`, the `WidgetView` methods (`name`,
`label`, `kind_is`, `reload`) and `Label.text`; each names `surface =
"sdk-object"` in `tests/l2/src/lib.rs`. A lane's census requires only the
exports whose surface contract the lane ran, so a lane that ran no
`sdk_object.feature` scenario does not require them. Path
entries under the testkit `internal_behavior_owners`: the new op builders
(`api-bones-sdk-testkit/src/step` object rows) and the census idioms
`object.release` and `object.collect`.

### C10. Drift and codegen failure

sdk-call C14 applies to both new features, plus: the lane fails when an object
op (`object.open`, `object.call`, `object.sub`, `object.pass`,
`object.release`, `object.collect`) renders for a target with no members row
(`unsupported`); when the Rust compile-fail `.stderr` or the Swift surface
golden differs (C8); when the executed scenario set of a feature differs from
its declared set (O01-O08, R01-R05, W01); when a generated wrapper has an
object class whose members differ from the model.

### C11. Evidence

sdk-call C15 applies: one generated native suite per feature per target;
Rust-recorded goldens; census manifests; canaries per expectation form;
Kotlin = JVM host plus Android emulator (API 26, 36); Swift = Linux host plus
iOS Simulator (iOS 16, 26), `unproven` until bw-m-1-host is in
`mobile_custody_runners`; Dart = Android emulator and iOS Simulator only;
Python and Go = Linux host lane only. Every canonical flow has separate Android
(Kotlin, Dart) and iOS (Swift, Dart) evidence. `sdk-object-wasm` runs in the
hand TypeScript lane of `tests/sdk-wasm` (`make ts-test`), two module instances
of the same package in one process.

Members: `docs/sdkspec-sdk-object.members.toml` (schema
`bones.sdk.members.v1`, authored from C1 only). The collection scenario (O08)
lowers to the sdk-call `idiom.gc` row of each target.

### C12. Scenarios

`sdk_object.feature` (surface `sdk-object`), in file order, Background "the
caller is anonymous":

- O01 An export returns an object whose methods read what its call answered.
  When the caller opens the view of widget "w1" through the SDK; then the
  server served 1 request to GetWidget; the view's name is the widget's name.
- O02 A method of an object returns a sub-object whose own method answers.
  The label of the view of "w1" reads "<name> (<kind>)".
- O03 A decision method of an object answers from the object's own state.
  `kind_is` is true for the widget's kind and false for another; the server
  served 1 request.
- O04 An async method of an object calls the server through the client's call
  environment. `reload` of the view of "w1" answers a view named like the
  widget; the server served 2 requests, the second under the trace of the
  client.
- O05 An export accepts the objects the caller holds. `same_widget` is true for
  two views of "w1" and false for the views of "w1" and "w2".
- O06 A sub-object keeps answering after the caller let go of the object it
  came from. The label read before the caller lets go of the view still reads
  its text.
- O07 An object the caller lets go of while its method is pending lets that
  method finish. A `reload` pending at a server that holds its answer; the
  caller lets go of the view; the server answers; `reload` answers the view.
- O08 Objects the caller dropped are freed once the host collects its garbage.
  Two views open: `live_views` is 2; the caller drops both without releasing
  them and the host collects its garbage: `live_views` is 0.

"Lets go" lowers to `object.release`: Rust `drop`, Swift the last reference
set to `nil`, every other target its release member (C1).

`sdk_object_release.feature` (surface `sdk-object-release`):

- R01 A released object refuses its methods as HANDLE_RELEASED (`name`,
  `label`, `kind_is`).
- R02 A released object refuses an async method as HANDLE_RELEASED and sends
  nothing (the server served 1 request, the open).
- R03 An export given a released object refuses as HANDLE_RELEASED
  (`same_widget`).
- R04 Releasing an object twice is a no-op: no error; `live_views` drops by one.
- R05 Releasing an object frees it at once: `live_views` drops with no
  garbage collection.

`sdk_object_wasm.feature` (surface `sdk-object-wasm`):

- W01 An object passed to a client of another SDK module is refused as
  HANDLE_FOREIGN. Two instances of the package's wasm module; a view opened
  through the first; `sameWidget` of the second with that view refuses
  `HANDLE_FOREIGN`, emitter `bones`, Connect `failed_precondition`; the view
  still answers through the first module.

### Resolved contradictions

- R1. Swift and Rust lack a release member, while #351 asks that "a use after
  free fails with a typed error" on every target: the use is unrepresentable
  there, so the release scenarios form their own surface (#302 rule,
  `docs/sdkspec-language-scoped-features.md`) and the two targets are guarded
  by construction goldens (C8), never skipped.
- R2. #351 names "free / finalization / drop" for wasm, UniFFI and Dart; the
  finalization cell runs on all seven targets through each target's sdk-call
  `idiom.gc` (O08), so no target is proven by `free()` alone.
- R3. Mobile target set against `SPEC.md` `sdk_targets`: sdk-call R3 and C15
  (per-change check; mobile targets enter `SPEC.md` with their lanes).

### Parity matrix

Proof commands: those of sdk-call (rust `cargo test --locked --no-fail-fast -p
api-bones-sdk-call-contract-rust --test sdk_object`, which runs only `sdk_object.feature` of
`tests/sdk-call/features`; typescript `make ci-e2e-typescript-lane` and `make
sdk-call-typescript`; kotlin `make sdk-call-kotlin sdk-call-kotlin-android`;
swift `make sdk-call-swift sdk-call-swift-ios`; dart `make
sdk-call-dart-android sdk-call-dart-ios`; python `make sdk-call-python`; go
`make sdk-call-go`); W01 `make ts-test` (`tests/sdk-wasm`). Contract IDs number
the scenarios of each feature in file order.

| Surface | Target | Kind | Contract ID | Complete | Deferred | Partial | Behavior | Typed errors | Auth | Async | Pagination | Retry/timeout | Streaming | Naming | L1 root | L2 surface | Host evidence | Android evidence | iOS evidence | Proof |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| sdk-object | rust | scenario | O01 An export returns an object whose methods read what its call answered | true | false | false | C1: open_view sends one GetWidget, name() reads it | `api_bones_sdk::Error`: none (call succeeds) | CallEnv credential source | async fn | n/a | Rust: 30 s budget per send | n/a | snake_case, Result | contract.v1 prost (buf) + api-bones-sdk-macros | `api_bones_test_service_l2` `open_view` | n/a: native Rust | n/a: not a mobile target | n/a: not a mobile target | `cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_object` |
| sdk-object | typescript | scenario | O01 An export returns an object whose methods read what its call answered | true | false | false | C1: open_view sends one GetWidget, name() reads it | `BonesError`: none (call succeeds) | SdkSession | Promise | n/a | Rust: 30 s budget per send | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` `openView` | `make ci-e2e-typescript-lane` (Node) | n/a: not a mobile target | n/a: not a mobile target | `make ci-e2e-typescript-lane` + `make sdk-call-typescript` |
| sdk-object | kotlin | scenario | O01 An export returns an object whose methods read what its call answered | true | false | false | C1: open_view sends one GetWidget, name() reads it | `ApiBonesError.Call`: none (call succeeds) | FfiHost credential/anonymous/unauthenticated | suspend | n/a | Rust: 30 s budget per send | n/a | lowerCamelCase, throws ApiBonesError | protobuf-kotlin-lite (buf.gen.yaml) + uniffi.api_bones_test_service_l2 | `com.brefwiz.apibones.testservice` `openView` | `make sdk-call-kotlin` (JVM) | `make sdk-call-kotlin-android` (emulator API 26, 36) | n/a: Kotlin cell is Android | `make sdk-call-kotlin sdk-call-kotlin-android` |
| sdk-object | swift | scenario | O01 An export returns an object whose methods read what its call answered | true | false | false | C1: open_view sends one GetWidget, name() reads it | `ApiBonesError.call`: none (call succeeds) | FfiHost credential/anonymous/unauthenticated | async throws | n/a | Rust: 30 s budget per send | n/a | lowerCamelCase labels, throws ApiBonesError | swift-protobuf (buf.gen.yaml) + uniffi api_bones_test_service_l2.swift | `ApiBonesTestService` `openView(id:)` | `make sdk-call-swift` (Linux) | n/a: Swift cell is iOS | `make sdk-call-swift-ios` (Simulator iOS 16, 26), unproven until bw-m-1-host is in mobile_custody_runners | `make sdk-call-swift sdk-call-swift-ios` |
| sdk-object | dart | scenario | O01 An export returns an object whose methods read what its call answered | true | false | false | C1: open_view sends one GetWidget, name() reads it | `ApiBonesError (CallFailed)`: none (call succeeds) | native FfiHost on the platform side; Dart passes no credential (C11) | Future (Pigeon HostApi) | n/a | Rust: 30 s budget per send | n/a | lowerCamelCase, named params, throws ApiBonesError | protoc_plugin lib/src/generated/ + pigeons/api_bones_test_service.dart | `api_bones_test_service_sdk` `openView` | n/a: Pigeon needs a Flutter host; device lanes only | `make sdk-call-dart-android` (emulator API 26, 36) | `make sdk-call-dart-ios` (Simulator iOS 16, 26), unproven until bw-m-1-host is in mobile_custody_runners | `make sdk-call-dart-android sdk-call-dart-ios` |
| sdk-object | python | scenario | O01 An export returns an object whose methods read what its call answered | true | false | false | C1: open_view sends one GetWidget, name() reads it | `ApiBonesError`: none (call succeeds) | FfiHost credential/anonymous/unauthenticated | async def (asyncio) | n/a | Rust: 30 s budget per send | n/a | snake_case, raises ApiBonesError | protobuf python (buf.gen.yaml) + uniffi api_bones_test_service_l2.py | `brefwiz_apibones_testservice` `open_view` | `make sdk-call-python` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-python` |
| sdk-object | go | scenario | O01 An export returns an object whose methods read what its call answered | true | false | false | C1: open_view sends one GetWidget, name() reads it | `*Error` (errors.As): none (call succeeds) | FfiHost credential/anonymous/unauthenticated | blocking call bound to ctx | n/a | Rust: 30 s budget per send | n/a | MixedCaps, Go initialisms, returns *Error | protoc-gen-go (buf.gen.yaml) + uniffi-bindgen-go fork api_bones_test_service_l2.go | `github.com/brefwiz/apibones/testservice` `OpenView` | `make sdk-call-go` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-go` |
| sdk-object | rust | scenario | O02 A method of an object returns a sub-object whose own method answers | true | false | false | C1: label() sub-object, text() "<name> (<kind>)" | `api_bones_sdk::Error`: none (call succeeds) | CallEnv credential source | fn | n/a | n/a: sends nothing | n/a | snake_case, Result | contract.v1 prost (buf) + api-bones-sdk-macros | `api_bones_test_service_l2` `WidgetView::label` / `Label::text` | n/a: native Rust | n/a: not a mobile target | n/a: not a mobile target | `cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_object` |
| sdk-object | typescript | scenario | O02 A method of an object returns a sub-object whose own method answers | true | false | false | C1: label() sub-object, text() "<name> (<kind>)" | `BonesError`: none (call succeeds) | SdkSession | sync function | n/a | n/a: sends nothing | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` `WidgetView.label` / `Label.text` | `make ci-e2e-typescript-lane` (Node) | n/a: not a mobile target | n/a: not a mobile target | `make ci-e2e-typescript-lane` + `make sdk-call-typescript` |
| sdk-object | kotlin | scenario | O02 A method of an object returns a sub-object whose own method answers | true | false | false | C1: label() sub-object, text() "<name> (<kind>)" | `ApiBonesError.Call`: none (call succeeds) | FfiHost credential/anonymous/unauthenticated | fun | n/a | n/a: sends nothing | n/a | lowerCamelCase, throws ApiBonesError | protobuf-kotlin-lite (buf.gen.yaml) + uniffi.api_bones_test_service_l2 | `com.brefwiz.apibones.testservice` `WidgetView.label` / `Label.text` | `make sdk-call-kotlin` (JVM) | `make sdk-call-kotlin-android` (emulator API 26, 36) | n/a: Kotlin cell is Android | `make sdk-call-kotlin sdk-call-kotlin-android` |
| sdk-object | swift | scenario | O02 A method of an object returns a sub-object whose own method answers | true | false | false | C1: label() sub-object, text() "<name> (<kind>)" | `ApiBonesError.call`: none (call succeeds) | FfiHost credential/anonymous/unauthenticated | throws | n/a | n/a: sends nothing | n/a | lowerCamelCase labels, throws ApiBonesError | swift-protobuf (buf.gen.yaml) + uniffi api_bones_test_service_l2.swift | `ApiBonesTestService` `WidgetView.label()` / `Label.text()` | `make sdk-call-swift` (Linux) | n/a: Swift cell is iOS | `make sdk-call-swift-ios` (Simulator iOS 16, 26), unproven until bw-m-1-host is in mobile_custody_runners | `make sdk-call-swift sdk-call-swift-ios` |
| sdk-object | dart | scenario | O02 A method of an object returns a sub-object whose own method answers | true | false | false | C1: label() sub-object, text() "<name> (<kind>)" | `ApiBonesError (CallFailed)`: none (call succeeds) | native FfiHost on the platform side; Dart passes no credential (C11) | Future (Pigeon HostApi) | n/a | n/a: sends nothing | n/a | lowerCamelCase, named params, throws ApiBonesError | protoc_plugin lib/src/generated/ + pigeons/api_bones_test_service.dart | `api_bones_test_service_sdk` `WidgetView.label` / `Label.text` | n/a: Pigeon needs a Flutter host; device lanes only | `make sdk-call-dart-android` (emulator API 26, 36) | `make sdk-call-dart-ios` (Simulator iOS 16, 26), unproven until bw-m-1-host is in mobile_custody_runners | `make sdk-call-dart-android sdk-call-dart-ios` |
| sdk-object | python | scenario | O02 A method of an object returns a sub-object whose own method answers | true | false | false | C1: label() sub-object, text() "<name> (<kind>)" | `ApiBonesError`: none (call succeeds) | FfiHost credential/anonymous/unauthenticated | def | n/a | n/a: sends nothing | n/a | snake_case, raises ApiBonesError | protobuf python (buf.gen.yaml) + uniffi api_bones_test_service_l2.py | `brefwiz_apibones_testservice` `WidgetView.label` / `Label.text` | `make sdk-call-python` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-python` |
| sdk-object | go | scenario | O02 A method of an object returns a sub-object whose own method answers | true | false | false | C1: label() sub-object, text() "<name> (<kind>)" | `*Error` (errors.As): none (call succeeds) | FfiHost credential/anonymous/unauthenticated | func returning error | n/a | n/a: sends nothing | n/a | MixedCaps, Go initialisms, returns *Error | protoc-gen-go (buf.gen.yaml) + uniffi-bindgen-go fork api_bones_test_service_l2.go | `github.com/brefwiz/apibones/testservice` `(*WidgetView).Label` / `(*Label).Text` | `make sdk-call-go` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-go` |
| sdk-object | rust | scenario | O03 A decision method of an object answers from the object's own state | true | false | false | C1: kind_is true/false, no request | `api_bones_sdk::Error`: none (call succeeds) | CallEnv credential source | fn | n/a | n/a: sends nothing | n/a | snake_case, Result | contract.v1 prost (buf) + api-bones-sdk-macros | `api_bones_test_service_l2` `WidgetView::kind_is` | n/a: native Rust | n/a: not a mobile target | n/a: not a mobile target | `cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_object` |
| sdk-object | typescript | scenario | O03 A decision method of an object answers from the object's own state | true | false | false | C1: kind_is true/false, no request | `BonesError`: none (call succeeds) | SdkSession | sync function | n/a | n/a: sends nothing | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` `WidgetView.kindIs` | `make ci-e2e-typescript-lane` (Node) | n/a: not a mobile target | n/a: not a mobile target | `make ci-e2e-typescript-lane` + `make sdk-call-typescript` |
| sdk-object | kotlin | scenario | O03 A decision method of an object answers from the object's own state | true | false | false | C1: kind_is true/false, no request | `ApiBonesError.Call`: none (call succeeds) | FfiHost credential/anonymous/unauthenticated | fun | n/a | n/a: sends nothing | n/a | lowerCamelCase, throws ApiBonesError | protobuf-kotlin-lite (buf.gen.yaml) + uniffi.api_bones_test_service_l2 | `com.brefwiz.apibones.testservice` `WidgetView.kindIs` | `make sdk-call-kotlin` (JVM) | `make sdk-call-kotlin-android` (emulator API 26, 36) | n/a: Kotlin cell is Android | `make sdk-call-kotlin sdk-call-kotlin-android` |
| sdk-object | swift | scenario | O03 A decision method of an object answers from the object's own state | true | false | false | C1: kind_is true/false, no request | `ApiBonesError.call`: none (call succeeds) | FfiHost credential/anonymous/unauthenticated | throws | n/a | n/a: sends nothing | n/a | lowerCamelCase labels, throws ApiBonesError | swift-protobuf (buf.gen.yaml) + uniffi api_bones_test_service_l2.swift | `ApiBonesTestService` `WidgetView.kindIs(kind:)` | `make sdk-call-swift` (Linux) | n/a: Swift cell is iOS | `make sdk-call-swift-ios` (Simulator iOS 16, 26), unproven until bw-m-1-host is in mobile_custody_runners | `make sdk-call-swift sdk-call-swift-ios` |
| sdk-object | dart | scenario | O03 A decision method of an object answers from the object's own state | true | false | false | C1: kind_is true/false, no request | `ApiBonesError (CallFailed)`: none (call succeeds) | native FfiHost on the platform side; Dart passes no credential (C11) | Future (Pigeon HostApi) | n/a | n/a: sends nothing | n/a | lowerCamelCase, named params, throws ApiBonesError | protoc_plugin lib/src/generated/ + pigeons/api_bones_test_service.dart | `api_bones_test_service_sdk` `WidgetView.kindIs` | n/a: Pigeon needs a Flutter host; device lanes only | `make sdk-call-dart-android` (emulator API 26, 36) | `make sdk-call-dart-ios` (Simulator iOS 16, 26), unproven until bw-m-1-host is in mobile_custody_runners | `make sdk-call-dart-android sdk-call-dart-ios` |
| sdk-object | python | scenario | O03 A decision method of an object answers from the object's own state | true | false | false | C1: kind_is true/false, no request | `ApiBonesError`: none (call succeeds) | FfiHost credential/anonymous/unauthenticated | def | n/a | n/a: sends nothing | n/a | snake_case, raises ApiBonesError | protobuf python (buf.gen.yaml) + uniffi api_bones_test_service_l2.py | `brefwiz_apibones_testservice` `WidgetView.kind_is` | `make sdk-call-python` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-python` |
| sdk-object | go | scenario | O03 A decision method of an object answers from the object's own state | true | false | false | C1: kind_is true/false, no request | `*Error` (errors.As): none (call succeeds) | FfiHost credential/anonymous/unauthenticated | func returning error | n/a | n/a: sends nothing | n/a | MixedCaps, Go initialisms, returns *Error | protoc-gen-go (buf.gen.yaml) + uniffi-bindgen-go fork api_bones_test_service_l2.go | `github.com/brefwiz/apibones/testservice` `(*WidgetView).KindIs` | `make sdk-call-go` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-go` |
| sdk-object | rust | scenario | O04 An async method of an object calls the server through the client's call environment | true | false | false | C1: reload() sends one GetWidget under the client's CallEnv | `api_bones_sdk::Error`: none (call succeeds) | CallEnv credential source | async fn | n/a | Rust: 30 s budget per send | n/a | snake_case, Result | contract.v1 prost (buf) + api-bones-sdk-macros | `api_bones_test_service_l2` `WidgetView::reload` | n/a: native Rust | n/a: not a mobile target | n/a: not a mobile target | `cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_object` |
| sdk-object | typescript | scenario | O04 An async method of an object calls the server through the client's call environment | true | false | false | C1: reload() sends one GetWidget under the client's CallEnv | `BonesError`: none (call succeeds) | SdkSession | Promise | n/a | Rust: 30 s budget per send | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` `WidgetView.reload` | `make ci-e2e-typescript-lane` (Node) | n/a: not a mobile target | n/a: not a mobile target | `make ci-e2e-typescript-lane` + `make sdk-call-typescript` |
| sdk-object | kotlin | scenario | O04 An async method of an object calls the server through the client's call environment | true | false | false | C1: reload() sends one GetWidget under the client's CallEnv | `ApiBonesError.Call`: none (call succeeds) | FfiHost credential/anonymous/unauthenticated | suspend | n/a | Rust: 30 s budget per send | n/a | lowerCamelCase, throws ApiBonesError | protobuf-kotlin-lite (buf.gen.yaml) + uniffi.api_bones_test_service_l2 | `com.brefwiz.apibones.testservice` `WidgetView.reload` | `make sdk-call-kotlin` (JVM) | `make sdk-call-kotlin-android` (emulator API 26, 36) | n/a: Kotlin cell is Android | `make sdk-call-kotlin sdk-call-kotlin-android` |
| sdk-object | swift | scenario | O04 An async method of an object calls the server through the client's call environment | true | false | false | C1: reload() sends one GetWidget under the client's CallEnv | `ApiBonesError.call`: none (call succeeds) | FfiHost credential/anonymous/unauthenticated | async throws | n/a | Rust: 30 s budget per send | n/a | lowerCamelCase labels, throws ApiBonesError | swift-protobuf (buf.gen.yaml) + uniffi api_bones_test_service_l2.swift | `ApiBonesTestService` `WidgetView.reload()` | `make sdk-call-swift` (Linux) | n/a: Swift cell is iOS | `make sdk-call-swift-ios` (Simulator iOS 16, 26), unproven until bw-m-1-host is in mobile_custody_runners | `make sdk-call-swift sdk-call-swift-ios` |
| sdk-object | dart | scenario | O04 An async method of an object calls the server through the client's call environment | true | false | false | C1: reload() sends one GetWidget under the client's CallEnv | `ApiBonesError (CallFailed)`: none (call succeeds) | native FfiHost on the platform side; Dart passes no credential (C11) | Future (Pigeon HostApi) | n/a | Rust: 30 s budget per send | n/a | lowerCamelCase, named params, throws ApiBonesError | protoc_plugin lib/src/generated/ + pigeons/api_bones_test_service.dart | `api_bones_test_service_sdk` `WidgetView.reload` | n/a: Pigeon needs a Flutter host; device lanes only | `make sdk-call-dart-android` (emulator API 26, 36) | `make sdk-call-dart-ios` (Simulator iOS 16, 26), unproven until bw-m-1-host is in mobile_custody_runners | `make sdk-call-dart-android sdk-call-dart-ios` |
| sdk-object | python | scenario | O04 An async method of an object calls the server through the client's call environment | true | false | false | C1: reload() sends one GetWidget under the client's CallEnv | `ApiBonesError`: none (call succeeds) | FfiHost credential/anonymous/unauthenticated | async def (asyncio) | n/a | Rust: 30 s budget per send | n/a | snake_case, raises ApiBonesError | protobuf python (buf.gen.yaml) + uniffi api_bones_test_service_l2.py | `brefwiz_apibones_testservice` `WidgetView.reload` | `make sdk-call-python` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-python` |
| sdk-object | go | scenario | O04 An async method of an object calls the server through the client's call environment | true | false | false | C1: reload() sends one GetWidget under the client's CallEnv | `*Error` (errors.As): none (call succeeds) | FfiHost credential/anonymous/unauthenticated | blocking call bound to ctx | n/a | Rust: 30 s budget per send | n/a | MixedCaps, Go initialisms, returns *Error | protoc-gen-go (buf.gen.yaml) + uniffi-bindgen-go fork api_bones_test_service_l2.go | `github.com/brefwiz/apibones/testservice` `(*WidgetView).Reload` | `make sdk-call-go` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-go` |
| sdk-object | rust | scenario | O05 An export accepts the objects the caller holds | true | false | false | C1: same_widget(&a, &b) true/false | `api_bones_sdk::Error`: none (call succeeds) | CallEnv credential source | fn | n/a | n/a: sends nothing | n/a | snake_case, Result | contract.v1 prost (buf) + api-bones-sdk-macros | `api_bones_test_service_l2` `same_widget` | n/a: native Rust | n/a: not a mobile target | n/a: not a mobile target | `cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_object` |
| sdk-object | typescript | scenario | O05 An export accepts the objects the caller holds | true | false | false | C1: same_widget(&a, &b) true/false | `BonesError`: none (call succeeds) | SdkSession | sync function | n/a | n/a: sends nothing | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` `sameWidget` | `make ci-e2e-typescript-lane` (Node) | n/a: not a mobile target | n/a: not a mobile target | `make ci-e2e-typescript-lane` + `make sdk-call-typescript` |
| sdk-object | kotlin | scenario | O05 An export accepts the objects the caller holds | true | false | false | C1: same_widget(&a, &b) true/false | `ApiBonesError.Call`: none (call succeeds) | FfiHost credential/anonymous/unauthenticated | fun | n/a | n/a: sends nothing | n/a | lowerCamelCase, throws ApiBonesError | protobuf-kotlin-lite (buf.gen.yaml) + uniffi.api_bones_test_service_l2 | `com.brefwiz.apibones.testservice` `sameWidget` | `make sdk-call-kotlin` (JVM) | `make sdk-call-kotlin-android` (emulator API 26, 36) | n/a: Kotlin cell is Android | `make sdk-call-kotlin sdk-call-kotlin-android` |
| sdk-object | swift | scenario | O05 An export accepts the objects the caller holds | true | false | false | C1: same_widget(&a, &b) true/false | `ApiBonesError.call`: none (call succeeds) | FfiHost credential/anonymous/unauthenticated | throws | n/a | n/a: sends nothing | n/a | lowerCamelCase labels, throws ApiBonesError | swift-protobuf (buf.gen.yaml) + uniffi api_bones_test_service_l2.swift | `ApiBonesTestService` `sameWidget(a:b:)` | `make sdk-call-swift` (Linux) | n/a: Swift cell is iOS | `make sdk-call-swift-ios` (Simulator iOS 16, 26), unproven until bw-m-1-host is in mobile_custody_runners | `make sdk-call-swift sdk-call-swift-ios` |
| sdk-object | dart | scenario | O05 An export accepts the objects the caller holds | true | false | false | C1: same_widget(&a, &b) true/false | `ApiBonesError (CallFailed)`: none (call succeeds) | native FfiHost on the platform side; Dart passes no credential (C11) | Future (Pigeon HostApi) | n/a | n/a: sends nothing | n/a | lowerCamelCase, named params, throws ApiBonesError | protoc_plugin lib/src/generated/ + pigeons/api_bones_test_service.dart | `api_bones_test_service_sdk` `sameWidget` | n/a: Pigeon needs a Flutter host; device lanes only | `make sdk-call-dart-android` (emulator API 26, 36) | `make sdk-call-dart-ios` (Simulator iOS 16, 26), unproven until bw-m-1-host is in mobile_custody_runners | `make sdk-call-dart-android sdk-call-dart-ios` |
| sdk-object | python | scenario | O05 An export accepts the objects the caller holds | true | false | false | C1: same_widget(&a, &b) true/false | `ApiBonesError`: none (call succeeds) | FfiHost credential/anonymous/unauthenticated | def | n/a | n/a: sends nothing | n/a | snake_case, raises ApiBonesError | protobuf python (buf.gen.yaml) + uniffi api_bones_test_service_l2.py | `brefwiz_apibones_testservice` `same_widget` | `make sdk-call-python` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-python` |
| sdk-object | go | scenario | O05 An export accepts the objects the caller holds | true | false | false | C1: same_widget(&a, &b) true/false | `*Error` (errors.As): none (call succeeds) | FfiHost credential/anonymous/unauthenticated | func returning error | n/a | n/a: sends nothing | n/a | MixedCaps, Go initialisms, returns *Error | protoc-gen-go (buf.gen.yaml) + uniffi-bindgen-go fork api_bones_test_service_l2.go | `github.com/brefwiz/apibones/testservice` `SameWidget` | `make sdk-call-go` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-go` |
| sdk-object | rust | scenario | O06 A sub-object keeps answering after the caller let go of the object it came from | true | false | false | C1/C2: sub-object is its own Arc | `api_bones_sdk::Error`: none (call succeeds) | CallEnv credential source | fn | n/a | n/a: sends nothing | n/a | snake_case, Result | contract.v1 prost (buf) + api-bones-sdk-macros | `api_bones_test_service_l2` `drop` after `drop` | n/a: native Rust | n/a: not a mobile target | n/a: not a mobile target | `cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_object` |
| sdk-object | typescript | scenario | O06 A sub-object keeps answering after the caller let go of the object it came from | true | false | false | C1/C2: sub-object is its own Arc | `BonesError`: none (call succeeds) | SdkSession | sync function | n/a | n/a: sends nothing | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` `free()` / `[Symbol.dispose]()` after `free()` / `[Symbol.dispose]()` | `make ci-e2e-typescript-lane` (Node) | n/a: not a mobile target | n/a: not a mobile target | `make ci-e2e-typescript-lane` + `make sdk-call-typescript` |
| sdk-object | kotlin | scenario | O06 A sub-object keeps answering after the caller let go of the object it came from | true | false | false | C1/C2: sub-object is its own Arc | `ApiBonesError.Call`: none (call succeeds) | FfiHost credential/anonymous/unauthenticated | fun | n/a | n/a: sends nothing | n/a | lowerCamelCase, throws ApiBonesError | protobuf-kotlin-lite (buf.gen.yaml) + uniffi.api_bones_test_service_l2 | `com.brefwiz.apibones.testservice` `close()` after `close()` | `make sdk-call-kotlin` (JVM) | `make sdk-call-kotlin-android` (emulator API 26, 36) | n/a: Kotlin cell is Android | `make sdk-call-kotlin sdk-call-kotlin-android` |
| sdk-object | swift | scenario | O06 A sub-object keeps answering after the caller let go of the object it came from | true | false | false | C1/C2: sub-object is its own Arc | `ApiBonesError.call`: none (call succeeds) | FfiHost credential/anonymous/unauthenticated | throws | n/a | n/a: sends nothing | n/a | lowerCamelCase labels, throws ApiBonesError | swift-protobuf (buf.gen.yaml) + uniffi api_bones_test_service_l2.swift | `ApiBonesTestService` last reference set to nil (ARC) after last reference set to nil (ARC) | `make sdk-call-swift` (Linux) | n/a: Swift cell is iOS | `make sdk-call-swift-ios` (Simulator iOS 16, 26), unproven until bw-m-1-host is in mobile_custody_runners | `make sdk-call-swift sdk-call-swift-ios` |
| sdk-object | dart | scenario | O06 A sub-object keeps answering after the caller let go of the object it came from | true | false | false | C1/C2: sub-object is its own Arc | `ApiBonesError (CallFailed)`: none (call succeeds) | native FfiHost on the platform side; Dart passes no credential (C11) | Future (Pigeon HostApi) | n/a | n/a: sends nothing | n/a | lowerCamelCase, named params, throws ApiBonesError | protoc_plugin lib/src/generated/ + pigeons/api_bones_test_service.dart | `api_bones_test_service_sdk` `release()` after `release()` | n/a: Pigeon needs a Flutter host; device lanes only | `make sdk-call-dart-android` (emulator API 26, 36) | `make sdk-call-dart-ios` (Simulator iOS 16, 26), unproven until bw-m-1-host is in mobile_custody_runners | `make sdk-call-dart-android sdk-call-dart-ios` |
| sdk-object | python | scenario | O06 A sub-object keeps answering after the caller let go of the object it came from | true | false | false | C1/C2: sub-object is its own Arc | `ApiBonesError`: none (call succeeds) | FfiHost credential/anonymous/unauthenticated | def | n/a | n/a: sends nothing | n/a | snake_case, raises ApiBonesError | protobuf python (buf.gen.yaml) + uniffi api_bones_test_service_l2.py | `brefwiz_apibones_testservice` `close()` / `with` after `close()` / `with` | `make sdk-call-python` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-python` |
| sdk-object | go | scenario | O06 A sub-object keeps answering after the caller let go of the object it came from | true | false | false | C1/C2: sub-object is its own Arc | `*Error` (errors.As): none (call succeeds) | FfiHost credential/anonymous/unauthenticated | func returning error | n/a | n/a: sends nothing | n/a | MixedCaps, Go initialisms, returns *Error | protoc-gen-go (buf.gen.yaml) + uniffi-bindgen-go fork api_bones_test_service_l2.go | `github.com/brefwiz/apibones/testservice` `Close()` after `Close()` | `make sdk-call-go` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-go` |
| sdk-object | rust | scenario | O07 An object the caller lets go of while its method is pending lets that method finish | true | false | false | C1/C2: in-flight method holds its own Arc | `api_bones_sdk::Error`: none (call succeeds) | CallEnv credential source | async fn | n/a | Rust: 30 s budget per send | n/a | snake_case, Result | contract.v1 prost (buf) + api-bones-sdk-macros | `api_bones_test_service_l2` `WidgetView::reload` after `drop` | n/a: native Rust | n/a: not a mobile target | n/a: not a mobile target | `cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_object` |
| sdk-object | typescript | scenario | O07 An object the caller lets go of while its method is pending lets that method finish | true | false | false | C1/C2: in-flight method holds its own Arc | `BonesError`: none (call succeeds) | SdkSession | Promise | n/a | Rust: 30 s budget per send | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` `WidgetView.reload` after `free()` / `[Symbol.dispose]()` | `make ci-e2e-typescript-lane` (Node) | n/a: not a mobile target | n/a: not a mobile target | `make ci-e2e-typescript-lane` + `make sdk-call-typescript` |
| sdk-object | kotlin | scenario | O07 An object the caller lets go of while its method is pending lets that method finish | true | false | false | C1/C2: in-flight method holds its own Arc | `ApiBonesError.Call`: none (call succeeds) | FfiHost credential/anonymous/unauthenticated | suspend | n/a | Rust: 30 s budget per send | n/a | lowerCamelCase, throws ApiBonesError | protobuf-kotlin-lite (buf.gen.yaml) + uniffi.api_bones_test_service_l2 | `com.brefwiz.apibones.testservice` `WidgetView.reload` after `close()` | `make sdk-call-kotlin` (JVM) | `make sdk-call-kotlin-android` (emulator API 26, 36) | n/a: Kotlin cell is Android | `make sdk-call-kotlin sdk-call-kotlin-android` |
| sdk-object | swift | scenario | O07 An object the caller lets go of while its method is pending lets that method finish | true | false | false | C1/C2: in-flight method holds its own Arc | `ApiBonesError.call`: none (call succeeds) | FfiHost credential/anonymous/unauthenticated | async throws | n/a | Rust: 30 s budget per send | n/a | lowerCamelCase labels, throws ApiBonesError | swift-protobuf (buf.gen.yaml) + uniffi api_bones_test_service_l2.swift | `ApiBonesTestService` `WidgetView.reload()` after last reference set to nil (ARC) | `make sdk-call-swift` (Linux) | n/a: Swift cell is iOS | `make sdk-call-swift-ios` (Simulator iOS 16, 26), unproven until bw-m-1-host is in mobile_custody_runners | `make sdk-call-swift sdk-call-swift-ios` |
| sdk-object | dart | scenario | O07 An object the caller lets go of while its method is pending lets that method finish | true | false | false | C1/C2: in-flight method holds its own Arc | `ApiBonesError (CallFailed)`: none (call succeeds) | native FfiHost on the platform side; Dart passes no credential (C11) | Future (Pigeon HostApi) | n/a | Rust: 30 s budget per send | n/a | lowerCamelCase, named params, throws ApiBonesError | protoc_plugin lib/src/generated/ + pigeons/api_bones_test_service.dart | `api_bones_test_service_sdk` `WidgetView.reload` after `release()` | n/a: Pigeon needs a Flutter host; device lanes only | `make sdk-call-dart-android` (emulator API 26, 36) | `make sdk-call-dart-ios` (Simulator iOS 16, 26), unproven until bw-m-1-host is in mobile_custody_runners | `make sdk-call-dart-android sdk-call-dart-ios` |
| sdk-object | python | scenario | O07 An object the caller lets go of while its method is pending lets that method finish | true | false | false | C1/C2: in-flight method holds its own Arc | `ApiBonesError`: none (call succeeds) | FfiHost credential/anonymous/unauthenticated | async def (asyncio) | n/a | Rust: 30 s budget per send | n/a | snake_case, raises ApiBonesError | protobuf python (buf.gen.yaml) + uniffi api_bones_test_service_l2.py | `brefwiz_apibones_testservice` `WidgetView.reload` after `close()` / `with` | `make sdk-call-python` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-python` |
| sdk-object | go | scenario | O07 An object the caller lets go of while its method is pending lets that method finish | true | false | false | C1/C2: in-flight method holds its own Arc | `*Error` (errors.As): none (call succeeds) | FfiHost credential/anonymous/unauthenticated | blocking call bound to ctx | n/a | Rust: 30 s budget per send | n/a | MixedCaps, Go initialisms, returns *Error | protoc-gen-go (buf.gen.yaml) + uniffi-bindgen-go fork api_bones_test_service_l2.go | `github.com/brefwiz/apibones/testservice` `(*WidgetView).Reload` after `Close()` | `make sdk-call-go` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-go` |
| sdk-object | rust | scenario | O08 Objects the caller dropped are freed once the host collects its garbage | true | false | false | C2: collection frees the core object, live_views 2 to 0 | `api_bones_sdk::Error`: none (call succeeds) | CallEnv credential source | fn | n/a | n/a: sends nothing | n/a | snake_case, Result | contract.v1 prost (buf) + api-bones-sdk-macros | `api_bones_test_service_l2` `live_views`; collection by sdk-call `idiom.gc` | n/a: native Rust | n/a: not a mobile target | n/a: not a mobile target | `cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_object` |
| sdk-object | typescript | scenario | O08 Objects the caller dropped are freed once the host collects its garbage | true | false | false | C2: collection frees the core object, live_views 2 to 0 | `BonesError`: none (call succeeds) | SdkSession | sync function | n/a | n/a: sends nothing | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` `liveViews`; collection by sdk-call `idiom.gc` | `make ci-e2e-typescript-lane` (Node) | n/a: not a mobile target | n/a: not a mobile target | `make ci-e2e-typescript-lane` + `make sdk-call-typescript` |
| sdk-object | kotlin | scenario | O08 Objects the caller dropped are freed once the host collects its garbage | true | false | false | C2: collection frees the core object, live_views 2 to 0 | `ApiBonesError.Call`: none (call succeeds) | FfiHost credential/anonymous/unauthenticated | fun | n/a | n/a: sends nothing | n/a | lowerCamelCase, throws ApiBonesError | protobuf-kotlin-lite (buf.gen.yaml) + uniffi.api_bones_test_service_l2 | `com.brefwiz.apibones.testservice` `liveViews`; collection by sdk-call `idiom.gc` | `make sdk-call-kotlin` (JVM) | `make sdk-call-kotlin-android` (emulator API 26, 36) | n/a: Kotlin cell is Android | `make sdk-call-kotlin sdk-call-kotlin-android` |
| sdk-object | swift | scenario | O08 Objects the caller dropped are freed once the host collects its garbage | true | false | false | C2: collection frees the core object, live_views 2 to 0 | `ApiBonesError.call`: none (call succeeds) | FfiHost credential/anonymous/unauthenticated | throws | n/a | n/a: sends nothing | n/a | lowerCamelCase labels, throws ApiBonesError | swift-protobuf (buf.gen.yaml) + uniffi api_bones_test_service_l2.swift | `ApiBonesTestService` `liveViews()`; collection by sdk-call `idiom.gc` | `make sdk-call-swift` (Linux) | n/a: Swift cell is iOS | `make sdk-call-swift-ios` (Simulator iOS 16, 26), unproven until bw-m-1-host is in mobile_custody_runners | `make sdk-call-swift sdk-call-swift-ios` |
| sdk-object | dart | scenario | O08 Objects the caller dropped are freed once the host collects its garbage | true | false | false | C2: collection frees the core object, live_views 2 to 0 | `ApiBonesError (CallFailed)`: none (call succeeds) | native FfiHost on the platform side; Dart passes no credential (C11) | Future (Pigeon HostApi) | n/a | n/a: sends nothing | n/a | lowerCamelCase, named params, throws ApiBonesError | protoc_plugin lib/src/generated/ + pigeons/api_bones_test_service.dart | `api_bones_test_service_sdk` `liveViews`; collection by sdk-call `idiom.gc` | n/a: Pigeon needs a Flutter host; device lanes only | `make sdk-call-dart-android` (emulator API 26, 36) | `make sdk-call-dart-ios` (Simulator iOS 16, 26), unproven until bw-m-1-host is in mobile_custody_runners | `make sdk-call-dart-android sdk-call-dart-ios` |
| sdk-object | python | scenario | O08 Objects the caller dropped are freed once the host collects its garbage | true | false | false | C2: collection frees the core object, live_views 2 to 0 | `ApiBonesError`: none (call succeeds) | FfiHost credential/anonymous/unauthenticated | def | n/a | n/a: sends nothing | n/a | snake_case, raises ApiBonesError | protobuf python (buf.gen.yaml) + uniffi api_bones_test_service_l2.py | `brefwiz_apibones_testservice` `live_views`; collection by sdk-call `idiom.gc` | `make sdk-call-python` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-python` |
| sdk-object | go | scenario | O08 Objects the caller dropped are freed once the host collects its garbage | true | false | false | C2: collection frees the core object, live_views 2 to 0 | `*Error` (errors.As): none (call succeeds) | FfiHost credential/anonymous/unauthenticated | func returning error | n/a | n/a: sends nothing | n/a | MixedCaps, Go initialisms, returns *Error | protoc-gen-go (buf.gen.yaml) + uniffi-bindgen-go fork api_bones_test_service_l2.go | `github.com/brefwiz/apibones/testservice` `LiveViews`; collection by sdk-call `idiom.gc` | `make sdk-call-go` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-go` |
| sdk-object-release | typescript | scenario | R01 A released object refuses its methods as HANDLE_RELEASED | true | false | false | C2/C4: method on released handle | `BonesError` code HANDLE_RELEASED (FAILED_PRECONDITION, platform GONE) | SdkSession | sync function | n/a | n/a: sends nothing | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` `WidgetView.name` after `free()` / `[Symbol.dispose]()` | `make ci-e2e-typescript-lane` (Node) | n/a: not a mobile target | n/a: not a mobile target | `make ci-e2e-typescript-lane` + `make sdk-call-typescript` |
| sdk-object-release | kotlin | scenario | R01 A released object refuses its methods as HANDLE_RELEASED | true | false | false | C2/C4: method on released handle | `ApiBonesError.Call` code HANDLE_RELEASED (FAILED_PRECONDITION, platform GONE) | FfiHost credential/anonymous/unauthenticated | fun | n/a | n/a: sends nothing | n/a | lowerCamelCase, throws ApiBonesError | protobuf-kotlin-lite (buf.gen.yaml) + uniffi.api_bones_test_service_l2 | `com.brefwiz.apibones.testservice` `WidgetView.name` after `close()` | `make sdk-call-kotlin` (JVM) | `make sdk-call-kotlin-android` (emulator API 26, 36) | n/a: Kotlin cell is Android | `make sdk-call-kotlin sdk-call-kotlin-android` |
| sdk-object-release | dart | scenario | R01 A released object refuses its methods as HANDLE_RELEASED | true | false | false | C2/C4: method on released handle | `ApiBonesError (CallFailed)` code HANDLE_RELEASED (FAILED_PRECONDITION, platform GONE) | native FfiHost on the platform side; Dart passes no credential (C11) | Future (Pigeon HostApi) | n/a | n/a: sends nothing | n/a | lowerCamelCase, named params, throws ApiBonesError | protoc_plugin lib/src/generated/ + pigeons/api_bones_test_service.dart | `api_bones_test_service_sdk` `WidgetView.name` after `release()` | n/a: Pigeon needs a Flutter host; device lanes only | `make sdk-call-dart-android` (emulator API 26, 36) | `make sdk-call-dart-ios` (Simulator iOS 16, 26), unproven until bw-m-1-host is in mobile_custody_runners | `make sdk-call-dart-android sdk-call-dart-ios` |
| sdk-object-release | python | scenario | R01 A released object refuses its methods as HANDLE_RELEASED | true | false | false | C2/C4: method on released handle | `ApiBonesError` code HANDLE_RELEASED (FAILED_PRECONDITION, platform GONE) | FfiHost credential/anonymous/unauthenticated | def | n/a | n/a: sends nothing | n/a | snake_case, raises ApiBonesError | protobuf python (buf.gen.yaml) + uniffi api_bones_test_service_l2.py | `brefwiz_apibones_testservice` `WidgetView.name` after `close()` / `with` | `make sdk-call-python` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-python` |
| sdk-object-release | go | scenario | R01 A released object refuses its methods as HANDLE_RELEASED | true | false | false | C2/C4: method on released handle | `*Error` (errors.As) code HANDLE_RELEASED (FAILED_PRECONDITION, platform GONE) | FfiHost credential/anonymous/unauthenticated | func returning error | n/a | n/a: sends nothing | n/a | MixedCaps, Go initialisms, returns *Error | protoc-gen-go (buf.gen.yaml) + uniffi-bindgen-go fork api_bones_test_service_l2.go | `github.com/brefwiz/apibones/testservice` `(*WidgetView).Name` after `Close()` | `make sdk-call-go` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-go` |
| sdk-object-release | typescript | scenario | R02 A released object refuses an async method as HANDLE_RELEASED and sends nothing | true | false | false | C2/C4: async method on released handle, no request | `BonesError` code HANDLE_RELEASED (FAILED_PRECONDITION, platform GONE) | SdkSession | Promise | n/a | Rust: 30 s budget per send | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` `WidgetView.reload` after `free()` / `[Symbol.dispose]()` | `make ci-e2e-typescript-lane` (Node) | n/a: not a mobile target | n/a: not a mobile target | `make ci-e2e-typescript-lane` + `make sdk-call-typescript` |
| sdk-object-release | kotlin | scenario | R02 A released object refuses an async method as HANDLE_RELEASED and sends nothing | true | false | false | C2/C4: async method on released handle, no request | `ApiBonesError.Call` code HANDLE_RELEASED (FAILED_PRECONDITION, platform GONE) | FfiHost credential/anonymous/unauthenticated | suspend | n/a | Rust: 30 s budget per send | n/a | lowerCamelCase, throws ApiBonesError | protobuf-kotlin-lite (buf.gen.yaml) + uniffi.api_bones_test_service_l2 | `com.brefwiz.apibones.testservice` `WidgetView.reload` after `close()` | `make sdk-call-kotlin` (JVM) | `make sdk-call-kotlin-android` (emulator API 26, 36) | n/a: Kotlin cell is Android | `make sdk-call-kotlin sdk-call-kotlin-android` |
| sdk-object-release | dart | scenario | R02 A released object refuses an async method as HANDLE_RELEASED and sends nothing | true | false | false | C2/C4: async method on released handle, no request | `ApiBonesError (CallFailed)` code HANDLE_RELEASED (FAILED_PRECONDITION, platform GONE) | native FfiHost on the platform side; Dart passes no credential (C11) | Future (Pigeon HostApi) | n/a | Rust: 30 s budget per send | n/a | lowerCamelCase, named params, throws ApiBonesError | protoc_plugin lib/src/generated/ + pigeons/api_bones_test_service.dart | `api_bones_test_service_sdk` `WidgetView.reload` after `release()` | n/a: Pigeon needs a Flutter host; device lanes only | `make sdk-call-dart-android` (emulator API 26, 36) | `make sdk-call-dart-ios` (Simulator iOS 16, 26), unproven until bw-m-1-host is in mobile_custody_runners | `make sdk-call-dart-android sdk-call-dart-ios` |
| sdk-object-release | python | scenario | R02 A released object refuses an async method as HANDLE_RELEASED and sends nothing | true | false | false | C2/C4: async method on released handle, no request | `ApiBonesError` code HANDLE_RELEASED (FAILED_PRECONDITION, platform GONE) | FfiHost credential/anonymous/unauthenticated | async def (asyncio) | n/a | Rust: 30 s budget per send | n/a | snake_case, raises ApiBonesError | protobuf python (buf.gen.yaml) + uniffi api_bones_test_service_l2.py | `brefwiz_apibones_testservice` `WidgetView.reload` after `close()` / `with` | `make sdk-call-python` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-python` |
| sdk-object-release | go | scenario | R02 A released object refuses an async method as HANDLE_RELEASED and sends nothing | true | false | false | C2/C4: async method on released handle, no request | `*Error` (errors.As) code HANDLE_RELEASED (FAILED_PRECONDITION, platform GONE) | FfiHost credential/anonymous/unauthenticated | blocking call bound to ctx | n/a | Rust: 30 s budget per send | n/a | MixedCaps, Go initialisms, returns *Error | protoc-gen-go (buf.gen.yaml) + uniffi-bindgen-go fork api_bones_test_service_l2.go | `github.com/brefwiz/apibones/testservice` `(*WidgetView).Reload` after `Close()` | `make sdk-call-go` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-go` |
| sdk-object-release | typescript | scenario | R03 An export given a released object refuses as HANDLE_RELEASED | true | false | false | C2/C4: released argument | `BonesError` code HANDLE_RELEASED (FAILED_PRECONDITION, platform GONE) | SdkSession | sync function | n/a | n/a: sends nothing | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` `sameWidget` after `free()` / `[Symbol.dispose]()` | `make ci-e2e-typescript-lane` (Node) | n/a: not a mobile target | n/a: not a mobile target | `make ci-e2e-typescript-lane` + `make sdk-call-typescript` |
| sdk-object-release | kotlin | scenario | R03 An export given a released object refuses as HANDLE_RELEASED | true | false | false | C2/C4: released argument | `ApiBonesError.Call` code HANDLE_RELEASED (FAILED_PRECONDITION, platform GONE) | FfiHost credential/anonymous/unauthenticated | fun | n/a | n/a: sends nothing | n/a | lowerCamelCase, throws ApiBonesError | protobuf-kotlin-lite (buf.gen.yaml) + uniffi.api_bones_test_service_l2 | `com.brefwiz.apibones.testservice` `sameWidget` after `close()` | `make sdk-call-kotlin` (JVM) | `make sdk-call-kotlin-android` (emulator API 26, 36) | n/a: Kotlin cell is Android | `make sdk-call-kotlin sdk-call-kotlin-android` |
| sdk-object-release | dart | scenario | R03 An export given a released object refuses as HANDLE_RELEASED | true | false | false | C2/C4: released argument | `ApiBonesError (CallFailed)` code HANDLE_RELEASED (FAILED_PRECONDITION, platform GONE) | native FfiHost on the platform side; Dart passes no credential (C11) | Future (Pigeon HostApi) | n/a | n/a: sends nothing | n/a | lowerCamelCase, named params, throws ApiBonesError | protoc_plugin lib/src/generated/ + pigeons/api_bones_test_service.dart | `api_bones_test_service_sdk` `sameWidget` after `release()` | n/a: Pigeon needs a Flutter host; device lanes only | `make sdk-call-dart-android` (emulator API 26, 36) | `make sdk-call-dart-ios` (Simulator iOS 16, 26), unproven until bw-m-1-host is in mobile_custody_runners | `make sdk-call-dart-android sdk-call-dart-ios` |
| sdk-object-release | python | scenario | R03 An export given a released object refuses as HANDLE_RELEASED | true | false | false | C2/C4: released argument | `ApiBonesError` code HANDLE_RELEASED (FAILED_PRECONDITION, platform GONE) | FfiHost credential/anonymous/unauthenticated | def | n/a | n/a: sends nothing | n/a | snake_case, raises ApiBonesError | protobuf python (buf.gen.yaml) + uniffi api_bones_test_service_l2.py | `brefwiz_apibones_testservice` `same_widget` after `close()` / `with` | `make sdk-call-python` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-python` |
| sdk-object-release | go | scenario | R03 An export given a released object refuses as HANDLE_RELEASED | true | false | false | C2/C4: released argument | `*Error` (errors.As) code HANDLE_RELEASED (FAILED_PRECONDITION, platform GONE) | FfiHost credential/anonymous/unauthenticated | func returning error | n/a | n/a: sends nothing | n/a | MixedCaps, Go initialisms, returns *Error | protoc-gen-go (buf.gen.yaml) + uniffi-bindgen-go fork api_bones_test_service_l2.go | `github.com/brefwiz/apibones/testservice` `SameWidget` after `Close()` | `make sdk-call-go` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-go` |
| sdk-object-release | typescript | scenario | R04 Releasing an object twice is a no-op | true | false | false | C2: idempotent release, live_views drops once | `BonesError`: none (call succeeds) | SdkSession | sync function | n/a | n/a: sends nothing | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` `free()` / `[Symbol.dispose]()`, `liveViews` | `make ci-e2e-typescript-lane` (Node) | n/a: not a mobile target | n/a: not a mobile target | `make ci-e2e-typescript-lane` + `make sdk-call-typescript` |
| sdk-object-release | kotlin | scenario | R04 Releasing an object twice is a no-op | true | false | false | C2: idempotent release, live_views drops once | `ApiBonesError.Call`: none (call succeeds) | FfiHost credential/anonymous/unauthenticated | fun | n/a | n/a: sends nothing | n/a | lowerCamelCase, throws ApiBonesError | protobuf-kotlin-lite (buf.gen.yaml) + uniffi.api_bones_test_service_l2 | `com.brefwiz.apibones.testservice` `close()`, `liveViews` | `make sdk-call-kotlin` (JVM) | `make sdk-call-kotlin-android` (emulator API 26, 36) | n/a: Kotlin cell is Android | `make sdk-call-kotlin sdk-call-kotlin-android` |
| sdk-object-release | dart | scenario | R04 Releasing an object twice is a no-op | true | false | false | C2: idempotent release, live_views drops once | `ApiBonesError (CallFailed)`: none (call succeeds) | native FfiHost on the platform side; Dart passes no credential (C11) | Future (Pigeon HostApi) | n/a | n/a: sends nothing | n/a | lowerCamelCase, named params, throws ApiBonesError | protoc_plugin lib/src/generated/ + pigeons/api_bones_test_service.dart | `api_bones_test_service_sdk` `release()`, `liveViews` | n/a: Pigeon needs a Flutter host; device lanes only | `make sdk-call-dart-android` (emulator API 26, 36) | `make sdk-call-dart-ios` (Simulator iOS 16, 26), unproven until bw-m-1-host is in mobile_custody_runners | `make sdk-call-dart-android sdk-call-dart-ios` |
| sdk-object-release | python | scenario | R04 Releasing an object twice is a no-op | true | false | false | C2: idempotent release, live_views drops once | `ApiBonesError`: none (call succeeds) | FfiHost credential/anonymous/unauthenticated | def | n/a | n/a: sends nothing | n/a | snake_case, raises ApiBonesError | protobuf python (buf.gen.yaml) + uniffi api_bones_test_service_l2.py | `brefwiz_apibones_testservice` `close()` / `with`, `live_views` | `make sdk-call-python` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-python` |
| sdk-object-release | go | scenario | R04 Releasing an object twice is a no-op | true | false | false | C2: idempotent release, live_views drops once | `*Error` (errors.As): none (call succeeds) | FfiHost credential/anonymous/unauthenticated | func returning error | n/a | n/a: sends nothing | n/a | MixedCaps, Go initialisms, returns *Error | protoc-gen-go (buf.gen.yaml) + uniffi-bindgen-go fork api_bones_test_service_l2.go | `github.com/brefwiz/apibones/testservice` `Close()`, `LiveViews` | `make sdk-call-go` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-go` |
| sdk-object-release | typescript | scenario | R05 Releasing an object frees it at once | true | false | false | C2: release frees without collection | `BonesError`: none (call succeeds) | SdkSession | sync function | n/a | n/a: sends nothing | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` `free()` / `[Symbol.dispose]()`, `liveViews` | `make ci-e2e-typescript-lane` (Node) | n/a: not a mobile target | n/a: not a mobile target | `make ci-e2e-typescript-lane` + `make sdk-call-typescript` |
| sdk-object-release | kotlin | scenario | R05 Releasing an object frees it at once | true | false | false | C2: release frees without collection | `ApiBonesError.Call`: none (call succeeds) | FfiHost credential/anonymous/unauthenticated | fun | n/a | n/a: sends nothing | n/a | lowerCamelCase, throws ApiBonesError | protobuf-kotlin-lite (buf.gen.yaml) + uniffi.api_bones_test_service_l2 | `com.brefwiz.apibones.testservice` `close()`, `liveViews` | `make sdk-call-kotlin` (JVM) | `make sdk-call-kotlin-android` (emulator API 26, 36) | n/a: Kotlin cell is Android | `make sdk-call-kotlin sdk-call-kotlin-android` |
| sdk-object-release | dart | scenario | R05 Releasing an object frees it at once | true | false | false | C2: release frees without collection | `ApiBonesError (CallFailed)`: none (call succeeds) | native FfiHost on the platform side; Dart passes no credential (C11) | Future (Pigeon HostApi) | n/a | n/a: sends nothing | n/a | lowerCamelCase, named params, throws ApiBonesError | protoc_plugin lib/src/generated/ + pigeons/api_bones_test_service.dart | `api_bones_test_service_sdk` `release()`, `liveViews` | n/a: Pigeon needs a Flutter host; device lanes only | `make sdk-call-dart-android` (emulator API 26, 36) | `make sdk-call-dart-ios` (Simulator iOS 16, 26), unproven until bw-m-1-host is in mobile_custody_runners | `make sdk-call-dart-android sdk-call-dart-ios` |
| sdk-object-release | python | scenario | R05 Releasing an object frees it at once | true | false | false | C2: release frees without collection | `ApiBonesError`: none (call succeeds) | FfiHost credential/anonymous/unauthenticated | def | n/a | n/a: sends nothing | n/a | snake_case, raises ApiBonesError | protobuf python (buf.gen.yaml) + uniffi api_bones_test_service_l2.py | `brefwiz_apibones_testservice` `close()` / `with`, `live_views` | `make sdk-call-python` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-python` |
| sdk-object-release | go | scenario | R05 Releasing an object frees it at once | true | false | false | C2: release frees without collection | `*Error` (errors.As): none (call succeeds) | FfiHost credential/anonymous/unauthenticated | func returning error | n/a | n/a: sends nothing | n/a | MixedCaps, Go initialisms, returns *Error | protoc-gen-go (buf.gen.yaml) + uniffi-bindgen-go fork api_bones_test_service_l2.go | `github.com/brefwiz/apibones/testservice` `Close()`, `LiveViews` | `make sdk-call-go` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-go` |
| sdk-object-wasm | typescript | scenario | W01 An object passed to a client of another SDK module is refused as HANDLE_FOREIGN | true | false | false | C2/C4: owner token of the handle table checked in Rust | `BonesError` code HANDLE_FOREIGN (FAILED_PRECONDITION, platform CONFLICT) | SdkSession | sync function | n/a | n/a: sends nothing | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` `sameWidget` of a second module instance | `make ts-test` (tests/sdk-wasm, Node) | n/a: not a mobile target | n/a: not a mobile target | `make ts-test` (tests/sdk-wasm) |

Cells: 56 (sdk-object, 8 × 7) + 25 (sdk-object-release, 5 × 5) + 1 (sdk-object-wasm) = 82, each once.
Open questions: 0
Contradictions: 0
Deferred cells: 0
Partial cells: 0

