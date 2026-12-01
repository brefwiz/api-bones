# SDKSpec — quorumauth single public verify

Contract for the one public `verify` of the QuorumAuth SDK: Rust
`quorumauth-sdk-core`, its wasm binding, its UniFFI binding (`quorumauth-sdk-ffi`),
the TypeScript Layer 2 `@brefwiz/quorumauth-sdk` and every generated wrapper.
Implementation input for the quorumauth ImplementationSpec; it owns no
implementation, architecture or QA verdict.

## Sources

- Locked decisions: user rulings of 2026-11-30 (session quorumauth-bf), the
  decision brief `verify-brief.md` items 1-10 (one public verify; signature
  `verify(credential, request: VerifyRequest) -> Verified`; caller-declared
  `presentation`; opaque `Verified`; rejected designs; absorbed and privatized
  entry points; middlewares; pre-1.0 breaking minor; `sdk-single-entry` gate;
  downstream order), and memory `project_one_public_verify_explicit_context`.
- Principal-engineer verdicts of 2026-11-30, DECIDED-BY PE a93f5c03 and
  aaed7bd4, locked: A (ActionGrant through a sdk-core `Transport` port), B
  (relay and operator verifiers built by the SDK at the workload connect step),
  C (check in verify, spend in admit; no in-memory spend store), D (`Issued`
  out of every public enum), E (Q1 recommendation draft, Q3 locked per C).
- Mobile architecture: brefwiz-architecture `atlas/adr/keys-substrate-plumbing.md`
  § sdk-surfaces-and-gherkin-closure decision 17 (every non-Rust Layer 2 is the
  Rust Layer 2 through its binding) and decision 7 (closure per declared
  target), as cited by `docs/sdkspec-sdk-call.md`; its amendment A2 (Python and
  Go wrapper shapes) governs the draft shapes of C13.
- Ergonomics rule E9 (`~/.claude/reviewers/ergonomics.md`): own identity,
  audience and served scopes come from workload identity and the registered
  contract, never from a caller parameter.
- Code read, quorumauth@317a5f485b1e099ac9df121a3cdf1435480add61 (origin/rc):
  `SPEC.md` (blob 6bd5426a0f19b449d821f1278f90338fb8658b63) § `sdk_languages`
  l.146, `sdk_surfaces` `sdk-key-auto-fetch` l.1724, `sdk-l2-stale-view-bounded`
  l.1745, `sdk-l2-delegation` l.1843 (l2_methods l.1859-1863),
  `sdk-l2-operator-biscuit` l.1960 (l.1973-1974), `sdk-l2-spiffe-token` l.2245,
  `sdk-l2-verify-symmetric` l.2359, `sdk-l2-verify` l.2410,
  `workflow-action-grants` l.2752 (l.2778-2779), `workload-own-workflow-delegation`
  l.2827; `sdk/tests/features/sdk_l2_verify.feature` (25 scenarios, l.14-262);
  `sdk/tests/features/workload_own_workflow_delegation.feature` l.153, 162,
  229, 237, 312 and its steps `workload_own_workflow_delegation.{rs,ts}`
  (`edge_verify_action_grant_for_instance` l.914, `verifyActionGrantForInstance`
  l.633); `crates/quorumauth-sdk-core/src/domain/types.rs` `VerifyError` l.739
  (`#[non_exhaustive]`, no `code()` yet); `relay.rs` `RelayError::code` l.82,
  `RelayRefusal::code` l.209; `quorumauth-core/src/error.rs`
  `DelegationChainRefusal` l.180; `quorumauth-operator-biscuit/src/claim.rs`
  `VerifyError::code`; `sdk/tests/rust/tests/steps/sdk_l2*.rs` (the `VerifyError`
  variants each existing Then step matches); `sdk/typescript/src/middleware.ts`
  l.64 and `crates/quorumauth-sdk-core/src/adapters/axum_middleware.rs` l.149.
- Normalized surfaces: `spec-load --sdk-surfaces` output at that revision
  (schema 1, source `refined`): `languages: [rust, typescript]`; every surface
  declares rust and typescript only; `ownership` maps
  `EdgeAuthService/VerifyToken` to `token-lifecycle` and
  `EdgeAuthService/VerifyActionGrant` to `workflow-action-grants`;
  `sdk-l2-verify` owns no endpoint (rust `quorumauth-sdk-core`, typescript
  `@brefwiz/quorumauth-sdk`); `workload-own-workflow-delegation` rust
  `quorumauth-sdk`, typescript `@brefwiz/quorumauth-sdk`.
- Wazero spike: api-bones#347 (amended), governs the draft Go begin/resume
  wrapper of C13.

## SDKSpec

Status: locked — every clause and every rust × typescript cell below, except
the one draft item Q1 (C2 `service` ownership refusal) and the draft items of
C9 (code strings of new variants) and C13 (shapes of undeclared languages).
No locked cell depends on a draft item: C16 fixes the fixtures so each cell
holds under either answer to Q1, and every cell names the Rust variant, which
is locked.
Open questions: 1 (Q1, Status: draft). Draft items: 3 (Q1, C9 new code
strings, C13). Deferred cells: 0. Partial cells: 0.
SPEC revision: quorumauth 317a5f485b1e099ac9df121a3cdf1435480add61; `SPEC.md`
blob 6bd5426a0f19b449d821f1278f90338fb8658b63. The lock is valid only while
`git rev-parse <reviewed commit>:SPEC.md` equals that blob, except for the
declarations C14 names, which the implementing quorumauth change makes.
SDK targets: [rust, typescript]
SDK surfaces:
  - id: sdk-l2-verify
    contract: sdk/tests/features/sdk_l2_verify.feature
    targets: [rust, typescript]
    packages: {rust: [quorumauth-sdk-core], typescript: ["@brefwiz/quorumauth-sdk"]}
    canonical_endpoints: []
    canonical_scenarios: [S01 … S21, S25, S26 … S43, listed in the parity matrix]
  - id: workload-own-workflow-delegation (traversal rows only, C8)
    contract: sdk/tests/features/workload_own_workflow_delegation.feature
    targets: [rust, typescript]
    packages: {rust: [quorumauth-sdk, quorumauth-sdk-core (C14)], typescript: ["@brefwiz/quorumauth-sdk"]}
    canonical_endpoints: [] (its owned endpoints are unchanged and outside this lock)
    canonical_scenarios: [W01 … W05, the five scenarios whose When step reaches the renamed L2 call]

Scope. `sdk-l2-verify` is mapped whole. Endpoints stay with their owners:
`EdgeAuthService/VerifyToken` (`token-lifecycle`) and
`EdgeAuthService/VerifyActionGrant` (`workflow-action-grants`) contribute no
endpoint row here; their L1 Connect stubs are wire names and unchanged. The
other surfaces that declare a `verify*` L2 name (`sdk-key-auto-fetch`,
`sdk-l2-stale-view-bounded`, `sdk-l2-verify-symmetric`, `session-standing` (l.2581),
`sdk-l2-delegation`, `sdk-l2-operator-biscuit`, `workflow-action-grants`) change
only the SPEC.md declarations C14 lists and the step call sites the brief
names; their scenarios keep their behaviour and are re-proved by their own
lanes. `sdk-l2-middleware` owns the middleware scenarios (C11). Dart is not
declared; no mobile target is declared, so Android and iOS evidence columns
read `n/a: not a mobile target`.

### C1. One public entry

Exactly one public `verify` across Rust `quorumauth-sdk-core`,
`quorumauth-sdk-wasm`, `quorumauth-sdk-ffi`, `quorumauth-sdk` and
`@brefwiz/quorumauth-sdk`, and every generated wrapper.

