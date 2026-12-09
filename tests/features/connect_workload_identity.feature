# SPDX-License-Identifier: MIT
@library @connect @ts-sdk-only
Feature: Connect workload identity

  Workload identity reads the local Workload API socket and validates X.509
  certificates with Node's crypto, so it ships from the Node entry beside the
  Node transport, never from the runtime-agnostic entry browser code imports.

  Scenario Outline: A mesh workload's trust domain comes from its SPIFFE ID
    Given a workload whose SVID names "<spiffe_id>"
    Then its trust domain is "<trust_domain>"

    Examples:
      | spiffe_id                          | trust_domain  |
      | spiffe://example.org/ns/web/sa/api | example.org   |
      | spiffe://mesh.internal/workload    | mesh.internal |
      | https://example.org/ns/web         | none          |

  # No trust domain means no peer allow-list to derive. The transport refuses
  # rather than falling back to an anonymous identity.
  Scenario: An SVID with no usable trust domain is refused
    Given a workload whose SVID names "https://example.org/ns/web"
    Then deriving its TLS identity fails as "unusable_trust_domain"

  # A process outside the mesh has no Workload API to ask. The transport says
  # so after bounded attempts rather than starting without an identity.
  Scenario: A process with no Workload API has no in-fleet identity
    Given the workload's first SVID fetch window is 1 second
    And a process with no Workload API socket
    When it asks for its workload TLS identity
    Then asking fails as "workload_api_unavailable"

  # A named workload is reached at a derived address and pinned to a derived
  # identity: the caller's own, with only the trailing service swapped. The
  # organization segment is carried over, so a peer is never resolved across
  # organizations.
  Scenario Outline: A named workload is reached in the caller's own organization
    Given a workload whose SVID names "<own_id>"
    When it reaches the workload "<service>"
    Then the peer address is "<url>"
    And the peer identity is "<peer_id>"

    Examples:
      | own_id                              | service | url                  | peer_id                                 |
      | spiffe://prod.example/o/acme/svc/bff | ledger  | https://ledger:8080  | spiffe://prod.example/o/acme/svc/ledger |
      | spiffe://prod.example/svc/bff        | ledger  | https://ledger:8080  | spiffe://prod.example/svc/ledger        |

  # The name is interpolated into both an address and an identity, so anything
  # that is not a single DNS label is refused outright.
  Scenario Outline: A workload name that is not a DNS label is refused
    Given a workload whose SVID names "spiffe://prod.example/o/acme/svc/bff"
    When it tries to reach the workload "<service>"
    Then reaching the peer fails as "invalid_workload_name"

    Examples:
      | service    |
      | Ledger     |
      | led/ger    |
      | ledger:80  |
      | -ledger    |

  Scenario: An identity with no service to replace yields no peer
    Given a workload whose SVID names "spiffe://prod.example/o/acme"
    When it tries to reach the workload "ledger"
    Then reaching the peer fails as "unusable_peer_identity"

  # Which server leaf paths are admitted belongs to the product that knows its
  # own issuance topology, so the caller supplies the rule and the package has
  # no default. An in-fleet transport with no rule is refused rather than
  # started with an implicit one.
  Scenario: An in-fleet transport needs the caller's peer path rule
    Given a workload whose SVID names "spiffe://prod.example/o/acme/svc/bff"
    When it configures an in-fleet https transport without a peer path rule
    Then configuring fails because the peer path rule is missing

  # The rule is not decoration: it decides the handshake. A peer the caller's
  # rule refuses is refused even though its leaf chains to the trust bundle,
  # and one it admits completes.
  Scenario: An in-fleet transport refuses a peer its path rule refuses
    Given a workload whose SVID names "spiffe://prod.example/o/acme/svc/bff"
    And a server in its trust domain presenting an SVID for "spiffe://prod.example/o/acme/svc/ledger"
    When it calls that server over an in-fleet transport whose peer path rule refuses every path
    Then the call is refused by the peer path rule

  Scenario: An in-fleet transport admits a peer its path rule admits
    Given a workload whose SVID names "spiffe://prod.example/o/acme/svc/bff"
    And a server in its trust domain presenting an SVID for "spiffe://prod.example/o/acme/svc/ledger"
    When it calls that server over an in-fleet transport whose peer path rule admits every path
    Then the call completes

  # The Node transport owns the connections it opens, so the caller that is
  # done with it can release them and let the process exit. Closing twice is
  # harmless.
  Scenario: A Node transport releases its connections when closed
    Given a Node transport that has served a call over HTTP 1.1
    When the transport is closed twice
    Then every connection it opened is destroyed

  # A peer that serves gRPC-Web only is reached by opting in: the caller names
  # the protocol, and the same call then goes out as gRPC-Web on either HTTP
  # version. Naming nothing keeps the Connect protocol.
  Scenario Outline: A Node transport speaks the protocol the caller selects
    Given a peer that records the content type of the call it receives over HTTP <version>
    When a Node transport that speaks <protocol> calls it
    Then the peer received content type "<content_type>"

    Examples:
      | version | protocol | content_type              |
      | 1.1     | gRPC-Web | application/grpc-web+proto |
      | 2       | gRPC-Web | application/grpc-web+proto |
      | 1.1     | Connect  | application/proto          |
      | 2       | Connect  | application/proto          |
