// SPDX-License-Identifier: MIT
//
// Contract annotations for service authors.
// F1: Every bones.v1.TypedValue field carries typed_by naming the sibling
// string field holding its definition id.
//
// `bones.v1.errors` — declares the error variants an RPC may return.
// Variant names are ALL_CAPS_SNAKE strings referencing the service's
// companion error enum (the enum itself is service-owned; this
// option just enumerates which variants apply per RPC).
//
// Usage:
//
//   service AuthService {
//     rpc Login(LoginRequest) returns (LoginResponse) {
//       option (bones.v1.errors) = "INVALID_CREDENTIALS";
//       option (bones.v1.errors) = "ACCOUNT_LOCKED";
//       option (bones.v1.errors) = "MFA_REQUIRED";
//     }
//   }
//
// SDK generators consume the annotation to emit typed per-RPC error
// surfaces; undeclared runtime errors map to a catch-all variant
// keyed off `google.rpc.Status`.
//
// `bones.v1.authz` — declares what authority an RPC requires. The
// declaration belongs to the contract, so it travels with the
// contract: the RPC carries it, not the server implementation.
//
// Authority is capability, not principal class. `requires` names the
// CanonicalClaim scopes a caller must hold. The question an RPC asks
// is "does this principal hold the authority for this operation",
// never "what kind of thing is this principal". Scope strings are the
// platform's existing operation-authority vocabulary; this option
// introduces no second one.
//
// There is deliberately no service-vs-user axis here. A delegated
// token carries a user subject and a service actor simultaneously, so
// no single class describes it, and a class gate on such a token can
// only be made permissive rather than correct. Authenticating a
// caller establishes who they are; it never establishes what they may
// do.
//
// Usage:
//
//   service ReservationService {
//     rpc Reserve(ReserveRequest) returns (ReserveResponse) {
//       option (bones.v1.authz) = {
//         kind: AUTHZ_KIND_AUTHENTICATED,
//         requires: "reservation:write"
//       };
//     }
//     rpc GetHealth(GetHealthRequest) returns (GetHealthResponse) {
//       option (bones.v1.authz) = {
//         kind: AUTHZ_KIND_PUBLIC,
//         reason: "liveness probe, no tenant data"
//       };
//     }
//   }
//
// An RPC with no `authz` option is denied, and an authenticated RPC
// naming no `requires` scope is denied. A new RPC is therefore secure
// before anyone remembers it exists; declaring the authority it needs
// is the only way to make it reachable.
//
// `bones.v1.provided_capabilities` names the allocated capabilities one
// protobuf service serves. Enrollment tooling derives each capability's
// authority from the service's authenticated RPC `requires` values and from
// its `provided_broker_scopes` entries. Consumers name the capability; they
// never copy its provider-owned scope vocabulary.
//
// Naming one here does not make it yours. A capability name is allocated by
// the authority to an owner, and this option states which allocated names this
// service serves — a declaration that the authority verifies against the
// allocation, never one that creates it. A service naming a capability its
// owner does not hold is refused when its workload is declared.
//
// Tier-zero names are the exception, and are genesis rather than allocated:
// what every other workload attests against cannot hold a title issued by the
// authority it bootstraps.
//
// Plural because a service may serve more than one allocated name, and because
// which of them it serves at a given moment is not always all of them — an
// entitlement decides that, and a singular field cannot express a subset.
//
// Usage:
//
//   service ReservationService {
//     option (bones.v1.provided_capabilities) = "reservations.schedule";
//     option (bones.v1.provided_capabilities) = "reservations.waitlist";
//     // RPC declarations follow.
//   }
//
// `bones.v1.capability` is the singular predecessor. It carries the same
// meaning for one name and stays readable, so a service migrates when it
// chooses rather than when this file changes. A service setting both is
// refused rather than merged: two answers to what a service provides is the
// condition the allocation exists to remove.
//
// `bones.v1.required_capabilities` names the capabilities a service
// must have bound before it can serve — the same declaration, pointed
// the other way. A service already states what it provides here, and
// enrollment reads that from this descriptor; what it needs belongs
// beside it rather than in a second document the binary does not
// carry.
//
// The names are the platform's capability vocabulary, the one a
// service manifest already uses and a runtime intent is already
// compiled from. This option introduces no second one.
//
// Each entry carries the scopes the service intends to exercise against
// that capability, for the same reason an RPC carries `authz.requires`: a
// dependency is not "I reach this provider", it is "I reach this provider
// and hold what its surface asks of me". A bare name cannot be reconciled
// into a grant, so anything reconciling one had to read a second document,
// and a service admitted on a reachable-but-ungranted dependency reports
// itself able to serve and fails the first real call.
//
// The entry is the ask and never the answer. Which asks are granted, whether
// a grant is enabled, and at what extent are the authority's to decide, and
// they resolve when the credential refreshes rather than when the service was
// built. A declaration that stated its own grant would be the provider
// authorising itself — the condition an allocation exists to remove.
//
// The provided side carries no scopes but one kind: what a served capability
// requires of its callers is already declared once, on the RPCs that offer it,
// and deriving it from there is what keeps one answer. The one exception is a
// broker scope (`provided_broker_scopes` below): no RPC requires it, so there
// is nothing to derive it from.
//
// Absent means this service requires nothing to serve, which is the
// correct reading for a tier-zero component: what every other workload
// attests against cannot itself wait on one of them.
//
// Usage:
//
//   service ReservationService {
//     option (bones.v1.capability) = "reservations.schedule";
//     option (bones.v1.required_capabilities) = {
//       name: "platform.auth",
//       scopes: ["auth:introspect"]
//     };
//     option (bones.v1.required_capabilities) = { name: "platform.config" };
//     // RPC declarations follow.
//   }
//
// `bones.v1.capability_labels` and `bones.v1.permission_labels` let a
// provider label, in the same contract, the capabilities and scopes it
// defines. The identifiers above are for machines; the person who
// grants a capability or a scope reads a label, not the identifier.
// Declaring the label beside what defines it means no consumer keeps a
// map from identifier to text.
//
// Across one contract's descriptor set, every capability it provides
// (via `capability` or `provided_capabilities`) and every scope its
// authenticated RPCs require or it declares in `provided_broker_scopes`
// carries exactly one label, declared on a service that provides that
// capability, requires that scope, or declares it. A second label for the
// same name is refused, not merged, and a label for a name or scope the
// contract does not provide is refused: a provider labels only its own
// authority.
//
// A permission label says what a holder can do ("Create and change
// reservations"); a capability label names the area it belongs to
// ("Reservations"). Neither names an internal service.
//
// Labels are presentation, not authority: declaring one grants
// nothing and narrows nothing. What is granted stays exactly what
// `capability`, `provided_capabilities`, `AuthzRule.requires`, and
// `provided_broker_scopes` already say.
//
// Usage:
//
//   service ReservationService {
//     option (bones.v1.capability) = "reservations.schedule";
//     option (bones.v1.capability_labels) = {
//       name: "reservations.schedule",
//       label: { text: "Reservations", translations: { key: "fr" value: "Réservations" } }
//     };
//     option (bones.v1.permission_labels) = {
//       scope: "reservation:write",
//       label: { text: "Create and change reservations" }
//     };
//     // RPC declarations follow.
//   }

// `bones.v1.provided_broker_scopes` declares scopes of a capability this
// contract provides that no RPC requires, because a broker rather than an
// RPC enforces them: the right to subscribe to the provider's own events,
// or a broker's own provisioning authority. Enrollment derives a
// capability's scopes from RPC `requires` alone, so a capability over
// events, which serves no RPC, would otherwise have no scope to confer.
//
// Each entry names the provided capability it belongs to, the scope, and
// optionally `implied_by`. Its grant class is `capability` by construction,
// so the entry states none: the scope is granted by capability consumption
// or an explicit capability grant, exactly like an RPC-derived scope, and
// registered, granted, revoked and audited by the same authority, the
// registration authority. It names no enforcer either: the event form is
// recognized by its shape, and the enforcer of any other scope by the
// registration authority's enforcer registry. Declaring a scope without
// `implied_by` grants nothing.
//
// `implied_by` is a third grant path, for the
// `<ns>:events:<topic>:subscribe:own` form only: the platform gives the
// scope to every holder of the named capability with no grant record, and
// only while the holder holds that capability. When the holder's standing
// grant or consumption of that capability is withdrawn, the scope goes with
// it at the next mint, and the relay consent facts follow the same rule.
//
// A broker scope is a CanonicalClaim scope, byte-identical wherever it is
// named, and carries no subject. Its namespace is the text before its first
// `:`, the same parse the registration authority applies to every scope.
//
// Admission. A broker scope is admitted in exactly four forms:
//   - `<ns>:events:subscribe`, an event scope, declared by the workload whose
//     service name (the service segment of its SVID) is `<ns>`;
//   - `<ns>:events:<topic>:subscribe`, a topic event scope, declared by the
//     same workload; `<topic>` is a single token with the characters of a
//     namespace token and none of `:`, `.`, `*` or `>`;
//   - `<ns>:events:<topic>:subscribe:own`, an own-events scope, declared by
//     the same workload on a broker-only capability, with a single-token
//     `<topic>` as above; the broker compiles it to the holder's own events
//     only, never a sibling's, and `implied_by` grants it (S6-S8);
//   - `<ns>:<right>`, a broker's own right, declared by the workload the
//     enforcer registry names as the enforcer of `<ns>`.
// Every other shape names a scope no broker enforces, and is refused as a
// dead grant.
//
// The three event forms differ in how they are served. The namespace form
// `<ns>:events:subscribe` is served by the per-organization durables. A topic
// scope is served live only: per-replica ephemeral core subscriptions that the
// broker grants per granting organization, never a durable, with no queue
// group and no replay. A consumer holding a topic scope by a platform grant
// hears every organization. The `:own` form is served by a short-lived
// core-NATS subscription limited to the holder's own `/svc` segment, as the
// last subject segment, never wider and never a per-organization durable; the
// reconciler sets nothing up for it and creates no consumer object. A fact a
// consumer must never miss belongs on the namespace form.
//
// The event forms are recognized by shape; the enforcer is recognized by the
// registry, never by the scope. A registered enforcer declaring an event
// scope of any of the three event forms whose `<ns>` differs from its own
// service name is therefore still
// refused, under A1 below.
//
// For an event scope, `<ns>` is the provider's event-subject service segment,
// and the platform's event broker derives everything else from it, never from
// the scope's text: the platform's canonical stream name for that service
// (the service name uppercased, `-` replaced by `_`), the subscription on
// `<ns>.events.>` under the platform's event-subject prefix, anchored to the
// organization, and the durable operations the platform owns. Because A1
// refuses any other `<ns>`, a provider can never declare, and so never
// confer, another provider's events.
//
// A broker's own right lives in the broker's namespace, on a capability of
// the broker's own: for example `broker:accounts:provision` on
// `broker.provisioning`, declared by the broker's workload. Subject-shaped
// broker vocabulary (`<broker>:stream:subscribe:<pattern>`) is the broker
// operator's and is never declared here.
//
// Refusals. This is the complete list; the registration authority and every
// static validator apply it identically. Across one contract's descriptor
// set, registered by one provider workload, an entry is refused when any
// item below holds.
//
// Admission refusals:
//   A1. its `scope` is an event scope, exactly `<ns>:events:subscribe`,
//      `<ns>:events:<topic>:subscribe` or
//      `<ns>:events:<topic>:subscribe:own`, and `<ns>` is not the registering
//      workload's service name, even when that workload is a registered
//      enforcer;
//   A2. its `scope` is any scope other than an event scope of the three event forms, and the
//      registering workload is not the registered enforcer of its namespace
//      in the enforcer registry;
//   A3. its `scope` is an event scope of any of the three forms, and the registering workload's
//      canonical stream name equals that of another service already
//      registered, as `order-book` and `order_book` both yield `ORDER_BOOK`:
//      the first registrant keeps the stream, and the later registration is
//      refused.
//
// Structural well-formedness refusals:
//   S1. its `capability` is not one the contract provides;
//   S2. its `scope` has no namespace: it is empty, contains no `:`, or has
//      nothing before or nothing after its first `:`;
//   S3. its `scope` contains `.`, `*` or `>`: a broker scope carries no
//      subject;
//   S4. its `capability` also carries an RPC-required scope, that is some
//      service providing it has an RPC whose `authz.requires` is non-empty:
//      a broker-scope capability serves no RPC, so a grant of it can never
//      widen to an RPC surface;
//   S5. the same scope is declared twice, or is also required by an RPC: one
//      scope, one declaration.
//   S6. its `implied_by` is non-empty and is not a syntactically valid
//      capability name.
//   S7. its `implied_by` is non-empty and does not name a capability the same
//      contract or provider provides: a name of another provider's
//      capability, or an unknown one, is refused at declaration;
//   S8. its `implied_by` is non-empty and its `scope` is not of the form
//      `<ns>:events:<topic>:subscribe:own` with a single-token topic: only
//      that own-events form may be implied by a capability.
//
// Usage — a separate event capability, distinct from the RPC capability
// `reservations.schedule`, registered by the workload whose service name is
// `reservations`:
//
//   service ReservationEvents {
//     option (bones.v1.provided_capabilities) = "reservations.events";
//     option (bones.v1.provided_broker_scopes) = {
//       capability: "reservations.events",
//       scope: "reservations:events:subscribe"
//     };
//     option (bones.v1.capability_labels) = {
//       name: "reservations.events",
//       label: { text: "Reservation changes" }
//     };
//     option (bones.v1.permission_labels) = {
//       scope: "reservations:events:subscribe",
//       label: { text: "Follow reservation changes" }
//     };
//   }

// `bones.v1.capability_scopes` groups a provider's RPC scopes into
// task-level permission groups. Each entry is one capability and the set of
// scopes holding it confers. A scope is the unit a gate enforces; a group is
// the unit a person grants, named for a job an operator understands
// ("Take and change bookings") rather than for an area of the API. The
// provider declares its groups in its own contract, beside the RPCs they
// cover, so no second document maps a group to its scopes.
//
// Repeated, one entry per group, so one service may declare several groups.
// Each `capability` is a capability this contract provides, exactly as
// `capability` or `provided_capabilities` names it, and is labelled through
// `capability_labels` like any other. Each listed scope is labelled through
// `permission_labels`. A scope may appear in more than one group: grants are
// a union, so overlap widens nothing.
//
// This option carries no validation of its own. The rules below belong to the
// contract compiler and to the static check that runs on the contract, and
// both apply them identically. Across one contract's descriptor set, an
// entry set is refused when any item holds:
//   - a listed scope is required by no RPC, declared in no
//     `provided_broker_scopes` entry, and named by no admitted
//     `enforced_permissions` entry (a dead grant);
//   - an RPC-required scope appears in no group (an unreachable RPC);
//   - a group names a capability the contract does not provide, or lists no
//     scope, or two entries name the same capability;
//   - a group or a listed scope carries no label.
//
// Declaring a group grants nothing: which roles hold it is the authority's to
// decide, through the ordinary guarded grant path.
//
// Usage:
//
//   service ReservationService {
//     option (bones.v1.provided_capabilities) = "reservations.view";
//     option (bones.v1.provided_capabilities) = "reservations.manage";
//     option (bones.v1.capability_scopes) = {
//       capability: "reservations.view",
//       scopes: ["reservation:read"]
//     };
//     option (bones.v1.capability_scopes) = {
//       capability: "reservations.manage",
//       scopes: ["reservation:read", "reservation:write"]
//     };
//     option (bones.v1.capability_labels) = {
//       name: "reservations.manage",
//       label: { text: "Take and change reservations" }
//     };
//     // The other labels, and the RPC declarations, follow.
//   }

// `bones.v1.approval_capabilities` flags a capability this contract provides
// as an approval capability: its holders are the people who may approve a
// class of action, and the capability's name IS that action class, one name
// with no second registry beside it. A product declares it in its own
// contract, beside the capability it serves, and states a human label for the
// class so a screen that lists the classes shows words, never the identifier.
//
// Declaring one is the provider's statement that holding the capability
// confers approval of that class of action. It grants nothing: which roles
// hold the capability stays the authority's to decide, through the ordinary
// guarded grant path, exactly like any other capability. An approval
// capability is declared through `provided_capabilities` and labelled through
// `capability_labels`. It carries no authenticated scope and declares no
// audience: the authority admits a provided capability without a scope only
// when this option flags it, and grants it to no role by default.
//
// Repeated, one entry per approval capability, so one service may flag
// several. This option carries no validation of its own. The rules below
// belong to the contract compiler and to the static check that runs on the
// contract, and both apply them identically. Across one contract's descriptor
// set, an entry is refused when any item holds:
//   - its `capability` is not one the contract provides, exactly as
//     `capability` or `provided_capabilities` names it;
//   - its `label` is absent, or its `label.text` is empty or only whitespace;
//   - two entries name the same capability.
//
// Usage:
//
//   service RefundService {
//     option (bones.v1.provided_capabilities) = "billing.refund-approval";
//     option (bones.v1.approval_capabilities) = {
//       capability: "billing.refund-approval",
//       label: { text: "Approve refunds" }
//     };
//     // The capability's own label and the RPC declarations follow.
//   }

