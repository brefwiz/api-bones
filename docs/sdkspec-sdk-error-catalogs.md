# SDKSpec — sdk-error-catalogs (service error catalogs on every target, P1 to P3)

Contract for the `sdk-error-catalogs` and `sdk-error-catalogs-loading` SDK
surfaces: a Layer 2 crate names its service error catalogs once, the Rust core
registers them before anything renders, and every target renders a service
refusal from them through the one Rust negotiation and fallback chain. The
TypeScript package loads each non-English locale lazily.
This lock is implementation input for the ImplementationSpec. It does not own
the implementation, the architecture or the QA verdict.

## Sources

- Locked ADO: api-bones epic #242 (one Rust Layer 2; every other language is a
  generated wrapper) and its issues:
  - #310: P1 macro catalog registration, `Once`-guarded and explicit rather
    than `inventory`, the same on wasm32 and in a cdylib; P2 `format_error`
    (UniFFI) and `resolve_error` (wasm) generated in every L2 crate, with
    negotiation and fallback in Rust only.
  - #311: P3, where `wrapper typescript` emits lazy `error-catalogs/<locale>`
    chunks and a loader table that feed wasm `register_catalog`; `formatError`
    keeps no fallback chain; lazy load is verified for all 29 platform locales.
  - #320 is closed as a duplicate of #310 and #311 (R4).
  - The source is the PE i18n verdict, #242 comment 456978, P1 to P3.
- Governing locks:
  - `docs/sdkspec-sdk-call.md` (sdk-call) owns the targets, packages, binding
    per target (C13), Dart over Pigeon (C11), the typed error and the
    `formatError` member per target (C12), the evidence program (C15), the drift
    gate (C14) and R1 to R3.
  - `docs/sdkspec-error-localization.md` owns the key-major chain (C3),
    negotiation (C5), message syntax and arguments (C6 to C9), and packaging and
    registry rules (C10).
  - `docs/sdkspec-language-scoped-features.md` C5 names this lock's two features
    and their scope.
  - Every rule of those locks applies unless a section below names a difference.
- Mobile architecture, brefwiz-architecture@f34bbca426472558f7f6b797170185574e325982:
  - `atlas/adr/keys-substrate-plumbing.md` § sdk-surfaces-and-gherkin-closure,
    decision 17 (wasm for TypeScript; UniFFI for Kotlin and Swift; Pigeon over
    the native cores for Dart; `formatMessage` of `@brefwiz/api-bones-i18n` in TypeScript is the only
    rendering decision 17 exempts) and decision 7 (closure per declared target).
  - `atlas/adr/delivery-products-engineering.md` § new:mobile-app-factory,
    decisions 1 and 2. Dart is declared, so the mobile gate applies.