- Rust: `QuorumAuthSdk::verify(&self, credential: &str, request: VerifyRequest)
  -> impl Future<Output = Result<Verified, VerifyError>>`.
- TypeScript: `QuorumAuthSdk.verify(credential: string, request: VerifyRequest):
  Promise<Verified>`, rejecting with `VerifyError`.
- FFI: the exported `verify_token` (ffi `lib.rs` l.387) is renamed `verify` and
  takes `VerifyRequest`. wasm: one exported `verify`.
- No generics, no overloads, no second verify-named method, no binder or
  per-request verifier object (brief 5).
- Private after the change (absorbed through `presentation`, C3):
  `verify_delegation_chain`, `verify_delegation_identity`, the four
  `verify_relayed*`, `verify_operator`, `verify_operator_capability`,
  `verify_operator_session_claims`, `edge_verify_action_grant*`
  (quorumauth-sdk; removed, C8). Private and wrapped:
  `verify_service_credential` (by `Verified::service_token`),
  `verify_own_credential` (by the workload connect step; boot retry moves
  there), `verify_role_facts`, `verify_consent`,
  `verify_certificate_projection` (by the replicas' `may`, `holds`,
  `decisionsFor`), `QuorumAuthClient::verify` (client.rs l.23). TypeScript
  `verifyStandingOf`, `verifyOperatorCapability`, `verifyRoleFacts`,
  `verifyCertificateProjection`, `verifyServiceCredential`,
  `verifyOwnCredential` leave the public surface the same way.
- Excluded by name, a different noun: MFA `verify_totp`, `verify_recovery`,
  `verify_sms` and TypeScript `SmsChallenge.verify` (C15).

### C2. `VerifyRequest`

`VerifyRequest { service, method, presentation }`.

- `service`: the registered service the request is addressed to (string).
  `method`: the full RPC path (`/pkg.v1.Svc/Method`). Both are matched against
  a holder restriction (S17-S18) and select the served scopes of `Relayed
  {Contract}` (C6).
- `presentation`: tagged enum declared by the caller, never sniffed from the
  credential; default `Presented`. Variants: `Presented`,
  `Relayed { peer_spiffe_id, peer_credential, served: Contract |
  CheckedByReceiver }`, `Delegated { request: Option<DelegatedRequest> }`,
  `Operator { capabilities }`, `ActionGrant { workflow_instance }`. `Issued`
  exists in no public enum of any binding (PE D); `RequestContext::issued_to`
  becomes `pub(crate)`.
- Rust: `VerifyRequest::new(service, method)` with `Presentation::Presented`;
  `VerifyRequest { presentation, .. }` struct update for the others; enum
  `Presentation` `#[non_exhaustive]`. TypeScript: object
  `{ service, method, presentation? }`, `presentation` a discriminated union on
  `kind`: `'presented' | 'relayed' | 'delegated' | 'operator' | 'actionGrant'`,
  `served: 'contract' | 'checkedByReceiver'`.
- Never passed: own identity, audience, served scopes (E9, C6).
- **Q1 (Status: draft).** Whether `service` must be one of the verifying
  workload's own registered services, a `service` outside them refused with
  `VerifyError::ServiceNotOwn` (`verify.service_not_own`). Recommendation (PE
  E): yes. Until decided, no locked cell exercises a `service` outside the
  verifying workload's own services (C16), and the refusal has no scenario.
  Deciding it adds one scenario and one variant; it changes no locked cell.

### C3. Check order and presentation semantics

1. Format-on-channel: a credential whose token format (JWT, Biscuit, Macaroon)
   the declared presentation does not accept is refused from its envelope
   before any key is fetched and before any authority call (S27a-b, S28a-b,
   S29a-b, S30a-b). Only format refusals run here.
2. Signature, expiry, revocation and registry epoch, from held keys or the key
   ladder (S01-S10, S13, S19-S20).
3. Content-kind and chain refusals run only after the signature verifies:
   carries an action-execution grant, carries a delegation chain, no relay
   block, chain order, wrong signer, not addressed (S11, S25, S26, S27c, S28c).
   A tampered credential is refused as `Invalid`, never by its kind (S31).
4. Presentation checks: restriction on `service`/`method` (C2), relay path
   (C6), delegation (C5), operator capability (C7), action grant (C8).