// `bones.v1.capability_audience` declares which organization roles a
// product's capability is granted to when an organization enables the
// product. The provider states it in the contract, beside the capability it
// serves, so enablement reads one descriptor and no second document maps a
// capability to its default audience.
//
//   ADMINISTRATORS -> admin
//   MEMBERS        -> admin, member
//   EVERYONE       -> admin, member, viewer
//   MEMBERS_RELAYED -> admin, member, only through a consuming product
//   PLATFORM_OPERATORS -> no default role, platform-organization people only
//   PURCHASERS -> purchaser
//   ORGANIZATION_PEOPLE -> no role: every person who is a member
//   ORGANIZATION_ADMINISTRATORS -> admin, of every organization
//
// MEMBERS_RELAYED is a relay-only audience: the roles are granted solely
// through a product that consumes the capability, bound to that product's
// workload-facing server. The provider's own enablement never grants it and
// an explicit role-capability grant of it is refused. It is not ordinal;
// readers never compare audience values numerically.
//
// A contract that declares `bones.v1.default_roles` may not use this audience:
// its capabilities leave the audience unset, and an unset audience grants the
// capability to nobody beside those roles, so `admin` and `member` hold it
// only through a default role that names it in `groups`. Such a group is
// marked relay-only by `bones.v1.relay_only_capabilities`.
//
// PLATFORM_OPERATORS marks an operator capability group, the only source of the
// service's operator vocabulary. No default grant holds it. It is granted only
// to a role in the platform organization, bound only to a person, and never
// delegated. Binding it takes the approval of a second platform administrator.
// It is not ordinal either.
//
// PURCHASERS grants a capability to the platform role `purchaser` alone, the
// role of the people who buy the platform's plans for an organization. `admin`
// holds it only through its include of `purchaser`; `member` and `viewer`
// never do. The grant needs no product enablement. It is not ordinal.
//
// ORGANIZATION_PEOPLE is held through membership itself: the authority adds the
// capability's scopes to the session of a person who is a member of the
// session's organization, whatever their role, writes no role grant, and needs
// no product enablement. A workload, a guest and a person of another
// organization never receive them, and a session narrowed to other scopes does
// not regain them. It is not ordinal.
//
// ORGANIZATION_ADMINISTRATORS grants a capability to the platform role `admin`
// of every organization with no product enablement, existing organizations
// included, where ADMINISTRATORS waits for the organization to enable the
// product. It is the audience of the capability to accept platform agreements,
// which an organization needs before it enables its first product, and of no
// other capability. It is not ordinal.
//
// Only a provider of the platform organization may declare any of the three.
// The contract compilers refuse a declaration when any item holds, and the
// authority refuses each of these and the provider rule at registration:
//   A1: a PURCHASERS capability is flagged in `approval_capabilities`, is a
//       platform-operator group, or confers a service-only `svc:` scope;
//   A2: an ORGANIZATION_PEOPLE capability is flagged in
//       `approval_capabilities`, is a platform-operator group, or confers an
//       `svc:` scope;
//   A3: an ORGANIZATION_PEOPLE capability admits a method with side effects;
//   A4: an ORGANIZATION_ADMINISTRATORS capability is not the one that accepts
//       platform agreements, is flagged in `approval_capabilities`, is a
//       platform-operator group, or confers a service-only `svc:` scope.
//
// `admin` is otherwise granted explicitly. Unset, or
// CAPABILITY_AUDIENCE_UNSPECIFIED, means the capability is never part of a
// default grant: it is reachable only through an explicit role-capability
// grant or a default role that names it. Declaring an audience is the
// provider's statement of who the capability is for, never a grant by itself;
// the authority applies it through the ordinary guarded grant path.
//
// Usage:
//
//   service ReservationService {
//     option (bones.v1.provided_capabilities) = "reservations.schedule";
//     option (bones.v1.capability_audience) = CAPABILITY_AUDIENCE_EVERYONE;
//   }
//
// Two more rules bound an audience. Once a contract declares
// `bones.v1.default_roles`, its capabilities declare no audience, PURCHASERS
// and ORGANIZATION_ADMINISTRATORS excepted, since a purchase and the acceptance
// of platform agreements come before the product is enabled. A financial
// capability never declares one.

// `bones.v1.relay_only_capabilities` marks a capability this contract provides
// as relay-only: it confers its scopes only over the relay of a product that
// consumes it, never in a person's own session. Relay-only is a property of the
// group, apart from who holds it. The option grants the capability to nobody:
// it is how a default role holds a group that is usable only through a
// product, which an audience cannot say in a contract that declares default
// roles. The authority reads relay-only from this option as it does from
// MEMBERS_RELAYED, under the same refusals: an explicit role-capability grant
// is refused, and the capability's scopes overlap no other binding in the
// partition.
//
// This option carries no validation of its own. Across one contract's
// descriptor set, the contract compilers refuse an entry when any item holds,
// and the authority refuses it again at registration:
//   - it is not a capability the contract provides, exactly as `capability` or
//     `provided_capabilities` names it;
//   - it is listed twice.
//
// Usage:
//
//   service PeopleService {
//     option (bones.v1.provided_capabilities) = "profile.people";
//     option (bones.v1.relay_only_capabilities) = "profile.people";
//     option (bones.v1.default_roles) = {
//       name: "profile:people-reader",
//       label: { text: "People reader" },
//       groups: ["profile.people"]
//     };
//   }

// `bones.v1.default_roles` declares the roles a product asks the authority to
// create, locked, in every organization that enables it, and to include in
// that organization's `admin`. Each entry names the role, the label a person
// reads and what the role holds: the permission groups of this contract
// (`groups`), other roles (`includes`) and groups of consumed capabilities
// (`consumed_groups`). A group is a capability, named in full
// ("billing.orders", never "orders").
//
// A role's `audience` names the platform roles that include it:
//
//   unset, or CAPABILITY_AUDIENCE_UNSPECIFIED -> admin
//   CAPABILITY_AUDIENCE_MEMBERS               -> admin, member
//   CAPABILITY_AUDIENCE_EVERYONE              -> admin, member, viewer
//
// Each is a visible include an administrator can remove, and no later
// application of the contract puts it back. A financial capability is never
// declared on a role with an audience: an administrator holds it through the
// included roles, and anyone else only through a role given to them by name.
//
// An included role is a role of the same contract, a default role of a provider
// the contract consumes, or the platform's `member` or `viewer`. A consumed
// group is a capability the contract consumes from a provider that declares no
// default role; it is granted bound to the product's own servers, as consumed
// enablement is.
//
// Any service in the contract's descriptor set may carry the option. Roles are
// merged across services, and each name is declared once across the whole set.
//
// A name is `<namespace>:<slug>`. `<namespace>` is the leading segment of
// every group `groups` names and equals the contract's registered namespace;
// the slug matches `[a-z0-9]+(-[a-z0-9]+)*`; the whole name is at most 64
// bytes. The name is the role's permanent identity: renaming one removes a
// role and adds another. A label is free to change.
//
// This option carries no validation of its own. The rules below belong to the
// contract compilers, and the authority applies them again at registration.
// Across one contract's descriptor set, a declaration is refused when any item
// holds:
//   D1: a group is not a capability this contract provides;
//   D2: a role names no group, included role or consumed group, or lists one
//       entry of a field twice;
//   D3: a role name is declared twice;
//   D4: a name is not `<namespace>:<slug>`, its namespace differs from its
//       groups' or the registered namespace, or it is longer than 64 bytes;
//   D5: `label.text` is absent, empty, equal to the name or the slug, or
//       shared by two roles; or a translation is empty or keyed by a
//       malformed BCP 47 tag;
//   D6: a group is flagged in `approval_capabilities`, since approval is never
//       a default;
//   D7: the contract declares default roles while a capability declares an
//       audience other than CAPABILITY_AUDIENCE_UNSPECIFIED,
//       CAPABILITY_AUDIENCE_PURCHASERS or
//       CAPABILITY_AUDIENCE_ORGANIZATION_ADMINISTRATORS,
//       CAPABILITY_AUDIENCE_MEMBERS_RELAYED included;
//   D8: an included role is unknown, or the contract does not consume every
//       group of its provider that the role holds;
//   D9: includes form a cycle, counting the include an audience adds to
//       `member` or `viewer`, or run more than 4 levels deep, counting the
//       includes roles declare and not the one an audience adds;
//   D10: an include or a consumed group reaches an approval group, a
//       platform-operator group or a group conferring a service-only `svc:`
//       scope;
//   D11: a consumed group is one the contract does not consume, or its provider
//       declares default roles;
//   D12: a role's `audience` is other than CAPABILITY_AUDIENCE_UNSPECIFIED,
//       CAPABILITY_AUDIENCE_MEMBERS or CAPABILITY_AUDIENCE_EVERYONE;
//   D13: a role whose `audience` is CAPABILITY_AUDIENCE_MEMBERS or
//       CAPABILITY_AUDIENCE_EVERYONE holds, through `groups`, an include or a
//       consumed group, a CAPABILITY_AUDIENCE_PURCHASERS group, a
//       CAPABILITY_AUDIENCE_ORGANIZATION_ADMINISTRATORS group or a group
//       conferring a service-only `svc:` scope.
//
// Usage:
//
//   service OrderService {
//     option (bones.v1.provided_capabilities) = "billing.orders";
//     option (bones.v1.default_roles) = {
//       name: "billing:front-desk",
//       label: { text: "Front desk" },
//       groups: ["billing.orders"],
//       includes: ["viewer"],
//       consumed_groups: ["notify.templates"],
//       audience: CAPABILITY_AUDIENCE_MEMBERS
//     };
//   }

