# SDKSpec — language-scoped features (#302)

Contract for which generated lane runs which feature of the sdk-call family.
A scenario whose concept exists in only some languages lives in a feature of
its own whose surface names those languages; no lane skips, tags out or owes
a scenario. Implementation input for the ImplementationSpec; it owns no
implementation, architecture or QA verdict.

## Sources

- Locked ADO: api-bones epic #242 and issue #302 (scenarios that do not apply
  to every language move to a feature/surface scoped to the languages where
  the concept exists; never a per-language skip tag; owed lists deleted).
- Governing lock: `docs/sdkspec-sdk-call.md` (sdk-call, 630 cells): C14 (a
  skip tag is red; the executed set equals the declared set), C15 (program,
  generated native suites, a wrapper language enters `SPEC.md` in the change
  that ships its wrapper, generated suite and green lane) and R8 (the Go
  draft's owed skips for S73 and S78 are dropped: settled there, not here).
  `docs/sdkspec-sdk-object.md` R1 already cites this rule for
  `sdk-object-release`.
- Mobile architecture, brefwiz-architecture@a7597443428f8504ca5366c4ecfd49d8f627b017:
  `atlas/adr/keys-substrate-plumbing.md` § sdk-surfaces-and-gherkin-closure
  decision 7 (closure per declared target). Dart is declared by the governed
  locks, so the mobile gate applies to every feature this rule scopes.
- Rulings: user 2026-11-29 "generated for all languages, never TS-only or a
  hand-written per-language layer" (scope is a property of the surface, not
  of a lane); CTO 2026-11-22 "everything goes to the Rust core".
- Code read, api-bones@d592b12b56e230e0351c15fb8f0dd603bdb28e26
  (feat/lane-typescript, PR #353, parent fe4087fab269bd5dbea873eba9b495e7ba7ade2e
  = rc): `api-bones-sdk-testkit/src/compile.rs` (`TS_ONLY_TAG`, `ts_only`,
  `SKIP_TAGS`), `api-bones-sdk-call-gen/src/tests/core.rs:587` (golden
  recording drops `ts_only` features), `tests/sdk-call/rust/src/corpus.rs:118`
  and `src/suite.rs:182,203` (lane corpus drops them),
  `tests/sdk-call/rust/tests/world.rs` (formerly `sdk_call.rs:2217`) (`skip_tags: ["wip",
  "ts-sdk-only"]`), `docs/sdkspec-sdk-call.members.toml` (`surface`,
  `targets`), `docs/sdkspec-sdk-object.members.toml`.

## SDKSpec

Status: locked
SPEC revision: the #353 commit that adds this file, whose parent is
fe4087fab269bd5dbea873eba9b495e7ba7ade2e (rc); `SPEC.md` blob
17937349fc152f34ed2b61f7b6c5475d90524e8b (`git hash-object SPEC.md` in the
#353 worktree: blob 3bead9e7059d87ccb3de7827362f86573a765ab6 of d592b12b plus
the A1 `internal_behavior_owners` path entries of the push-2 ruling, the surface stanzas and testkit path entries of the sibling C9 sections, and the `l2_methods` stated per surface by the sdk-architect ruling on per-export surfaces (re-pin)).
Re-pinned at the #379 commit (parent 5c7cfdb6c36e167e4eb77070c90c5f7d8f9e881f)
that adds `sdk_object_hold.feature` to C5 and the scope matrix: `SPEC.md` blob
45594ca27e731a060bba4fc227baa9666de41e56, the blob the sdk-object lock pins
(its C9 `sdk-object-hold` stanza and `contract.v1.EventsService/Watch`
`l2_methods` entries). Re-pinned 2026-12-06 at the same commit to blob
be2f217d8425d51cde7d0133c735937273620beb, which only adds the
`sdk-cookie-jar` comment to 45594ca2. No scope changes: sdk-cookie-jar keeps
its rust and typescript targets. The lock
is valid only while `git rev-parse <reviewed commit>:SPEC.md` equals the
re-pinned blob, except for the surface stanzas the sibling locks name (C6) and the
testkit path entries C6 names. Any other `SPEC.md` change needs a re-pin by
sdk-architect before the lock is used.
SDK targets: [rust, typescript, kotlin, swift, dart, python, go]
SDK surfaces: none added. The rule scopes the features of the surfaces of
`docs/sdkspec-sdk-call.md`, `docs/sdkspec-sdk-object.md`,
`docs/sdkspec-sdk-error-catalogs.md`, `docs/sdkspec-browser-host.md` and
`docs/sdkspec-node-transport.md` whose
contract lies in `tests/sdk-call/features/` (C5).