`Presented` accepts JWT, Biscuit and Macaroon (Macaroon answered by the
authority's VerifyToken, S03). A workload's own claim arriving on `Presented`
or as a relayed peer credential is refused `NotAddressed` (S25).

### C4. `Verified`

Opaque sum, a handle in every binding: `kind()` (`bearer`, `service_token`,
`relayed`, `delegation`, `operator`, `action_grant`) and one accessor per kind
(`bearer()`, `service_token()`, `relayed()`, `delegation()`, `operator()`,
`action_grant()`), each answering the value for its kind and empty for every
other (S42); `holds_scope(scope)`, `holds_namespace_grant(grant)` over interned
grants, never listing a scope it was not handed by name (S12-S17, S21).
Late-authorization lives on the accessors: `operator().grants(capability)`,
`delegation().admit(attributes, spent)`. Rust returns `Option<&T>`; TypeScript
returns `T | undefined`; no generic accessor.

### C5. Delegation: check in verify, spend in admit

`verify(Delegated { request })` runs every chain check without spending (as
`admit_delegation` sdk.rs l.4249-4255). `delegation().admit(attributes, spent)`
spends only after every check passes. `Verified::delegation()` authorizes no
bound or budgeted operation until `admit` succeeds (S33). No in-memory default
spend store: with none wired, a bound use is refused `NoSpentApprovals` (S34).
wasm: host-supplied store through `HostAnswer`. Known gap, recorded not fixed:
a shared spend store or spend RPC on the authority (CTO follow-up; it would
change the `admit` signature).

### C6. Relayed

The SDK builds the relay verifier itself, lazily on the first `Relayed`
verify, from its own keys, `SessionRevocationWatcher::from_sdk` and
`RelayConsentReplica::from_sdk`; no setter, no knob (PE B). Own SPIFFE ID from
`for_workload`/`own_spiffe_ids`. The peer credential is verified as
`Presented` first. `served: Contract` reads the scopes the registered contract
requires of `request.method` (per method, from
`register_capability_contract_with_tools`); before registration it fails
closed with `ContractNotRegistered` (S36). TypeScript adopts per-method served
scopes (today the union of all methods, workload-runtime.ts l.360): parity
fix in the same change (S37). `served: CheckedByReceiver` skips the
served-scope check and returns the path for the receiver to check (S38). Known
gap, recorded not fixed: relay blocks are unsigned (stolen-session relay
chain). An SDK with no workload identity (browser) refuses `Relayed` with
`NoWorkloadIdentity` before any key fetch (S43a).

### C7. Operator

The SDK builds the operator root key resolver itself at the workload connect
step; the `OperatorRootKeyResolver::from_sdk` reference cycle is broken by the
internal revocation plane or a `Weak` (implementation choice, not contract).
`Operator { capabilities }` verifies against operator roots; the session's
capabilities are read with `operator().grants(capability)`, true for a named
capability, false for any other (S39). A non-operator credential is refused
`Operator(InvalidBiscuit)` (S29). No workload identity: `NoWorkloadIdentity`
(S43b).

### C8. ActionGrant

Through verify, via a new sdk-core `Transport` port method
`verify_action_grant(&self, grant) -> Result<ActionGrantVerified, SdkError>`
(default unsupported, as `enrich_svid`; `ConnectTransport` and the FFI
`HttpTransport` implement it). wasm: one begin/resume `FetchRequest` to
`EdgeAuthService/VerifyActionGrant`, the response bound by correlation id.
`check_grant_instance` moves into the sdk-core domain; the instance is compared
in the SDK after the RPC (`WorkflowInstanceMismatch { expected, granted }`,
S41, W02). Only the owning service, with its own workload bearer, may call;
fail closed; an authority refusal maps to `ActionGrantRefused(code)` (S30c,
W03, W04); a non-grant format to `NotActionGrant` before any call (S30a-b);
`UNAVAILABLE` to the existing retryable authority-unreachable refusal. No
positive caching beyond grant expiry and revocation epoch; the raw grant never
enters a log. L1 proto untouched. `quorumauth-sdk`'s
`edge_verify_action_grant*` are removed; W01-W05 call `verify` with
`ActionGrant { workflow_instance }`.

### C9. Typed errors

One `#[non_exhaustive]` `VerifyError` (the existing sdk-core enum, extended),
with stable `code() -> &'static str` and `retryable() -> bool`, crossing every
binding unchanged (TypeScript `VerifyError` with `code`, `retryable`).

- Kept variants (locked): `Revoked`, `RevocationUnknown`, `Invalid`,
  `NoKeyFound`, `KeysUnavailable`, `Stale`, `AlgorithmMismatch`,
  `CarriesActionGrant`, `CarriesDelegationChain`, `GrantsUnavailable`,
  `GrantsUnresolved`, `NotAddressed`, `Standing(TokenRefusal)`, `Transport`.
- Added variants (locked, PE A/B/C): `Relay(RelayRefusal)`,
  `Delegation(DelegationChainRefusal | NotDelegated | NoSpentApprovals)`,
  `Operator(operator-biscuit VerifyError)`, `WorkflowInstanceMismatch
  { expected, granted }`, `ActionGrantRefused(code)`, `NotActionGrant`,
  `ContractNotRegistered`, `NoWorkloadIdentity`.
- `retryable()` true for `KeysUnavailable`, `Stale`, `RevocationUnknown`,
  `GrantsUnavailable`, `Transport`, authority-unreachable and
  `ContractNotRegistered`; false otherwise.
- **Code format (Status: draft).** `<family>.<code>`, families `token`,
  `relay`, `delegation`, `operator`, `action_grant`, `verify`; the `<code>`
  segment reuses the existing stable names where one exists:
  `RelayRefusal::code` (`relay.not_a_biscuit`, `relay.no_relay_block`,
  `relay.peer_holds_no_served_scope`, …), `DelegationChainRefusal`
  (`delegation.out_of_order`, `delegation.wrong_signer`, …), operator-biscuit
  `VerifyError::code` (`operator.invalid_biscuit`,
  `operator.no_matching_capability`, …); new names in the matrix
  (`token.stale`, `action_grant.workflow_instance_mismatch`,
  `verify.contract_not_registered`, `verify.no_workload_identity`, …) are
  proposals. Step files read codes from one generated constant table, so a
  string change at lock touches no cell; cells are bound to the Rust variant.

### C10. Async, retry, timeout, pagination, streaming

Async in both targets (Rust `async fn`, TypeScript `Promise`). No pagination,
no streaming. verify retries nothing itself beyond the existing key-fetch and
refresh ladder; the SDK budget per authority call is unchanged; the caller
retries on `retryable()`.

### C11. Middlewares

The two shipped middlewares (`axum_middleware.rs` l.149,
`sdk/typescript/src/middleware.ts` l.64) pass `service` (the registered service
the route serves), `method` (the request path) and `presentation`
(`Presented` unless the route declares otherwise). Their scenarios belong to
`sdk-l2-middleware` and are outside this matrix.

### C12. Layer boundary and naming

Layer 1 generated Connect stubs (`verifyToken`, `verifyActionGrant`, …) are wire
names, unchanged. Layer 2 `verify` is hand-written once in Rust sdk-core; wasm
and UniFFI bindings and the TypeScript L2 are thin, holding no verify logic
(decision 17). Naming: Rust `verify`, `VerifyRequest`, `Presentation`,
`Verified`, `VerifyError`; TypeScript the same type names, camelCase members.

### C13. Undeclared languages (Status: draft)

`SPEC.md` declares only rust and typescript; no kotlin, swift, python, go or
dart cell exists in this lock. Draft shapes, following amendment A2: Kotlin
`suspend fun verify(credential: String, request: VerifyRequest): Verified`,
sealed `Presentation`, throws `VerifyException`; Swift
`func verify(credential:request:) async throws -> Verified`, `enum
Presentation`; Python `async def verify(credential: str, request:
VerifyRequest) -> Verified`, raises `VerifyError(Exception)`; Go
`func (s *Sdk) Verify(ctx context.Context, credential string, req
VerifyRequest) (*Verified, error)`, `*VerifyError` matched with `errors.As`
(the rename from "context" to "request" avoids the `context.Context` clash).
Go over wazero: one begin/resume wrapper, draft until api-bones#347 lands.
Dart: not declared. A language enters this lock only with its `SPEC.md`
target, rows and lane.

### C14. `SPEC.md` declarations the quorumauth change makes

1. Top level, next to `sdk_languages` (l.146): `sdk_single_entry: verify`.
2. `sdk_languages` equals the union of every surface's targets (today
   `[rust, typescript]`); the gate fails on a difference.
3. `sdk-l2-delegation` l.1859-1863: drop `verifyRelayed`, `verify_relayed`,
   `verify_relayed_with_peer`, `verifyRoleFacts`, `verify_role_facts`.
4. `sdk-l2-operator-biscuit` l.1973-1974: drop `verify_operator`,
   `verifyOperator`.
5. `workflow-action-grants` l.2778-2779: `EdgeAuthService/VerifyActionGrant`
   names `verify` in both languages; add `quorumauth-sdk-core` to its rust
   packages.
6. `workload-own-workflow-delegation`: add `quorumauth-sdk-core` to its rust
   packages (W01-W05 call sdk-core `verify`).
7. The `sdk-l2-verify` contract gains S26-S43 and loses S22-S24 (C16); the
   own-claim step scenarios move to `sdk-l2-spiffe-token`'s contract.

### C15. Enforcement gate

Canonical check `sdk-single-entry` in the brefwiz repo under
`brefwiz-conformance/canonical-checks/`: reads `sdk_single_entry` from
`SPEC.md`; counts public `verify*` items in the rustdoc JSON of
`quorumauth-sdk-core`, `quorumauth-sdk-ffi`, `quorumauth-sdk-wasm`,
`quorumauth-sdk`, in `api-surface.d.ts` and in `l2-methods.json`; each count
must be exactly 1 (`verify`); excluded by name: MFA `verify_totp`,
`verify_recovery`, `verify_sms`, TypeScript `SmsChallenge.verify`. Fails on a
missing rustdoc JSON, an empty discovery, a missing `sdk_single_entry` or a
skipped input. Not opened by this change (brefwiz repo 2-PR cap): a follow-up
item handed to the user.

### C16. Scenarios

- S01-S21: behaviour unchanged; steps call `verify(credential, request)` with
  `Presented`, `service` the verifying workload's own registered service and
  `method` a method of its contract. S18 (outline, examples a: `stock`
  `/ledger.v1.Ledger/Read`, b: `billing` `/ledger.v1.Ledger/Write`): the
  fixture registers the verifying workload as providing `stock` and
  `billing`, so each row holds `Invalid` under either answer to Q1.
- S22-S24 (own claim on the issued channel) leave this contract for the
  workload-connect own-claim step in `sdk-l2-spiffe-token` (PE D); their IDs
  are not reused. S25 stays (R2).
- New, appended in file order: S26-S43 as titled in the matrix. Outline
  examples are numbered by letter. Before-key-fetch rows assert zero authority
  key reads, observed as the `sdk-key-auto-fetch` steps observe them, and for
  ActionGrant zero authority calls.