// `bones.v1.attributes` declares the resource attributes a credential can be
// narrowed on at this service, and `bones.v1.attr` marks the request fields
// that carry each one. The vocabulary is closed: a restriction naming a
// dimension the service did not declare is refused.
//
// A dimension has a name (lower_snake_case, unique within the service), a
// value type, a polarity and a matching mode.
//
//   GRANTED    nothing is permitted until the authority names a value, so an
//              absent dimension denies.
//   NARROWABLE everything the scopes reach is permitted until a restriction
//              names values, so an absent dimension permits.
//   Polarity UNSPECIFIED is invalid.
//
// Values match EXACT by default; UNSPECIFIED and EXACT both mean exact.
// SEGMENT_PREFIX is opt-in and requires a `separator`: a prefix is a list of
// segments, never a metacharacter. Glob and regular-expression matching do
// not exist. `separator` is required if and only if the matching is
// SEGMENT_PREFIX; it is exactly one character that is not whitespace, `*`,
// `?` or `>`.
//
// This option carries no validation of its own; the service runtime enforces
// the rules above at boot. A field naming a dimension through `attr` must name
// one declared in its service's `attributes`.
//
// Usage:
//
//   service ReservationService {
//     option (bones.v1.attributes) = {
//       name: "venue",
//       type: ATTRIBUTE_TYPE_UUID,
//       polarity: ATTRIBUTE_POLARITY_NARROWABLE
//     };
//     option (bones.v1.attributes) = {
//       name: "folder",
//       type: ATTRIBUTE_TYPE_STRING,
//       polarity: ATTRIBUTE_POLARITY_GRANTED,
//       matching: ATTRIBUTE_MATCHING_SEGMENT_PREFIX,
//       separator: "/"
//     };
//   }
//
//   message ListReservationsRequest {
//     string venue_id = 1 [(bones.v1.attr) = "venue"];
//   }
//
// `bones.v1.mcp` opts one RPC into the MCP projection of the contract. An RPC
// with no `mcp` option is not projected, and an RPC declaring
// AUTHZ_KIND_PUBLIC is never projected. Name and description come from the
// RPC and its comments; the option adds an optional human title and the
// `additive` hint. The shape of the call is not an MCP concern:
// `bones.v1.call_shape` declares it once on the RPC and every projection reads
// that one declaration.
//
// A projected write is destructive to an MCP client unless its option sets
// `additive`. An RPC declaring `idempotency_level = NO_SIDE_EFFECTS` is a read
// and may not set `additive`.
//
// Usage:
//
//   service ReservationService {
//     rpc Reserve(ReserveRequest) returns (ReserveResponse) {
//       option (bones.v1.mcp) = { title: "Reserve a table" };
//     }
//     rpc WatchReservations(WatchRequest) returns (stream Reservation) {
//       option (bones.v1.call_shape) = CALL_SHAPE_UNBOUNDED_STREAM;
//       option (bones.v1.mcp) = {};
//     }
//   }
//
// `bones.v1.agent_disclosure` declares what a field's data is to an agent: a
// caller acting under a person's delegation, such as an MCP client. It does
// not apply to a person's own session or to a workload acting as itself.
// Field option number 5102390 reserved for FieldOptions.agent_disclosure.
//
//   `requires: "<scope>"`  the field is returned only when the delegation's
//                          operations include that scope. A request field
//                          must be empty unless the delegation's operations
//                          include that scope, or the call is refused.
//   `open: true`           the field is returned to agents as normal.
//
// `{}`, `requires: ""` and `open: false` declare nothing: each reads exactly as
// the option being absent. A field that must never reach an agent is classified
// DATA_CLASSIFICATION_RESTRICTED; there is no "never" value of this option.
//
// A scope that releases personal data is marked as a disclosure permission by
// `PermissionLabel.agent_disclosure`, which carries the copy an administrator
// reads before turning it on.
//
// Usage:
//
//   service GuestService {
//     option (bones.v1.permission_labels) = {
//       scope: "guest-contact:read",
//       label: { text: "Guest contact details" },
//       agent_disclosure: {
//         text: { text: "Phone numbers of your guests" },
//         data_destination_note: { text: "Sent to the AI provider that runs the agent" }
//       }
//     };
//   }
//
//   message Guest {
//     string id = 1 [
//       (bones.v1.classification) = DATA_CLASSIFICATION_CONFIDENTIAL,
//       (bones.v1.agent_disclosure) = { open: true }
//     ];
//     string phone = 2 [
//       (bones.v1.classification) = DATA_CLASSIFICATION_CONFIDENTIAL,
//       (bones.v1.agent_disclosure) = { requires: "guest-contact:read" }
//     ];
//     string medical_notes = 3 [(bones.v1.classification) = DATA_CLASSIFICATION_RESTRICTED];
//   }
//
// The rules below belong to the static checks that run on the contract and to
// the MCP projection, and both apply them identically. An RPC carrying
// `bones.v1.mcp` is refused, with an error naming the field, when any item
// holds. A field is reached when the RPC's request or response holds it, at
// any depth.
//   M1. a reached field is unclassified, as C1 defines it;
//   M2. a reached DATA_CLASSIFICATION_CONFIDENTIAL field declares no
//       `agent_disclosure`; `{}`, `requires: ""` and `open: false` count as
//       none. The error names the fix: `requires: "<scope>"` to release the
//       field under a permission, `open: true` to release it to every agent,
//       or DATA_CLASSIFICATION_RESTRICTED for a field that must never be
//       released;
//   M3. a reached DATA_CLASSIFICATION_RESTRICTED field carries
//       `agent_disclosure`, in any form: it can never be opened to agents;
//   M4. a reached field's `requires` names a scope the service does not declare
//       in `permission_labels`;
//   M5. a reached field is `debug_redact`.
//
// At run time, on a delegated call, the serving side hides every RESTRICTED
// field, every unclassified field, every CONFIDENTIAL field that declares no
// `agent_disclosure`, and every `requires` field whose scope the delegation
// lacks. It refuses the call when any reached request field among those is
// non-empty: a value the agent may not receive is a value it may not filter or
// match on.
//
// `bones.v1.call_shape` declares what kind of call an RPC is, in terms a
// descriptor cannot express: a unary RPC and a client stream are fully
// described by their signature, but a server stream may end, never end, or
// stand for a long-running operation. UNSPECIFIED means the shape is derived
// from the signature (unary or client stream); a server stream must declare
// FINITE_STREAM, UNBOUNDED_STREAM or LONG_RUNNING, and a bidirectional stream
// is never projectable. Every projection of the contract (MCP, infrastructure
// providers, SDKs) reads this one declaration.
//
// `bones.v1.list_stream_of` is set on a server-streaming RPC and names the
// unary List RPC of the same service whose request it accepts and whose items
// it streams. Its response message carries `repeated <Item> items = 1;
// bones.v1.PageResponse page = 2;`, one keyset batch per message, with
// `page.next_cursor` the resume cursor after that batch. The RPC also declares
// `call_shape = CALL_SHAPE_FINITE_STREAM`; `list_stream_of` on any other call
// shape is refused.
//
// `bones.v1.batch_of` names the single-item method of the same service that
// this RPC batches, so a consumer reads the batch form of an operation from
// the provider's surface instead of fanning out one call per item. It covers
// reads and writes alike: N independent singles, each with its own outcome. A
// batch method keeps the idempotency level, authorization and error set of the
// single it names, and each item's outcome is its own: one item's refusal
// never fails the others. A provider may accept more than 200 items per call;
// the SDK sends at most 200 items and 768 KiB per request, with no option to
// change either. A set of a parent and its children that commits or fails together
// is `nested_write_of`, not `batch_of`.
//
// A side-effecting batch runs its items in request order, each as the
// single's own transaction. A repeated id runs once and is answered at each of
// its positions. A batch whose request repeats the single's request
// message instead of ids runs every item, repeats included, and answers each at its
// own position. Pre-execution refusals, authentication and more than 200
// items, refuse the call. Once execution starts the call never fails whole: a
// failure that is not the item's own outcome answers that item `aborted`, and
// every item not run `aborted` too. An item's own refusals are the codes its
// single declares: `not_found`, `permission_denied`, `invalid_argument`,
// `failed_precondition` and, only when the single declares ALREADY_EXISTS,
// `already_exists` (a duplicate in a create batch: a resend fails again). A
// refused item never stops the later items, which still run.
//
// Usage:
//
//   service SubjectKeyService {
//     rpc DeriveSubjectKey(DeriveSubjectKeyRequest) returns (DeriveSubjectKeyResponse);
//     rpc BatchDeriveSubjectKeys(BatchDeriveSubjectKeysRequest)
//         returns (BatchDeriveSubjectKeysResponse) {
//       option (bones.v1.batch_of) = "DeriveSubjectKey";
//     }
//   }
//
// `bones.v1.idempotency_key` set to true, on any write (a single or a batch),
// declares one platform retry rule the service that marks the method must
// keep: the call requires the caller's key, a resend with the same key and
// the same request is answered the first answer again, recorded in the call's
// own transaction and only when it commits, and the same key with a different
// request is refused ALREADY_EXISTS and runs nothing. The request message
// carries the key as its top-level `string idempotency_key` field: singular,
// with no `optional` and outside any oneof, so empty and absent are one
// value. The value is an `api_bones::IdempotencyKey`, 1 to 255 printable
// ASCII characters; a missing or malformed key refuses the call
// INVALID_ARGUMENT before anything runs. A key and its stored answer belong
// to the calling organization, the calling workload, the person it relays when
// it relays one, and the method (`<package>.<Service>/<Method>`): the same key
// under any other organization, workload, person or method is a different
// key, which gets neither the stored answer nor ALREADY_EXISTS and learns
// nothing about the first. The service authenticates and authorizes the call
// before it looks a key up: a caller not allowed to run the method learns
// neither a stored answer nor whether a key exists, and the relayed person is
// taken only from the verified relay, never from the request. A keyed single's
// request reused inside another request (a batch's `items`, a field of another
// keyed request, or itself directly or through a cycle) carries a key field of
// its own; that embedded key must be empty, and a non-empty embedded key
// refuses the whole call INVALID_ARGUMENT, so a call has one key, the
// top-level one, which is the only key the service reads. A keyed RPC
// declares `idempotency_level = IDEMPOTENT`; a read (NO_SIDE_EFFECTS) is
// never keyed. A keyed RPC whose request holds a field besides the key lists
// ALREADY_EXISTS in `bones.v1.errors`; one whose request holds nothing but the
// key never lists it, because the key's scope includes the method and the
// caller, so the same key never arrives with a different request; a request
// with an extension range holds a body. A keyed RPC whose request
// embeds, directly or through message fields at any depth (repeated included),
// the request of a keyed RPC lists INVALID_ARGUMENT. Absent or false means the
// RPC takes no key.
//
// This vocabulary and its checks verify the declaration's shape only, never
// that the service keeps the promise. Because a marked method is IDEMPOTENT,
// clients resend it automatically (api-bones-connect-ts `retry.ts`, and
// `retry_eligibility` in the api-bones crate), so a service must not mark
// a method until it records and replays answers; the platform replay record
// of service-kit is the intended implementation. A method that carries an
// `idempotency_key` field without the marker is not checked.
//
// A batch and the single it names are keyed together: both declare the marker
// or neither does, and each keeps the level and errors of the other. The
// single's request holds a field besides the key, since each item embeds it
// and its key stays empty; a keyed single whose request holds nothing but the
// key has no keyed batch. A keyed
// batch runs all its items in one transaction, each under its own savepoint,
// so an item's own refusal never stops the later items. A failure that is not
// an item's own outcome rolls back the whole call: every item is answered
// `aborted` and nothing is recorded, so a resend under the same key runs
// afresh.
//
// Usage:
//
//   message BatchCreateSlotsRequest {
//     repeated CreateSlotRequest items = 1;
//     string idempotency_key = 2;
//   }
//   message CreateSlotRequest {
//     string name = 1;
//     string idempotency_key = 2;
//   }
//   service SlotService {
//     rpc CreateSlot(CreateSlotRequest) returns (CreateSlotResponse) {
//       option (bones.v1.idempotency_key) = true;
//       option idempotency_level = IDEMPOTENT;
//       option (bones.v1.errors) = "ALREADY_EXISTS";
//     }
//     rpc BatchCreateSlots(BatchCreateSlotsRequest)
//         returns (BatchCreateSlotsResponse) {
//       option (bones.v1.batch_of) = "CreateSlot";
//       option (bones.v1.idempotency_key) = true;
//       option idempotency_level = IDEMPOTENT;
//       option (bones.v1.errors) = "INVALID_ARGUMENT";
//       option (bones.v1.errors) = "ALREADY_EXISTS";
//     }
//   }
//
// `bones.v1.docs_public` set to true, on a method whose authorization kind is
// `AUTHZ_KIND_PUBLIC`, is the explicit opt-in that makes the RPC eligible for
// public SDK documentation. `AUTHZ_KIND_PUBLIC` never implies it, because
// that kind also covers operator and peer-attested RPCs that need no
// credential from the caller: an RPC is documented publicly only when its
// owner marks it. Absent or false means the RPC is not eligible through this
// option. The marker is read, never enforced: it changes no authorization
// decision and no wire behavior. On a method of any other authorization kind
// it has no effect.
//
// Usage:
//
//   service SessionService {
//     rpc GetSigningKeys(GetSigningKeysRequest) returns (GetSigningKeysResponse) {
//       option (bones.v1.authz) = { kind: AUTHZ_KIND_PUBLIC };
//       option (bones.v1.docs_public) = true;
//     }
//   }
//
// `bones.v1.nested_write_of` is set on the children field of a parent write
// request and names the single child write that each child passes through: a
// bare method name of the same service, like `batch_of`, or
// `<package>.<Service>/<Method>` for a method of another service of the same
// proto package as the RPC carrying the field (a name in another package is refused; so is an
// unknown service or method). On create the
// field is `repeated <Child> <children>`, at most 200. On update it is
// `optional <Child>Set <children>`, with `message <Child>Set { repeated <Child>
// items = 1; }`: unset leaves the stored children unchanged; set, even empty,
// is the complete set, so listed keys are upserted and every other key is
// deleted. `<Child>` is the message the named single writes: that method's
// request message itself, or the type of the one singular message field of
// that type in its request; a request with two such fields is ambiguous and
// refused. The request carrying `nested_write_of` is never the input of a
// read, an RPC declaring `NO_SIDE_EFFECTS`. Every RPC that has that request
// as its input resolves the name in its own service and passes the whole
// check; one refusal refuses the field. The resolved method follows every rule
// of a same-service one. When the field is set, the server runs each child
// through the named method in-process and authorizes it as that method
// requires, even when it lives in another service: the call then needs the
// parent method's authorization and the child method's. The cap of 200 is the server's to
// enforce; no option declares it. The parent and its children commit in one
// transaction, all or nothing: one refused child refuses the call and
// nothing commits, answered `invalid_argument` with
// `bones.v1.ValidationFailure.field` `<children>[i].<field>`. Each child
// passes the validation and authorization of the single child write. The
// server writes any number of children with a statement count independent of
// how many there are, and the response echoes the stored children. This is
// deliberately unlike `batch_of`, whose items each have their own outcome: a
// partial nested write would leave the caller to compensate.
//
// Usage:
//
//   message CreateWidgetRequest {
//     string name = 1;
//     repeated WidgetPart parts = 2 [(bones.v1.nested_write_of) = "PutWidgetPart"];
//   }
//   message PutWidgetPartRequest { string widget_id = 1; WidgetPart part = 2; }
//   message WidgetPartSet { repeated WidgetPart items = 1; }
//   message UpdateWidgetRequest {
//     string id = 1;
//     optional WidgetPartSet parts = 2 [(bones.v1.nested_write_of) = "PutWidgetPart"];
//   }
//   service WidgetService {
//     rpc PutWidgetPart(PutWidgetPartRequest) returns (WidgetPart);
//     rpc CreateWidget(CreateWidgetRequest) returns (CreateWidgetResponse);
//     rpc UpdateWidget(UpdateWidgetRequest) returns (UpdateWidgetResponse);
//   }
//
// `bones.v1.instance_of` names the message an instance message is
// instantiated from, by fully-qualified name: a slot names the schedule rule
// it is generated from, a booking line the price-list item it prices. An
// absent option means the message is not an instance of another message.
//
// `bones.v1.defaulted_from` names, on a field of such an instance, the field
// of the `instance_of` message that proposes this field's default, as
// `<package>.<Message>.<field>`. The instance's value stays overridable: the
// option records the origin of the proposal and never constrains the value.
// A consumer reads the origin to show where a default came from and to
// record who changed it.
//
// `bones.v1.resource` declares that a message is a managed resource: `type` is
// its Terraform noun in snake_case, `identity_field` names the field that
// identifies an instance, and `methods` optionally names the RPCs of the same
// service that implement each verb. An empty verb means the AIP convention:
// `<Verb><Message>`, and `List<Message>s` for list.
//
// Usage:
//
//   message Reservation {
//     option (bones.v1.resource) = {
//       type: "reservation",
//       identity_field: "id",
//       methods: { update: "ReplaceReservation" }
//     };
//     string id = 1;
//   }

// Automation surface. A product declares what organizations may automate
// over it with three options on the protos it already has, and with nothing
// else: no second document lists the surface.
//
//   `bones.v1.automation_trigger` marks a domain-event message as a trigger.
//   The trigger is identified by the message's full name.
//
//   `bones.v1.automation_action` marks a public RPC as an action. The action
//   is identified by the method's full name and is dispatched only as that
//   RPC of the declaring product, so there is no action kind to choose and no
//   way to declare a raw HTTP, proto, shell or SQL action. Its grant is
//   exactly the RPC's `authz.requires`; the option carries no scope.
//
//   `bones.v1.classification` classifies one field. Every field of a trigger
//   message, and every field of the response of an action whose effect is
//   PURE (a read action), carries one, at every depth: through each
//   message-typed field defined in the product's own files. A field whose
//   type is defined elsewhere (a well-known type, a bones.v1 message) is
//   classified at the field and not descended into.
//
//   `bones.v1.meaning` labels one field with what it denotes. It sits beside
//   `classification`: a core record's fields carry both, and the business
//   kernel's registry reads them instead of restating them. The value is a
//   term of the curated vocabulary, which is schema.org core plus the
//   extensions the platform curates. A product picks a term and never
//   defines one: a term outside the vocabulary is refused by the registry's
//   closed-vocabulary check, and the missing term is filed as a curation
//   request. A field with no meaning mapping is treated as
//   DATA_CLASSIFICATION_CONFIDENTIAL by the registry. The field's value type
//   is its proto type, so no option restates it.
//
// Guardrails are declaration flags on the action:
//   - `effect` is mandatory. POINT_OF_NO_RETURN marks an irreversible action;
//     it is never a second flag.
//   - `person_reserved` marks an action only a person's own signed press can
//     run. No automation step may call it.
//   - `planner_pinned` states that the action changes state the product's
//     own planner owns, and that the product pins an automation's change so
//     the planner never moves it behind the operator's back. A mutation of
//     planner-owned state without that guarantee is not declared at all.
//
// These options carry no validation of their own. The rules below belong to
// the surface compiler and to the static checks that run on the contract,
// and all apply them identically. Across one product's descriptor set a
// declaration is refused when any item holds:
//   T1. a trigger carries no label;
//   A1. an action carries no label, or its effect is UNSPECIFIED;
//   A2. the RPC is not AUTHZ_KIND_AUTHENTICATED with a non-empty `requires`;
//   A3. the RPC is not unary;
//   A4. the effect is not PURE and `idempotency` is UNSPECIFIED, or it is
//       KEYED and `idempotency_key_fields` is empty or names anything other
//       than a top-level field of the request;
//   A5. `resolves` is set on an action whose effect is not PURE, or names a
//       field the request or response does not have; or its `lookup_method`
//       is set and is not a unary NO_SIDE_EFFECTS `batch_of` RPC of the same
//       service that batches a get, answers the resolver's own candidate
//       message as the `item` of each result and keeps the action's
//       authorization, or is set while `value_field` is not a singular
//       `string`;
//   A6. the request or response reaches a `google.protobuf.Any`,
//       `google.protobuf.Struct` or `google.protobuf.Value` field: an untyped
//       payload is a generic dispatcher;
//   A7. `person_reserved` and `planner_pinned` are both set;
//   C1. a field the classification rule covers is unclassified: the option is
//       absent or DATA_CLASSIFICATION_UNSPECIFIED. The two read the same.
//
// Usage:
//
//   message DepartureConfirmed {
//     option (bones.v1.automation_trigger) = {
//       label: { text: "Departure confirmed" }
//     };
//     string departure_id = 1 [(bones.v1.classification) = DATA_CLASSIFICATION_INTERNAL];
//     string guide_name = 2 [(bones.v1.classification) = DATA_CLASSIFICATION_CONFIDENTIAL];
//   }
//
//   service DepartureService {
//     rpc SearchDepartures(SearchDeparturesRequest) returns (SearchDeparturesResponse) {
//       option (bones.v1.authz) = {
//         kind: AUTHZ_KIND_AUTHENTICATED,
//         requires: "departure:read"
//       };
//       option (bones.v1.automation_action) = {
//         label: { text: "Find departures" },
//         effect: ACTION_EFFECT_PURE,
//         resolves: {
//           query_field: "query",
//           results_field: "departures",
//           value_field: "id",
//           label_field: "title",
//           lookup_method: "BatchGetDepartures"
//         }
//       };
//     }
//     rpc BatchGetDepartures(BatchGetDeparturesRequest) returns (BatchGetDeparturesResponse) {
//       option (bones.v1.batch_of) = "GetDeparture";
//       option (bones.v1.authz) = {
//         kind: AUTHZ_KIND_AUTHENTICATED,
//         requires: "departure:read"
//       };
//       option idempotency_level = NO_SIDE_EFFECTS;
//     }
//     rpc ConfirmDeparture(ConfirmDepartureRequest) returns (ConfirmDepartureResponse) {
//       option (bones.v1.authz) = {
//         kind: AUTHZ_KIND_AUTHENTICATED,
//         requires: "departure:confirm"
//       };
//       option (bones.v1.automation_action) = {
//         label: { text: "Confirm a departure" },
//         effect: ACTION_EFFECT_POINT_OF_NO_RETURN,
//         person_reserved: true
//       };
//     }
//   }
//
// Templates a product ships, and the manifest a release signs, are in
// `bones/v1/automation_manifest.proto`.

