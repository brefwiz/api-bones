# SDKSpec — sdk-client-identity (a session's own certificate, a set of server SPIFFE IDs)

Contract for the `sdk-client-identity` and `sdk-client-identity-fault` SDK
surfaces. Until this lock neither surface had an SDKSpec; this document is
their owning contract and carries amendment A1 (api-bones#373).

This lock is implementation input for the ImplementationSpec. It does not own
the implementation, the architecture or the QA verdict.

## Sources

- **Locked ADO.** api-bones epic #242 (one Rust Layer 2; every other language
  is a generated wrapper); #275 (anchored peers) and #276 (native peer pin),
  whose client identity this surface exposes; api-bones#373 (`peerSpiffeIds`
  set, exact key set, boundary 2).
- **Governing locks.** Every rule of these applies unless a section below names
  a difference.
  - `docs/sdkspec-sdk-call.md` owns targets, packages, binding per target
    (C13), typed errors (C12), drift (C14) and evidence (C15).
  - `docs/sdkspec-node-transport.md` owns the in-fleet rule (workload
    identity, `/svc/<label>` peer). A client identity is the non-fleet case and
    leaves that rule unchanged.
  - `docs/sdkspec-browser-host.md` C1: a browser host refuses a client
    identity before anything is sent (unchanged).
- **Mobile architecture.**
  brefwiz-architecture@a7597443428f8504ca5366c4ecfd49d8f627b017,
  `atlas/adr/keys-substrate-plumbing.md` § sdk-surfaces-and-gherkin-closure,
  decisions 7 and 17. Neither surface declares a mobile target (Kotlin, Swift,
  Dart absent from both stanzas), so the mobile gate has no cell here.
- **Rulings.** CTO 2026-11-22 "everything goes to the Rust core"; E9: no
  configuration knob beyond the identity itself.
- **Code read.** api-bones `feat/ts-peer-set` 4898dff3 (parent 8b58378a, rc):
  `api-bones-transport/src/client_identity.rs` (`expecting_peers`),
  `api-bones-sdk/src/call/host.rs` (`IDENTITY_MEMBERS`, l.268),
  `api-bones-sdk/src/lib.rs` (`BOUNDARY`), `api-bones-sdk/src/private.rs`
  (`check_boundary`), `api-bones-sdk-runtime-ts/src/session.ts`
  (`RUNTIME_BOUNDARY`, `SdkClientIdentity`), `api-bones-sdk-gen/src/wrapper_ts.rs`
  (`WRAPPER_BOUNDARY`). Feature-closure law: ci-workflows origin/main
  `ci-scripts/check-feature-closure.py` (read, not run).

## SDKSpec

Status: locked
Open questions: 0.
SPEC revision: api-bones 8b58378a, `SPEC.md` blob
45d323f1109a112fe64d2e8dd55325cb0c2efed6. The lock is valid on that blob plus
exactly the `SPEC.md` edits of C6, which the implementing change makes; any
other `SPEC.md` change needs a re-pin by sdk-architect.
SDK targets of the surfaces (SPEC.md `sdk_surfaces`, no extra, none missing):

| Surface | Contract | Targets | Packages |
|---|---|---|---|
| sdk-client-identity | `tests/sdk-call/features/sdk_client_identity.feature` | rust, typescript | `api-bones-test-service-l2`, `api-bones-sdk`; `@brefwiz/api-bones-test-service-sdk` |
| sdk-client-identity-fault | `tests/sdk-call/features/sdk_client_identity_fault.feature` | typescript | `@brefwiz/api-bones-test-service-sdk` |

No endpoint is owned here: the call each scenario makes is
`contract.v1.SessionService/WhoAmI`, mapped under `sdk-browser-host`.
Nothing is deferred, allowlisted or skipped.

### C1. API (amendment A1)

| | Rust | TypeScript |
|---|---|---|
| identity | `ClientPresentation::from_pem(chain, key, trust, peers: &[&str])` | `SdkSession.clientIdentity: SdkClientIdentity` |
| members | the four arguments | exactly `chainPem`, `keyPem`, `trustPem` (text) and optional `peerSpiffeIds` (`readonly string[]`) |
| peer rule | the server leaf presents any one of `peers` | the server leaf presents any one of `peerSpiffeIds` |
| none named | empty slice: the server must name the URL host | absent or `[]`: the server must name the URL host |

- A1.1 `peerSpiffeIds` replaces `peerSpiffeId` outright (pre-1.0, no
  compatibility alias).