- Proof: rust `make test-sdk-bdd`; typescript `make test-bdd-ts`. Unknown or
  undefined steps fail the lane; no skip tag.

### Resolved contradictions

- R1. Skill lock gate (open questions zero) against the caller's instruction to
  keep Q1 draft: resolved by scoping. Q1 is draft and named; C16 makes every
  cell Q1-neutral, so the cells lock and the ImplementationSpec takes Q1 as
  the one undecided item (no `ServiceNotOwn` variant, no scenario, until
  decided).
- R2. PE D moves "the 4 issued-channel scenarios": S22-S24 exercise `Issued`
  and move; S25 exercises `Presented` and `Relayed`, which stay public, so it
  cannot move to a step without `verify`. It stays here, its two examples
  S25a, S25b.
- R3. `workflow-action-grants` declares the `VerifyActionGrant` L2 name, but the
  scenarios reaching it belong to `workload-own-workflow-delegation`: rows W01-W05
  go to the owning surface of the scenarios; the endpoint keeps its owner and
  contributes no row.
- R4. "Wrong-kind refusals before any key fetch" against "chain/action-grant
  refusals after signature": only format-on-channel refusals precede key
  fetch; content-kind refusals follow the signature (C3); S31 proves the order.
- R5. TypeScript served scopes (union) against Rust (per method): per method
  in both, S37.

### Parity matrix

Proof commands: rust `make test-sdk-bdd` (cucumber `quorumauth-sdk-e2e-rust`,
test `sdk_e2e`); typescript `make test-bdd-ts` (`sdk/tests/typescript`).
Contract IDs: `sdk_l2_verify.feature` scenarios in file order at
317a5f48 (S01-S25), new ones appended (S26-S43); W01-W05 the
`workload_own_workflow_delegation.feature` scenarios at l.153, 162, 229, 237,
312. Rows run scenario by scenario, rust then typescript. Required =
{rust, typescript} × (55 sdk-l2-verify contract IDs + 5 traversal IDs) = 120
rows; observed = 120 unique rows, all complete.