//
// Consumer permissions. A product declares a permission in its own namespace
// that the provider of a capability it consumes enforces. The provider marks
// the methods that enforce it with `AuthzRule.consumer_permission` and names
// the request field carrying the resource with `permission_key`. Rules the
// contract compiler applies:
//   - a method declaring `consumer_permission` has a non-empty `requires`;
//   - its access matches `[a-z][a-z0-9-]{0,31}`;
//   - its request has exactly one `permission_key` field, top-level, a
//     singular or repeated `string`;
//   - its service confers a capability, which then enforces consumer
//     permissions;
//   - `permission_key` on a method without `consumer_permission` is refused;
//   - an `enforced_permissions` entry is admitted only when its scope is in
//     the declaring contract's own namespace, its capability is one the
//     contract consumes, no RPC of the contract requires the scope, it is in
//     no `provided_broker_scopes` entry, it is not an event scope, it sits in
//     a labelled `capability_scopes` group with a `permission_labels` entry,
//     and it appears once.
// A product that stops consuming the capability no longer compiles while the
// entry remains.
//
// A declared permission grants no authority. It is granted only to persons,
// by role grant, and reaches only that person's session. It is never carried
// in a workload token, consumption grant, service role, delegation ceiling,
// relay claim, or acting or consent fact, so the provider honours it only on
// a direct person call and refuses relayed and acting calls. It is honoured
// only while the organization uses the declaring product, and it stops being
// grantable when the provider stops enforcing the capability.

// @generated by protoc-gen-es v2.16.0 with parameter "target=ts,import_extension=js"
// @generated from file bones/v1/annotations.proto (package bones.v1, syntax proto3)
/* eslint-disable */

import type { GenEnum, GenExtension, GenFile, GenMessage } from "@bufbuild/protobuf/codegenv2";
import { enumDesc, extDesc, fileDesc, messageDesc } from "@bufbuild/protobuf/codegenv2";
import type { EnumValueOptions, FieldOptions, MessageOptions, MethodOptions, ServiceOptions } from "@bufbuild/protobuf/wkt";
import { file_google_protobuf_descriptor } from "@bufbuild/protobuf/wkt";
import type { Message } from "@bufbuild/protobuf";

/**
 * Describes the file bones/v1/annotations.proto.
 */
export const file_bones_v1_annotations: GenFile = /*@__PURE__*/
  fileDesc("Chpib25lcy92MS9hbm5vdGF0aW9ucy5wcm90bxIIYm9uZXMudjEipgEKC0RlZmF1bHRSb2xlEgwKBG5hbWUYASABKAkSHgoFbGFiZWwYAiABKAsyDy5ib25lcy52MS5MYWJlbBIOCgZncm91cHMYAyADKAkSEAoIaW5jbHVkZXMYBCADKAkSFwoPY29uc3VtZWRfZ3JvdXBzGAUgAygJEi4KCGF1ZGllbmNlGAYgASgOMhwuYm9uZXMudjEuQ2FwYWJpbGl0eUF1ZGllbmNlIjcKEkVuZm9yY2VkUGVybWlzc2lvbhINCgVzY29wZRgBIAEoCRISCgpjYXBhYmlsaXR5GAIgASgJIkkKE0Vycm9yQXJnRGVjbGFyYXRpb24SDAoEbmFtZRgBIAEoCRIkCgRraW5kGAIgASgOMhYuYm9uZXMudjEuRXJyb3JBcmdLaW5kIjIKElJlcXVpcmVkQ2FwYWJpbGl0eRIMCgRuYW1lGAEgASgJEg4KBnNjb3BlcxgCIAMoCSKDAQoFTGFiZWwSDAoEdGV4dBgBIAEoCRI3Cgx0cmFuc2xhdGlvbnMYAiADKAsyIS5ib25lcy52MS5MYWJlbC5UcmFuc2xhdGlvbnNFbnRyeRozChFUcmFuc2xhdGlvbnNFbnRyeRILCgNrZXkYASABKAkSDQoFdmFsdWUYAiABKAk6AjgBIj8KD0NhcGFiaWxpdHlMYWJlbBIMCgRuYW1lGAEgASgJEh4KBWxhYmVsGAIgASgLMg8uYm9uZXMudjEuTGFiZWwiegoPUGVybWlzc2lvbkxhYmVsEg0KBXNjb3BlGAEgASgJEh4KBWxhYmVsGAIgASgLMg8uYm9uZXMudjEuTGFiZWwSOAoQYWdlbnRfZGlzY2xvc3VyZRgDIAEoCzIeLmJvbmVzLnYxLkFnZW50RGlzY2xvc3VyZUxhYmVsImUKFEFnZW50RGlzY2xvc3VyZUxhYmVsEh0KBHRleHQYASABKAsyDy5ib25lcy52MS5MYWJlbBIuChVkYXRhX2Rlc3RpbmF0aW9uX25vdGUYAiABKAsyDy5ib25lcy52MS5MYWJlbCJDCg9BZ2VudERpc2Nsb3N1cmUSEgoIcmVxdWlyZXMYASABKAlIABIOCgRvcGVuGAIgASgISABCDAoKZGlzY2xvc3VyZSJECgtCcm9rZXJTY29wZRISCgpjYXBhYmlsaXR5GAEgASgJEg0KBXNjb3BlGAIgASgJEhIKCmltcGxpZWRfYnkYAyABKAkiNgoQQ2FwYWJpbGl0eVNjb3BlcxISCgpjYXBhYmlsaXR5GAEgASgJEg4KBnNjb3BlcxgCIAMoCSJIChJBcHByb3ZhbENhcGFiaWxpdHkSEgoKY2FwYWJpbGl0eRgBIAEoCRIeCgVsYWJlbBgCIAEoCzIPLmJvbmVzLnYxLkxhYmVsIpsBCglBdXRoelJ1bGUSIQoEa2luZBgBIAEoDjITLmJvbmVzLnYxLkF1dGh6S2luZBIOCgZyZWFzb24YAiABKAkSEAoIcmVxdWlyZXMYAyADKAkSGwoTY29uc3VtZXJfcGVybWlzc2lvbhgEIAEoCRIOCgZhZG1pdHMYBSADKAkSHAoUb3duZXJfcmVsYXllZF9wZXJzb24YBiABKAgi2gEKEkF0dHJpYnV0ZURpbWVuc2lvbhIMCgRuYW1lGAEgASgJEiUKBHR5cGUYAiABKA4yFy5ib25lcy52MS5BdHRyaWJ1dGVUeXBlEi0KCHBvbGFyaXR5GAMgASgOMhsuYm9uZXMudjEuQXR0cmlidXRlUG9sYXJpdHkSLQoIbWF0Y2hpbmcYBCABKA4yGy5ib25lcy52MS5BdHRyaWJ1dGVNYXRjaGluZxIRCglzZXBhcmF0b3IYBSABKAkSHgoFbGFiZWwYBiABKAsyDy5ib25lcy52MS5MYWJlbCI9Cg1NY3BQcm9qZWN0aW9uEg0KBXRpdGxlGAIgASgJEhAKCGFkZGl0aXZlGAMgASgISgQIARACUgVzaGFwZSJiCg5SZXNvdXJjZU9wdGlvbhIMCgR0eXBlGAEgASgJEhYKDmlkZW50aXR5X2ZpZWxkGAIgASgJEioKB21ldGhvZHMYAyABKAsyGS5ib25lcy52MS5SZXNvdXJjZU1ldGhvZHMiXAoPUmVzb3VyY2VNZXRob2RzEg4KBmNyZWF0ZRgBIAEoCRILCgNnZXQYAiABKAkSDgoGdXBkYXRlGAMgASgJEg4KBmRlbGV0ZRgEIAEoCRIMCgRsaXN0GAUgASgJIjMKEUF1dG9tYXRpb25UcmlnZ2VyEh4KBWxhYmVsGAEgASgLMg8uYm9uZXMudjEuTGFiZWwihwIKEEF1dG9tYXRpb25BY3Rpb24SHgoFbGFiZWwYASABKAsyDy5ib25lcy52MS5MYWJlbBImCgZlZmZlY3QYAiABKA4yFi5ib25lcy52MS5BY3Rpb25FZmZlY3QSLgoLaWRlbXBvdGVuY3kYAyABKA4yGS5ib25lcy52MS5JZGVtcG90ZW5jeU1vZGUSHgoWaWRlbXBvdGVuY3lfa2V5X2ZpZWxkcxgEIAMoCRIXCg9wZXJzb25fcmVzZXJ2ZWQYBSABKAgSFgoOcGxhbm5lcl9waW5uZWQYBiABKAgSKgoIcmVzb2x2ZXMYByABKAsyGC5ib25lcy52MS5FbnRpdHlSZXNvbHZlciJ9Cg5FbnRpdHlSZXNvbHZlchITCgtxdWVyeV9maWVsZBgBIAEoCRIVCg1yZXN1bHRzX2ZpZWxkGAIgASgJEhMKC3ZhbHVlX2ZpZWxkGAMgASgJEhMKC2xhYmVsX2ZpZWxkGAQgASgJEhUKDWxvb2t1cF9tZXRob2QYBSABKAkiQAoORmllbGRSZWZlcmVuY2USDwoFZmllbGQYASABKAlIABITCglwcmluY2lwYWwYAiABKAhIAEIICgZ0YXJnZXQqnAEKDEVycm9yQXJnS2luZBIeChpFUlJPUl9BUkdfS0lORF9VTlNQRUNJRklFRBAAEhkKFUVSUk9SX0FSR19LSU5EX1NUUklORxABEhgKFEVSUk9SX0FSR19LSU5EX0lOVDY0EAISGQoVRVJST1JfQVJHX0tJTkRfRE9VQkxFEAMSHAoYRVJST1JfQVJHX0tJTkRfVElNRVNUQU1QEAQq/wIKEkNhcGFiaWxpdHlBdWRpZW5jZRIjCh9DQVBBQklMSVRZX0FVRElFTkNFX1VOU1BFQ0lGSUVEEAASJgoiQ0FQQUJJTElUWV9BVURJRU5DRV9BRE1JTklTVFJBVE9SUxABEh8KG0NBUEFCSUxJVFlfQVVESUVOQ0VfTUVNQkVSUxACEiAKHENBUEFCSUxJVFlfQVVESUVOQ0VfRVZFUllPTkUQAxInCiNDQVBBQklMSVRZX0FVRElFTkNFX01FTUJFUlNfUkVMQVlFRBAEEioKJkNBUEFCSUxJVFlfQVVESUVOQ0VfUExBVEZPUk1fT1BFUkFUT1JTEAUSIgoeQ0FQQUJJTElUWV9BVURJRU5DRV9QVVJDSEFTRVJTEAYSKwonQ0FQQUJJTElUWV9BVURJRU5DRV9PUkdBTklaQVRJT05fUEVPUExFEAcSMwovQ0FQQUJJTElUWV9BVURJRU5DRV9PUkdBTklaQVRJT05fQURNSU5JU1RSQVRPUlMQCCqNAQoJQXV0aHpLaW5kEhoKFkFVVEhaX0tJTkRfVU5TUEVDSUZJRUQQABIVChFBVVRIWl9LSU5EX1BVQkxJQxADEhwKGEFVVEhaX0tJTkRfQVVUSEVOVElDQVRFRBAEIgQIARABIgQIAhACKhJBVVRIWl9LSU5EX1NFUlZJQ0UqD0FVVEhaX0tJTkRfVVNFUipjCg1BdHRyaWJ1dGVUeXBlEh4KGkFUVFJJQlVURV9UWVBFX1VOU1BFQ0lGSUVEEAASGQoVQVRUUklCVVRFX1RZUEVfU1RSSU5HEAESFwoTQVRUUklCVVRFX1RZUEVfVVVJRBACKnoKEUF0dHJpYnV0ZVBvbGFyaXR5EiIKHkFUVFJJQlVURV9QT0xBUklUWV9VTlNQRUNJRklFRBAAEh4KGkFUVFJJQlVURV9QT0xBUklUWV9HUkFOVEVEEAESIQodQVRUUklCVVRFX1BPTEFSSVRZX05BUlJPV0FCTEUQAip8ChFBdHRyaWJ1dGVNYXRjaGluZxIiCh5BVFRSSUJVVEVfTUFUQ0hJTkdfVU5TUEVDSUZJRUQQABIcChhBVFRSSUJVVEVfTUFUQ0hJTkdfRVhBQ1QQARIlCiFBVFRSSUJVVEVfTUFUQ0hJTkdfU0VHTUVOVF9QUkVGSVgQAiq3AQoJQ2FsbFNoYXBlEhoKFkNBTExfU0hBUEVfVU5TUEVDSUZJRUQQABIUChBDQUxMX1NIQVBFX1VOQVJZEAESHAoYQ0FMTF9TSEFQRV9DTElFTlRfU1RSRUFNEAISHAoYQ0FMTF9TSEFQRV9GSU5JVEVfU1RSRUFNEAMSHwobQ0FMTF9TSEFQRV9VTkJPVU5ERURfU1RSRUFNEAQSGwoXQ0FMTF9TSEFQRV9MT05HX1JVTk5JTkcQBSqnAQoMQWN0aW9uRWZmZWN0Eh0KGUFDVElPTl9FRkZFQ1RfVU5TUEVDSUZJRUQQABIWChJBQ1RJT05fRUZGRUNUX1BVUkUQARIbChdBQ1RJT05fRUZGRUNUX0VQSEVNRVJBTBACEh0KGUFDVElPTl9FRkZFQ1RfQ09NUEVOU0FCTEUQAxIkCiBBQ1RJT05fRUZGRUNUX1BPSU5UX09GX05PX1JFVFVSThAEKm0KD0lkZW1wb3RlbmN5TW9kZRIgChxJREVNUE9URU5DWV9NT0RFX1VOU1BFQ0lGSUVEEAASHAoYSURFTVBPVEVOQ1lfTU9ERV9OQVRVUkFMEAESGgoWSURFTVBPVEVOQ1lfTU9ERV9LRVlFRBACKsUBChJEYXRhQ2xhc3NpZmljYXRpb24SIwofREFUQV9DTEFTU0lGSUNBVElPTl9VTlNQRUNJRklFRBAAEh4KGkRBVEFfQ0xBU1NJRklDQVRJT05fUFVCTElDEAESIAocREFUQV9DTEFTU0lGSUNBVElPTl9JTlRFUk5BTBACEiQKIERBVEFfQ0xBU1NJRklDQVRJT05fQ09ORklERU5USUFMEAMSIgoeREFUQV9DTEFTU0lGSUNBVElPTl9SRVNUUklDVEVEEAQqWAoLVmFsdWVGb3JtYXQSHAoYVkFMVUVfRk9STUFUX1VOU1BFQ0lGSUVEEAASFQoRVkFMVUVfRk9STUFUX1VVSUQQARIUChBWQUxVRV9GT1JNQVRfVVJJEAI6QgoKY2FwYWJpbGl0eRIfLmdvb2dsZS5wcm90b2J1Zi5TZXJ2aWNlT3B0aW9ucxiNtrcCIAEoCVIKY2FwYWJpbGl0eTp1ChVyZXF1aXJlZF9jYXBhYmlsaXRpZXMSHy5nb29nbGUucHJvdG9idWYuU2VydmljZU9wdGlvbnMYjra3AiADKAsyHC5ib25lcy52MS5SZXF1aXJlZENhcGFiaWxpdHlSFHJlcXVpcmVkQ2FwYWJpbGl0aWVzOlcKFXByb3ZpZGVkX2NhcGFiaWxpdGllcxIfLmdvb2dsZS5wcm90b2J1Zi5TZXJ2aWNlT3B0aW9ucxiPtrcCIAMoCVIUcHJvdmlkZWRDYXBhYmlsaXRpZXM6agoRY2FwYWJpbGl0eV9sYWJlbHMSHy5nb29nbGUucHJvdG9idWYuU2VydmljZU9wdGlvbnMYkLa3AiADKAsyGS5ib25lcy52MS5DYXBhYmlsaXR5TGFiZWxSEGNhcGFiaWxpdHlMYWJlbHM6agoRcGVybWlzc2lvbl9sYWJlbHMSHy5nb29nbGUucHJvdG9idWYuU2VydmljZU9wdGlvbnMYkba3AiADKAsyGS5ib25lcy52MS5QZXJtaXNzaW9uTGFiZWxSEHBlcm1pc3Npb25MYWJlbHM6bwoWcHJvdmlkZWRfYnJva2VyX3Njb3BlcxIfLmdvb2dsZS5wcm90b2J1Zi5TZXJ2aWNlT3B0aW9ucxiStrcCIAMoCzIVLmJvbmVzLnYxLkJyb2tlclNjb3BlUhRwcm92aWRlZEJyb2tlclNjb3BlczpxChNjYXBhYmlsaXR5X2F1ZGllbmNlEh8uZ29vZ2xlLnByb3RvYnVmLlNlcnZpY2VPcHRpb25zGJO2twIgASgOMhwuYm9uZXMudjEuQ2FwYWJpbGl0eUF1ZGllbmNlUhJjYXBhYmlsaXR5QXVkaWVuY2U6awoRY2FwYWJpbGl0eV9zY29wZXMSHy5nb29nbGUucHJvdG9idWYuU2VydmljZU9wdGlvbnMYlLa3AiADKAsyGi5ib25lcy52MS5DYXBhYmlsaXR5U2NvcGVzUhBjYXBhYmlsaXR5U2NvcGVzOmAKCmF0dHJpYnV0ZXMSHy5nb29nbGUucHJvdG9idWYuU2VydmljZU9wdGlvbnMYlra3AiADKAsyHC5ib25lcy52MS5BdHRyaWJ1dGVEaW1lbnNpb25SCmF0dHJpYnV0ZXM6dQoVYXBwcm92YWxfY2FwYWJpbGl0aWVzEh8uZ29vZ2xlLnByb3RvYnVmLlNlcnZpY2VPcHRpb25zGKi2twIgAygLMhwuYm9uZXMudjEuQXBwcm92YWxDYXBhYmlsaXR5UhRhcHByb3ZhbENhcGFiaWxpdGllczpqCh9pbnZpdGF0aW9uX3JlZmVyZW5jZV9uYW1lc3BhY2VzEh8uZ29vZ2xlLnByb3RvYnVmLlNlcnZpY2VPcHRpb25zGK22twIgAygJUh1pbnZpdGF0aW9uUmVmZXJlbmNlTmFtZXNwYWNlczpzChRlbmZvcmNlZF9wZXJtaXNzaW9ucxIfLmdvb2dsZS5wcm90b2J1Zi5TZXJ2aWNlT3B0aW9ucxiwtrcCIAMoCzIcLmJvbmVzLnYxLkVuZm9yY2VkUGVybWlzc2lvblITZW5mb3JjZWRQZXJtaXNzaW9uczpeCg1kZWZhdWx0X3JvbGVzEh8uZ29vZ2xlLnByb3RvYnVmLlNlcnZpY2VPcHRpb25zGLK2twIgAygLMhUuYm9uZXMudjEuRGVmYXVsdFJvbGVSDGRlZmF1bHRSb2xlczpaChdyZWxheV9vbmx5X2NhcGFiaWxpdGllcxIfLmdvb2dsZS5wcm90b2J1Zi5TZXJ2aWNlT3B0aW9ucxi4trcCIAMoCVIVcmVsYXlPbmx5Q2FwYWJpbGl0aWVzOjkKBmVycm9ycxIeLmdvb2dsZS5wcm90b2J1Zi5NZXRob2RPcHRpb25zGIu2twIgAygJUgZlcnJvcnM6TAoFYXV0aHoSHi5nb29nbGUucHJvdG9idWYuTWV0aG9kT3B0aW9ucxiMtrcCIAEoCzITLmJvbmVzLnYxLkF1dGh6UnVsZVIFYXV0aHo6TAoDbWNwEh4uZ29vZ2xlLnByb3RvYnVmLk1ldGhvZE9wdGlvbnMYl7a3AiABKAsyFy5ib25lcy52MS5NY3BQcm9qZWN0aW9uUgNtY3A6VQoKY2FsbF9zaGFwZRIeLmdvb2dsZS5wcm90b2J1Zi5NZXRob2RPcHRpb25zGJq2twIgASgOMhMuYm9uZXMudjEuQ2FsbFNoYXBlUgljYWxsU2hhcGU6PAoIYmF0Y2hfb2YSHi5nb29nbGUucHJvdG9idWYuTWV0aG9kT3B0aW9ucxiftrcCIAEoCVIHYmF0Y2hPZjpqChFhdXRvbWF0aW9uX2FjdGlvbhIeLmdvb2dsZS5wcm90b2J1Zi5NZXRob2RPcHRpb25zGJy2twIgASgLMhouYm9uZXMudjEuQXV0b21hdGlvbkFjdGlvblIQYXV0b21hdGlvbkFjdGlvbjpHCg5saXN0X3N0cmVhbV9vZhIeLmdvb2dsZS5wcm90b2J1Zi5NZXRob2RPcHRpb25zGKO2twIgASgJUgxsaXN0U3RyZWFtT2Y6SgoPaWRlbXBvdGVuY3lfa2V5Eh4uZ29vZ2xlLnByb3RvYnVmLk1ldGhvZE9wdGlvbnMYp7a3AiABKAhSDmlkZW1wb3RlbmN5S2V5OkIKC2RvY3NfcHVibGljEh4uZ29vZ2xlLnByb3RvYnVmLk1ldGhvZE9wdGlvbnMYrra3AiABKAhSCmRvY3NQdWJsaWM6WAoIcmVzb3VyY2USHy5nb29nbGUucHJvdG9idWYuTWVzc2FnZU9wdGlvbnMYmba3AiABKAsyGC5ib25lcy52MS5SZXNvdXJjZU9wdGlvblIIcmVzb3VyY2U6bgoSYXV0b21hdGlvbl90cmlnZ2VyEh8uZ29vZ2xlLnByb3RvYnVmLk1lc3NhZ2VPcHRpb25zGJu2twIgASgLMhsuYm9uZXMudjEuQXV0b21hdGlvblRyaWdnZXJSEWF1dG9tYXRpb25UcmlnZ2VyOkMKC2luc3RhbmNlX29mEh8uZ29vZ2xlLnByb3RvYnVmLk1lc3NhZ2VPcHRpb25zGKG2twIgASgJUgppbnN0YW5jZU9mOjQKBGF0dHISHS5nb29nbGUucHJvdG9idWYuRmllbGRPcHRpb25zGJi2twIgASgJUgRhdHRyOmYKDmNsYXNzaWZpY2F0aW9uEh0uZ29vZ2xlLnByb3RvYnVmLkZpZWxkT3B0aW9ucxidtrcCIAEoDjIcLmJvbmVzLnYxLkRhdGFDbGFzc2lmaWNhdGlvblIOY2xhc3NpZmljYXRpb246OgoHbWVhbmluZxIdLmdvb2dsZS5wcm90b2J1Zi5GaWVsZE9wdGlvbnMYoLa3AiABKAlSB21lYW5pbmc6RwoOZGVmYXVsdGVkX2Zyb20SHS5nb29nbGUucHJvdG9idWYuRmllbGRPcHRpb25zGKK2twIgASgJUg1kZWZhdWx0ZWRGcm9tOjsKCHR5cGVkX2J5Eh0uZ29vZ2xlLnByb3RvYnVmLkZpZWxkT3B0aW9ucxiktrcCIAEoCVIHdHlwZWRCeTpICg9uZXN0ZWRfd3JpdGVfb2YSHS5nb29nbGUucHJvdG9idWYuRmllbGRPcHRpb25zGKW2twIgASgJUg1uZXN0ZWRXcml0ZU9mOk8KBmZvcm1hdBIdLmdvb2dsZS5wcm90b2J1Zi5GaWVsZE9wdGlvbnMYqba3AiABKA4yFS5ib25lcy52MS5WYWx1ZUZvcm1hdFIGZm9ybWF0OloKCnJlZmVyZW5jZXMSHS5nb29nbGUucHJvdG9idWYuRmllbGRPcHRpb25zGKq2twIgASgLMhguYm9uZXMudjEuRmllbGRSZWZlcmVuY2VSCnJlZmVyZW5jZXM6RQoNZ3VhcmRfZmFjdG9yeRIdLmdvb2dsZS5wcm90b2J1Zi5GaWVsZE9wdGlvbnMYr7a3AiABKAlSDGd1YXJkRmFjdG9yeTpHCg5wZXJtaXNzaW9uX2tleRIdLmdvb2dsZS5wcm90b2J1Zi5GaWVsZE9wdGlvbnMYsba3AiABKAhSDXBlcm1pc3Npb25LZXk6SAoPb21pdF9mcm9tX3ByaW50Eh0uZ29vZ2xlLnByb3RvYnVmLkZpZWxkT3B0aW9ucxiztrcCIAEoCFINb21pdEZyb21QcmludDpECgx0cmFuc2xhdGFibGUSHS5nb29nbGUucHJvdG9idWYuRmllbGRPcHRpb25zGLS2twIgASgIUgx0cmFuc2xhdGFibGU6ZgoQYWdlbnRfZGlzY2xvc3VyZRIdLmdvb2dsZS5wcm90b2J1Zi5GaWVsZE9wdGlvbnMYtra3AiABKAsyGS5ib25lcy52MS5BZ2VudERpc2Nsb3N1cmVSD2FnZW50RGlzY2xvc3VyZTpFCgtvdXRwdXRfb25seRIhLmdvb2dsZS5wcm90b2J1Zi5FbnVtVmFsdWVPcHRpb25zGKu2twIgASgIUgpvdXRwdXRPbmx5OmIKCmVycm9yX2FyZ3MSIS5nb29nbGUucHJvdG9idWYuRW51bVZhbHVlT3B0aW9ucxistrcCIAMoCzIdLmJvbmVzLnYxLkVycm9yQXJnRGVjbGFyYXRpb25SCWVycm9yQXJnc2IGcHJvdG8z", [file_google_protobuf_descriptor]);