- Rulings:
  - CTO 2026-11-22, "everything goes to the Rust core";
  - user 2026-11-29, "generated for all languages, never TS-only or a
    hand-written per-language layer";
  - CTO 2026-11-22 (api-bones#252): translation files cover all 29 platform
    locales;
  - E9 configuration ergonomics: no configuration knob.
- Code read at api-bones@d592b12b56e230e0351c15fb8f0dd603bdb28e26
  (feat/lane-typescript, PR #353, parent
  fe4087fab269bd5dbea873eba9b495e7ba7ade2e = rc):
  - `api-bones-i18n/src/lib.rs` (`error_catalogs!` through `inventory`,
    `emitter_error_catalogs!`);
  - `src/catalog.rs` (`register_catalog`: emitter `bones` and non-platform
    locales ignored; identical re-registration is a no-op; a different one is a
    conflict);
  - `src/build.rs` (`emit_error_catalogs`);
  - `src/localize.rs` (`localize`; `text` is `.title`, `hint` is
    `.description`);
  - `catalogs/errors/*.json` (29 locales, about 248 KiB);
  - `api-bones-sdk-ffi/src/format.rs` (`#[uniffi::export] format_error(error:
    Vec<u8>, locale, time_zone) -> Vec<u8>` in namespace `api_bones_sdk_ffi`);
  - `api-bones-sdk/src/error.rs` (`Error::emitted`, `Error::local`, emitter
    `bones`, platform to Connect map l.617-646);
  - `api-bones-sdk-runtime-ts/src/format-error.ts` (`registerErrorCatalog`
    store, a fallback chain written in TypeScript, `FormatErrorOptions
    {timeZone}`, `FormatErrorOptionError`);
  - `api-bones-sdk-gen/src/wrapper_ts.rs` (`Catalogs {platform, service}`,
    eager `catalogs_ts()`);
  - `tests/l2` (`api-bones-test-service-l2`, no catalogs);
  - `tests/sdk-call/fixture/src/services.rs` (`with_error_info`);
  - quorumauth `crates/quorumauth-api/src/lib.rs:69` (`ERROR_CATALOGS:
    &[(&str, &str, &str)]`).

## SDKSpec

Status: locked

SPEC revision: the #353 commit that adds this file, whose parent is
fe4087fab269bd5dbea873eba9b495e7ba7ade2e (rc).
- `SPEC.md` blob: 17937349fc152f34ed2b61f7b6c5475d90524e8b (`git hash-object
  SPEC.md` in the #353 worktree). It is blob
  3bead9e7059d87ccb3de7827362f86573a765ab6 of d592b12b plus the A1
  `internal_behavior_owners` path entries of the push-2 ruling, the surface stanzas and testkit path entries of the sibling C9 sections, and the `l2_methods` stated per surface by the sdk-architect ruling on per-export surfaces (re-pin).
- The lock is valid only while `git rev-parse <reviewed commit>:SPEC.md` equals
  that blob. Two exceptions: the two surface stanzas of C9 and the path entries
  C9 names, which the implementing change adds.
- Any other `SPEC.md` change needs a re-pin by sdk-architect before the lock is
  used.

SDK targets: [rust, typescript, kotlin, swift, dart, python, go]

SDK surfaces:
  - id: sdk-error-catalogs
    contract: tests/sdk-call/features/sdk_error_catalogs.feature
    targets: [rust, typescript, kotlin, swift, dart, python, go]
    packages: {rust: [api-bones-test-service-l2], typescript: ["@brefwiz/api-bones-test-service-sdk"], kotlin: [com.brefwiz.apibones.testservice], swift: [ApiBonesTestService], dart: [api_bones_test_service_sdk], python: [brefwiz_apibones_testservice], go: [github.com/brefwiz/apibones/testservice]}
    canonical_endpoints: []
    canonical_scenarios: [E01 … E05]
  - id: sdk-error-catalogs-loading
    contract: tests/sdk-call/features/sdk_error_catalogs_loading.feature
    targets: [typescript]
    packages: {typescript: ["@brefwiz/api-bones-test-service-sdk"]}
    canonical_endpoints: []
    canonical_scenarios: [L01 … L05]

Normalized by `spec-load --sdk-surfaces` at that blob:
- `languages: [rust, typescript]`. Neither surface is present yet; C9 adds
  both.
- No surface owns an RPC endpoint (a library with no image), so the matrix has
  scenario rows only: 5 × 7 + 5 × 1 = 40 cells, each once.
- Scope follows `docs/sdkspec-language-scoped-features.md` C1. `SPEC.md`
  targets at the implementing change:
  - `sdk-error-catalogs`: rust, typescript;
  - `sdk-error-catalogs-loading`: typescript.
- Members-file targets are typescript, kotlin and swift. Dart, Python and Go
  enter the members file and `SPEC.md` with their wrapper PRs (sdk-call C15).
- No mobile pilot allowlist, no deferred endpoint, no deferred cell, no partial
  cell.

### C1. API

Rust, written by the Layer 2 author. The macro is function-like and is invoked
once at the crate root of the L2 crate:

```rust
api_bones_sdk_macros::l2! { error_catalogs = api_bones_test_service_l2::ERROR_CATALOGS }

// the table, generated by the crate's build script:
//   api_bones_i18n::build::emit_error_catalog_table("catalogs/errors", "<emitter>")
pub const ERROR_CATALOGS: &[(&str /* emitter */, &str /* locale */, &str /* json */)] =
    include!(concat!(env!("OUT_DIR"), "/error_catalog_table.rs"));
```

All of the following is decided in the Rust model and macros:

- **Registration function.** `l2!` emits one `Once`-guarded
  `crate::__api_bones_l2_register()`. It calls
  `api_bones_i18n::register_catalog(emitter, locale, json)` for every row of
  the table.
- **When it runs.** Every `#[export]` of the crate (client constructors, client
  and object methods) and both formatter exports call it as their first
  statement. Registration has therefore run before any export runs and before
  any refusal renders, on wasm32 and in a cdylib alike. No `inventory` is
  involved.
- **Missing `l2!`.** A crate with `#[client]` and no `l2!` fails to compile: the
  `#[export]` expansion names `crate::__api_bones_l2_register`.
- **No catalogs.** A crate with no service catalogs writes
  `l2! { error_catalogs = &[] }`.
- **Server crates are unchanged.** They keep `error_catalogs!` through
  `inventory` (R1).
- **Formatter exports.** `l2!` also generates the crate's formatter exports.
  They call the registration function first and then the shared Rust
  formatter:
  - UniFFI, in the L2 crate's own namespace:
    `format_error(error: Vec<u8>, locale: String, time_zone: Option<String>) ->
    Vec<u8>`. It takes the `bones.sdk.v1.CallError` bytes and answers the
    `FormatResult` bytes. The body is today's `api_bones_sdk_ffi::format_error`,
    moved behind a plain `pub fn` (`api_bones_sdk_ffi::format::format_error_bytes`)
    that both call. The `api_bones_sdk_ffi` UniFFI export of the same name is
    removed (R2).
  - wasm: `resolve_error(error: ResolveInput, locale: String) ->
    Result<Resolved, JsValue>`.
    - `ResolveInput` is `{code, emitter, platform, args}`, the identity fields
      `BonesError` already carries. No bytes cross the wasm binding (sdk-call
      C12).
    - `Resolved` is `{tag, titlePattern, hintPattern?, args}`.
    - Rust negotiates the locale (`negotiate_locale`), walks the key-major
      chain `<emitter>.errors.<code>` → `bones.errors.<code>` →
      `bones.errors.<PLATFORM>` (error-localization C3) and checks the
      arguments (C8). It answers the patterns of the first key that resolves
      and the negotiated platform tag.
    - It refuses with rule `locale_not_loaded` when that tag is not `en` and
      the tag's chunk is not registered for `bones` or for the error's emitter
      (C2).
- **Bones catalogs.** The `bones` catalogs stay embedded in `api-bones-i18n` on
  every native target. Under wasm32, `api-bones-i18n` embeds `bones` `en` and
  the SHA-256 digest of each of the other 28 `bones` locale files. A non-en
  `bones` chunk enters through the hidden wasm export
  `__api_bones_load_bones_catalog(locale, json)`, which accepts the chunk only
  when its digest matches the embedded one. A mismatch is refused, rule
  `catalog_digest`. This keeps error-localization C10 intact: `bones.*` keys
  come only from the package's own catalogs, and a `register_catalog` for
  emitter `bones` is still ignored.
- **Table under wasm32.** When `CARGO_CFG_TARGET_ARCH` is `wasm32`,
  `emit_error_catalog_table` writes the `en` rows only. The other locales reach
  wasm only as the generated chunks of C2. A page that renders English carries
  no other language.

Fixture, test service only (`tests/l2`, not a product surface):

- Emitter `api-bones-test-service`, with catalogs in `tests/l2/catalogs/errors/`
  for all 29 platform locales, plus a `<locale>.sources.json` sidecar for each
  of the 28 non-en locales. They are produced by a `/translate-locales` run and
  checked by `api_bones_i18n::check_error_catalogs` from `tests/l2/build.rs`.
- Two declared codes, declared with `bones.v1.error_args` (error-localization
  C10):

| Code | Platform (Connect) | Args | en `title` / `description` | fr `title` / `description` |
|---|---|---|---|---|
| `WIDGET_LOCKED` | `CONFLICT` (`aborted`) | `holder` string | `Widget locked by {holder}` / `Ask {holder} to release it.` | `Widget verrouillé par {holder}` / `Demandez à {holder} de le libérer.` |
| `WIDGET_EMBARGOED` | `PRECONDITION_FAILED` (`failed_precondition`) | `until` timestamp | `Widget embargoed until {until, date, medium}` / none | `Widget sous embargo jusqu’au {until, date, medium}` / none |

- The fixture server raises a third code, `WIDGET_RETIRED` (platform
  `CONFLICT`). The catalogs do not carry it and the emitter does not declare
  it. It exists to exercise the platform-code fallback (E03).
- The fixture raises each code on `GetWidget` when the scenario scripts it,
  through `with_error_info`.

Per target. Every member is generated; none is written by hand:

| Target | Render a refusal | Make a locale renderable | Not loaded |
|---|---|---|---|
| Rust | the core formatter (sdk-call C12), after the registration prologue | none: the native core embeds every locale | none |
| TypeScript | `formatError(error: BonesError, locale: string, options?: { timeZone?: string }): FormattedError` | `loadErrorCatalog(locale: string): Promise<void>` | `FormatErrorOptionError` rule `locale_not_loaded` |
| Kotlin | `formatError(error: ApiBonesError, locale: String, timeZone: String? = null): FormattedError` | `none: the native core embeds every locale` | none |
| Swift | `formatError(_ error: ApiBonesError, locale: String, timeZone: String? = nil) throws -> FormattedError` | `none: the native core embeds every locale` | none |
| Dart | sdk-call C12 (one Pigeon HostApi call to the native formatter) | none | none |
| Python | sdk-call C12 `format_error` | none | none |
| Go | sdk-call C12 `FormatError` | none | none |

How each member is built:

- **Kotlin and Swift `formatError`** call the L2 crate's UniFFI `format_error`.
  They no longer call `api_bones_sdk_ffi`'s.
- **TypeScript.** `wrapper typescript` emits `formatError` and
  `loadErrorCatalog` from the package root, bound to the package's wasm module.
  - `api-bones-sdk-runtime-ts` provides `makeErrorFormatter(binding)`.
    `formatError` calls `resolve_error` and formats the patterns with
    `@brefwiz/api-bones-i18n` `formatMessage` (tag, args, `timeZone`, default `UTC`).
  - The rest of `format-error.ts` is removed: `registerErrorCatalog`, the
    catalog store and the fallback chain written in TypeScript.
  - TypeScript's `formatError` gains the optional third argument. The two-
    argument sdk-call C12 form stays valid.
- **Dart, Python and Go** reach the same L2 `format_error` with their wrapper
  PRs.

### C2. Lazy loading (TypeScript)

`wrapper typescript` reads `<krate>/catalogs/errors` (service) and the
`api-bones-i18n` catalogs (`bones`), and emits:

- `error-catalogs/<emitter>/<locale>.generated.ts` for each of the 28 non-en
  locales of each emitter, including `bones`. Each is one `export default`
  string holding the catalog JSON as committed, so it is pure data.
- `error-catalogs/loaders.generated.ts`, the loader table, `Record<locale,
  Array<() => Promise<{default: string}>>>`. Each loader is a dynamic
  `import()` of one chunk.

`loadErrorCatalog(locale)` behaves as follows:

- It negotiates the locale in Rust (`negotiate_locale`, through the binding).
- `en`, and any tag that negotiates to `en`, resolves at once and imports
  nothing.
- Any other platform locale imports that locale's chunks once per module
  instance and hands each chunk to wasm: `bones` through
  `__api_bones_load_bones_catalog`, service emitters through `register_catalog`
  (the no-op and conflict rules apply).
- Concurrent calls for one locale share one import per chunk.
- A rejected import rejects the call, and the next call retries. This retry is
  error-localization C1 behavior and is proven there.

Which locales are loaded is kept in the wasm store, so every copy of the
generated package in one module instance shares it. Nothing is kept in
TypeScript.

The following are retired at the E2 retirement node:

- quorumauth `sdk/typescript/scripts/embed-catalogs.mjs`;
- sealwiz's committed catalog copies;
- the `api-bones-connect-ts` `embed-error-catalogs` bin.

Each consumer's migration rides its own E2 change, not this lock's
implementing change.

### C3. Async shape

- Rendering is synchronous on every target except Dart, where it is a `Future`
  (sdk-call C11).
- `loadErrorCatalog` is the only async member, a `Promise<void>`.
- The native targets load nothing and have no counterpart.
- Registration never blocks. `Once` runs on the first export call of the
  process or module instance.

### C4. Typed errors

Error types per target are those of sdk-call C12. The service codes of the
C1 fixture arrive as `Error::emitted` refusals with emitter
`api-bones-test-service`.

No SDK error code is added. Refusals specific to formatting:

| Rule | Where | Raised when |
|---|---|---|
| `locale_not_loaded` | TypeScript `FormatErrorOptionError` (wasm `resolve_error`) | the negotiated locale is not `en` and its `bones` or emitter chunk is not loaded (L02) |
| `catalog_digest` | wasm `__api_bones_load_bones_catalog` (rejects `loadErrorCatalog`) | a `bones` chunk differs from the digest compiled into the module |
| `unknown_time_zone` | every target, unchanged (error-localization C7, sdk-call C12) | an unknown or empty IANA zone |

### C5. Naming

As in sdk-call C10: Rust snake_case, TypeScript camelCase, Kotlin and Swift
lowerCamelCase (Swift argument labels), Dart lowerCamelCase, Python snake_case,
Go MixedCaps. Catalog file names are platform locale codes
(error-localization C10).

### C6. Pagination, retry, streaming

None of these surfaces pages or streams. The refused `GetWidget` of each
scenario is one send under the sdk-call budget (30 s per send, sdk-call C3).
The scripted refusals are not retryable (`aborted` and `failed_precondition`
per sdk-call C4), so one request is served. Formatting and loading send
nothing to the service.

### C7. Layer boundary and packaging

- **Layer 1** per target is that of sdk-call C13.
- **Layer 2** is the Rust crate. `l2!` (in `api-bones-sdk-macros`) owns
  registration and both formatter exports.
- **Wrappers.** `wrapper typescript|kotlin|swift` emit thin calls to those
  exports, plus, for TypeScript, the chunks and the loader table. No wrapper
  holds a locale rule, a key chain or catalog text.
- **TypeScript package.** It ships the C2 chunks next to its wasm. A bundler
  splits them per dynamic `import()`.
- **Native packages.** They embed every locale in the native library and ship
  no catalog files.

### C8. Construction guards (not applicable by construction)

`sdk-error-catalogs-loading` targets TypeScript only:

- Rust and every UniFFI target embed all 29 locales in the native library, so
  a locale that is not loaded cannot be represented there.
- No target is skipped. A native wrapper golden (`api-surface.<lang>.txt` of
  `wrapper kotlin|swift`) has no `loadErrorCatalog` member, and the drift check
  (C10) compares it.
- On wasm32 the `en`-only table is checked by a `api-bones-i18n` unit case
  (`ci-coverage`) that builds the table for `wasm32` and asserts its only
  locale is `en`.

### C9. SPEC.md entries the implementing change adds

These go under `sdk_surfaces`, after `sdk-list-abort`, with `rust` and
`typescript` targets only. Other targets enter per sdk-call C15.

```yaml
  sdk-error-catalogs:
    contract: tests/sdk-call/features/sdk_error_catalogs.feature
    targets:
      rust: {delivery: package, packages: [api-bones-test-service-l2]}
      typescript: {delivery: package, packages: ["@brefwiz/api-bones-test-service-sdk"]}
  sdk-error-catalogs-loading:
    contract: tests/sdk-call/features/sdk_error_catalogs_loading.feature
    targets:
      typescript: {delivery: package, packages: ["@brefwiz/api-bones-test-service-sdk"]}
```

No `l2_methods` entry is added: both features refuse the existing
`contract.v1.WidgetsService/GetWidget` (`get_widget`, `getWidget`).

Path entries under the testkit `internal_behavior_owners`:
- the new op builders (`api-bones-sdk-testkit/src/step` rows `catalog.render`,
  `catalog.load`, `catalog.chunks`);
- the fixture script field for scripted refusals.

### C10. Drift and codegen failure

sdk-call C14 applies to both features. In addition, the lane or the drift
check fails when:

- a `catalog.*` op renders for a target that has no members row
  (`unsupported`);
- a generated chunk, or the loader table, differs from its regeneration from
  the catalog directories, or a non-en platform locale of any emitter has no
  chunk;
- the `bones` digests compiled into wasm differ from the shipped chunks;
- a crate with `#[client]` compiles without `l2!` (`trybuild` compile-fail
  case `l2_missing.rs` in `api-bones-sdk-macros/tests`, with a committed
  `.stderr`);
- a wrapper calls `api_bones_sdk_ffi`'s formatter, or holds a fallback chain or
  catalog text: the wrapper goldens contain no `bones.errors.` string and no
  `registerErrorCatalog`;
- the C8 native golden gains a load member;
- the executed scenario set of a feature differs from its declared set
  (E01-E05, L01-L05).

Unit proof (`make ci-coverage`):
- `__api_bones_l2_register` runs once, before the first export and before the
  first `format_error` called in a fresh test binary;
- `catalog_digest` refusal;
- the wasm32 `en`-only table.

### C11. Evidence

sdk-call C15 applies:
- one generated native suite per feature per target;
- Rust-recorded goldens; the E05 expected text of each locale is read from the
  fixture catalog at golden recording;
- census manifests;
- Kotlin runs on a JVM host and on the Android emulator (API 26, 36);
- Swift runs on a Linux host and on the iOS Simulator (iOS 16, 26), and is
  `unproven` until bw-m-1-host is in `mobile_custody_runners`;
- Dart runs on the Android emulator and the iOS Simulator only;
- Python and Go run on the Linux host lane only.

Every canonical flow has separate Android evidence (Kotlin, Dart) and iOS
evidence (Swift, Dart).

`sdk-error-catalogs-loading` runs in the generated TypeScript lane. The lane
counts chunk imports with a Node module customization hook
(`module.register`) that records every resolved URL under `error-catalogs/`.
No runtime member exists for observation, so no surface is widened for a test.

Members: `docs/sdkspec-sdk-error-catalogs.members.toml` (schema
`bones.sdk.members.v1`, `[[surfaces]]` per language-scoped C1, authored from
C1 only).

### C12. Scenarios

`sdk_error_catalogs.feature` (surface `sdk-error-catalogs`) is tagged
`@library @sdk-call`. Scenarios in file order, Background "the caller is
anonymous":

- **E01 A service refusal renders from the service's own catalog.** The server
  refuses `GetWidget "w1"` as `WIDGET_LOCKED`, holder "ada". The caller gets
  "w1" and is refused with code `WIDGET_LOCKED`, emitter
  `api-bones-test-service`, platform `CONFLICT`, Connect `aborted`. Rendering:
  - `en`: text "Widget locked by ada", hint "Ask ada to release it.";
  - `fr`: text "Widget verrouillé par ada", hint "Demandez à ada de le
    libérer.".
  - The server served 1 request.
- **E02 The viewer's locale is negotiated over the platform locales.** For the
  E01 refusal, "fr-CA" renders the `fr` text and "tlh" renders the `en` text.
- **E03 A service code its catalog does not carry renders from its platform
  code.** `WIDGET_RETIRED`, platform `CONFLICT`, renders as follows:
  - `en`: "Conflict", hint "This change conflicts with another update. Please
    refresh and try again.";
  - `fr`: "Conflit", hint "Ce changement est en conflit avec une autre mise à
    jour. Veuillez actualiser et réessayer.".
- **E04 A timestamp argument renders in the requested time zone, UTC by
  default.** `WIDGET_EMBARGOED`, until `2026-03-01T23:30:00Z`, renders as
  follows:
  - `en` with no zone: "Widget embargoed until Mar 1, 2026", no hint;
  - `en` in "Asia/Tokyo": "Widget embargoed until Mar 2, 2026";
  - `fr` with no zone: "Widget sous embargo jusqu’au 1 mars 2026".
- **E05 Every platform locale renders the service's own text.** This is a
  Scenario Outline over the 29 platform locales. The E01 refusal renders, in
  `<locale>`, the fixture catalog's `WIDGET_LOCKED` title with holder "ada",
  and never another locale's text.
- **E06 A code the service's ty-PF catalog lacks renders the service's English
  text.** The E01 refusal renders in `ty-PF` as the `en` text and hint.
- **E07 A ty-PF text formats its date as fr-PF.** `WIDGET_EMBARGOED`, until
  `2026-03-01T23:30:00Z`, renders in `ty-PF` as "[ty-PF] Widget embargoed until
  1 mars 2026", no hint.

On TypeScript, "renders in `<locale>`" lowers to `await
loadErrorCatalog(locale)` followed by `formatError`. On every other target it
lowers to `formatError` alone (op `catalog.render`).

`sdk_error_catalogs_loading.feature` (surface `sdk-error-catalogs-loading`) is
tagged `@library @sdk-call`. Each scenario uses a fresh module instance of the
package:

- **L01 English renders with no catalog loaded.** The E01 refusal renders in
  `en`. The lane recorded no chunk import.
- **L02 A platform locale not loaded is refused, not rendered in English.**
  `formatError` in "de" before any load throws `FormatErrorOptionError`, rule
  `locale_not_loaded`.
- **L03 Loading a locale imports exactly that locale's chunks and renders
  it.** This is a Scenario Outline over the 28 non-en platform locales.
  `loadErrorCatalog("<locale>")` imports one `bones` chunk and one
  `api-bones-test-service` chunk, both of `<locale>`, and nothing else. The
  E01 refusal then renders the fixture catalog title of `<locale>`. Together
  with L01, this covers all 29 platform locales.
- **L04 Concurrent loads of one locale share one import.** Two concurrent
  `loadErrorCatalog("de")` calls resolve, and the lane recorded one import per
  chunk.
- **L05 A locale tag loads its negotiated platform locale.**
  `loadErrorCatalog("fr-CA")` imports the `fr` chunks, and the E01 refusal
  renders in "fr-CA" with the `fr` text.

### Resolved contradictions

- **R1. Registration mechanism.** `error-localization` C10 registers emitter
  catalogs through `inventory` (`error_catalogs!`), while #310 asks for an
  explicit call. Resolution:
  - Server crates keep `error_catalogs!` through `inventory`, unchanged. A
    server binary is a native executable, where `inventory` is reliable.
  - L2 crates use the explicit `Once` registration of C1. `inventory` is
    unreliable on wasm32 and across a cdylib's dead-code elimination, and an L2
    must behave the same on both.
  - Both write to the one `register_catalog` store.
- **R2. Where `format_error` lives.** `format_error` already exists in
  `api-bones-sdk-ffi/src/format.rs`, while #310 asks for it to be generated in
  every L2 crate. Resolution:
  - The body is reused unchanged behind `format_error_bytes`.
  - The UniFFI export moves to the L2 crate (generated by `l2!`), so the
    registration prologue runs in the same library before rendering.
  - The `api_bones_sdk_ffi` export is removed, so no unregistered path
    remains.
- **R3. The issue attribute syntax.** #310 writes `#[api_bones_sdk::l2(...)]`
  as an attribute. A crate-level custom inner attribute is unstable Rust, so
  the same single naming is the function-like `l2! { error_catalogs = ... }`
  at the crate root (C1).
- **R4. #320 is a duplicate.** It asks for the same P1 to P3 as #310 and #311
  and is closed as their duplicate.
  - Its P4 (a thin `formatError` per language) is the existing sdk-call C12
    member rows plus C1 here.
  - Its P5 (proof corpus) is C11 and C12.
  - Its open question (whether to fold into #301) is moot: this lock is the
    owner.
  - Its G4 review-record backfill is not a surface and stays with its own issue.
- **R5. Lazy loading and the `bones` registry rule.** #311 keeps per-locale
  lazy load, while error-localization C10 resolves `bones.*` keys only from the
  package's own embedded catalogs. Resolution:
  - Under wasm, the non-en `bones` locales are package-owned chunks admitted
    only by digest (C1).
  - Natively, all 29 stay embedded.
- **R6. `tests/l2` has no catalogs.** C1 adds fixture catalogs for all 29
  locales with sidecars (CTO ruling, api-bones#252). Rust-only or en/fr-only
  fixtures are rejected.
- **R7. Mobile target set against `SPEC.md` `sdk_targets`.** As in sdk-call R3
  and C15.

### Parity matrix

Proof commands are those of sdk-call:

| Target | Proof |
|---|---|
| rust | `cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_error_catalogs`, which runs only `sdk_error_catalogs.feature` (language-scoped C2) |
| typescript | `make ci-e2e-typescript-lane` and `make sdk-call-typescript` |
| kotlin | `make sdk-call-kotlin sdk-call-kotlin-android` |
| swift | `make sdk-call-swift sdk-call-swift-ios` |
| dart | `make sdk-call-dart-android sdk-call-dart-ios` |
| python | `make sdk-call-python` |
| go | `make sdk-call-go` |

- Dart, Python and Go cells run from their wrapper PRs ("runs (wrapper PR)",
  language-scoped C5). They are never skipped: no lane exists on this branch.
- Contract IDs number the scenarios of each feature in file order.

| Surface | Target | Kind | Contract ID | Complete | Deferred | Partial | Behavior | Typed errors | Auth | Async | Pagination | Retry/timeout | Streaming | Naming | L1 root | L2 surface | Host evidence | Android evidence | iOS evidence | Proof |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| sdk-error-catalogs | rust | scenario | E01 A service refusal renders from the service's own catalog | true | false | false | C1: emitter key chain step 1, en/fr text and hint | `api_bones_sdk::Error` code WIDGET_LOCKED (CONFLICT, emitter api-bones-test-service) | CallEnv credential source | async fn | n/a | Rust: 30 s budget per send; aborted/failed_precondition not retried | n/a | snake_case, Result | contract.v1 prost (buf) + api-bones-sdk-macros | `api_bones_test_service_l2` get_widget refusal, core formatter after `__api_bones_l2_register` | n/a: native Rust | n/a: not a mobile target | n/a: not a mobile target | `cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_error_catalogs` |
| sdk-error-catalogs | typescript | scenario | E01 A service refusal renders from the service's own catalog | true | false | false | C1: emitter key chain step 1, en/fr text and hint | `BonesError` code WIDGET_LOCKED (CONFLICT, emitter api-bones-test-service) | SdkSession | Promise | n/a | Rust: 30 s budget per send; aborted/failed_precondition not retried | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` get_widget refusal, `formatError(error, locale, { timeZone })` | `make ci-e2e-typescript-lane` (Node) | n/a: not a mobile target | n/a: not a mobile target | `make ci-e2e-typescript-lane` + `make sdk-call-typescript` |
| sdk-error-catalogs | kotlin | scenario | E01 A service refusal renders from the service's own catalog | true | false | false | C1: emitter key chain step 1, en/fr text and hint | `ApiBonesError.Call` code WIDGET_LOCKED (CONFLICT, emitter api-bones-test-service) | FfiHost credential/anonymous/unauthenticated | suspend | n/a | Rust: 30 s budget per send; aborted/failed_precondition not retried | n/a | lowerCamelCase, throws ApiBonesError | protobuf-kotlin-lite (buf.gen.yaml) + uniffi.api_bones_test_service_l2 | `com.brefwiz.apibones.testservice` get_widget refusal, `formatError(error, locale, timeZone)` | `make sdk-call-kotlin` (JVM) | `make sdk-call-kotlin-android` (emulator API 26, 36) | n/a: Kotlin cell is Android | `make sdk-call-kotlin sdk-call-kotlin-android` |
| sdk-error-catalogs | swift | scenario | E01 A service refusal renders from the service's own catalog | true | false | false | C1: emitter key chain step 1, en/fr text and hint | `ApiBonesError.call` code WIDGET_LOCKED (CONFLICT, emitter api-bones-test-service) | FfiHost credential/anonymous/unauthenticated | async throws | n/a | Rust: 30 s budget per send; aborted/failed_precondition not retried | n/a | lowerCamelCase labels, throws ApiBonesError | swift-protobuf (buf.gen.yaml) + uniffi api_bones_test_service_l2.swift | `ApiBonesTestService` get_widget refusal, `formatError(_:locale:timeZone:)` | `make sdk-call-swift` (Linux) | n/a: Swift cell is iOS | `make sdk-call-swift-ios` (Simulator iOS 16, 26), unproven until bw-m-1-host is in mobile_custody_runners | `make sdk-call-swift sdk-call-swift-ios` |
| sdk-error-catalogs | dart | scenario | E01 A service refusal renders from the service's own catalog | true | false | false | C1: emitter key chain step 1, en/fr text and hint; runs (wrapper PR) | `ApiBonesError (CallFailed)` code WIDGET_LOCKED (CONFLICT, emitter api-bones-test-service) | native FfiHost on the platform side; Dart passes no credential (C11) | Future (Pigeon HostApi) | n/a | Rust: 30 s budget per send; aborted/failed_precondition not retried | n/a | lowerCamelCase, named params, throws ApiBonesError | protoc_plugin lib/src/generated/ + pigeons/api_bones_test_service.dart | `api_bones_test_service_sdk` get_widget refusal, `formatError` (Pigeon HostApi to the native L2 `format_error`) | n/a: Pigeon needs a Flutter host; device lanes only | `make sdk-call-dart-android` (emulator API 26, 36) | `make sdk-call-dart-ios` (Simulator iOS 16, 26), unproven until bw-m-1-host is in mobile_custody_runners | `make sdk-call-dart-android sdk-call-dart-ios` |
| sdk-error-catalogs | python | scenario | E01 A service refusal renders from the service's own catalog | true | false | false | C1: emitter key chain step 1, en/fr text and hint; runs (wrapper PR) | `ApiBonesError` code WIDGET_LOCKED (CONFLICT, emitter api-bones-test-service) | FfiHost credential/anonymous/unauthenticated | async def (asyncio) | n/a | Rust: 30 s budget per send; aborted/failed_precondition not retried | n/a | snake_case, raises ApiBonesError | protobuf python (buf.gen.yaml) + uniffi api_bones_test_service_l2.py | `brefwiz_apibones_testservice` get_widget refusal, `format_error` | `make sdk-call-python` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-python` |
| sdk-error-catalogs | go | scenario | E01 A service refusal renders from the service's own catalog | true | false | false | C1: emitter key chain step 1, en/fr text and hint; runs (wrapper PR) | `*Error` (errors.As) code WIDGET_LOCKED (CONFLICT, emitter api-bones-test-service) | FfiHost credential/anonymous/unauthenticated | blocking call bound to ctx | n/a | Rust: 30 s budget per send; aborted/failed_precondition not retried | n/a | MixedCaps, Go initialisms, returns *Error | protoc-gen-go (buf.gen.yaml) + uniffi-bindgen-go fork api_bones_test_service_l2.go | `github.com/brefwiz/apibones/testservice` get_widget refusal, `FormatError` | `make sdk-call-go` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-go` |
| sdk-error-catalogs | rust | scenario | E02 The viewer's locale is negotiated over the platform locales | true | false | false | C1: negotiate_locale in Rust, fr-CA to fr, tlh to en | `api_bones_sdk::Error` code WIDGET_LOCKED (CONFLICT, emitter api-bones-test-service) | CallEnv credential source | async fn | n/a | Rust: 30 s budget per send; aborted/failed_precondition not retried | n/a | snake_case, Result | contract.v1 prost (buf) + api-bones-sdk-macros | `api_bones_test_service_l2` get_widget refusal, core formatter after `__api_bones_l2_register` | n/a: native Rust | n/a: not a mobile target | n/a: not a mobile target | `cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_error_catalogs` |
| sdk-error-catalogs | typescript | scenario | E02 The viewer's locale is negotiated over the platform locales | true | false | false | C1: negotiate_locale in Rust, fr-CA to fr, tlh to en | `BonesError` code WIDGET_LOCKED (CONFLICT, emitter api-bones-test-service) | SdkSession | Promise | n/a | Rust: 30 s budget per send; aborted/failed_precondition not retried | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` get_widget refusal, `formatError(error, locale, { timeZone })` | `make ci-e2e-typescript-lane` (Node) | n/a: not a mobile target | n/a: not a mobile target | `make ci-e2e-typescript-lane` + `make sdk-call-typescript` |
| sdk-error-catalogs | kotlin | scenario | E02 The viewer's locale is negotiated over the platform locales | true | false | false | C1: negotiate_locale in Rust, fr-CA to fr, tlh to en | `ApiBonesError.Call` code WIDGET_LOCKED (CONFLICT, emitter api-bones-test-service) | FfiHost credential/anonymous/unauthenticated | suspend | n/a | Rust: 30 s budget per send; aborted/failed_precondition not retried | n/a | lowerCamelCase, throws ApiBonesError | protobuf-kotlin-lite (buf.gen.yaml) + uniffi.api_bones_test_service_l2 | `com.brefwiz.apibones.testservice` get_widget refusal, `formatError(error, locale, timeZone)` | `make sdk-call-kotlin` (JVM) | `make sdk-call-kotlin-android` (emulator API 26, 36) | n/a: Kotlin cell is Android | `make sdk-call-kotlin sdk-call-kotlin-android` |
| sdk-error-catalogs | swift | scenario | E02 The viewer's locale is negotiated over the platform locales | true | false | false | C1: negotiate_locale in Rust, fr-CA to fr, tlh to en | `ApiBonesError.call` code WIDGET_LOCKED (CONFLICT, emitter api-bones-test-service) | FfiHost credential/anonymous/unauthenticated | async throws | n/a | Rust: 30 s budget per send; aborted/failed_precondition not retried | n/a | lowerCamelCase labels, throws ApiBonesError | swift-protobuf (buf.gen.yaml) + uniffi api_bones_test_service_l2.swift | `ApiBonesTestService` get_widget refusal, `formatError(_:locale:timeZone:)` | `make sdk-call-swift` (Linux) | n/a: Swift cell is iOS | `make sdk-call-swift-ios` (Simulator iOS 16, 26), unproven until bw-m-1-host is in mobile_custody_runners | `make sdk-call-swift sdk-call-swift-ios` |
| sdk-error-catalogs | dart | scenario | E02 The viewer's locale is negotiated over the platform locales | true | false | false | C1: negotiate_locale in Rust, fr-CA to fr, tlh to en; runs (wrapper PR) | `ApiBonesError (CallFailed)` code WIDGET_LOCKED (CONFLICT, emitter api-bones-test-service) | native FfiHost on the platform side; Dart passes no credential (C11) | Future (Pigeon HostApi) | n/a | Rust: 30 s budget per send; aborted/failed_precondition not retried | n/a | lowerCamelCase, named params, throws ApiBonesError | protoc_plugin lib/src/generated/ + pigeons/api_bones_test_service.dart | `api_bones_test_service_sdk` get_widget refusal, `formatError` (Pigeon HostApi to the native L2 `format_error`) | n/a: Pigeon needs a Flutter host; device lanes only | `make sdk-call-dart-android` (emulator API 26, 36) | `make sdk-call-dart-ios` (Simulator iOS 16, 26), unproven until bw-m-1-host is in mobile_custody_runners | `make sdk-call-dart-android sdk-call-dart-ios` |
| sdk-error-catalogs | python | scenario | E02 The viewer's locale is negotiated over the platform locales | true | false | false | C1: negotiate_locale in Rust, fr-CA to fr, tlh to en; runs (wrapper PR) | `ApiBonesError` code WIDGET_LOCKED (CONFLICT, emitter api-bones-test-service) | FfiHost credential/anonymous/unauthenticated | async def (asyncio) | n/a | Rust: 30 s budget per send; aborted/failed_precondition not retried | n/a | snake_case, raises ApiBonesError | protobuf python (buf.gen.yaml) + uniffi api_bones_test_service_l2.py | `brefwiz_apibones_testservice` get_widget refusal, `format_error` | `make sdk-call-python` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-python` |
| sdk-error-catalogs | go | scenario | E02 The viewer's locale is negotiated over the platform locales | true | false | false | C1: negotiate_locale in Rust, fr-CA to fr, tlh to en; runs (wrapper PR) | `*Error` (errors.As) code WIDGET_LOCKED (CONFLICT, emitter api-bones-test-service) | FfiHost credential/anonymous/unauthenticated | blocking call bound to ctx | n/a | Rust: 30 s budget per send; aborted/failed_precondition not retried | n/a | MixedCaps, Go initialisms, returns *Error | protoc-gen-go (buf.gen.yaml) + uniffi-bindgen-go fork api_bones_test_service_l2.go | `github.com/brefwiz/apibones/testservice` get_widget refusal, `FormatError` | `make sdk-call-go` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-go` |
| sdk-error-catalogs | rust | scenario | E03 A service code its catalog does not carry renders from its platform code | true | false | false | C1: chain step 3 bones.errors.CONFLICT | `api_bones_sdk::Error` code WIDGET_RETIRED (CONFLICT, emitter api-bones-test-service) | CallEnv credential source | async fn | n/a | Rust: 30 s budget per send; aborted/failed_precondition not retried | n/a | snake_case, Result | contract.v1 prost (buf) + api-bones-sdk-macros | `api_bones_test_service_l2` get_widget refusal, core formatter after `__api_bones_l2_register` | n/a: native Rust | n/a: not a mobile target | n/a: not a mobile target | `cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_error_catalogs` |
| sdk-error-catalogs | typescript | scenario | E03 A service code its catalog does not carry renders from its platform code | true | false | false | C1: chain step 3 bones.errors.CONFLICT | `BonesError` code WIDGET_RETIRED (CONFLICT, emitter api-bones-test-service) | SdkSession | Promise | n/a | Rust: 30 s budget per send; aborted/failed_precondition not retried | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` get_widget refusal, `formatError(error, locale, { timeZone })` | `make ci-e2e-typescript-lane` (Node) | n/a: not a mobile target | n/a: not a mobile target | `make ci-e2e-typescript-lane` + `make sdk-call-typescript` |
| sdk-error-catalogs | kotlin | scenario | E03 A service code its catalog does not carry renders from its platform code | true | false | false | C1: chain step 3 bones.errors.CONFLICT | `ApiBonesError.Call` code WIDGET_RETIRED (CONFLICT, emitter api-bones-test-service) | FfiHost credential/anonymous/unauthenticated | suspend | n/a | Rust: 30 s budget per send; aborted/failed_precondition not retried | n/a | lowerCamelCase, throws ApiBonesError | protobuf-kotlin-lite (buf.gen.yaml) + uniffi.api_bones_test_service_l2 | `com.brefwiz.apibones.testservice` get_widget refusal, `formatError(error, locale, timeZone)` | `make sdk-call-kotlin` (JVM) | `make sdk-call-kotlin-android` (emulator API 26, 36) | n/a: Kotlin cell is Android | `make sdk-call-kotlin sdk-call-kotlin-android` |
| sdk-error-catalogs | swift | scenario | E03 A service code its catalog does not carry renders from its platform code | true | false | false | C1: chain step 3 bones.errors.CONFLICT | `ApiBonesError.call` code WIDGET_RETIRED (CONFLICT, emitter api-bones-test-service) | FfiHost credential/anonymous/unauthenticated | async throws | n/a | Rust: 30 s budget per send; aborted/failed_precondition not retried | n/a | lowerCamelCase labels, throws ApiBonesError | swift-protobuf (buf.gen.yaml) + uniffi api_bones_test_service_l2.swift | `ApiBonesTestService` get_widget refusal, `formatError(_:locale:timeZone:)` | `make sdk-call-swift` (Linux) | n/a: Swift cell is iOS | `make sdk-call-swift-ios` (Simulator iOS 16, 26), unproven until bw-m-1-host is in mobile_custody_runners | `make sdk-call-swift sdk-call-swift-ios` |
| sdk-error-catalogs | dart | scenario | E03 A service code its catalog does not carry renders from its platform code | true | false | false | C1: chain step 3 bones.errors.CONFLICT; runs (wrapper PR) | `ApiBonesError (CallFailed)` code WIDGET_RETIRED (CONFLICT, emitter api-bones-test-service) | native FfiHost on the platform side; Dart passes no credential (C11) | Future (Pigeon HostApi) | n/a | Rust: 30 s budget per send; aborted/failed_precondition not retried | n/a | lowerCamelCase, named params, throws ApiBonesError | protoc_plugin lib/src/generated/ + pigeons/api_bones_test_service.dart | `api_bones_test_service_sdk` get_widget refusal, `formatError` (Pigeon HostApi to the native L2 `format_error`) | n/a: Pigeon needs a Flutter host; device lanes only | `make sdk-call-dart-android` (emulator API 26, 36) | `make sdk-call-dart-ios` (Simulator iOS 16, 26), unproven until bw-m-1-host is in mobile_custody_runners | `make sdk-call-dart-android sdk-call-dart-ios` |
| sdk-error-catalogs | python | scenario | E03 A service code its catalog does not carry renders from its platform code | true | false | false | C1: chain step 3 bones.errors.CONFLICT; runs (wrapper PR) | `ApiBonesError` code WIDGET_RETIRED (CONFLICT, emitter api-bones-test-service) | FfiHost credential/anonymous/unauthenticated | async def (asyncio) | n/a | Rust: 30 s budget per send; aborted/failed_precondition not retried | n/a | snake_case, raises ApiBonesError | protobuf python (buf.gen.yaml) + uniffi api_bones_test_service_l2.py | `brefwiz_apibones_testservice` get_widget refusal, `format_error` | `make sdk-call-python` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-python` |
| sdk-error-catalogs | go | scenario | E03 A service code its catalog does not carry renders from its platform code | true | false | false | C1: chain step 3 bones.errors.CONFLICT; runs (wrapper PR) | `*Error` (errors.As) code WIDGET_RETIRED (CONFLICT, emitter api-bones-test-service) | FfiHost credential/anonymous/unauthenticated | blocking call bound to ctx | n/a | Rust: 30 s budget per send; aborted/failed_precondition not retried | n/a | MixedCaps, Go initialisms, returns *Error | protoc-gen-go (buf.gen.yaml) + uniffi-bindgen-go fork api_bones_test_service_l2.go | `github.com/brefwiz/apibones/testservice` get_widget refusal, `FormatError` | `make sdk-call-go` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-go` |
| sdk-error-catalogs | rust | scenario | E04 A timestamp argument renders in the requested time zone, UTC by default | true | false | false | C1: date medium, UTC default, Asia/Tokyo | `api_bones_sdk::Error` code WIDGET_EMBARGOED (PRECONDITION_FAILED, emitter api-bones-test-service) | CallEnv credential source | async fn | n/a | Rust: 30 s budget per send; aborted/failed_precondition not retried | n/a | snake_case, Result | contract.v1 prost (buf) + api-bones-sdk-macros | `api_bones_test_service_l2` get_widget refusal, core formatter after `__api_bones_l2_register` | n/a: native Rust | n/a: not a mobile target | n/a: not a mobile target | `cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_error_catalogs` |
| sdk-error-catalogs | typescript | scenario | E04 A timestamp argument renders in the requested time zone, UTC by default | true | false | false | C1: date medium, UTC default, Asia/Tokyo | `BonesError` code WIDGET_EMBARGOED (PRECONDITION_FAILED, emitter api-bones-test-service) | SdkSession | Promise | n/a | Rust: 30 s budget per send; aborted/failed_precondition not retried | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` get_widget refusal, `formatError(error, locale, { timeZone })` | `make ci-e2e-typescript-lane` (Node) | n/a: not a mobile target | n/a: not a mobile target | `make ci-e2e-typescript-lane` + `make sdk-call-typescript` |
| sdk-error-catalogs | kotlin | scenario | E04 A timestamp argument renders in the requested time zone, UTC by default | true | false | false | C1: date medium, UTC default, Asia/Tokyo | `ApiBonesError.Call` code WIDGET_EMBARGOED (PRECONDITION_FAILED, emitter api-bones-test-service) | FfiHost credential/anonymous/unauthenticated | suspend | n/a | Rust: 30 s budget per send; aborted/failed_precondition not retried | n/a | lowerCamelCase, throws ApiBonesError | protobuf-kotlin-lite (buf.gen.yaml) + uniffi.api_bones_test_service_l2 | `com.brefwiz.apibones.testservice` get_widget refusal, `formatError(error, locale, timeZone)` | `make sdk-call-kotlin` (JVM) | `make sdk-call-kotlin-android` (emulator API 26, 36) | n/a: Kotlin cell is Android | `make sdk-call-kotlin sdk-call-kotlin-android` |
| sdk-error-catalogs | swift | scenario | E04 A timestamp argument renders in the requested time zone, UTC by default | true | false | false | C1: date medium, UTC default, Asia/Tokyo | `ApiBonesError.call` code WIDGET_EMBARGOED (PRECONDITION_FAILED, emitter api-bones-test-service) | FfiHost credential/anonymous/unauthenticated | async throws | n/a | Rust: 30 s budget per send; aborted/failed_precondition not retried | n/a | lowerCamelCase labels, throws ApiBonesError | swift-protobuf (buf.gen.yaml) + uniffi api_bones_test_service_l2.swift | `ApiBonesTestService` get_widget refusal, `formatError(_:locale:timeZone:)` | `make sdk-call-swift` (Linux) | n/a: Swift cell is iOS | `make sdk-call-swift-ios` (Simulator iOS 16, 26), unproven until bw-m-1-host is in mobile_custody_runners | `make sdk-call-swift sdk-call-swift-ios` |
| sdk-error-catalogs | dart | scenario | E04 A timestamp argument renders in the requested time zone, UTC by default | true | false | false | C1: date medium, UTC default, Asia/Tokyo; runs (wrapper PR) | `ApiBonesError (CallFailed)` code WIDGET_EMBARGOED (PRECONDITION_FAILED, emitter api-bones-test-service) | native FfiHost on the platform side; Dart passes no credential (C11) | Future (Pigeon HostApi) | n/a | Rust: 30 s budget per send; aborted/failed_precondition not retried | n/a | lowerCamelCase, named params, throws ApiBonesError | protoc_plugin lib/src/generated/ + pigeons/api_bones_test_service.dart | `api_bones_test_service_sdk` get_widget refusal, `formatError` (Pigeon HostApi to the native L2 `format_error`) | n/a: Pigeon needs a Flutter host; device lanes only | `make sdk-call-dart-android` (emulator API 26, 36) | `make sdk-call-dart-ios` (Simulator iOS 16, 26), unproven until bw-m-1-host is in mobile_custody_runners | `make sdk-call-dart-android sdk-call-dart-ios` |
| sdk-error-catalogs | python | scenario | E04 A timestamp argument renders in the requested time zone, UTC by default | true | false | false | C1: date medium, UTC default, Asia/Tokyo; runs (wrapper PR) | `ApiBonesError` code WIDGET_EMBARGOED (PRECONDITION_FAILED, emitter api-bones-test-service) | FfiHost credential/anonymous/unauthenticated | async def (asyncio) | n/a | Rust: 30 s budget per send; aborted/failed_precondition not retried | n/a | snake_case, raises ApiBonesError | protobuf python (buf.gen.yaml) + uniffi api_bones_test_service_l2.py | `brefwiz_apibones_testservice` get_widget refusal, `format_error` | `make sdk-call-python` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-python` |
| sdk-error-catalogs | go | scenario | E04 A timestamp argument renders in the requested time zone, UTC by default | true | false | false | C1: date medium, UTC default, Asia/Tokyo; runs (wrapper PR) | `*Error` (errors.As) code WIDGET_EMBARGOED (PRECONDITION_FAILED, emitter api-bones-test-service) | FfiHost credential/anonymous/unauthenticated | blocking call bound to ctx | n/a | Rust: 30 s budget per send; aborted/failed_precondition not retried | n/a | MixedCaps, Go initialisms, returns *Error | protoc-gen-go (buf.gen.yaml) + uniffi-bindgen-go fork api_bones_test_service_l2.go | `github.com/brefwiz/apibones/testservice` get_widget refusal, `FormatError` | `make sdk-call-go` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-go` |
| sdk-error-catalogs | rust | scenario | E05 Every platform locale renders the service's own text | true | false | false | C1/C2: 29-locale outline, service title per locale | `api_bones_sdk::Error` code WIDGET_LOCKED (CONFLICT, emitter api-bones-test-service) | CallEnv credential source | async fn | n/a | Rust: 30 s budget per send; aborted/failed_precondition not retried | n/a | snake_case, Result | contract.v1 prost (buf) + api-bones-sdk-macros | `api_bones_test_service_l2` get_widget refusal, core formatter after `__api_bones_l2_register` | n/a: native Rust | n/a: not a mobile target | n/a: not a mobile target | `cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_error_catalogs` |
| sdk-error-catalogs | typescript | scenario | E05 Every platform locale renders the service's own text | true | false | false | C1/C2: 29-locale outline, service title per locale | `BonesError` code WIDGET_LOCKED (CONFLICT, emitter api-bones-test-service) | SdkSession | Promise | n/a | Rust: 30 s budget per send; aborted/failed_precondition not retried | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` get_widget refusal, `formatError(error, locale, { timeZone })` | `make ci-e2e-typescript-lane` (Node) | n/a: not a mobile target | n/a: not a mobile target | `make ci-e2e-typescript-lane` + `make sdk-call-typescript` |
| sdk-error-catalogs | kotlin | scenario | E05 Every platform locale renders the service's own text | true | false | false | C1/C2: 29-locale outline, service title per locale | `ApiBonesError.Call` code WIDGET_LOCKED (CONFLICT, emitter api-bones-test-service) | FfiHost credential/anonymous/unauthenticated | suspend | n/a | Rust: 30 s budget per send; aborted/failed_precondition not retried | n/a | lowerCamelCase, throws ApiBonesError | protobuf-kotlin-lite (buf.gen.yaml) + uniffi.api_bones_test_service_l2 | `com.brefwiz.apibones.testservice` get_widget refusal, `formatError(error, locale, timeZone)` | `make sdk-call-kotlin` (JVM) | `make sdk-call-kotlin-android` (emulator API 26, 36) | n/a: Kotlin cell is Android | `make sdk-call-kotlin sdk-call-kotlin-android` |
| sdk-error-catalogs | swift | scenario | E05 Every platform locale renders the service's own text | true | false | false | C1/C2: 29-locale outline, service title per locale | `ApiBonesError.call` code WIDGET_LOCKED (CONFLICT, emitter api-bones-test-service) | FfiHost credential/anonymous/unauthenticated | async throws | n/a | Rust: 30 s budget per send; aborted/failed_precondition not retried | n/a | lowerCamelCase labels, throws ApiBonesError | swift-protobuf (buf.gen.yaml) + uniffi api_bones_test_service_l2.swift | `ApiBonesTestService` get_widget refusal, `formatError(_:locale:timeZone:)` | `make sdk-call-swift` (Linux) | n/a: Swift cell is iOS | `make sdk-call-swift-ios` (Simulator iOS 16, 26), unproven until bw-m-1-host is in mobile_custody_runners | `make sdk-call-swift sdk-call-swift-ios` |
| sdk-error-catalogs | dart | scenario | E05 Every platform locale renders the service's own text | true | false | false | C1/C2: 29-locale outline, service title per locale; runs (wrapper PR) | `ApiBonesError (CallFailed)` code WIDGET_LOCKED (CONFLICT, emitter api-bones-test-service) | native FfiHost on the platform side; Dart passes no credential (C11) | Future (Pigeon HostApi) | n/a | Rust: 30 s budget per send; aborted/failed_precondition not retried | n/a | lowerCamelCase, named params, throws ApiBonesError | protoc_plugin lib/src/generated/ + pigeons/api_bones_test_service.dart | `api_bones_test_service_sdk` get_widget refusal, `formatError` (Pigeon HostApi to the native L2 `format_error`) | n/a: Pigeon needs a Flutter host; device lanes only | `make sdk-call-dart-android` (emulator API 26, 36) | `make sdk-call-dart-ios` (Simulator iOS 16, 26), unproven until bw-m-1-host is in mobile_custody_runners | `make sdk-call-dart-android sdk-call-dart-ios` |
| sdk-error-catalogs | python | scenario | E05 Every platform locale renders the service's own text | true | false | false | C1/C2: 29-locale outline, service title per locale; runs (wrapper PR) | `ApiBonesError` code WIDGET_LOCKED (CONFLICT, emitter api-bones-test-service) | FfiHost credential/anonymous/unauthenticated | async def (asyncio) | n/a | Rust: 30 s budget per send; aborted/failed_precondition not retried | n/a | snake_case, raises ApiBonesError | protobuf python (buf.gen.yaml) + uniffi api_bones_test_service_l2.py | `brefwiz_apibones_testservice` get_widget refusal, `format_error` | `make sdk-call-python` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-python` |
| sdk-error-catalogs | go | scenario | E05 Every platform locale renders the service's own text | true | false | false | C1/C2: 29-locale outline, service title per locale; runs (wrapper PR) | `*Error` (errors.As) code WIDGET_LOCKED (CONFLICT, emitter api-bones-test-service) | FfiHost credential/anonymous/unauthenticated | blocking call bound to ctx | n/a | Rust: 30 s budget per send; aborted/failed_precondition not retried | n/a | MixedCaps, Go initialisms, returns *Error | protoc-gen-go (buf.gen.yaml) + uniffi-bindgen-go fork api_bones_test_service_l2.go | `github.com/brefwiz/apibones/testservice` get_widget refusal, `FormatError` | `make sdk-call-go` (Linux host) | n/a: not a mobile target | n/a: not a mobile target | `make sdk-call-go` |
| sdk-error-catalogs-loading | typescript | scenario | L01 English renders with no catalog loaded | true | false | false | C2: en ready, zero chunk imports | `BonesError`: none (call succeeds) | SdkSession | sync function | n/a | n/a: sends nothing to the service; a rejected import retries on the next call (error-localization C1) | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` `formatError(error, "en")` | `make ci-e2e-typescript-lane` (Node) | n/a: not a mobile target | n/a: not a mobile target | `make ci-e2e-typescript-lane` + `make sdk-call-typescript` |
| sdk-error-catalogs-loading | typescript | scenario | L02 A platform locale not loaded is refused, not rendered in English | true | false | false | C2/C4: resolve_error refuses locale_not_loaded | `BonesError` code `FormatErrorOptionError` rule locale_not_loaded | SdkSession | sync function | n/a | n/a: sends nothing to the service; a rejected import retries on the next call (error-localization C1) | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` `formatError(error, "de")` | `make ci-e2e-typescript-lane` (Node) | n/a: not a mobile target | n/a: not a mobile target | `make ci-e2e-typescript-lane` + `make sdk-call-typescript` |
| sdk-error-catalogs-loading | typescript | scenario | L03 Loading a locale imports exactly that locale's chunks and renders it | true | false | false | C2: 28-locale outline, one bones + one service chunk each | `BonesError`: none (call succeeds) | SdkSession | Promise | n/a | n/a: sends nothing to the service; a rejected import retries on the next call (error-localization C1) | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` `loadErrorCatalog(locale)` then `formatError` | `make ci-e2e-typescript-lane` (Node) | n/a: not a mobile target | n/a: not a mobile target | `make ci-e2e-typescript-lane` + `make sdk-call-typescript` |
| sdk-error-catalogs-loading | typescript | scenario | L04 Concurrent loads of one locale share one import | true | false | false | C2: shared in-flight import per chunk | `BonesError`: none (call succeeds) | SdkSession | Promise | n/a | n/a: sends nothing to the service; a rejected import retries on the next call (error-localization C1) | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` `loadErrorCatalog("de")` x2 | `make ci-e2e-typescript-lane` (Node) | n/a: not a mobile target | n/a: not a mobile target | `make ci-e2e-typescript-lane` + `make sdk-call-typescript` |
| sdk-error-catalogs-loading | typescript | scenario | L05 A locale tag loads its negotiated platform locale | true | false | false | C2: fr-CA loads fr chunks | `BonesError`: none (call succeeds) | SdkSession | Promise | n/a | n/a: sends nothing to the service; a rejected import retries on the next call (error-localization C1) | n/a | camelCase, throws | `generated/contract/v1/*_pb.ts` + wasm binding | `@brefwiz/api-bones-test-service-sdk` `loadErrorCatalog("fr-CA")` | `make ci-e2e-typescript-lane` (Node) | n/a: not a mobile target | n/a: not a mobile target | `make ci-e2e-typescript-lane` + `make sdk-call-typescript` |

Cells: 40 (5 scenarios × 7 targets + 5 scenarios × 1 target), each once.
Open questions: 0
Contradictions: 0
Deferred cells: 0
Partial cells: 0