- A1.2 Exact key set. The member set is closed and checked in Rust
  (`host.rs` `IDENTITY_MEMBERS`): a `clientIdentity` with any other own member,
  `peerSpiffeId` included, or a member of the wrong type, is refused
  `invalid_argument` before anything is sent. A misspelled pin is never
  dropped with the server left unpinned. Rust has no cell: its type system
  forbids an unknown member. A `clientIdentity` with an own `serverSpiffeId`
  is a server trust, with its own closed set (`trustPem`, `serverSpiffeId`):
  the TypeScript runtime writes `SdkSession.serverTrust` in this member, so a
  mixed shape is refused. `serverSpiffeId` is optional in `serverTrust`: the
  runtime reads it from the trust, inherited members and getters included, and
  states it as `undefined` where the trust has no such member, and the core
  then verifies the anchor and the URL host. An empty ID is refused, and the
  runtime refuses a `serverSpiffeId` member holding `undefined`.
- A1.3 Boundary 3 (superseded from 2 by sdk-credential-peers).
  `api_bones_sdk::BOUNDARY`, `RUNTIME_BOUNDARY` and the generated
  `WRAPPER_BOUNDARY` are 3. A wrapper or runtime of another boundary
  is refused `SDK_BOUNDARY_MISMATCH` at client construction, naming the core,
  wrapper and runtime versions, before any request. Rust has no cell: a Rust
  client compiles together with its core. The server trust keeps boundary 3: a
  boundary-3 core that predates it refuses the unknown `serverSpiffeId` member
  at construction, before any request.

### C2. Typed errors and async shape

Unchanged from sdk-call C12/C1: Rust `api_bones_sdk::Error` (`async fn`), TypeScript
`BonesError` (`Promise`). Codes: `PEER_ANCHOR_REFUSED`, `PEER_IDENTITY_REFUSED`,
`UNUSABLE_ANCHOR`, `INSECURE_ANCHORED_PEER`, Connect `invalid_argument`,
`SDK_BOUNDARY_MISMATCH`. No pagination, retry change, streaming or new
option. A refusal never quotes PEM text.

### C3. Layer boundary

Every rule (key set, peer set, boundary) is decided in the Rust core; the
TypeScript runtime declares the type and its boundary stamp only; the wrapper
is generated (`wrapper_ts.rs`), no hand-written Layer 1 or Layer 2.

### C4. Scenario homes (A1)

- Every `sdk_client_identity.feature` scenario: rust and typescript cells,
  one generated-SDK call (`apiBonesSdk(...)` then `sessionClient.whoAmI()`).
- `sdk_client_identity_fault.feature` "A client identity stating peerSpiffeId
  is refused": typescript cell, same call.