/**
 * A role a product asks the authority to create, locked, in every organization
 * that enables it, and to include in that organization's `admin`.
 *
 * @generated from message bones.v1.DefaultRole
 */
export type DefaultRole = Message<"bones.v1.DefaultRole"> & {
  /**
   * `<namespace>:<slug>`, the role's permanent name in every organization.
   *
   * @generated from field: string name = 1;
   */
  name: string;

  /**
   * What a person reads in place of `name`. `label.text` is mandatory.
   *
   * @generated from field: bones.v1.Label label = 2;
   */
  label?: Label | undefined;

  /**
   * Capabilities this contract provides, named exactly as `capability` or
   * `provided_capabilities` names them.
   *
   * @generated from field: repeated string groups = 3;
   */
  groups: string[];

  /**
   * Roles this role also holds, each by its full name: a role of this contract,
   * a default role of a consumed provider, or `member` or `viewer`.
   *
   * @generated from field: repeated string includes = 4;
   */
  includes: string[];

  /**
   * Capabilities this contract consumes that the role holds, from providers
   * that declare no default role.
   *
   * @generated from field: repeated string consumed_groups = 5;
   */
  consumedGroups: string[];

  /**
   * The platform roles that include this role beside `admin`: MEMBERS adds
   * `member`, EVERYONE adds `member` and `viewer`. Unset or UNSPECIFIED means
   * `admin` alone. No other value is admitted. See file header.
   *
   * @generated from field: bones.v1.CapabilityAudience audience = 6;
   */
  audience: CapabilityAudience;
};

/**
 * Describes the message bones.v1.DefaultRole.
 * Use `create(DefaultRoleSchema)` to create a new message.
 */
export const DefaultRoleSchema: GenMessage<DefaultRole> = /*@__PURE__*/
  messageDesc(file_bones_v1_annotations, 0);

/**
 * One permission of the declaring workload that a consumed capability's
 * provider enforces.
 *
 * @generated from message bones.v1.EnforcedPermission
 */
export type EnforcedPermission = Message<"bones.v1.EnforcedPermission"> & {
  /**
   * A scope in the declaring workload's own namespace,
   * `<namespace>:<resource>:<access>`.
   *
   * @generated from field: string scope = 1;
   */
  scope: string;

  /**
   * A capability this contract consumes, whose provider enforces `scope` on
   * its methods declaring `authz.consumer_permission`.
   *
   * @generated from field: string capability = 2;
   */
  capability: string;
};

/**
 * Describes the message bones.v1.EnforcedPermission.
 * Use `create(EnforcedPermissionSchema)` to create a new message.
 */
export const EnforcedPermissionSchema: GenMessage<EnforcedPermission> = /*@__PURE__*/
  messageDesc(file_bones_v1_annotations, 1);

/**
 * One declared argument of an error code: the name a catalog placeholder
 * refers to and the kind of value the emitter always supplies for it.
 *
 * @generated from message bones.v1.ErrorArgDeclaration
 */
export type ErrorArgDeclaration = Message<"bones.v1.ErrorArgDeclaration"> & {
  /**
   * The placeholder name, e.g. `seat` for `{seat}` in the catalog string.
   *
   * @generated from field: string name = 1;
   */
  name: string;

  /**
   * The kind of value carried in `bones.v1.ErrorArg`.
   *
   * @generated from field: bones.v1.ErrorArgKind kind = 2;
   */
  kind: ErrorArgKind;
};

/**
 * Describes the message bones.v1.ErrorArgDeclaration.
 * Use `create(ErrorArgDeclarationSchema)` to create a new message.
 */
export const ErrorArgDeclarationSchema: GenMessage<ErrorArgDeclaration> = /*@__PURE__*/
  messageDesc(file_bones_v1_annotations, 2);

/**
 * One capability a service depends on, and the authority it intends to
 * exercise against it.
 *
 * This is a request, not a grant. See the file header.
 *
 * @generated from message bones.v1.RequiredCapability
 */
export type RequiredCapability = Message<"bones.v1.RequiredCapability"> & {
  /**
   * Allocated capability name, in the platform's capability vocabulary.
   * An entry naming nothing declares no dependency and is refused rather
   * than skipped: a dependency the service cannot name is one nothing can
   * bind, and dropping it would let the service serve without it.
   *
   * @generated from field: string name = 1;
   */
  name: string;

  /**
   * Scopes the service intends to exercise against `name`. Empty means it
   * reaches the provider without exercising any named authority — true of a
   * dependency consumed only as transport or attestation.
   *
   * @generated from field: repeated string scopes = 2;
   */
  scopes: string[];
};

/**
 * Describes the message bones.v1.RequiredCapability.
 * Use `create(RequiredCapabilitySchema)` to create a new message.
 */
export const RequiredCapabilitySchema: GenMessage<RequiredCapability> = /*@__PURE__*/
  messageDesc(file_bones_v1_annotations, 3);

/**
 * Text a person reads in place of an identifier.
 *
 * @generated from message bones.v1.Label
 */
export type Label = Message<"bones.v1.Label"> & {
  /**
   * The label in the platform's source language, English. Mandatory and
   * non-empty; plain text, one short phrase, never the identifier it labels.
   *
   * @generated from field: string text = 1;
   */
  text: string;

  /**
   * Translations of `text`, keyed by BCP 47 language tag ("fr", "es", "he").
   * A viewer whose language has no entry reads `text`.
   *
   * @generated from field: map<string, string> translations = 2;
   */
  translations: { [key: string]: string };
};

/**
 * Describes the message bones.v1.Label.
 * Use `create(LabelSchema)` to create a new message.
 */
export const LabelSchema: GenMessage<Label> = /*@__PURE__*/
  messageDesc(file_bones_v1_annotations, 4);

/**
 * The label of one capability this contract provides.
 *
 * @generated from message bones.v1.CapabilityLabel
 */
export type CapabilityLabel = Message<"bones.v1.CapabilityLabel"> & {
  /**
   * A capability this contract provides, exactly as `capability` or
   * `provided_capabilities` names it.
   *
   * @generated from field: string name = 1;
   */
  name: string;

  /**
   * @generated from field: bones.v1.Label label = 2;
   */
  label?: Label | undefined;
};

/**
 * Describes the message bones.v1.CapabilityLabel.
 * Use `create(CapabilityLabelSchema)` to create a new message.
 */
export const CapabilityLabelSchema: GenMessage<CapabilityLabel> = /*@__PURE__*/
  messageDesc(file_bones_v1_annotations, 5);

/**
 * The label of one scope this contract's RPCs require or it declares in
 * `provided_broker_scopes`.
 *
 * @generated from message bones.v1.PermissionLabel
 */
export type PermissionLabel = Message<"bones.v1.PermissionLabel"> & {
  /**
   * A scope named in some `authz.requires` or `provided_broker_scopes` entry
   * of this contract, byte-identical.
   *
   * @generated from field: string scope = 1;
   */
  scope: string;

  /**
   * @generated from field: bones.v1.Label label = 2;
   */
  label?: Label | undefined;

  /**
   * Marks the scope as a disclosure permission: holding it releases personal
   * data to agents, so an organization grants it only once an administrator
   * has turned it on. Absent means the scope is not a disclosure permission.
   *
   * @generated from field: bones.v1.AgentDisclosureLabel agent_disclosure = 3;
   */
  agentDisclosure?: AgentDisclosureLabel | undefined;
};

/**
 * Describes the message bones.v1.PermissionLabel.
 * Use `create(PermissionLabelSchema)` to create a new message.
 */
