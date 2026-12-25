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

  # A host holding no client certificate has no identity in the fleet. The
  # refusal is the Rust transport's, for the same hosts and with the same codes.
  Scenario Outline: A call to the fleet with no client certificate is refused before it is sent
    When a Node transport holding no client certificate calls "<base_url>"
    Then the call is refused "<code>" before it is sent

    Examples:
      | base_url                              | code                          |
      | https://ledger:8080                   | WORKLOAD_IDENTITY_UNAVAILABLE |
      | https://ledger.prod.svc:8080          | WORKLOAD_IDENTITY_UNAVAILABLE |
      | https://ledger.prod.svc.cluster.local | WORKLOAD_IDENTITY_UNAVAILABLE |
      | http://ledger.prod.svc:8080           | INSECURE_IN_FLEET             |

  Scenario: A workload in the fleet is reached with a client certificate
    Given a server in the fleet at "ledger.prod.svc"
    When a Node transport holding a client certificate calls it
    Then the call completes
    And the server saw the client certificate

  Scenario: An in-fleet transport with no Workload API has no workload identity
    Given the workload's first SVID fetch window is 1 second
    And a process with no Workload API socket
    When it configures an in-fleet https transport with a peer path rule
    Then configuring fails with the code "WORKLOAD_IDENTITY_UNAVAILABLE"

  Scenario: A public host is reached over server-only TLS
    Given a server at the public name "api.example.com"
    When a Node transport holding only its CA calls it
    Then the call completes
    And the server saw no client certificate

  # A pin names the one peer it reaches, so it stands without a certificate.
  Scenario: A pinned peer in the fleet is reached with no client certificate
    Given a server in the fleet at "signer.prod.svc" presenting an SVID for "spiffe://prod.example/svc/signer"
    When a Node transport pinned to that peer calls it
    Then the call completes
    And the server saw no client certificate

  # The Node transport owns the connections it opens, so the caller that is
  # done with it can release them and let the process exit. Closing twice is
  # harmless.
  Scenario: A Node transport releases its connections when closed
    Given a Node transport that has served a call over HTTP 1.1
    When the transport is closed twice
    Then every connection it opened is destroyed