Normalized by `spec-load --sdk-surfaces` at that blob: `languages: [rust,
typescript]`; the one surface with a contract in `tests/sdk-call/features/` is
`sdk-call` (rust, typescript). No RPC endpoint; the matrix is feature ×
target scope cells only: 8 features × 7 targets = 56 cells, each once. No
mobile pilot allowlist, no deferred endpoint, no deferred cell, no partial
cell.

### C1. Scope rule

The language scope of a feature `F` in `tests/sdk-call/features/` is

  scope(F) = targets(`SPEC.md` `sdk_surfaces` stanza whose `contract` is F)
           ∪ targets(every members-file surface entry whose `contract` is F)

- Exactly one `SPEC.md` stanza names `F` as its `contract`. None (an orphan
  feature) or two is a compile error of the program compiler naming `F`.
- A members file (`docs/sdkspec-*.members.toml`, schema
  `bones.sdk.members.v1`) declares its surfaces as `[[surfaces]]` entries
  (`id`, `contract`, `targets`), placed after the top-level keys and before
  the first target table. A members file without `[[surfaces]]` declares one
  entry: `id = surface`, `contract` = the `SPEC.md` contract of that surface,
  `targets = targets` (the sdk-call members file reads this way and is not
  edited). An entry whose `id` has no `SPEC.md` stanza, or whose `contract`
  differs from that stanza's, is a compile error.
- A target in scope(F) through a members file only (not yet in `SPEC.md`) is
  a target whose wrapper language enters `SPEC.md` in the change that ships
  its wrapper, generated suite and green lane (sdk-call C15). Its lane runs F
  from the moment the members entry lists it; a missing member row for an op
  F renders is `unsupported`, red (sdk-call C14).
- Scope is the only selector. A feature, scenario or rule carries no
  language tag. The compiler refuses `@ts-sdk-only` and every tag of the form
  `@<word>-only` or `@not-<word>` anywhere in a feature of
  `tests/sdk-call/features/` (compile error naming the tag and the line);
  `SKIP_TAGS` (`wip`, `skip`, `ignore`) stay refused as today.

### C2. Program compiler and lanes

- `api-bones-sdk-testkit/src/compile.rs`: `TS_ONLY_TAG` and `ts_only` are
  removed. A new `scope(feature_path, spec_md, members_files) ->
  Result<BTreeSet<Target>, CompileError>` implements C1 and is the one place a
  lane learns its features. `ts_only`'s callers move to it:
  `api-bones-sdk-call-gen/src/tests/core.rs` (golden recording and native
  suite emission keep a feature iff the target is in scope; golden recording
  is the Rust direct lane, so it keeps a feature iff `rust` is in scope) and
  `tests/sdk-call/rust/src/corpus.rs` (`Corpus::load(directory, target)`).
- `tests/sdk-call/rust/tests/literal_*.rs` (one target per feature; shared steps in `world.rs`): each runs its own feature of
  `tests/sdk-call/features/` whose scope holds `rust`; `TwoPass.skip_tags` becomes `vec![]` (the `"wip"` and
  `"ts-sdk-only"` entries go: a skip tag never reaches a lane because the
  compiler refuses it first). `suite.rs` doc comments at l.182 and l.203 say
  scope, not `@ts-sdk-only`.
- `api-bones-sdk-call-gen tests <lang>` and `lane <lang>` take
  `--members <file>` repeatable (default: every `docs/sdkspec-*.members.toml`),
  and read `SPEC.md` from the repository root.