export const PermissionLabelSchema: GenMessage<PermissionLabel> = /*@__PURE__*/
  messageDesc(file_bones_v1_annotations, 6);

/**
 * What an administrator reads before letting agents hold a disclosure
 * permission.
 *
 * @generated from message bones.v1.AgentDisclosureLabel
 */
export type AgentDisclosureLabel = Message<"bones.v1.AgentDisclosureLabel"> & {
  /**
   * The data the permission releases.
   *
   * @generated from field: bones.v1.Label text = 1;
   */
  text?: Label | undefined;

  /**
   * Where that data goes once it is released.
   *
   * @generated from field: bones.v1.Label data_destination_note = 2;
   */
  dataDestinationNote?: Label | undefined;
};

/**
 * Describes the message bones.v1.AgentDisclosureLabel.
 * Use `create(AgentDisclosureLabelSchema)` to create a new message.
 */
export const AgentDisclosureLabelSchema: GenMessage<AgentDisclosureLabel> = /*@__PURE__*/
  messageDesc(file_bones_v1_annotations, 7);

/**
 * What one field is to an agent acting under a person's delegation. An unset
 * oneof, `requires: ""` and `open: false` declare nothing. See file header.
 *
 * @generated from message bones.v1.AgentDisclosure
 */
export type AgentDisclosure = Message<"bones.v1.AgentDisclosure"> & {
  /**
   * @generated from oneof bones.v1.AgentDisclosure.disclosure
   */
  disclosure: {
    /**
     * The scope the delegation's operations must include.
     *
     * @generated from field: string requires = 1;
     */
    value: string;
    case: "requires";
  } | {
    /**
     * The field is returned to agents as normal.
     *
     * @generated from field: bool open = 2;
     */
    value: boolean;
    case: "open";
  } | { case: undefined; value?: undefined };
};

/**
 * Describes the message bones.v1.AgentDisclosure.
 * Use `create(AgentDisclosureSchema)` to create a new message.
 */
export const AgentDisclosureSchema: GenMessage<AgentDisclosure> = /*@__PURE__*/
  messageDesc(file_bones_v1_annotations, 8);

/**
 * One scope of a provided capability that no RPC requires and a broker
 * enforces.
 *
 * @generated from message bones.v1.BrokerScope
 */
export type BrokerScope = Message<"bones.v1.BrokerScope"> & {
  /**
   * A capability this contract provides, exactly as `capability` or
   * `provided_capabilities` names it.
   *
   * @generated from field: string capability = 1;
   */
  capability: string;

  /**
   * The CanonicalClaim scope, carrying no subject: `<ns>:events:subscribe`
   * for the provider's own events, `<ns>:events:<topic>:subscribe` for one
   * live-only topic of them, `<ns>:events:<topic>:subscribe:own` for one
   * topic of the holder's own entity's events only, or `<ns>:<right>` for a
   * broker's own right.
   * The file header holds its forms and the complete refusal list.
   *
   * @generated from field: string scope = 2;
   */
  scope: string;

  /**
   * A capability that implies this scope. Applies only to the own-events
   * form `<ns>:events:<topic>:subscribe:own`, and names a capability the same
   * provider provides. When set, every workload that holds the named
   * capability, through its own standing grant or its consumption, is granted
   * this broker scope without a grant record.
   * Only while the holder holds that capability; the scope drops at the next
   * mint once it is withdrawn.
   * Empty: nothing is implied; the scope is granted only by consuming
   * `capability` or by an explicit grant. Names a capability by the same
   * grammar as `capability`.
   *
   * @generated from field: string implied_by = 3;
   */
  impliedBy: string;
};

/**
 * Describes the message bones.v1.BrokerScope.
 * Use `create(BrokerScopeSchema)` to create a new message.
 */
export const BrokerScopeSchema: GenMessage<BrokerScope> = /*@__PURE__*/
  messageDesc(file_bones_v1_annotations, 9);

/**
 * One permission group: a provided capability and the scopes it confers.
 *
 * @generated from message bones.v1.CapabilityScopes
 */
export type CapabilityScopes = Message<"bones.v1.CapabilityScopes"> & {
  /**
   * A capability this contract provides, exactly as `capability` or
   * `provided_capabilities` names it.
   *
   * @generated from field: string capability = 1;
   */
  capability: string;

  /**
   * The scopes holding the capability confers, byte-identical to how
   * `authz.requires` or `provided_broker_scopes` names them.
   *
   * @generated from field: repeated string scopes = 2;
   */
  scopes: string[];
};

/**
 * Describes the message bones.v1.CapabilityScopes.
 * Use `create(CapabilityScopesSchema)` to create a new message.
 */
export const CapabilityScopesSchema: GenMessage<CapabilityScopes> = /*@__PURE__*/
  messageDesc(file_bones_v1_annotations, 10);

/**
 * One provided capability flagged as conferring approval of a class of
 * action.
 *
 * @generated from message bones.v1.ApprovalCapability
 */
export type ApprovalCapability = Message<"bones.v1.ApprovalCapability"> & {
  /**
   * A capability this contract provides, exactly as `capability` or
   * `provided_capabilities` names it. It is also the name of the action class
   * its holders approve.
   *
   * @generated from field: string capability = 1;
   */
  capability: string;

  /**
   * What the class is called to a person who picks approvers: "Approve
   * refunds", never the identifier. `label.text` is mandatory and non-empty.
   *
   * @generated from field: bones.v1.Label label = 2;
   */
  label?: Label | undefined;
};

/**
 * Describes the message bones.v1.ApprovalCapability.
 * Use `create(ApprovalCapabilitySchema)` to create a new message.
 */
export const ApprovalCapabilitySchema: GenMessage<ApprovalCapability> = /*@__PURE__*/
  messageDesc(file_bones_v1_annotations, 11);

/**
 * Authorization declaration attached to an RPC.
 *
 * @generated from message bones.v1.AuthzRule
 */
export type AuthzRule = Message<"bones.v1.AuthzRule"> & {
  /**
   * Whether a credential is required. See `AuthzKind`.
   *
   * @generated from field: bones.v1.AuthzKind kind = 1;
   */
  kind: AuthzKind;

  /**
   * Why the RPC is unauthenticated. Mandatory and non-empty for
   * AUTHZ_KIND_PUBLIC; ignored otherwise.
   *
   * @generated from field: string reason = 2;
   */
  reason: string;

  /**
   * CanonicalClaim scopes the caller must hold. Every listed scope
   * must be present — the list is a conjunction, so adding one can
   * only ever narrow who may call.
   *
   * Mandatory and non-empty for AUTHZ_KIND_AUTHENTICATED: an
   * authenticated RPC that names no scope would admit every
   * authenticated caller on the platform, which is the failure this
   * option exists to prevent. Must be empty for AUTHZ_KIND_PUBLIC,
   * which has no credential to read scopes from.
   *
   * @generated from field: repeated string requires = 3;
   */
  requires: string[];

  /**
   * Access a consumer permission must grant for this call: `read`, `act`, ...
   * (`[a-z][a-z0-9-]{0,31}`). Legal only with a non-empty `requires` and
   * exactly one `permission_key` field on the request. Empty: none. It is
   * checked in addition to every `requires` scope and only narrows. A call
   * whose key resolves to no permission, or whose caller lacks it, is denied.
   * A direct person call can hold it, and so can a person relayed by the
   * service that owns the key when `owner_relayed_person` is set. Acting,
   * delegated and every other relayed call is refused.
   *
   * @generated from field: string consumer_permission = 4;
   */
  consumerPermission: string;

  /**
   * Scopes a handler reads to widen what it does; the gate never requires
   * them.
   *
   * @generated from field: repeated string admits = 5;
   */
  admits: string[];

  /**
   * Also admit a person relayed, in one hop, by the service that owns the
   * permission key: the relaying workload is the direct peer and the key's
   * owner, the call stays in the person's organization, and the person (not
   * the relaying service) holds `consumer_permission` and every `requires`
   * scope. Legal only with a non-empty `requires` and a non-empty
   * `consumer_permission`; a service declaring it without relay admission
   * fails at startup. False: only a direct person call is admitted.
   *
   * @generated from field: bool owner_relayed_person = 6;
   */
  ownerRelayedPerson: boolean;
};

/**
 * Describes the message bones.v1.AuthzRule.
 * Use `create(AuthzRuleSchema)` to create a new message.
 */
export const AuthzRuleSchema: GenMessage<AuthzRule> = /*@__PURE__*/
  messageDesc(file_bones_v1_annotations, 12);

/**
 * One resource attribute a credential can be narrowed on at a service.
 *
 * @generated from message bones.v1.AttributeDimension
 */
export type AttributeDimension = Message<"bones.v1.AttributeDimension"> & {
  /**
   * lower_snake_case, unique within the service.
   *
   * @generated from field: string name = 1;
   */
  name: string;

  /**
   * @generated from field: bones.v1.AttributeType type = 2;
   */
  type: AttributeType;

  /**
   * UNSPECIFIED is invalid.
   *
   * @generated from field: bones.v1.AttributePolarity polarity = 3;
   */
  polarity: AttributePolarity;

  /**
   * UNSPECIFIED and EXACT both mean exact.
   *
   * @generated from field: bones.v1.AttributeMatching matching = 4;
   */
  matching: AttributeMatching;

  /**
   * Required if and only if `matching` is SEGMENT_PREFIX, forbidden
   * otherwise. Exactly one character, not whitespace, `*`, `?` or `>`.
   *
   * @generated from field: string separator = 5;
   */
  separator: string;

  /**
   * Human label of the dimension, per locale. Consumers render it and
   * never fall back to `name`.
   *
   * @generated from field: bones.v1.Label label = 6;
   */
  label?: Label | undefined;
};

/**
 * Describes the message bones.v1.AttributeDimension.
 * Use `create(AttributeDimensionSchema)` to create a new message.
 */
export const AttributeDimensionSchema: GenMessage<AttributeDimension> = /*@__PURE__*/
  messageDesc(file_bones_v1_annotations, 13);

/**
 * The MCP projection of one RPC. The shape of the call is
 * `bones.v1.call_shape`, not a field here.
 *
 * @generated from message bones.v1.McpProjection
 */
export type McpProjection = Message<"bones.v1.McpProjection"> & {
  /**
   * Optional human title. Name and description come from the RPC and its
   * comments.
   *
   * @generated from field: string title = 2;
   */
  title: string;

  /**
   * This write only adds state: it never changes or removes what already
   * exists. Absent or false means the write may be destructive. Illegal on a
   * NO_SIDE_EFFECTS RPC.
   *
   * @generated from field: bool additive = 3;
   */
  additive: boolean;
};

/**
 * Describes the message bones.v1.McpProjection.
 * Use `create(McpProjectionSchema)` to create a new message.
 */
export const McpProjectionSchema: GenMessage<McpProjection> = /*@__PURE__*/
  messageDesc(file_bones_v1_annotations, 14);

/**
 * A message declared as a managed resource.
 *
 * @generated from message bones.v1.ResourceOption
 */
export type ResourceOption = Message<"bones.v1.ResourceOption"> & {
  /**
   * The Terraform noun, lower_snake_case.
   *
   * @generated from field: string type = 1;
   */
  type: string;

  /**
   * The field of the message that identifies an instance.
   *
   * @generated from field: string identity_field = 2;
   */
  identityField: string;

  /**
   * Per-verb RPC overrides.
   *
   * @generated from field: bones.v1.ResourceMethods methods = 3;
   */
  methods?: ResourceMethods | undefined;
};

/**
 * Describes the message bones.v1.ResourceOption.
 * Use `create(ResourceOptionSchema)` to create a new message.
 */
export const ResourceOptionSchema: GenMessage<ResourceOption> = /*@__PURE__*/
  messageDesc(file_bones_v1_annotations, 15);

/**
 * The RPCs implementing each verb of a resource. Each is the name of a method
 * in the same service; empty means the AIP convention `<Verb><Message>`, and
 * `List<Message>s` for list.
 *
 * @generated from message bones.v1.ResourceMethods
 */
export type ResourceMethods = Message<"bones.v1.ResourceMethods"> & {
  /**
   * @generated from field: string create = 1;
   */
  create: string;

  /**
   * @generated from field: string get = 2;
   */
  get: string;

  /**
   * @generated from field: string update = 3;
   */
  update: string;

  /**
   * @generated from field: string delete = 4;
   */
  delete: string;

  /**
   * @generated from field: string list = 5;
   */
  list: string;
};

/**
 * Describes the message bones.v1.ResourceMethods.
 * Use `create(ResourceMethodsSchema)` to create a new message.
 */
export const ResourceMethodsSchema: GenMessage<ResourceMethods> = /*@__PURE__*/
  messageDesc(file_bones_v1_annotations, 16);

/**
 * A domain event declared as a trigger.
 *
 * @generated from message bones.v1.AutomationTrigger
 */
export type AutomationTrigger = Message<"bones.v1.AutomationTrigger"> & {
  /**
   * What a person picking a trigger reads, in domain terms. Mandatory.
   *
   * @generated from field: bones.v1.Label label = 1;
   */
  label?: Label | undefined;
};

/**
 * Describes the message bones.v1.AutomationTrigger.
 * Use `create(AutomationTriggerSchema)` to create a new message.
 */
export const AutomationTriggerSchema: GenMessage<AutomationTrigger> = /*@__PURE__*/
  messageDesc(file_bones_v1_annotations, 17);

/**
 * A public RPC declared as an action.
 *
 * @generated from message bones.v1.AutomationAction
 */
export type AutomationAction = Message<"bones.v1.AutomationAction"> & {
  /**
   * What a person picking a step reads, in domain terms. Mandatory.
   *
   * @generated from field: bones.v1.Label label = 1;
   */
  label?: Label | undefined;

  /**
   * What running the action changes. UNSPECIFIED is refused.
   *
   * @generated from field: bones.v1.ActionEffect effect = 2;
   */
  effect: ActionEffect;

  /**
   * How a repeat of one business operation behaves. Mandatory unless the
   * effect is PURE, which is natural by definition.
   *
   * @generated from field: bones.v1.IdempotencyMode idempotency = 3;
   */
  idempotency: IdempotencyMode;

  /**
   * Top-level request fields that identify one business operation. Required
   * and non-empty if and only if `idempotency` is KEYED.
   *
   * @generated from field: repeated string idempotency_key_fields = 4;
   */
  idempotencyKeyFields: string[];

  /**
   * Only a person's own signed press runs this action; no automation step
   * may call it.
   *
   * @generated from field: bool person_reserved = 5;
   */
  personReserved: boolean;

  /**
   * The action changes state the product's planner owns, and the product
   * pins an automation's change so its planner respects it.
   *
   * @generated from field: bool planner_pinned = 6;
   */
  plannerPinned: boolean;

  /**
   * Set on a read action that finds instances of one kind of entity, so a
   * form renders a parameter of that kind as a picker over this action.
   *
   * @generated from field: bones.v1.EntityResolver resolves = 7;
   */
  resolves?: EntityResolver | undefined;
};

/**
 * Describes the message bones.v1.AutomationAction.
 * Use `create(AutomationActionSchema)` to create a new message.
 */
export const AutomationActionSchema: GenMessage<AutomationAction> = /*@__PURE__*/
  messageDesc(file_bones_v1_annotations, 18);

/**
 * How a read action turns a person's search text into candidates. Every path
 * is a dot-separated list of proto field names.
 *
 * Paging is read from the RPC, never declared here: a resolver is paged when
 * its request has a top-level `bones.v1.PageRequest` field and its response a
 * top-level `bones.v1.PageResponse` field. Any other resolver answers all its
 * candidates at once.
 *
 * @generated from message bones.v1.EntityResolver
 */
export type EntityResolver = Message<"bones.v1.EntityResolver"> & {
  /**
   * The top-level string field of the request that takes the search text.
   *
   * @generated from field: string query_field = 1;
   */
  queryField: string;

  /**
   * The repeated message field of the response that holds the candidates.
   *
   * @generated from field: string results_field = 2;
   */
  resultsField: string;

  /**
   * The field of a candidate whose value a binding receives.
   *
   * @generated from field: string value_field = 3;
   */
  valueField: string;

  /**
   * The field of a candidate a person reads.
   *
   * @generated from field: string label_field = 4;
   */
  labelField: string;

  /**
   * The bare name of the `bones.v1.batch_of` RPC of the same service that
   * finds candidates again from the values bindings already hold, so a form
   * shows the label of a saved value. It batches a get whose key is what
   * `value_field` holds: the values are its request's keys, every other
   * request field stays unset, and the `item` of each result is a candidate,
   * read through `value_field` and `label_field`. It is a NO_SIDE_EFFECTS read
   * under this action's own authorization, so whoever may search may look up.
   * A value answered with an error has no label to show. Empty means the
   * action only searches.
   *
   * @generated from field: string lookup_method = 5;
   */
  lookupMethod: string;
};