| Surface | Target | Kind | Contract ID | Complete | Deferred | Partial | Behavior | Typed errors | Auth | Async | Pagination | Retry/timeout | Streaming | Naming | L1 root | L2 surface | Host evidence | Android evidence | iOS evidence | Proof |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| sdk-l2-verify | rust | scenario | S01 Valid JWT is verified locally without a round-trip | true | false | false | C3/C4: kind bearer, verified from held keys, no authority call | `VerifyError`: none | own workload identity (E9); `Presented` | async fn -> Result<Verified, VerifyError> | n/a | none; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S01 Valid JWT is verified locally without a round-trip | true | false | false | C3/C4: kind bearer, verified from held keys, no authority call | `VerifyError`: none | own workload identity (E9); `{kind: 'presented'}` | Promise<Verified>, rejects VerifyError | n/a | none; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S02 Valid Biscuit is verified and carries a future expiry | true | false | false | C4: kind bearer, expiry in future | `VerifyError`: none | own workload identity (E9); `Presented` | async fn -> Result<Verified, VerifyError> | n/a | none; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S02 Valid Biscuit is verified and carries a future expiry | true | false | false | C4: kind bearer, expiry in future | `VerifyError`: none | own workload identity (E9); `{kind: 'presented'}` | Promise<Verified>, rejects VerifyError | n/a | none; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S03 Valid Macaroon is verified via the authority and carries a future expiry | true | false | false | C3: Macaroon answered by authority VerifyToken, kind bearer | `VerifyError`: none | own workload identity (E9); `Presented` | async fn -> Result<Verified, VerifyError> | n/a | key/authority ladder, SDK budget; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S03 Valid Macaroon is verified via the authority and carries a future expiry | true | false | false | C3: Macaroon answered by authority VerifyToken, kind bearer | `VerifyError`: none | own workload identity (E9); `{kind: 'presented'}` | Promise<Verified>, rejects VerifyError | n/a | key/authority ladder, SDK budget; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S04 A verifier left idle past its sessions-ended bound still verifies a freshly issued token | true | false | false | C3: idle verifier refreshes, verifies | `VerifyError`: none | own workload identity (E9); `Presented` | async fn -> Result<Verified, VerifyError> | n/a | refresh bound; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S04 A verifier left idle past its sessions-ended bound still verifies a freshly issued token | true | false | false | C3: idle verifier refreshes, verifies | `VerifyError`: none | own workload identity (E9); `{kind: 'presented'}` | Promise<Verified>, rejects VerifyError | n/a | refresh bound; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S05 A verifier fed by an edge stays current while no origin carries rounds of ended sessions to the trust plane | true | false | false | C3: edge-fed verifier current | `VerifyError`: none | own workload identity (E9); `Presented` | async fn -> Result<Verified, VerifyError> | n/a | refresh bound; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S05 A verifier fed by an edge stays current while no origin carries rounds of ended sessions to the trust plane | true | false | false | C3: edge-fed verifier current | `VerifyError`: none | own workload identity (E9); `{kind: 'presented'}` | Promise<Verified>, rejects VerifyError | n/a | refresh bound; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S06 A verifier cut off from the authority refuses a session as stale once its round has aged past the bound | true | false | false | C3: stale round refused | `VerifyError::Stale` (token.stale) | own workload identity (E9); `Presented` | async fn -> Result<Verified, VerifyError> | n/a | retryable; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S06 A verifier cut off from the authority refuses a session as stale once its round has aged past the bound | true | false | false | C3: stale round refused | `VerifyError` code token.stale | own workload identity (E9); `{kind: 'presented'}` | Promise<Verified>, rejects VerifyError | n/a | retryable; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S07 A verifier whose connections to the authority went silent verifies a freshly issued token once its refresh bound has passed | true | false | false | C3: refresh after silence, verifies | `VerifyError`: none | own workload identity (E9); `Presented` | async fn -> Result<Verified, VerifyError> | n/a | refresh bound; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S07 A verifier whose connections to the authority went silent verifies a freshly issued token once its refresh bound has passed | true | false | false | C3: refresh after silence, verifies | `VerifyError`: none | own workload identity (E9); `{kind: 'presented'}` | Promise<Verified>, rejects VerifyError | n/a | refresh bound; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S08 A verifier fed rounds of ended sessions stays current without reading them | true | false | false | C3: current without reading rounds | `VerifyError`: none | own workload identity (E9); `Presented` | async fn -> Result<Verified, VerifyError> | n/a | none; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S08 A verifier fed rounds of ended sessions stays current without reading them | true | false | false | C3: current without reading rounds | `VerifyError`: none | own workload identity (E9); `{kind: 'presented'}` | Promise<Verified>, rejects VerifyError | n/a | none; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S09 Tampered JWT is rejected locally | true | false | false | C3: signature fails | `VerifyError::Invalid, AlgorithmMismatch or NoKeyFound` (token.invalid) | own workload identity (E9); `Presented` | async fn -> Result<Verified, VerifyError> | n/a | not retryable; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S09 Tampered JWT is rejected locally | true | false | false | C3: signature fails | `VerifyError` code token.invalid | own workload identity (E9); `{kind: 'presented'}` | Promise<Verified>, rejects VerifyError | n/a | not retryable; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S10 Revoked token is rejected locally once the SDK detects the revocation | true | false | false | C3: revoked refused | `VerifyError::Revoked` (token.revoked) | own workload identity (E9); `Presented` | async fn -> Result<Verified, VerifyError> | n/a | not retryable; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S10 Revoked token is rejected locally once the SDK detects the revocation | true | false | false | C3: revoked refused | `VerifyError` code token.revoked | own workload identity (E9); `{kind: 'presented'}` | Promise<Verified>, rejects VerifyError | n/a | not retryable; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S11 Local verify refuses a token carrying an action-execution grant | true | false | false | C3: kind refusal after signature | `VerifyError::CarriesActionGrant` (token.carries_action_grant) | own workload identity (E9); `Presented` | async fn -> Result<Verified, VerifyError> | n/a | not retryable; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S11 Local verify refuses a token carrying an action-execution grant | true | false | false | C3: kind refusal after signature | `VerifyError` code token.carries_action_grant | own workload identity (E9); `{kind: 'presented'}` | Promise<Verified>, rejects VerifyError | n/a | not retryable; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S12 A token naming its scopes by registry number holds those scopes | true | false | false | C4: holds_scope over interned grants, no name listed | `VerifyError`: none | own workload identity (E9); `Presented` | async fn -> Result<Verified, VerifyError> | n/a | none; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S12 A token naming its scopes by registry number holds those scopes | true | false | false | C4: holds_scope over interned grants, no name listed | `VerifyError`: none | own workload identity (E9); `{kind: 'presented'}` | Promise<Verified>, rejects VerifyError | n/a | none; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S13 A token minted at a registry epoch the verifier has not reached is refused | true | false | false | C3: epoch not reached | `VerifyError::GrantsUnavailable` (token.grants_unavailable) | own workload identity (E9); `Presented` | async fn -> Result<Verified, VerifyError> | n/a | retryable; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S13 A token minted at a registry epoch the verifier has not reached is refused | true | false | false | C3: epoch not reached | `VerifyError` code token.grants_unavailable | own workload identity (E9); `{kind: 'presented'}` | Promise<Verified>, rejects VerifyError | n/a | retryable; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S14 A scope the registry has retired is ignored | true | false | false | C4: retired scope not held | `VerifyError`: none | own workload identity (E9); `Presented` | async fn -> Result<Verified, VerifyError> | n/a | none; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S14 A scope the registry has retired is ignored | true | false | false | C4: retired scope not held | `VerifyError`: none | own workload identity (E9); `{kind: 'presented'}` | Promise<Verified>, rejects VerifyError | n/a | none; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S15 A service admits a token whose scope is held as an interned grant | true | false | false | C4: holds_scope true | `VerifyError`: none | own workload identity (E9); `Presented` | async fn -> Result<Verified, VerifyError> | n/a | none; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S15 A service admits a token whose scope is held as an interned grant | true | false | false | C4: holds_scope true | `VerifyError`: none | own workload identity (E9); `{kind: 'presented'}` | Promise<Verified>, rejects VerifyError | n/a | none; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S16 A service refuses a scope the interned token does not hold | true | false | false | C4: holds_scope false, verify succeeds | `VerifyError`: none | own workload identity (E9); `Presented` | async fn -> Result<Verified, VerifyError> | n/a | none; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S16 A service refuses a scope the interned token does not hold | true | false | false | C4: holds_scope false, verify succeeds | `VerifyError`: none | own workload identity (E9); `{kind: 'presented'}` | Promise<Verified>, rejects VerifyError | n/a | none; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S17 A service admits a request the holder's restriction names and reads the interned grants | true | false | false | C2/C4: request.service+method match restriction; holds_scope, holds_namespace_grant | `VerifyError`: none | own workload identity (E9); `Presented` | async fn -> Result<Verified, VerifyError> | n/a | none; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S17 A service admits a request the holder's restriction names and reads the interned grants | true | false | false | C2/C4: request.service+method match restriction; holds_scope, holds_namespace_grant | `VerifyError`: none | own workload identity (E9); `{kind: 'presented'}` | Promise<Verified>, rejects VerifyError | n/a | none; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S18a A service refuses a request the holder's restriction does not name (stock, /ledger.v1.Ledger/Read) | true | false | false | C2: method outside restriction | `VerifyError::Invalid` (token.invalid) | own workload identity (E9); `Presented` | async fn -> Result<Verified, VerifyError> | n/a | not retryable; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S18a A service refuses a request the holder's restriction does not name (stock, /ledger.v1.Ledger/Read) | true | false | false | C2: method outside restriction | `VerifyError` code token.invalid | own workload identity (E9); `{kind: 'presented'}` | Promise<Verified>, rejects VerifyError | n/a | not retryable; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S18b A service refuses a request the holder's restriction does not name (billing, /ledger.v1.Ledger/Write) | true | false | false | C2: service outside restriction (fixture: Q1-neutral, C16) | `VerifyError::Invalid` (token.invalid) | own workload identity (E9); `Presented` | async fn -> Result<Verified, VerifyError> | n/a | not retryable; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S18b A service refuses a request the holder's restriction does not name (billing, /ledger.v1.Ledger/Write) | true | false | false | C2: service outside restriction (fixture: Q1-neutral, C16) | `VerifyError` code token.invalid | own workload identity (E9); `{kind: 'presented'}` | Promise<Verified>, rejects VerifyError | n/a | not retryable; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S19 A service refuses a token minted at a registry epoch it has not reached as one to retry | true | false | false | C3: grants unreadable yet | `VerifyError::GrantsUnavailable` (token.grants_unavailable) | own workload identity (E9); `Presented` | async fn -> Result<Verified, VerifyError> | n/a | retryable; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S19 A service refuses a token minted at a registry epoch it has not reached as one to retry | true | false | false | C3: grants unreadable yet | `VerifyError` code token.grants_unavailable | own workload identity (E9); `{kind: 'presented'}` | Promise<Verified>, rejects VerifyError | n/a | retryable; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S20 A service refuses for good a token naming a grant its registry never numbered | true | false | false | C3: grants unresolved | `VerifyError::GrantsUnresolved` (token.grants_unresolved) | own workload identity (E9); `Presented` | async fn -> Result<Verified, VerifyError> | n/a | not retryable; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S20 A service refuses for good a token naming a grant its registry never numbered | true | false | false | C3: grants unresolved | `VerifyError` code token.grants_unresolved | own workload identity (E9); `{kind: 'presented'}` | Promise<Verified>, rejects VerifyError | n/a | not retryable; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S21 A service admits a credential too long to name its namespace grants | true | false | false | C4: namespace grants held without listing | `VerifyError`: none | own workload identity (E9); `Presented` | async fn -> Result<Verified, VerifyError> | n/a | none; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S21 A service admits a credential too long to name its namespace grants | true | false | false | C4: namespace grants held without listing | `VerifyError`: none | own workload identity (E9); `{kind: 'presented'}` | Promise<Verified>, rejects VerifyError | n/a | none; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S25a A workload's own claim presented or relayed is refused as not addressed (presented) | true | false | false | C3: own claim on Presented not addressed | `VerifyError::NotAddressed` (token.not_addressed) | own workload identity (E9); `Presented` | async fn -> Result<Verified, VerifyError> | n/a | not retryable; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S25a A workload's own claim presented or relayed is refused as not addressed (presented) | true | false | false | C3: own claim on Presented not addressed | `VerifyError` code token.not_addressed | own workload identity (E9); `{kind: 'presented'}` | Promise<Verified>, rejects VerifyError | n/a | not retryable; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S25b A workload's own claim presented or relayed is refused as not addressed (relayed) | true | false | false | C3/C6: own claim as peer credential not addressed | `VerifyError::NotAddressed` (token.not_addressed) | own workload identity (E9); `Relayed{Contract}` | async fn -> Result<Verified, VerifyError> | n/a | not retryable; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S25b A workload's own claim presented or relayed is refused as not addressed (relayed) | true | false | false | C3/C6: own claim as peer credential not addressed | `VerifyError` code token.not_addressed | own workload identity (E9); `{kind: 'relayed'}` | Promise<Verified>, rejects VerifyError | n/a | not retryable; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S26a Presented refuses a credential of another kind after its signature verifies (action-execution grant) | true | false | false | C3: kind refusal after signature | `VerifyError::CarriesActionGrant` (token.carries_action_grant) | own workload identity (E9); `Presented` | async fn -> Result<Verified, VerifyError> | n/a | not retryable; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S26a Presented refuses a credential of another kind after its signature verifies (action-execution grant) | true | false | false | C3: kind refusal after signature | `VerifyError` code token.carries_action_grant | own workload identity (E9); `{kind: 'presented'}` | Promise<Verified>, rejects VerifyError | n/a | not retryable; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S26b Presented refuses a credential of another kind after its signature verifies (delegation chain) | true | false | false | C3: kind refusal after signature | `VerifyError::CarriesDelegationChain` (token.carries_delegation_chain) | own workload identity (E9); `Presented` | async fn -> Result<Verified, VerifyError> | n/a | not retryable; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S26b Presented refuses a credential of another kind after its signature verifies (delegation chain) | true | false | false | C3: kind refusal after signature | `VerifyError` code token.carries_delegation_chain | own workload identity (E9); `{kind: 'presented'}` | Promise<Verified>, rejects VerifyError | n/a | not retryable; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S27a Relayed refuses a credential it cannot carry (JWT, before any key fetch) | true | false | false | C3: format-on-channel, zero key reads | `VerifyError::Relay(NotABiscuit)` (relay.not_a_biscuit) | own workload identity (E9); `Relayed{Contract}` | async fn -> Result<Verified, VerifyError> | n/a | not retryable; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S27a Relayed refuses a credential it cannot carry (JWT, before any key fetch) | true | false | false | C3: format-on-channel, zero key reads | `VerifyError` code relay.not_a_biscuit | own workload identity (E9); `{kind: 'relayed'}` | Promise<Verified>, rejects VerifyError | n/a | not retryable; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S27b Relayed refuses a credential it cannot carry (Macaroon, before any key fetch) | true | false | false | C3: format-on-channel, zero key reads | `VerifyError::Relay(NotABiscuit)` (relay.not_a_biscuit) | own workload identity (E9); `Relayed{Contract}` | async fn -> Result<Verified, VerifyError> | n/a | not retryable; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S27b Relayed refuses a credential it cannot carry (Macaroon, before any key fetch) | true | false | false | C3: format-on-channel, zero key reads | `VerifyError` code relay.not_a_biscuit | own workload identity (E9); `{kind: 'relayed'}` | Promise<Verified>, rejects VerifyError | n/a | not retryable; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S27c Relayed refuses a credential it cannot carry (session Biscuit without relay block, after signature) | true | false | false | C3: kind refusal after signature | `VerifyError::Relay(NoRelayBlock)` (relay.no_relay_block) | own workload identity (E9); `Relayed{Contract}` | async fn -> Result<Verified, VerifyError> | n/a | not retryable; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S27c Relayed refuses a credential it cannot carry (session Biscuit without relay block, after signature) | true | false | false | C3: kind refusal after signature | `VerifyError` code relay.no_relay_block | own workload identity (E9); `{kind: 'relayed'}` | Promise<Verified>, rejects VerifyError | n/a | not retryable; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S28a Delegated refuses a credential that is no delegation chain (JWT, before any key fetch) | true | false | false | C3: format-on-channel, zero key reads | `VerifyError::Delegation(NotDelegated)` (delegation.not_delegated) | own workload identity (E9); `Delegated{None}` | async fn -> Result<Verified, VerifyError> | n/a | not retryable; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S28a Delegated refuses a credential that is no delegation chain (JWT, before any key fetch) | true | false | false | C3: format-on-channel, zero key reads | `VerifyError` code delegation.not_delegated | own workload identity (E9); `{kind: 'delegated'}` | Promise<Verified>, rejects VerifyError | n/a | not retryable; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S28b Delegated refuses a credential that is no delegation chain (Macaroon, before any key fetch) | true | false | false | C3: format-on-channel, zero key reads | `VerifyError::Delegation(NotDelegated)` (delegation.not_delegated) | own workload identity (E9); `Delegated{None}` | async fn -> Result<Verified, VerifyError> | n/a | not retryable; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S28b Delegated refuses a credential that is no delegation chain (Macaroon, before any key fetch) | true | false | false | C3: format-on-channel, zero key reads | `VerifyError` code delegation.not_delegated | own workload identity (E9); `{kind: 'delegated'}` | Promise<Verified>, rejects VerifyError | n/a | not retryable; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S28c Delegated refuses a credential that is no delegation chain (session Biscuit, after signature) | true | false | false | C3: kind refusal after signature | `VerifyError::Delegation(NotDelegated)` (delegation.not_delegated) | own workload identity (E9); `Delegated{None}` | async fn -> Result<Verified, VerifyError> | n/a | not retryable; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S28c Delegated refuses a credential that is no delegation chain (session Biscuit, after signature) | true | false | false | C3: kind refusal after signature | `VerifyError` code delegation.not_delegated | own workload identity (E9); `{kind: 'delegated'}` | Promise<Verified>, rejects VerifyError | n/a | not retryable; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S29a Operator refuses a credential that is no operator session (JWT, before any key fetch) | true | false | false | C3: format-on-channel, zero key reads | `VerifyError::Operator(InvalidBiscuit)` (operator.invalid_biscuit) | own workload identity (E9); `Operator{capabilities}` | async fn -> Result<Verified, VerifyError> | n/a | not retryable; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S29a Operator refuses a credential that is no operator session (JWT, before any key fetch) | true | false | false | C3: format-on-channel, zero key reads | `VerifyError` code operator.invalid_biscuit | own workload identity (E9); `{kind: 'operator'}` | Promise<Verified>, rejects VerifyError | n/a | not retryable; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S29b Operator refuses a credential that is no operator session (Macaroon, before any key fetch) | true | false | false | C3: format-on-channel, zero key reads | `VerifyError::Operator(InvalidBiscuit)` (operator.invalid_biscuit) | own workload identity (E9); `Operator{capabilities}` | async fn -> Result<Verified, VerifyError> | n/a | not retryable; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S29b Operator refuses a credential that is no operator session (Macaroon, before any key fetch) | true | false | false | C3: format-on-channel, zero key reads | `VerifyError` code operator.invalid_biscuit | own workload identity (E9); `{kind: 'operator'}` | Promise<Verified>, rejects VerifyError | n/a | not retryable; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S29c Operator refuses a credential that is no operator session (platform session Biscuit, at its signature) | true | false | false | C3/C7: operator-root signature fails | `VerifyError::Operator(InvalidBiscuit)` (operator.invalid_biscuit) | own workload identity (E9); `Operator{capabilities}` | async fn -> Result<Verified, VerifyError> | n/a | not retryable; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S29c Operator refuses a credential that is no operator session (platform session Biscuit, at its signature) | true | false | false | C3/C7: operator-root signature fails | `VerifyError` code operator.invalid_biscuit | own workload identity (E9); `{kind: 'operator'}` | Promise<Verified>, rejects VerifyError | n/a | not retryable; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S30a ActionGrant refuses a credential that is no action grant (JWT, before any key fetch or authority call) | true | false | false | C3/C8: format-on-channel, zero key reads, zero RPC | `VerifyError::NotActionGrant` (action_grant.not_action_grant) | own workload identity (E9); `ActionGrant{instance}` | async fn -> Result<Verified, VerifyError> | n/a | not retryable; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S30a ActionGrant refuses a credential that is no action grant (JWT, before any key fetch or authority call) | true | false | false | C3/C8: format-on-channel, zero key reads, zero RPC | `VerifyError` code action_grant.not_action_grant | own workload identity (E9); `{kind: 'actionGrant'}` | Promise<Verified>, rejects VerifyError | n/a | not retryable; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S30b ActionGrant refuses a credential that is no action grant (Macaroon, before any key fetch or authority call) | true | false | false | C3/C8: format-on-channel, zero key reads, zero RPC | `VerifyError::NotActionGrant` (action_grant.not_action_grant) | own workload identity (E9); `ActionGrant{instance}` | async fn -> Result<Verified, VerifyError> | n/a | not retryable; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S30b ActionGrant refuses a credential that is no action grant (Macaroon, before any key fetch or authority call) | true | false | false | C3/C8: format-on-channel, zero key reads, zero RPC | `VerifyError` code action_grant.not_action_grant | own workload identity (E9); `{kind: 'actionGrant'}` | Promise<Verified>, rejects VerifyError | n/a | not retryable; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S30c ActionGrant refuses a credential that is no action grant (session Biscuit, after the authority checks it) | true | false | false | C8: authority refuses, mapped | `VerifyError::ActionGrantRefused(code)` (action_grant.refused) | own workload identity (E9); `ActionGrant{instance}` | async fn -> Result<Verified, VerifyError> | n/a | not retryable; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S30c ActionGrant refuses a credential that is no action grant (session Biscuit, after the authority checks it) | true | false | false | C8: authority refuses, mapped | `VerifyError` code action_grant.refused | own workload identity (E9); `{kind: 'actionGrant'}` | Promise<Verified>, rejects VerifyError | n/a | not retryable; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S31a A tampered credential of another kind is refused as invalid before its kind is read (delegation chain, presented) | true | false | false | C3 ordering proof: signature before kind | `VerifyError::Invalid` (token.invalid) | own workload identity (E9); `Presented` | async fn -> Result<Verified, VerifyError> | n/a | not retryable; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S31a A tampered credential of another kind is refused as invalid before its kind is read (delegation chain, presented) | true | false | false | C3 ordering proof: signature before kind | `VerifyError` code token.invalid | own workload identity (E9); `{kind: 'presented'}` | Promise<Verified>, rejects VerifyError | n/a | not retryable; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S31b A tampered credential of another kind is refused as invalid before its kind is read (action-execution grant, presented) | true | false | false | C3 ordering proof: signature before kind | `VerifyError::Invalid` (token.invalid) | own workload identity (E9); `Presented` | async fn -> Result<Verified, VerifyError> | n/a | not retryable; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S31b A tampered credential of another kind is refused as invalid before its kind is read (action-execution grant, presented) | true | false | false | C3 ordering proof: signature before kind | `VerifyError` code token.invalid | own workload identity (E9); `{kind: 'presented'}` | Promise<Verified>, rejects VerifyError | n/a | not retryable; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S31c A tampered credential of another kind is refused as invalid before its kind is read (delegation chain, delegated) | true | false | false | C3 ordering proof: signature before chain checks | `VerifyError::Invalid` (token.invalid) | own workload identity (E9); `Delegated{None}` | async fn -> Result<Verified, VerifyError> | n/a | not retryable; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S31c A tampered credential of another kind is refused as invalid before its kind is read (delegation chain, delegated) | true | false | false | C3 ordering proof: signature before chain checks | `VerifyError` code token.invalid | own workload identity (E9); `{kind: 'delegated'}` | Promise<Verified>, rejects VerifyError | n/a | not retryable; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S32 A delegation chain verified through verify is admitted once its use is spent | true | false | false | C5: verify checks, admit spends | `VerifyError`: none | own workload identity (E9); `Delegated{Some(request)}` | async fn -> Result<Verified, VerifyError> | n/a | none; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S32 A delegation chain verified through verify is admitted once its use is spent | true | false | false | C5: verify checks, admit spends | `VerifyError`: none | own workload identity (E9); `{kind: 'delegated'}` | Promise<Verified>, rejects VerifyError | n/a | none; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S33 A verified delegation authorizes no bound operation until it is admitted | true | false | false | C5: delegation() unauthorizing before admit | `VerifyError`: none | own workload identity (E9); `Delegated{Some(request)}` | async fn -> Result<Verified, VerifyError> | n/a | none; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S33 A verified delegation authorizes no bound operation until it is admitted | true | false | false | C5: delegation() unauthorizing before admit | `VerifyError`: none | own workload identity (E9); `{kind: 'delegated'}` | Promise<Verified>, rejects VerifyError | n/a | none; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S34 A bound delegation use is refused when no spent-approvals store is wired | true | false | false | C5: no store, bound use refused at admit | `VerifyError::Delegation(NoSpentApprovals)` (delegation.no_spent_approvals) | own workload identity (E9); `Delegated{Some(request)}` | async fn -> Result<Verified, VerifyError> | n/a | not retryable; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S34 A bound delegation use is refused when no spent-approvals store is wired | true | false | false | C5: no store, bound use refused at admit | `VerifyError` code delegation.no_spent_approvals | own workload identity (E9); `{kind: 'delegated'}` | Promise<Verified>, rejects VerifyError | n/a | not retryable; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S35 A relayed request verified against the registered contract is admitted for the method it calls | true | false | false | C6: per-method served scopes | `VerifyError`: none | own workload identity (E9); `Relayed{Contract}` | async fn -> Result<Verified, VerifyError> | n/a | none; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S35 A relayed request verified against the registered contract is admitted for the method it calls | true | false | false | C6: per-method served scopes | `VerifyError`: none | own workload identity (E9); `{kind: 'relayed'}` | Promise<Verified>, rejects VerifyError | n/a | none; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S36 A relayed request verified before the workload registers its contract is refused | true | false | false | C6: fail closed before registration | `VerifyError::ContractNotRegistered` (verify.contract_not_registered) | own workload identity (E9); `Relayed{Contract}` | async fn -> Result<Verified, VerifyError> | n/a | retryable (after registration); SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S36 A relayed request verified before the workload registers its contract is refused | true | false | false | C6: fail closed before registration | `VerifyError` code verify.contract_not_registered | own workload identity (E9); `{kind: 'relayed'}` | Promise<Verified>, rejects VerifyError | n/a | retryable (after registration); SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S37 A relayed peer holding only another method's scope is refused | true | false | false | C6: per-method, parity fix | `VerifyError::Relay(PeerHoldsNoServedScope)` (relay.peer_holds_no_served_scope) | own workload identity (E9); `Relayed{Contract}` | async fn -> Result<Verified, VerifyError> | n/a | not retryable; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S37 A relayed peer holding only another method's scope is refused | true | false | false | C6: per-method, parity fix | `VerifyError` code relay.peer_holds_no_served_scope | own workload identity (E9); `{kind: 'relayed'}` | Promise<Verified>, rejects VerifyError | n/a | not retryable; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S38 A relayed request checked by the receiver is admitted and carries its relay path | true | false | false | C6: CheckedByReceiver skips served-scope check | `VerifyError`: none | own workload identity (E9); `Relayed{CheckedByReceiver}` | async fn -> Result<Verified, VerifyError> | n/a | none; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S38 A relayed request checked by the receiver is admitted and carries its relay path | true | false | false | C6: CheckedByReceiver skips served-scope check | `VerifyError`: none | own workload identity (E9); `{kind: 'relayed'}` | Promise<Verified>, rejects VerifyError | n/a | none; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S39 An operator session verified through verify grants the capability it names and no other | true | false | false | C7: operator().grants(capability) | `VerifyError`: none | own workload identity (E9); `Operator{capabilities}` | async fn -> Result<Verified, VerifyError> | n/a | none; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S39 An operator session verified through verify grants the capability it names and no other | true | false | false | C7: operator().grants(capability) | `VerifyError`: none | own workload identity (E9); `{kind: 'operator'}` | Promise<Verified>, rejects VerifyError | n/a | none; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S40 The owning service verifies an action grant for the instance it serves through verify | true | false | false | C8: authority RPC, instance compared in SDK | `VerifyError`: none | own workload identity (E9); `ActionGrant{instance}` | async fn -> Result<Verified, VerifyError> | n/a | UNAVAILABLE retryable; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S40 The owning service verifies an action grant for the instance it serves through verify | true | false | false | C8: authority RPC, instance compared in SDK | `VerifyError`: none | own workload identity (E9); `{kind: 'actionGrant'}` | Promise<Verified>, rejects VerifyError | n/a | UNAVAILABLE retryable; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S41 An action grant for another instance is refused | true | false | false | C8: instance compare after RPC | `VerifyError::WorkflowInstanceMismatch{expected,granted}` (action_grant.workflow_instance_mismatch) | own workload identity (E9); `ActionGrant{instance}` | async fn -> Result<Verified, VerifyError> | n/a | not retryable; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S41 An action grant for another instance is refused | true | false | false | C8: instance compare after RPC | `VerifyError` code action_grant.workflow_instance_mismatch | own workload identity (E9); `{kind: 'actionGrant'}` | Promise<Verified>, rejects VerifyError | n/a | not retryable; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S42a Verified answers exactly one kind (user session: bearer) | true | false | false | C4: kind bearer, other accessors empty | `VerifyError`: none | own workload identity (E9); `Presented` | async fn -> Result<Verified, VerifyError> | n/a | none; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S42a Verified answers exactly one kind (user session: bearer) | true | false | false | C4: kind bearer, other accessors empty | `VerifyError`: none | own workload identity (E9); `{kind: 'presented'}` | Promise<Verified>, rejects VerifyError | n/a | none; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S42b Verified answers exactly one kind (service credential: service_token) | true | false | false | C4: kind service_token, other accessors empty | `VerifyError`: none | own workload identity (E9); `Presented` | async fn -> Result<Verified, VerifyError> | n/a | none; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S42b Verified answers exactly one kind (service credential: service_token) | true | false | false | C4: kind service_token, other accessors empty | `VerifyError`: none | own workload identity (E9); `{kind: 'presented'}` | Promise<Verified>, rejects VerifyError | n/a | none; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S43a An SDK without a workload identity refuses a relayed presentation | true | false | false | C6/C7: stable refusal before key fetch | `VerifyError::NoWorkloadIdentity` (verify.no_workload_identity) | own workload identity (E9); `Relayed{Contract}` | async fn -> Result<Verified, VerifyError> | n/a | not retryable; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S43a An SDK without a workload identity refuses a relayed presentation | true | false | false | C6/C7: stable refusal before key fetch | `VerifyError` code verify.no_workload_identity | own workload identity (E9); `{kind: 'relayed'}` | Promise<Verified>, rejects VerifyError | n/a | not retryable; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| sdk-l2-verify | rust | scenario | S43b An SDK without a workload identity refuses an operator presentation | true | false | false | C6/C7: stable refusal before key fetch | `VerifyError::NoWorkloadIdentity` (verify.no_workload_identity) | own workload identity (E9); `Operator{capabilities}` | async fn -> Result<Verified, VerifyError> | n/a | not retryable; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| sdk-l2-verify | typescript | scenario | S43b An SDK without a workload identity refuses an operator presentation | true | false | false | C6/C7: stable refusal before key fetch | `VerifyError` code verify.no_workload_identity | own workload identity (E9); `{kind: 'operator'}` | Promise<Verified>, rejects VerifyError | n/a | not retryable; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| workload-own-workflow-delegation | rust | scenario | W01 The owning service verifies the grant for the instance it is serving | true | false | false | C8: accepted, grant names instance | `VerifyError`: none | own workload identity (E9); `ActionGrant{instance}` | async fn -> Result<Verified, VerifyError> | n/a | UNAVAILABLE retryable; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| workload-own-workflow-delegation | typescript | scenario | W01 The owning service verifies the grant for the instance it is serving | true | false | false | C8: accepted, grant names instance | `VerifyError`: none | own workload identity (E9); `{kind: 'actionGrant'}` | Promise<Verified>, rejects VerifyError | n/a | UNAVAILABLE retryable; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| workload-own-workflow-delegation | rust | scenario | W02 A grant for one instance presented while serving another is refused | true | false | false | C8: instance compare after RPC | `VerifyError::WorkflowInstanceMismatch{expected,granted}` (action_grant.workflow_instance_mismatch) | own workload identity (E9); `ActionGrant{instance}` | async fn -> Result<Verified, VerifyError> | n/a | not retryable; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| workload-own-workflow-delegation | typescript | scenario | W02 A grant for one instance presented while serving another is refused | true | false | false | C8: instance compare after RPC | `VerifyError` code action_grant.workflow_instance_mismatch | own workload identity (E9); `{kind: 'actionGrant'}` | Promise<Verified>, rejects VerifyError | n/a | not retryable; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| workload-own-workflow-delegation | rust | scenario | W03 Another workload presenting the grant is refused at verification | true | false | false | C8: authority PermissionDenied | `VerifyError::ActionGrantRefused(code)` (action_grant.refused) | own workload identity (E9); `ActionGrant{instance}` | async fn -> Result<Verified, VerifyError> | n/a | not retryable; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| workload-own-workflow-delegation | typescript | scenario | W03 Another workload presenting the grant is refused at verification | true | false | false | C8: authority PermissionDenied | `VerifyError` code action_grant.refused | own workload identity (E9); `{kind: 'actionGrant'}` | Promise<Verified>, rejects VerifyError | n/a | not retryable; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| workload-own-workflow-delegation | rust | scenario | W04 A grant an organization administrator has ended is refused at verification | true | false | false | C8: authority PermissionDenied (ended) | `VerifyError::ActionGrantRefused(code)` (action_grant.refused) | own workload identity (E9); `ActionGrant{instance}` | async fn -> Result<Verified, VerifyError> | n/a | not retryable; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| workload-own-workflow-delegation | typescript | scenario | W04 A grant an organization administrator has ended is refused at verification | true | false | false | C8: authority PermissionDenied (ended) | `VerifyError` code action_grant.refused | own workload identity (E9); `{kind: 'actionGrant'}` | Promise<Verified>, rejects VerifyError | n/a | not retryable; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |
| workload-own-workflow-delegation | rust | scenario | W05 A minted grant verifies as the work of the organization the delegation names | true | false | false | C8: accepted, work organization | `VerifyError`: none | own workload identity (E9); `ActionGrant{instance}` | async fn -> Result<Verified, VerifyError> | n/a | UNAVAILABLE retryable; SDK budget unchanged | n/a | snake_case `verify`, enum `Presentation` | generated Connect stubs (buf) via sdk-core `Transport` | `quorumauth-sdk-core` `QuorumAuthSdk::verify` | Linux cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-sdk-bdd` |
| workload-own-workflow-delegation | typescript | scenario | W05 A minted grant verifies as the work of the organization the delegation names | true | false | false | C8: accepted, work organization | `VerifyError`: none | own workload identity (E9); `{kind: 'actionGrant'}` | Promise<Verified>, rejects VerifyError | n/a | UNAVAILABLE retryable; SDK budget unchanged | n/a | camelCase `verify`, discriminated union `Presentation` | `quorumauth-sdk-wasm` binding; host fetch begin/resume | `@brefwiz/quorumauth-sdk` `QuorumAuthSdk.verify` | Node cucumber lane | n/a: not a mobile target | n/a: not a mobile target | `make test-bdd-ts` |

Contradictions: 0
Open questions: 1 (Q1, draft; no cell depends on it)
Deferred cells: 0
Partial cells: 0