- Each lane's census manifest records `scope: {<feature>: [targets]}` for the
  features it ran. The executed feature set of a lane equals
  `{F : lane target ∈ scope(F)}` and the executed scenario set of each F equals
  its declared set (sdk-call C14, per feature).
- Each export of `tests/l2/src/lib.rs` names its own surface, and a lane's
  census requires only the exports whose surface contract that lane ran: the
  surface's targets are `scope`, `SPEC.md` `sdk_surfaces` united with the
  members-file `[[surfaces]]`, never a list copied into a generator. The
  surfaces are `sdk-call` (`NumbersClient`: `list`, `clamp`, `echo_fields`,
  `MAX_PAGE_SIZE`; `get_widget`, `list_widget_parts`, `batch_get_widgets`,
  `EventsClient.watch`), `sdk-object` (`open_view`, `same_widget`,
  `live_views`, the `WidgetView` methods, `Label.text`), `sdk-host-capability`
  (`remember_widget`) and `sdk-browser-host` (`recalled_widget_name`,
  `remember_draft`, `draft`, `open_session`, `who_am_i`, `SessionClient`). The
  last is TypeScript alone, so `SessionClient` appears in no other target's
  wrapper, ffi lane or census; the raw uniffi `SessionClientFfi` stays and the
  wrapper goldens `api-surface.<lang>.txt` are its contract. The `l2_methods`
  of `SPEC.md` are stated per surface. A stanza that declares an endpoint
  lists the full set of names the wrapper snapshot exports for that endpoint,
  those of other surfaces included (brefwiz-feature-closure
  `wrapper/snapshot.rs` l.70-88). The export's own surface above still owns
  its behaviour.

### C3. Typed failures

Build-time only, `CompileError::Build` with the feature path and line:
`orphan feature`, `two surfaces own <F>`, `members surface <id> has no
SPEC.md stanza`, `members contract differs from SPEC.md for <id>`,
`language tag @<tag> is not a selector; scope comes from SPEC.md and the
members file`. No SDK error code is added; no runtime surface changes.

### C4. Out of scope (handed off)

Hand-written lanes keep their tags until their owner moves them: the 13
`tests/features/*.feature` tagged `@ts-sdk-only` (connect and runtime lanes
under `tests/rust`, `tests/typescript`) and the five
`tests/sdk-wasm/features/*.feature` (hand TypeScript cucumber lane, selected
by `paths` in `tests/sdk-wasm/typescript/cucumber.cjs`) are handed to brefwiz
e8 separately, with the feature-surface closure gate that reads the tag. This
lock changes only the generated sdk-call lanes and the program compiler.
The Go `owed_test.go` and Python `NOT_YET_BOUND` lists named by #302 were
retired by sdk-call R8 (S73, S78 run on every target); the two remaining
concepts move as follows: `browserHost` to `docs/sdkspec-browser-host.md`
(TypeScript-only surface plus the seven-target host-capability scenario);
`noHandleBusy` is not a scope case: `HANDLE_BUSY` is a seven-target sdk-call
code (S73, sdk-call C5, C12).

### C5. Features scoped at this lock

| Feature (`tests/sdk-call/features/`) | Surface | `SPEC.md` targets at implementing change | Members-file targets | Lock |
|---|---|---|---|---|
| `sdk_call.feature` | sdk-call | rust, typescript | kotlin, typescript, swift, dart, python, go | sdk-call |
| `sdk_object.feature` | sdk-object | rust, typescript | typescript, kotlin, swift, dart, python, go | sdk-object |
| `sdk_object_hold.feature` | sdk-object-hold | typescript | typescript, kotlin, swift, dart, python, go | sdk-object |
| `sdk_object_release.feature` | sdk-object-release | typescript | typescript, kotlin, dart, python, go | sdk-object |
| `sdk_error_catalogs.feature` | sdk-error-catalogs | rust, typescript | typescript, kotlin, swift | sdk-error-catalogs |
| `sdk_error_catalogs_loading.feature` | sdk-error-catalogs-loading | typescript | typescript | sdk-error-catalogs |
| `sdk_host_capability.feature` | sdk-host-capability | rust, typescript | typescript, kotlin, swift | browser-host |
| `sdk_fleet_identity.feature` | sdk-fleet-identity | rust, typescript | typescript, kotlin, swift | node-transport |