/**
 * Describes the message bones.v1.EntityResolver.
 * Use `create(EntityResolverSchema)` to create a new message.
 */
export const EntityResolverSchema: GenMessage<EntityResolver> = /*@__PURE__*/
  messageDesc(file_bones_v1_annotations, 19);

/**
 * What a string field's value refers to.
 *
 * @generated from message bones.v1.FieldReference
 */
export type FieldReference = Message<"bones.v1.FieldReference"> & {
  /**
   * @generated from oneof bones.v1.FieldReference.target
   */
  target: {
    /**
     * The referenced field, `<package>.<Message>.<field>`, on a
     * `bones.v1.resource` message; the same format as `defaulted_from`.
     *
     * @generated from field: string field = 1;
     */
    value: string;
    case: "field";
  } | {
    /**
     * Declares the value names a principal id that must belong to the
     * caller's organization; a hint only, grants nothing. The server
     * verifies membership and authorizes the write; no consumer auto-fills
     * or trusts it.
     *
     * @generated from field: bool principal = 2;
     */
    value: boolean;
    case: "principal";
  } | { case: undefined; value?: undefined };
};

/**
 * Describes the message bones.v1.FieldReference.
 * Use `create(FieldReferenceSchema)` to create a new message.
 */
export const FieldReferenceSchema: GenMessage<FieldReference> = /*@__PURE__*/
  messageDesc(file_bones_v1_annotations, 20);

/**
 * The kind of an error argument, matching the member of `bones.v1.ErrorArg`
 * that carries it. The members are prefixed because proto enum values share
 * their enum's scope.
 *
 * @generated from enum bones.v1.ErrorArgKind
 */
export enum ErrorArgKind {
  /**
   * No declared kind. A declaration with it is refused.
   *
   * @generated from enum value: ERROR_ARG_KIND_UNSPECIFIED = 0;
   */
  UNSPECIFIED = 0,

  /**
   * `ErrorArg.string`: text, for `{x}` and `{x, select, ...}`.
   *
   * @generated from enum value: ERROR_ARG_KIND_STRING = 1;
   */
  STRING = 1,

  /**
   * `ErrorArg.int64`: a whole number, for `{x, number}` and `{x, plural, ...}`.
   *
   * @generated from enum value: ERROR_ARG_KIND_INT64 = 2;
   */
  INT64 = 2,

  /**
   * `ErrorArg.double`: a real number, for `{x, number}` and `{x, plural, ...}`.
   *
   * @generated from enum value: ERROR_ARG_KIND_DOUBLE = 3;
   */
  DOUBLE = 3,

  /**
   * `ErrorArg.timestamp`: an instant, for `{x, date, ...}` and `{x, time, ...}`.
   *
   * @generated from enum value: ERROR_ARG_KIND_TIMESTAMP = 4;
   */
  TIMESTAMP = 4,
}

/**
 * Describes the enum bones.v1.ErrorArgKind.
 */
export const ErrorArgKindSchema: GenEnum<ErrorArgKind> = /*@__PURE__*/
  enumDesc(file_bones_v1_annotations, 0);

/**
 * Who a product's capability is granted to when an organization enables the
 * product. For values 1 to 3 each value includes every role of the values
 * before it. Values 4 to 8 are not ordinal: they sit outside that ordering,
 * and readers never compare audience values numerically.
 *
 * @generated from enum bones.v1.CapabilityAudience
 */
export enum CapabilityAudience {
  /**
   * No declaration. The capability is never part of a default grant.
   *
   * @generated from enum value: CAPABILITY_AUDIENCE_UNSPECIFIED = 0;
   */
  UNSPECIFIED = 0,

  /**
   * Granted to the `admin` role.
   *
   * @generated from enum value: CAPABILITY_AUDIENCE_ADMINISTRATORS = 1;
   */
  ADMINISTRATORS = 1,

  /**
   * Granted to the `admin` and `member` roles.
   *
   * @generated from enum value: CAPABILITY_AUDIENCE_MEMBERS = 2;
   */
  MEMBERS = 2,

  /**
   * Granted to the `admin`, `member` and `viewer` roles.
   *
   * @generated from enum value: CAPABILITY_AUDIENCE_EVERYONE = 3;
   */
  EVERYONE = 3,

  /**
   * Granted to admin and member, but only through a product that consumes it,
   * bound to that product's workload-facing server; never by the provider's own
   * enablement nor by hand.
   *
   * @generated from enum value: CAPABILITY_AUDIENCE_MEMBERS_RELAYED = 4;
   */
  MEMBERS_RELAYED = 4,

  /**
   * An operator capability: never part of a default grant, granted only to a
   * role in the platform organization, bound only to a person, never
   * delegable, and appointed by two platform administrators.
   *
   * @generated from enum value: CAPABILITY_AUDIENCE_PLATFORM_OPERATORS = 5;
   */
  PLATFORM_OPERATORS = 5,

  /**
   * Granted to the `purchaser` role alone, which `admin` includes; needs no
   * product enablement. Only a platform-organization provider declares it, and
   * never on an approval, platform-operator or service-only `svc:` group.
   *
   * @generated from enum value: CAPABILITY_AUDIENCE_PURCHASERS = 6;
   */
  PURCHASERS = 6,

  /**
   * Held through membership of the organization, whatever the person's role,
   * with no role grant and no product enablement. Only a platform-organization
   * provider declares it, on a group whose every method is a read, and never on
   * an approval, platform-operator or `svc:` group.
   *
   * @generated from enum value: CAPABILITY_AUDIENCE_ORGANIZATION_PEOPLE = 7;
   */
  ORGANIZATION_PEOPLE = 7,

  /**
   * Granted to the `admin` role of every organization, with no product
   * enablement. Only a platform-organization provider declares it, on the
   * capability to accept platform agreements alone, and never on an approval,
   * platform-operator or service-only `svc:` group.
   *
   * @generated from enum value: CAPABILITY_AUDIENCE_ORGANIZATION_ADMINISTRATORS = 8;
   */
  ORGANIZATION_ADMINISTRATORS = 8,
}

/**
 * Describes the enum bones.v1.CapabilityAudience.
 */
export const CapabilityAudienceSchema: GenEnum<CapabilityAudience> = /*@__PURE__*/
  enumDesc(file_bones_v1_annotations, 1);

/**
 * Whether an RPC requires a credential at all.
 *
 * This is the only authorization question answerable before a
 * credential is parsed, which is why it is a declaration rather than a
 * scope. Everything else an RPC requires is expressed in
 * `AuthzRule.requires`.
 *
 * @generated from enum bones.v1.AuthzKind
 */
export enum AuthzKind {
  /**
   * No declaration. Enforcement denies the RPC — the option must name
   * a kind explicitly for the RPC to be reachable.
   *
   * @generated from enum value: AUTHZ_KIND_UNSPECIFIED = 0;
   */
  UNSPECIFIED = 0,

  /**
   * Served without authentication. `reason` is mandatory and must be
   * non-empty: an unauthenticated route is a decision that has to be
   * justified in the contract where reviewers can see it.
   *
   * Kept at its original pre-migration number (3) deliberately: a
   * stale vendored copy that still declares the old principal-class
   * enum will resolve this value identically under both schemas,
   * keeping genuinely-public declarations working across a
   * stale/new vendor mismatch instead of breaking them.
   *
   * @generated from enum value: AUTHZ_KIND_PUBLIC = 3;
   */
  PUBLIC = 3,

  /**
   * Requires a verified credential, plus every scope named in
   * `AuthzRule.requires`. The principal's class is irrelevant: a
   * workload, a human, and a delegated on-behalf-of token are all
   * admitted on identical terms if they hold the required scopes.
   *
   * @generated from enum value: AUTHZ_KIND_AUTHENTICATED = 4;
   */
  AUTHENTICATED = 4,
}

/**
 * Describes the enum bones.v1.AuthzKind.
 */
export const AuthzKindSchema: GenEnum<AuthzKind> = /*@__PURE__*/
  enumDesc(file_bones_v1_annotations, 2);

/**
 * The type of values a dimension carries.
 *
 * @generated from enum bones.v1.AttributeType
 */
export enum AttributeType {
  /**
   * No declaration. Invalid on a declared dimension.
   *
   * @generated from enum value: ATTRIBUTE_TYPE_UNSPECIFIED = 0;
   */
  UNSPECIFIED = 0,

  /**
   * @generated from enum value: ATTRIBUTE_TYPE_STRING = 1;
   */
  STRING = 1,

  /**
   * @generated from enum value: ATTRIBUTE_TYPE_UUID = 2;
   */
  UUID = 2,
}

/**
 * Describes the enum bones.v1.AttributeType.
 */
export const AttributeTypeSchema: GenEnum<AttributeType> = /*@__PURE__*/
  enumDesc(file_bones_v1_annotations, 3);

/**
 * What an absent restriction on a dimension means.
 *
 * @generated from enum bones.v1.AttributePolarity
 */
export enum AttributePolarity {
  /**
   * No declaration. Invalid.
   *
   * @generated from enum value: ATTRIBUTE_POLARITY_UNSPECIFIED = 0;
   */
  UNSPECIFIED = 0,

  /**
   * Nothing is permitted until the authority names a value; absent denies.
   *
   * @generated from enum value: ATTRIBUTE_POLARITY_GRANTED = 1;
   */
  GRANTED = 1,

  /**
   * Everything the scopes reach is permitted until a restriction names
   * values; absent permits.
   *
   * @generated from enum value: ATTRIBUTE_POLARITY_NARROWABLE = 2;
   */
  NARROWABLE = 2,
}

/**
 * Describes the enum bones.v1.AttributePolarity.
 */
export const AttributePolaritySchema: GenEnum<AttributePolarity> = /*@__PURE__*/
  enumDesc(file_bones_v1_annotations, 4);

/**
 * How a restriction value is compared with a request value.
 *
 * @generated from enum bones.v1.AttributeMatching
 */
export enum AttributeMatching {
  /**
   * Same as EXACT.
   *
   * @generated from enum value: ATTRIBUTE_MATCHING_UNSPECIFIED = 0;
   */
  UNSPECIFIED = 0,

  /**
   * @generated from enum value: ATTRIBUTE_MATCHING_EXACT = 1;
   */
  EXACT = 1,

  /**
   * A value is a list of segments split on `separator`; a prefix covers every
   * value beneath it.
   *
   * @generated from enum value: ATTRIBUTE_MATCHING_SEGMENT_PREFIX = 2;
   */
  SEGMENT_PREFIX = 2,
}

/**
 * Describes the enum bones.v1.AttributeMatching.
 */
export const AttributeMatchingSchema: GenEnum<AttributeMatching> = /*@__PURE__*/
  enumDesc(file_bones_v1_annotations, 5);

/**
 * What kind of call an RPC is.
 *
 * @generated from enum bones.v1.CallShape
 */
export enum CallShape {
  /**
   * No declaration. Derived from the signature: unary and client stream. A
   * server stream is refused until it declares one of the values below.
   *
   * @generated from enum value: CALL_SHAPE_UNSPECIFIED = 0;
   */
  UNSPECIFIED = 0,

  /**
   * One request, one response.
   *
   * @generated from enum value: CALL_SHAPE_UNARY = 1;
   */
  UNARY = 1,

  /**
   * A stream of requests, one response.
   *
   * @generated from enum value: CALL_SHAPE_CLIENT_STREAM = 2;
   */
  CLIENT_STREAM = 2,

  /**
   * A server stream that ends.
   *
   * @generated from enum value: CALL_SHAPE_FINITE_STREAM = 3;
   */
  FINITE_STREAM = 3,

  /**
   * A server stream with no end: a subscription.
   *
   * @generated from enum value: CALL_SHAPE_UNBOUNDED_STREAM = 4;
   */
  UNBOUNDED_STREAM = 4,

  /**
   * A long-running operation: an operation handle that completes later.
   *
   * @generated from enum value: CALL_SHAPE_LONG_RUNNING = 5;
   */
  LONG_RUNNING = 5,
}

/**
 * Describes the enum bones.v1.CallShape.
 */
export const CallShapeSchema: GenEnum<CallShape> = /*@__PURE__*/
  enumDesc(file_bones_v1_annotations, 6);

/**
 * What running an action changes in the world.
 *
 * @generated from enum bones.v1.ActionEffect
 */
export enum ActionEffect {
  /**
   * No declaration. Refused.
   *
   * @generated from enum value: ACTION_EFFECT_UNSPECIFIED = 0;
   */
  UNSPECIFIED = 0,

  /**
   * No effect outside the action's own result: a read action.
   *
   * @generated from enum value: ACTION_EFFECT_PURE = 1;
   */
  PURE = 1,

  /**
   * An effect confined to a scope that is discarded, never compensated.
   *
   * @generated from enum value: ACTION_EFFECT_EPHEMERAL = 2;
   */
  EPHEMERAL = 2,

  /**
   * A lasting effect the product can undo.
   *
   * @generated from enum value: ACTION_EFFECT_COMPENSABLE = 3;
   */
  COMPENSABLE = 3,

  /**
   * A lasting effect nothing undoes: an irreversible action.
   *
   * @generated from enum value: ACTION_EFFECT_POINT_OF_NO_RETURN = 4;
   */
  POINT_OF_NO_RETURN = 4,
}

/**
 * Describes the enum bones.v1.ActionEffect.
 */
export const ActionEffectSchema: GenEnum<ActionEffect> = /*@__PURE__*/
  enumDesc(file_bones_v1_annotations, 7);

/**
 * How a repeated invocation of one business operation behaves.
 *
 * @generated from enum bones.v1.IdempotencyMode
 */
export enum IdempotencyMode {
  /**
   * No declaration. Refused unless the effect is PURE.
   *
   * @generated from enum value: IDEMPOTENCY_MODE_UNSPECIFIED = 0;
   */
  UNSPECIFIED = 0,

  /**
   * Repeating the action is harmless by nature.
   *
   * @generated from enum value: IDEMPOTENCY_MODE_NATURAL = 1;
   */
  NATURAL = 1,

  /**
   * Repeating with the same values of `idempotency_key_fields` is
   * deduplicated by the product.
   *
   * @generated from enum value: IDEMPOTENCY_MODE_KEYED = 2;
   */
  KEYED = 2,
}

/**
 * Describes the enum bones.v1.IdempotencyMode.
 */
export const IdempotencyModeSchema: GenEnum<IdempotencyMode> = /*@__PURE__*/
  enumDesc(file_bones_v1_annotations, 8);

/**
 * How sensitive a field's data is. Each value is more sensitive than the
 * values before it.
 *
 * @generated from enum bones.v1.DataClassification
 */
export enum DataClassification {
  /**
   * Unclassified. Never a classification: a check refuses a covered field
   * in this state, and it reads the same as the option being absent.
   *
   * @generated from enum value: DATA_CLASSIFICATION_UNSPECIFIED = 0;
   */
  UNSPECIFIED = 0,

  /**
   * Anyone may see it.
   *
   * @generated from enum value: DATA_CLASSIFICATION_PUBLIC = 1;
   */
  PUBLIC = 1,

  /**
   * Any member of the organization may see it.
   *
   * @generated from enum value: DATA_CLASSIFICATION_INTERNAL = 2;
   */
  INTERNAL = 2,

  /**
   * Only those the organization authorizes may see it; personal data is at
   * least this.
   *
   * @generated from enum value: DATA_CLASSIFICATION_CONFIDENTIAL = 3;
   */
  CONFIDENTIAL = 3,

  /**
   * Credentials, payment and special-category data; never leaves the
   * product except to destinations cleared for it.
   *
   * @generated from enum value: DATA_CLASSIFICATION_RESTRICTED = 4;
   */
  RESTRICTED = 4,
}

/**
 * Describes the enum bones.v1.DataClassification.
 */
export const DataClassificationSchema: GenEnum<DataClassification> = /*@__PURE__*/
  enumDesc(file_bones_v1_annotations, 9);

/**
 * The format a string field's value takes.
 *
 * @generated from enum bones.v1.ValueFormat
 */
export enum ValueFormat {
  /**
   * No declared format.
   *
   * @generated from enum value: VALUE_FORMAT_UNSPECIFIED = 0;
   */
  UNSPECIFIED = 0,

  /**
   * A UUID.
   *
   * @generated from enum value: VALUE_FORMAT_UUID = 1;
   */
  UUID = 1,