- "A runtime stamped for the boundary before the core's is refused" is an
  altered-artifact fault: no SDK call can produce a runtime of another
  boundary, exactly the class SPEC.md `internal_behavior_owners` already rules
  for the wrapper stamp ("the proof alters a copy of the built package and
  opens it"). It moves, with every assertion, to
  `tests/internal-bdd/tests/features/sdk_wasm_integrity.feature`, beside
  "An SDK whose wrapper speaks another boundary version". It is relocated,
  not removed: the fault surface keeps its typescript cell through the
  peerSpiffeId scenario.

### C5. Step shape the feature-closure law proves

TypeScript (`tests/sdk-call/typescript/steps/sdk_client_identity.ts`):

- S1. The `When /^"..." asks "..." (over plain HTTP )?who they are through
  the SDK$/` callback calls the statically imported `apiBonesSdk` itself and
  then `sdk.sessionClient.whoAmI()`, writing `this.answeredSession` /
  `this.refusal`, as at parent 8b58378a. No helper that takes the factory as
  a parameter: the law credits a call only on an SDK symbol bound by a static
  `import` of a declared package, or a module-level function that calls one;
  a parameter `open(...)` is neither, which is the canary failure.
- S2. `clientIdentity` is `{ chainPem, keyPem, trustPem,
  ...(peerSpiffeIds === undefined ? {} : { peerSpiffeIds }), ...undeclared }`,
  so the peerSpiffeId scenario sends the undeclared member through the real
  call.
- S3. The `from a runtime stamped boundary {int}` step and the `names core
  boundary {int} and runtime boundary {int}` step leave this file, with
  `cpSync`, `readdirSync`, `dirname`, `relative`, `fileURLToPath`,
  `pathToFileURL`. No `import(...)`, `require`, `createRequire`,
  `registerHooks` or `tsImport` of any specifier remains in a step module.
- S4. Every other step and assertion is unchanged.

Rust internal-bdd (`tests/internal-bdd/tests/sdk_wasm_integrity.rs`), the
relocated scenario, which keeps every assertion of the TypeScript one:

```gherkin
  @state:error
  Scenario: A runtime stamped for the boundary before the core's is refused
    Given the SDK caller is "ada" of organization "acme"
    And a server that counts the connections it accepts
    When the caller opens an SDK whose runtime speaks boundary version 1
    Then the call is refused with the code "SDK_BOUNDARY_MISMATCH"
    And the refusal names core boundary 2 and runtime boundary 1
    And the server accepted 0 connections
```

- R1. The When copies the built package (`copy_built`), asserts the client
  module of `dist/generated-l2` holds `WRAPPER_BOUNDARY, RUNTIME_BOUNDARY)`
  at least once, replaces every occurrence with `WRAPPER_BOUNDARY, <n>)`, and
  opens it with `tests/node/open_sdk.mjs` against the counting server's
  address (the existing mechanism; the path is a process argument, not a step
  import).
- R2. The counting server is a `std::net::TcpListener` on `127.0.0.1:0`;
  "accepted 0 connections" drains it non-blocking after `open` returns and
  asserts none. Zero connections is at least as strong as the old zero
  requests.
- R3. "names core boundary {int} and runtime boundary {int}" asserts the
  message contains `core <a>,` and `runtime <b>` (the TypeScript text).

### C6. `SPEC.md` edits the implementing change makes

- E1. `sdk-client-identity-fault` comment: drop "or a runtime stamped for
  another boundary than the core's" and its boundary sentence.
- E2. The `internal_behavior_owners` comment above `sdk_wasm_integrity.feature`
  names the runtime stamp beside the wrapper stamp; its `paths` gain
  `api-bones-sdk/src/lib.rs` (`BOUNDARY`).
- E3. `sdk-client-identity` rust `packages` gain `api-bones-sdk` (the lane
  `api-bones-sdk-call-contract-rust` already depends on it), and its comment
  says so. No `internal_behavior_owners` row is added: the feature-closure
  law (ci-workflows `ci-scripts/check-feature-closure.py`) reads no such key,
  so ownership of a changed `api-bones-sdk` node comes only from the one
  changed surface whose declared package root contains it. That surface is
  `sdk-client-identity`; `connect-anchored-peer` also ships `api-bones-sdk`
  but is unchanged here, so the owner is unique. The rust target already
  holds all 11 scenario cells, so the package adds no cell and no target.

Ownership of the diff's implementation nodes (finding 1), as the law reads it:

- `api-bones-sdk-runtime-ts/src/session.ts` lies in
  `@brefwiz/api-bones-sdk-runtime`, shipped only by `sdk-runtime`, so only a
  scenario amendment of `tests/features/sdk_runtime.feature` owns it. Add:
  `Scenario: The runtime speaks SDK boundary 2` / `Then the runtime boundary
  is 2`. It runs on a real session host: `Given a session whose client
  identity expects the server "<a>" or "<b>"`, `When the host of that session
  is built`, `Then the host carries the client identity expecting "<a>" or
  "<b>"`, `And the runtime boundary is 2`, the last step reading the exported
  `RUNTIME_BOUNDARY`. The two set-up steps and the carried-identity assertion
  are part of the lock. In `tests/typescript/steps/sdk_runtime.ts` the When
  binds `hostOf(...)` to a `const` local, then copies it to `this.host`: the
  law reads a world-field assignment whose right side calls any imported
  declared-package symbol as a client establishment, never as a call, so a
  direct `this.host = hostOf(...)` proves no call. A `const` declarator is
  read as the call, and the copy carries its result to the Then assertion.
- `api-bones-sdk/src/lib.rs` and `api-bones-sdk/src/call/host.rs` by E3
  plus this diff's `sdk_client_identity.feature` amendment; `lib.rs`'s
  `BOUNDARY` is further proven by the relocated scenario (E2, amends
  `sdk_wasm_integrity.feature`).

### C7. Drift and evidence

sdk-call C14 and C15 apply unchanged: a missing generator, output root,
unsupported target, empty discovery or skip is red. Proof commands:
rust `cargo test --locked -p api-bones-sdk-call-contract-rust --test
literal_sdk_client_identity`; typescript `make ts-test` +
`make ci-e2e-typescript-lane`; relocated scenario `make` internal-bdd
(`sdk_wasm_integrity`). No Android or iOS cell exists: no mobile target is
declared on either surface.

### Parity matrix

| Surface | Target | Scenario | Error | Call |
|---|---|---|---|---|
| sdk-client-identity | rust, typescript | A server requiring a client certificate answers a session presenting one | n/a | whoAmI |
| sdk-client-identity | rust, typescript | A server outside the trusted authorities is refused before it is asked | PEER_ANCHOR_REFUSED | whoAmI |
| sdk-client-identity | rust, typescript | A session naming the SPIFFE ID of the server is answered | n/a | whoAmI |
| sdk-client-identity | rust, typescript | A server of another SPIFFE ID than the one named is refused | PEER_IDENTITY_REFUSED | whoAmI |
| sdk-client-identity | rust, typescript | A server presenting any one of the SPIFFE IDs named is answered | n/a | whoAmI |
| sdk-client-identity | rust, typescript | A server presenting none of the SPIFFE IDs named is refused | PEER_IDENTITY_REFUSED | whoAmI |
| sdk-client-identity | rust, typescript | A session naming an empty set of SPIFFE IDs is answered by server name | n/a | whoAmI |
| sdk-client-identity | rust, typescript | A key that is not the certificate's is refused without quoting it | invalid_argument | whoAmI |
| sdk-client-identity | rust, typescript | A certificate with no authority to trust the server under is refused | UNUSABLE_ANCHOR | whoAmI |
| sdk-client-identity | rust, typescript | A certificate is never presented over plain HTTP | INSECURE_ANCHORED_PEER | whoAmI |
| sdk-client-identity | rust, typescript | A new certificate is a new session and the server sees it on the next call | n/a | whoAmI |
| sdk-client-identity-fault | typescript | A client identity stating peerSpiffeId is refused | invalid_argument | whoAmI |

11 scenarios × 2 targets + 1 × 1 = 23 unique cells; the relocated boundary
scenario is an `internal_behavior_owners` proof, not a cell.

### Resolved contradictions

- RC1. "Never let a scenario go" against "no computed import": the boundary
  scenario is an artifact fault with no SDK call by nature (C4); relocating it
  to the existing altered-artifact owner keeps it and every assertion.
- RC2. The checker's "owning SDK contract amendment" is a scenario amendment
  of a surface shipping the node's package, not this document; C6 names the
  scenario that owns each node.

## Amendment A2: a peer policy that only refuses

### API (`api-bones-transport`)

```rust
pub trait PeerPolicy: Send + Sync {
    fn accepted(&self, own: Option<&str>) -> Result<BTreeSet<String>, Refusal>;
    fn admit_chain(&self, chain: &[Vec<u8>]) -> Result<(), Refusal>;
}
```

| Constructor | Targets | Policy stands in place of | `own` |
|---|---|---|---|
| `HttpTransport::anchored_with(anchor, policy)` | native, Node | the URL host name | `None` |
| `HttpTransport::bootstrap_with(anchor, policy)` | native, Node | the URL host name | `None` |
| `HttpTransport::presenting_with(anchor, identity, policy)` | native, Node | the URL host name | the identity leaf's SPIFFE ID |
| `HttpTransport::ambient_with(policy)` | Node | the SPIFFE ID the URL label names | the current workload SVID's ID |

Native has no ambient mode: `HttpTransport::fleet` takes the caller's TLS
configuration, whose verifier holds the in-fleet rule.

### Rules

- The transport's checks run first and are unchanged: chain verification
  against the anchor or the SVID's bundle, the destination rule, `https`,
  exactly one URI subjectAltName, a leaf that is not a CA.
- `accepted` names the SPIFFE IDs; `admit_chain` (DER, leaf first) is asked
  only for a peer among them. An empty set refuses every peer. Nothing falls
  back to the host name or the URL label.
- A policy's `Refusal` is the call's error, with its code.
- Under Node the host's chain is trusted for its leaf only. Rust proves the
  leaf again, for server authentication, to the anchor it set as `ca`
  (`anchored_with`, `presenting_with`) or to the identity's trust bundle
  (`ambient_with`), and `admit_chain` is shown that proven path alone, ending
  at the root. A chain that does not prove is `PEER_ANCHOR_REFUSED` and the
  policy's chain check is not asked.
- That proof verifies Ed25519 and ECDSA P-256 with SHA-256 certificate
  signatures only; a chain signed any other way (RSA, P-384) is refused, and
  the refusal says so. Natively the TLS provider's algorithms apply.
- SPIFFE IDs a `ClientIdentity` expects are required as well as the policy's.
- The policy is asked once per connection. An ambient transport asks again on
  the connections a new workload identity opens.
- An ambient transport dials workloads of the fleet only
  (`PEER_DESTINATION_REFUSED` otherwise). A host that is not Node refuses with
  `WORKLOAD_IDENTITY_UNAVAILABLE`. A request carrying a `ClientPresentation`
  is refused.
- A transport with a policy shares no connection with any other transport; its
  clones share its own.
- Constructors without a policy behave as the sections above state.
