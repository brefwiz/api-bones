# SPDX-License-Identifier: MIT
@library @connect @rust-sdk-only
Feature: Ambient workload transport

  A Rust workload reaches another workload of the fleet with the identity the
  SPIFFE Workload API gives it. It presents its current SVID, trusts that
  SVID's bundle alone and admits the server by the caller's peer policy in
  place of a name of the URL host. Every call is made with the workload
  identity or refused: there is no other trust to fall back to.

  @state:happy
  Scenario: A peer the policy admits is reached with the caller's own SVID
    Given a Workload API issuing the SVID "spiffe://prod/svc/caller"
    And a fleet peer "origin" presenting "the identity spiffe://prod/svc/origin"
    And an ambient transport whose policy accepts "spiffe://prod/svc/origin"
    When the workload calls the fleet peer "origin"
    Then the ambient call succeeds
    And the fleet peer "origin" was presented the SVID "spiffe://prod/svc/caller"
    And the peer policy was told the caller is "spiffe://prod/svc/caller"

  @state:happy
  Scenario: A generated client reaches a fleet peer with the caller's own SVID
    Given a Workload API issuing the SVID "spiffe://prod/svc/caller"
    And a fleet peer "origin" presenting "the identity spiffe://prod/svc/origin"
    And an ambient transport whose policy accepts "spiffe://prod/svc/origin"
    When a generated client gets a widget from the fleet peer "origin"
    Then the ambient call succeeds
    And the fleet peer "origin" was presented the SVID "spiffe://prod/svc/caller"

  @state:error
  Scenario Outline: A peer the policy, the leaf rule or the bundle does not admit is refused
    Given a Workload API issuing the SVID "spiffe://prod/svc/caller"
    And a fleet peer "origin" presenting "<certificate>"
    And an ambient transport whose policy accepts "spiffe://prod/svc/origin"
    When the workload calls the fleet peer "origin"
    Then the ambient call is refused with "<code>"
    And the fleet peer "origin" received no request

    Examples:
      | certificate                           | code                  |
      | the identity spiffe://prod/svc/other  | PEER_IDENTITY_REFUSED |
      | two identities                        | PEER_IDENTITY_REFUSED |
      | a certificate authority as its leaf   | PEER_ANCHOR_REFUSED   |
      | a chain outside the workload's bundle | PEER_ANCHOR_REFUSED   |

  @state:happy
  Scenario: A rotated SVID is presented on the next connection
    Given a Workload API issuing the SVID "spiffe://prod/svc/caller"
    And a fleet peer "origin" presenting "the identity spiffe://prod/svc/origin"
    And an ambient transport whose policy accepts "spiffe://prod/svc/origin"
    When the workload calls the fleet peer "origin"
    And the Workload API rotates the SVID to "spiffe://prod/svc/caller-rotated"
    And the workload calls the fleet peer "origin" until it opens a new connection
    And the workload calls the fleet peer "origin"
    Then the ambient call succeeds
    And the fleet peer "origin" was presented the SVID "spiffe://prod/svc/caller-rotated"
    And the peer policy was told the caller is "spiffe://prod/svc/caller-rotated"

  @state:happy
  Scenario: A workload reads its own SPIFFE ID, which follows a rotation
    Given a Workload API issuing the SVID "spiffe://prod/svc/caller"
    And an ambient transport whose policy accepts "spiffe://prod/svc/origin"
    When the workload asks the transport for its own SPIFFE ID
    Then the transport names the workload "spiffe://prod/svc/caller"
    When the Workload API rotates the SVID to "spiffe://prod/svc/caller-rotated"
    Then the transport comes to name the workload "spiffe://prod/svc/caller-rotated"

  @state:happy
  Scenario: A transport over a TLS configuration names the workload of its current certificate
    Given a fleet transport whose client certificate names "spiffe://prod/svc/held"
    When the workload asks the transport for its own SPIFFE ID
    Then the transport names the workload "spiffe://prod/svc/held"
    When the client certificate is renewed to name "spiffe://prod/svc/held-renewed"
    And the workload asks the transport for its own SPIFFE ID
    Then the transport names the workload "spiffe://prod/svc/held-renewed"

  @state:happy
  Scenario: A presenting transport names the workload of its client identity
    Given a transport presenting a client identity that names "spiffe://prod/svc/presented"
    When the workload asks the transport for its own SPIFFE ID
    Then the transport names the workload "spiffe://prod/svc/presented"

  @state:happy
  Scenario: A call environment names the workload of the identity it presents
    Given a call environment presenting a client identity that names "spiffe://prod/svc/env"
    When the workload asks the call environment for its own SPIFFE ID
    Then the call environment names the workload "spiffe://prod/svc/env"

  @state:happy
  Scenario: Without a client identity no workload is named
    Given an anchored transport presenting no client identity
    When the workload asks the transport for its own SPIFFE ID
    Then the transport names no workload
    When the workload asks the call environment for its own SPIFFE ID
    Then the call environment names no workload

  @state:error
  Scenario: Without a Workload API the transport names no workload
    Given no Workload API
    And an ambient transport whose policy accepts "spiffe://prod/svc/origin"
    When the workload asks the transport for its own SPIFFE ID
    Then the ambient call is refused with "WORKLOAD_IDENTITY_UNAVAILABLE"

  @state:error
  Scenario: Without a Workload API nothing is dialed
    Given no Workload API
    And a fleet peer "origin" presenting "the identity spiffe://prod/svc/origin"
    And an ambient transport whose policy accepts "spiffe://prod/svc/origin"
    When the workload calls the fleet peer "origin"
    Then the ambient call is refused with "WORKLOAD_IDENTITY_UNAVAILABLE"
    And the fleet peer "origin" accepted 0 connections

  @state:error
  Scenario Outline: Only https to a workload of the fleet is dialed
    Given a Workload API issuing the SVID "spiffe://prod/svc/caller"
    And an ambient transport whose policy accepts "spiffe://prod/svc/origin"
    When the workload calls the URL "<url>"
    Then the ambient call is refused with "PEER_DESTINATION_REFUSED"

    Examples:
      | url                      |
      | http://origin/           |
      | https://127.0.0.1/       |
      | https://169.254.169.254/ |
      | https://example.com/     |
      | https://user@origin/     |

  @state:error
  Scenario: A request presenting a client identity of its own is refused
    Given a Workload API issuing the SVID "spiffe://prod/svc/caller"
    And a fleet peer "origin" presenting "the identity spiffe://prod/svc/origin"
    And an ambient transport whose policy accepts "spiffe://prod/svc/origin"
    When the workload calls the fleet peer "origin" presenting a client identity of its own
    Then the ambient call fails its precondition
    And the fleet peer "origin" accepted 0 connections

  @state:happy
  Scenario: A transport and its clones share connections that no other transport uses
    Given a Workload API issuing the SVID "spiffe://prod/svc/caller"
    And a fleet peer "origin" presenting "the identity spiffe://prod/svc/origin"
    And an ambient transport whose policy accepts "spiffe://prod/svc/origin"
    When the workload calls the fleet peer "origin"
    And a clone of the transport calls the fleet peer "origin"
    Then the ambient call succeeds
    And the fleet peer "origin" accepted 1 connections
    When another ambient transport calls the fleet peer "origin"
    Then the ambient call succeeds
    And the fleet peer "origin" accepted 2 connections

  @state:error
  Scenario: A chain signed with neither Ed25519 nor ECDSA P-256 is refused
    Given a workload bundle signed with ECDSA P-384
    Given a Workload API issuing the SVID "spiffe://prod/svc/caller"
    And a fleet peer "origin" presenting "the identity spiffe://prod/svc/origin"
    And an ambient transport whose policy accepts "spiffe://prod/svc/origin"
    When the workload calls the fleet peer "origin"
    Then the ambient call is refused with "PEER_ANCHOR_REFUSED"
    And the fleet peer "origin" received no request

  @state:happy
  Scenario: A call in flight completes on its connection after the SVID rotates
    Given a Workload API issuing the SVID "spiffe://prod/svc/caller"
    And a fleet peer "origin" presenting "the identity spiffe://prod/svc/origin"
    And an ambient transport whose policy accepts "spiffe://prod/svc/origin"
    When the workload starts a call the fleet peer "origin" holds
    And the Workload API rotates the SVID to "spiffe://prod/svc/caller-rotated"
    And the workload calls the fleet peer "origin" until it opens a new connection
    And the fleet peer "origin" answers the held call
    And the workload calls the fleet peer "origin"
    Then the held call succeeds
    And the ambient call succeeds
    And the fleet peer "origin" accepted 2 connections

  @state:happy
  Scenario: A replacement connection never resumes a TLS session
    Given a Workload API issuing the SVID "spiffe://prod/svc/caller"
    And a fleet peer "origin" presenting "the identity spiffe://prod/svc/origin"
    And an ambient transport whose policy accepts "spiffe://prod/svc/origin"
    And the fleet peer "origin" closes each connection after a call
    When the workload calls the fleet peer "origin"
    Then the ambient call succeeds
    And the fleet peer "origin" completed at least 2 full handshakes and no resumed one

  @state:error
  Scenario: A peer that never answers is given up on within the fleet connect bound
    Given a Workload API issuing the SVID "spiffe://prod/svc/caller"
    And a fleet peer "silent" that accepts connections and never answers
    And an ambient transport whose policy accepts "spiffe://prod/svc/origin"
    When the workload calls the fleet peer "silent"
    Then the ambient call fails to connect at the fleet connect bound

  @state:happy
  Scenario: A Workload API appearing after a refusal serves the next call
    Given no Workload API
    And a fleet peer "origin" presenting "the identity spiffe://prod/svc/origin"
    And an ambient transport whose policy accepts "spiffe://prod/svc/origin"
    When the workload calls the fleet peer "origin"
    Then the ambient call is refused with "WORKLOAD_IDENTITY_UNAVAILABLE"
    When a Workload API starts issuing the SVID "spiffe://prod/svc/caller"
    And the workload calls the fleet peer "origin"
    Then the ambient call succeeds

  @state:error
  Scenario: A request pinning its peers is refused
    Given a Workload API issuing the SVID "spiffe://prod/svc/caller"
    And a fleet peer "origin" presenting "the identity spiffe://prod/svc/origin"
    And an ambient transport whose policy accepts "spiffe://prod/svc/origin"
    When the workload calls the fleet peer "origin" pinning the peer "spiffe://prod/svc/origin"
    Then the ambient call is refused with "PEER_SET_UNANCHORED"
    And the fleet peer "origin" accepted 0 connections

  @state:error
  Scenario: An identity the Workload API stopped renewing opens no connection
    Given a Workload API issuing the SVID "spiffe://prod/svc/caller" for 6 seconds
    And a fleet peer "origin" presenting "the identity spiffe://prod/svc/origin"
    And a fleet peer "ledger" presenting "the identity spiffe://prod/svc/origin"
    And an ambient transport whose policy accepts "spiffe://prod/svc/origin"
    When the workload calls the fleet peer "origin"
    Then the ambient call succeeds
    When the Workload API delivers nothing for 5 seconds
    And the workload calls the fleet peer "ledger"
    Then the ambient call is refused with "WORKLOAD_IDENTITY_UNAVAILABLE"
    And the fleet peer "ledger" accepted 0 connections

  @state:error
  Scenario: An expired SVID names no workload and opens no connection
    Given a Workload API issuing an expired SVID "spiffe://prod/svc/caller"
    And a fleet peer "origin" presenting "the identity spiffe://prod/svc/origin"
    And an ambient transport whose policy accepts "spiffe://prod/svc/origin"
    When the workload asks the transport for its own SPIFFE ID
    Then the ambient call is refused with "WORKLOAD_IDENTITY_UNAVAILABLE"
    When the workload calls the fleet peer "origin"
    Then the ambient call is refused with "WORKLOAD_IDENTITY_UNAVAILABLE"
    And the fleet peer "origin" accepted 0 connections

  @state:happy
  Scenario: A workload bundle of many roots admits the peer one of them issued
    Given a workload bundle holding 83 roots
    And a Workload API issuing the SVID "spiffe://prod/svc/caller"
    And a fleet peer "origin" presenting "the identity spiffe://prod/svc/origin"
    And an ambient transport whose policy accepts "spiffe://prod/svc/origin"
    When the workload calls the fleet peer "origin"
    Then the ambient call succeeds
    And the fleet peer "origin" was presented the SVID "spiffe://prod/svc/caller"

  @state:error
  Scenario: A workload bundle of more roots than the bound opens no connection
    Given a workload bundle holding 1025 roots
    And a Workload API issuing the SVID "spiffe://prod/svc/caller"
    And a fleet peer "origin" presenting "the identity spiffe://prod/svc/origin"
    And an ambient transport whose policy accepts "spiffe://prod/svc/origin"
    When the workload calls the fleet peer "origin"
    Then the ambient call is refused with "UNUSABLE_ANCHOR"
    And the fleet peer "origin" accepted 0 connections