  /**
   * An absolute URI per RFC 3986: it has a scheme. A syntax declaration
   * only; implies no scheme allowlist and no fetch. A consumer that
   * dereferences it applies its own scheme/host allowlist (SSRF).
   *
   * @generated from enum value: VALUE_FORMAT_URI = 2;
   */
  URI = 2,
}

/**
 * Describes the enum bones.v1.ValueFormat.
 */
export const ValueFormatSchema: GenEnum<ValueFormat> = /*@__PURE__*/
  enumDesc(file_bones_v1_annotations, 10);

/**
 * Singular predecessor of `provided_capabilities`, still read. Empty or
 * absent means this service is not enrolled as a capability provider.
 *
 * @generated from extension: string capability = 5102349;
 */
export const capability: GenExtension<ServiceOptions, string> = /*@__PURE__*/
  extDesc(file_bones_v1_annotations, 0);

/**
 * Capabilities this service must have bound before it can serve, with
 * the authority it intends to exercise against each. Absent means it
 * requires none. See file header for semantics.
 *
 * @generated from extension: repeated bones.v1.RequiredCapability required_capabilities = 5102350;
 */
export const required_capabilities: GenExtension<ServiceOptions, RequiredCapability[]> = /*@__PURE__*/
  extDesc(file_bones_v1_annotations, 1);

/**
 * Allocated capabilities this service serves. Naming one does not allocate
 * it. Absent means this service is not enrolled as a capability provider.
 * See file header for semantics.
 *
 * @generated from extension: repeated string provided_capabilities = 5102351;
 */
export const provided_capabilities: GenExtension<ServiceOptions, string[]> = /*@__PURE__*/
  extDesc(file_bones_v1_annotations, 2);

/**
 * Human labels for the capabilities this contract provides. See file header.
 *
 * @generated from extension: repeated bones.v1.CapabilityLabel capability_labels = 5102352;
 */
export const capability_labels: GenExtension<ServiceOptions, CapabilityLabel[]> = /*@__PURE__*/
  extDesc(file_bones_v1_annotations, 3);

/**
 * Human labels for every scope this contract's RPCs require or it declares
 * in `provided_broker_scopes`. See file header.
 *
 * @generated from extension: repeated bones.v1.PermissionLabel permission_labels = 5102353;
 */
export const permission_labels: GenExtension<ServiceOptions, PermissionLabel[]> = /*@__PURE__*/
  extDesc(file_bones_v1_annotations, 4);

/**
 * Scopes of a provided capability that a broker, not an RPC, enforces. See
 * file header.
 *
 * @generated from extension: repeated bones.v1.BrokerScope provided_broker_scopes = 5102354;
 */
export const provided_broker_scopes: GenExtension<ServiceOptions, BrokerScope[]> = /*@__PURE__*/
  extDesc(file_bones_v1_annotations, 5);

/**
 * Organization roles this service's capabilities are granted to when an
 * organization enables the product. Absent or UNSPECIFIED means never part
 * of a default grant. See file header.
 *
 * @generated from extension: bones.v1.CapabilityAudience capability_audience = 5102355;
 */
export const capability_audience: GenExtension<ServiceOptions, CapabilityAudience> = /*@__PURE__*/
  extDesc(file_bones_v1_annotations, 6);

/**
 * Task-level permission groups: each names a provided capability and the
 * scopes it confers. See file header.
 *
 * @generated from extension: repeated bones.v1.CapabilityScopes capability_scopes = 5102356;
 */
export const capability_scopes: GenExtension<ServiceOptions, CapabilityScopes[]> = /*@__PURE__*/
  extDesc(file_bones_v1_annotations, 7);

/**
 * Resource attribute dimensions a credential can be narrowed on at this
 * service. Absent means none. See file header.
 *
 * @generated from extension: repeated bones.v1.AttributeDimension attributes = 5102358;
 */
export const attributes: GenExtension<ServiceOptions, AttributeDimension[]> = /*@__PURE__*/
  extDesc(file_bones_v1_annotations, 8);

/**
 * Provided capabilities whose holders approve a class of action, each with
 * a human label. See file header.
 *
 * @generated from extension: repeated bones.v1.ApprovalCapability approval_capabilities = 5102376;
 */
export const approval_capabilities: GenExtension<ServiceOptions, ApprovalCapability[]> = /*@__PURE__*/
  extDesc(file_bones_v1_annotations, 9);

/**
 * Invitation reference namespaces this service serves. Naming one does not
 * allocate it: each name must sit inside a namespace allocated to the
 * declaring workload's org. The registry refuses tier-zero, reserved and bare
 * `platform` names, and any name that is also a capability. Only this provider
 * can read references in that namespace; anyone else gets NOT_FOUND. Absent
 * means the service serves none.
 *
 * @generated from extension: repeated string invitation_reference_namespaces = 5102381;
 */
export const invitation_reference_namespaces: GenExtension<ServiceOptions, string[]> = /*@__PURE__*/
  extDesc(file_bones_v1_annotations, 10);

/**
 * Permissions in this service's own namespace that a capability this
 * contract consumes enforces. See file header "Consumer permissions". An
 * entry grants the declaring workload no authority: the scope is granted
 * only to persons, by role grant.
 *
 * @generated from extension: repeated bones.v1.EnforcedPermission enforced_permissions = 5102384;
 */
export const enforced_permissions: GenExtension<ServiceOptions, EnforcedPermission[]> = /*@__PURE__*/
  extDesc(file_bones_v1_annotations, 11);

/**
 * Roles every organization that enables this product receives. See file
 * header.
 *
 * @generated from extension: repeated bones.v1.DefaultRole default_roles = 5102386;
 */
export const default_roles: GenExtension<ServiceOptions, DefaultRole[]> = /*@__PURE__*/
  extDesc(file_bones_v1_annotations, 12);

/**
 * Provided capabilities that confer their scopes only over a consuming
 * product's relay. See file header.
 *
 * @generated from extension: repeated string relay_only_capabilities = 5102392;
 */
export const relay_only_capabilities: GenExtension<ServiceOptions, string[]> = /*@__PURE__*/
  extDesc(file_bones_v1_annotations, 13);

/**
 * Declared error variants for this RPC. Variant names are
 * ALL_CAPS_SNAKE and must match a value in the service's
 * companion error enum. See file header for full semantics.
 *
 * @generated from extension: repeated string errors = 5102347;
 */
export const errors: GenExtension<MethodOptions, string[]> = /*@__PURE__*/
  extDesc(file_bones_v1_annotations, 14);

/**
 * Declared authorization requirement for this RPC. Absent option
 * means the RPC is denied to every caller. See file header.
 *
 * @generated from extension: bones.v1.AuthzRule authz = 5102348;
 */
export const authz: GenExtension<MethodOptions, AuthzRule> = /*@__PURE__*/
  extDesc(file_bones_v1_annotations, 15);

/**
 * Opts this RPC into the MCP projection. Absent means not projected. See
 * file header.
 *
 * @generated from extension: bones.v1.McpProjection mcp = 5102359;
 */
export const mcp: GenExtension<MethodOptions, McpProjection> = /*@__PURE__*/
  extDesc(file_bones_v1_annotations, 16);

/**
 * What kind of call this RPC is. Absent or UNSPECIFIED means derived from
 * the signature. Read by every projection. See file header.
 *
 * @generated from extension: bones.v1.CallShape call_shape = 5102362;
 */
export const call_shape: GenExtension<MethodOptions, CallShape> = /*@__PURE__*/
  extDesc(file_bones_v1_annotations, 17);

/**
 * The single-item method of the same service this RPC batches. Absent means
 * the RPC is not a batch form. See file header.
 *
 * @generated from extension: string batch_of = 5102367;
 */
export const batch_of: GenExtension<MethodOptions, string> = /*@__PURE__*/
  extDesc(file_bones_v1_annotations, 18);

/**
 * Declares this RPC an action of the product's automation surface. Absent
 * means organizations cannot automate it. See file header.
 *
 * @generated from extension: bones.v1.AutomationAction automation_action = 5102364;
 */
export const automation_action: GenExtension<MethodOptions, AutomationAction> = /*@__PURE__*/
  extDesc(file_bones_v1_annotations, 19);

/**
 * The unary List RPC of the same service whose request this server stream
 * accepts and whose items it streams. Absent means the RPC is not a list
 * stream. See file header.
 *
 * @generated from extension: string list_stream_of = 5102371;
 */
export const list_stream_of: GenExtension<MethodOptions, string> = /*@__PURE__*/
  extDesc(file_bones_v1_annotations, 20);

/**
 * The request carries the caller's top-level `string idempotency_key` and
 * the call is IDEMPOTENT under it, single or batch; the marking service
 * must record and replay the first answer per organization, workload, relayed
 * person and method.
 * Absent or false means the RPC takes no key. See file header.
 *
 * @generated from extension: bool idempotency_key = 5102375;
 */
export const idempotency_key: GenExtension<MethodOptions, boolean> = /*@__PURE__*/
  extDesc(file_bones_v1_annotations, 21);

/**
 * Marks an RPC whose authorization kind is AUTHZ_KIND_PUBLIC (no
 * credential) as eligible for public SDK documentation. AUTHZ_KIND_PUBLIC
 * never implies it. Absent or false means not eligible through this option.
 * See file header.
 *
 * @generated from extension: bool docs_public = 5102382;
 */
export const docs_public: GenExtension<MethodOptions, boolean> = /*@__PURE__*/
  extDesc(file_bones_v1_annotations, 22);

/**
 * Declares this message a managed resource. See file header.
 *
 * @generated from extension: bones.v1.ResourceOption resource = 5102361;
 */
export const resource: GenExtension<MessageOptions, ResourceOption> = /*@__PURE__*/
  extDesc(file_bones_v1_annotations, 23);

/**
 * Declares this domain-event message a trigger of the product's automation
 * surface. Absent means no automation starts from it. See file header.
 *
 * @generated from extension: bones.v1.AutomationTrigger automation_trigger = 5102363;
 */
export const automation_trigger: GenExtension<MessageOptions, AutomationTrigger> = /*@__PURE__*/
  extDesc(file_bones_v1_annotations, 24);

/**
 * The fully-qualified name of the message this message is instantiated
 * from. Absent means the message is not an instance of another message. See
 * file header.
 *
 * @generated from extension: string instance_of = 5102369;
 */
export const instance_of: GenExtension<MessageOptions, string> = /*@__PURE__*/
  extDesc(file_bones_v1_annotations, 25);

/**
 * The attribute dimension this field carries, naming one declared in the
 * service's `attributes`. See file header.
 *
 * @generated from extension: string attr = 5102360;
 */
export const attr: GenExtension<FieldOptions, string> = /*@__PURE__*/
  extDesc(file_bones_v1_annotations, 26);

/**
 * How sensitive this field's data is. Absent reads as
 * DATA_CLASSIFICATION_UNSPECIFIED, the unclassified state. See file header.
 *
 * @generated from extension: bones.v1.DataClassification classification = 5102365;
 */
export const classification: GenExtension<FieldOptions, DataClassification> = /*@__PURE__*/
  extDesc(file_bones_v1_annotations, 27);

/**
 * What this field denotes, as one term of the curated vocabulary (schema.org
 * core plus the extensions the platform curates), written with its
 * `schema:` prefix: `schema:startDate`. See file header.
 *
 * @generated from extension: string meaning = 5102368;
 */
export const meaning: GenExtension<FieldOptions, string> = /*@__PURE__*/
  extDesc(file_bones_v1_annotations, 28);

/**
 * The fully-qualified field (`<package>.<Message>.<field>`) on the
 * `instance_of` message that proposes this field's default. The value stays
 * overridable; absent means the field has no proposed default. See file
 * header.
 *
 * @generated from extension: string defaulted_from = 5102370;
 */
export const defaulted_from: GenExtension<FieldOptions, string> = /*@__PURE__*/
  extDesc(file_bones_v1_annotations, 29);

/**
 * F1: The sibling string field holding the definition id that types this
 * bones.v1.TypedValue. Every TypedValue field names its definition this way.
 *
 * @generated from extension: string typed_by = 5102372;
 */
export const typed_by: GenExtension<FieldOptions, string> = /*@__PURE__*/
  extDesc(file_bones_v1_annotations, 30);

/**
 * The single child write of the same service that each child in this
 * field passes through when it is written with its parent. Absent means
 * the field is not a nested write. See file header.
 *
 * @generated from extension: string nested_write_of = 5102373;
 */
export const nested_write_of: GenExtension<FieldOptions, string> = /*@__PURE__*/
  extDesc(file_bones_v1_annotations, 31);

/**
 * The format this string field's value takes. Absent reads as
 * VALUE_FORMAT_UNSPECIFIED, no declared format. On a repeated field it
 * applies to each element.
 *
 * @generated from extension: bones.v1.ValueFormat format = 5102377;
 */
export const format: GenExtension<FieldOptions, ValueFormat> = /*@__PURE__*/
  extDesc(file_bones_v1_annotations, 32);

/**
 * What this string field's value refers to. Absent means the field refers
 * to nothing declared. On a repeated field it applies to each element.
 *
 * @generated from extension: bones.v1.FieldReference references = 5102378;
 */
export const references: GenExtension<FieldOptions, FieldReference> = /*@__PURE__*/
  extDesc(file_bones_v1_annotations, 33);

/**
 * The request-guard factory a guard package exports for this case of a
 * requirement oneof. A requirement message annotates every case of the oneof
 * or none. A string case hands its value to the factory; a bool case selects
 * the factory when true.
 *
 * @generated from extension: string guard_factory = 5102383;
 */
export const guard_factory: GenExtension<FieldOptions, string> = /*@__PURE__*/
  extDesc(file_bones_v1_annotations, 34);

/**
 * This request field names the resource a consumer permission is resolved
 * for. A top-level singular or repeated `string`. Exactly one per request of
 * a method declaring `authz.consumer_permission`; illegal elsewhere.
 *
 * @generated from extension: bool permission_key = 5102385;
 */
export const permission_key: GenExtension<FieldOptions, boolean> = /*@__PURE__*/
  extDesc(file_bones_v1_annotations, 35);

/**
 * A `debug_redact` field also marked with this is left out of printed output
 * altogether, no key and no placeholder, in generated TypeScript only.
 * Generated Rust `Debug` prints the field as `[REDACTED]`. It has no effect on
 * a field without `debug_redact`.
 *
 * @generated from extension: bool omit_from_print = 5102387;
 */
export const omit_from_print: GenExtension<FieldOptions, boolean> = /*@__PURE__*/
  extDesc(file_bones_v1_annotations, 36);

/**
 * This string field is user-facing text to translate. On a repeated field it
 * applies to each element. Absent or false means the field is not marked.
 *
 * @generated from extension: bool translatable = 5102388;
 */
export const translatable: GenExtension<FieldOptions, boolean> = /*@__PURE__*/
  extDesc(file_bones_v1_annotations, 37);

/**
 * What an agent acting under a person's delegation may receive of this
 * field, and may send in it. Absent means nothing is declared. See file
 * header.
 *
 * @generated from extension: bones.v1.AgentDisclosure agent_disclosure = 5102390;
 */
export const agent_disclosure: GenExtension<FieldOptions, AgentDisclosure> = /*@__PURE__*/
  extDesc(file_bones_v1_annotations, 38);

/**
 * This enum value is output-only: the service reports it, but no request
 * may set it. A consumer that builds or validates a request, such as a
 * Terraform provider's schema or a conformance sampler, leaves it out of
 * the values a caller may choose; one that decodes a response still accepts
 * it. Absent reads as false: the value is settable.
 *
 * @generated from extension: bool output_only = 5102379;
 */
export const output_only: GenExtension<EnumValueOptions, boolean> = /*@__PURE__*/
  extDesc(file_bones_v1_annotations, 39);

/**
 * The typed arguments of this error code's message, in the order the code's
 * owner declares them. Goes on the value of the companion error enum that
 * `bones.v1.errors` names, so the code and its arguments are one
 * declaration. The code's catalog strings may use exactly these
 * placeholders, each with a compatible kind, and the `error-catalog` check
 * refuses a string that does not. Absent reads as no arguments. A name is
 * unique within the value and follows the `ErrorArg` key grammar
 * `^[a-z][a-z0-9_]{0,63}$`.
 *
 * @generated from extension: repeated bones.v1.ErrorArgDeclaration error_args = 5102380;
 */
export const error_args: GenExtension<EnumValueOptions, ErrorArgDeclaration[]> = /*@__PURE__*/
  extDesc(file_bones_v1_annotations, 40);