The sdk-object members file gains, in the implementing change of that lock,
three entries: `[[surfaces]] id = "sdk-object"`, contract
`tests/sdk-call/features/sdk_object.feature`, targets as its `targets`;
`[[surfaces]] id = "sdk-object-hold"`, contract
`tests/sdk-call/features/sdk_object_hold.feature`, the same targets as
sdk-object (no rust: Rust has no handle, sdk-object C8); and
`[[surfaces]] id = "sdk-object-release"`, contract
`tests/sdk-call/features/sdk_object_release.feature`, targets `["typescript",
"kotlin", "dart", "python", "go"]` (no swift: sdk-object C8). Dart, Python and
Go enter the error-catalog and host-capability members files with their
wrapper PRs (no `wrapper python|go|pigeon` generator on this branch; sdk-call
C15 precedent), which widens the scope of those features to them then.

### C6. SPEC.md entries the implementing change adds

None of its own. Path entries under the testkit `internal_behavior_owners`
already cover `api-bones-sdk-testkit/src/compile` and
`tests/sdk-call/rust/src/{corpus,suite}.rs`; the stanzas of the sibling locks
(sdk-object C9, sdk-error-catalogs C9, browser-host C9, node-transport C9)
are theirs.

### C7. Drift and codegen failure

sdk-call C14 applies, plus: the program compiler fails on any C3 refusal; the
lane fails when its executed feature set differs from C1's; `api-bones-sdk-call-gen
tests <lang> --check` fails when a scoped feature has no generated suite for
an in-scope target or a generated suite exists for an out-of-scope one; the
census manifest `scope` differs from its regeneration. Proof: `make
ci-coverage` (compile unit cases: orphan, two owners, members-only target,
union, every refused tag form), every lane's census check, and the scope
matrix below.

### Resolved contradictions

- R1. #302 asks for "a feature/surface scoped to the languages", while
  `SPEC.md` lists a wrapper language only once its lane is green (sdk-call
  C15): scope is the union of `SPEC.md` and the locked members file, so a
  language is in scope from the change that authors its member rows and in
  `SPEC.md` from the change that greens it. Neither source alone is complete.
- R2. sdk-call l.98 calls `@ts-sdk-only` the marker of TypeScript-only
  surfaces: for generated lanes it is superseded by C1; for the hand lanes it
  stays until the e8 handoff (C4).
- R3. Mobile target set against `SPEC.md` `sdk_targets`: sdk-call R3 and C15.

### Scope matrix

Cells are marked by the lanes that exist on this branch (`Makefile`, `mk/`,
`.cds/workflows/main.yml`). `runs` = a lane of that target compiles and runs
the feature in CI; `lane PR` = the target is in scope (C1) but no lane of it
runs the feature on this branch; `out` = the target is in neither scope source
and the compiler emits nothing for it (no suite, no skip). Every `out` cell is
guarded by C7 (`--check` fails if a suite appears). Proof per lane that
exists: rust `cargo test --locked --no-fail-fast -p
api-bones-sdk-call-contract-rust --test <target>` for each per-feature target
(sdk_call, sdk_error_catalogs, sdk_fleet_identity, sdk_host_capability,
sdk_object; `e2e-sdk-call-rust`, CI lane 0); typescript `make
sdk-call-typescript` (generated suites) + `make ci-e2e-typescript-lane` + the
`ts-test` Cucumber run of `tests/sdk-call/typescript/cucumber.cjs` (the
literal-step features sdk_object, sdk_object_hold, sdk_object_release), all in
`ci-ts` and CI lane 2; kotlin (JVM only) `make sdk-call-kotlin` (generated
suites) + `make ci-e2e-kotlin-lane`, CI lane 1. No lane exists on this branch
for Kotlin Android, swift (macOS or iOS; `ci-swift-sdk-smoke` smokes one
sdk_call scenario of the generated package and is not a generated sdk-call
suite), dart, python or go: no `sdk-call-kotlin-android`, `sdk-call-swift`,
`sdk-call-swift-ios`, `sdk-call-dart-*`, `sdk-call-python` or `sdk-call-go`
target, and `SDK_CALL_LANGS` is `kotlin typescript`.

| Feature | rust | typescript | kotlin | swift | dart | python | go |
|---|---|---|---|---|---|---|---|
| sdk_call | runs (`--test sdk_call`, `sdk_call_direct`) | runs (`sdk_call.test.ts`, lane, Cucumber) | runs (JVM `sdk-call-kotlin`, `SdkCallTest.kt`; Android: lane PR) | lane PR | lane PR | lane PR | lane PR |
| sdk_object | runs (`--test sdk_object`) | runs (Cucumber) | lane PR (literal steps) | lane PR | lane PR | lane PR | lane PR |
| sdk_object_hold | out (no handle, sdk-object C8) | runs (Cucumber) | lane PR (literal steps) | lane PR | lane PR | lane PR | lane PR |
| sdk_object_release | out (C8 compile-fail golden) | runs (Cucumber) | lane PR (literal steps) | out (C8 surface golden) | lane PR | lane PR | lane PR |
| sdk_error_catalogs | runs (`--test sdk_error_catalogs`) | runs (`sdk_error_catalogs.test.ts`) | runs (JVM `sdk-call-kotlin`, `SdkErrorCatalogsTest.kt`; Android: lane PR) | lane PR | out (wrapper PR) | out (wrapper PR) | out (wrapper PR) |
| sdk_error_catalogs_loading | out (Rust embeds every locale) | runs (`sdk_error_catalogs_loading.test.ts`) | out | out | out | out | out |
| sdk_host_capability | runs (`--test sdk_host_capability`) | runs (`sdk_host_capability.test.ts`) | runs (JVM `sdk-call-kotlin`, `SdkHostCapabilityTest.kt`; Android: lane PR) | lane PR | out (wrapper PR) | out (wrapper PR) | out (wrapper PR) |
| sdk_fleet_identity | runs (`--test sdk_fleet_identity`) | runs (`sdk_fleet_identity.test.ts`) | runs (JVM `sdk-call-kotlin`, `SdkFleetIdentityTest.kt`; Android: lane PR) | lane PR | out (wrapper PR) | out (wrapper PR) | out (wrapper PR) |

"out (wrapper PR)": dart, python and go are in neither scope source of
sdk_error_catalogs, sdk_host_capability or sdk_fleet_identity on this branch
(the error-catalog, browser-host and node-transport members files list
typescript, kotlin, swift). They enter scope with the wrapper PR that adds the
members entry for that language (C5), which also adds the lane; nothing is
skipped before.

"lane PR": the target is in scope through a members file (C1), but no lane of
that target runs the feature on this branch, so nothing runs and nothing is
skipped. For swift, dart, python and go no sdk-call lane target exists at all;
for kotlin, sdk_object, sdk_object_hold and sdk_object_release are
literal-step features (`LITERAL_STEP_FEATURES`,
`api-bones-sdk-testkit/src/compile.rs:33`): no program is compiled for them,
`sdk-call-kotlin` generates no suite and `ci-e2e-kotlin-lane` does not load
them, and no Kotlin literal-step suite exists. Kotlin Android has no lane for
any feature (no `sdk-call-kotlin-android`), so every kotlin `runs` cell is
JVM-only evidence. Only the change that adds that lane proves the cell
(sdk-call C15); Swift iOS stays `unproven` until bw-m-1-host is in
`mobile_custody_runners` (node-transport C11).

Cells: 56 (8 features × 7 targets), each once: `runs` 17 (rust 5,
typescript 8, kotlin 4 JVM-only), `lane PR` 21 (kotlin 3, swift 6, dart 4,
python 4, go 4), `out` 18 (rust 3, kotlin 1, swift 2, dart 4, python 4, go 4).
Kotlin Android: 0 of the 7 kotlin in-scope cells run (lane PR).
Open questions: 0
Contradictions: 0
Deferred cells: 0
Partial cells: 0
