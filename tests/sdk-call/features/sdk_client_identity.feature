# SPDX-License-Identifier: MIT
@library @sdk-call
Feature: A session outside a browser calls with a certificate of its own

  A host that is no browser gives its session a client certificate and the
  closed set of authorities it trusts a server under. The certificate is the
  caller's whole identity: no credential header travels beside it.

  Background:
    Given the authorities "servers", "callers" and "strangers"
    And the server "vault" of "servers" requires a client certificate of "callers"

  @state:happy
  Scenario: A server requiring a client certificate answers a session presenting one
    Given the caller "ada" holds a certificate of "callers" and trusts "servers"
    When "ada" asks "vault" who they are through the SDK
    Then "ada" is answered by "vault"
    And the server "vault" saw the certificate of "ada" on its last request
    And the server "vault" saw no authorization or cookie header

  @state:error
  Scenario: A server outside the trusted authorities is refused before it is asked
    Given the caller "ada" holds a certificate of "callers" and trusts "strangers"
    When "ada" asks "vault" who they are through the SDK
    Then "ada" is refused with "PEER_ANCHOR_REFUSED"
    And the server "vault" saw 0 requests
    And the server "vault" accepted 1 connection

  @state:happy
  Scenario: A session naming the SPIFFE ID of the server is answered
    Given the server "ledger" of "servers" identified as "spiffe://example.test/svc/ledger" requires a client certificate of "callers"
    And the caller "ada" holds a certificate of "callers", trusts "servers" and expects "spiffe://example.test/svc/ledger"
    When "ada" asks "ledger" who they are through the SDK
    Then "ada" is answered by "ledger"

  @state:error
  Scenario: A server of another SPIFFE ID than the one named is refused
    Given the server "ledger" of "servers" identified as "spiffe://example.test/svc/ledger" requires a client certificate of "callers"
    And the caller "ada" holds a certificate of "callers", trusts "servers" and expects "spiffe://example.test/svc/other"
    When "ada" asks "ledger" who they are through the SDK
    Then "ada" is refused with "PEER_IDENTITY_REFUSED"
    And the server "ledger" saw 0 requests

  @state:happy
  Scenario: A server presenting any one of the SPIFFE IDs named is answered
    Given the server "ledger" of "servers" identified as "spiffe://example.test/svc/ledger-b" requires a client certificate of "callers"
    And the caller "ada" holds a certificate of "callers", trusts "servers" and expects "spiffe://example.test/svc/ledger-a" or "spiffe://example.test/svc/ledger-b"
    When "ada" asks "ledger" who they are through the SDK
    Then "ada" is answered by "ledger"

  @state:error
  Scenario: A server presenting none of the SPIFFE IDs named is refused
    Given the server "ledger" of "servers" identified as "spiffe://example.test/svc/ledger-c" requires a client certificate of "callers"
    And the caller "ada" holds a certificate of "callers", trusts "servers" and expects "spiffe://example.test/svc/ledger-a" or "spiffe://example.test/svc/ledger-b"
    When "ada" asks "ledger" who they are through the SDK
    Then "ada" is refused with "PEER_IDENTITY_REFUSED"
    And the server "ledger" saw 0 requests

  @state:happy
  Scenario: A session naming an empty set of SPIFFE IDs is answered by server name
    Given the caller "ada" holds a certificate of "callers", trusts "servers" and expects an empty set of SPIFFE IDs
    When "ada" asks "vault" who they are through the SDK
    Then "ada" is answered by "vault"

  @state:error
  Scenario: A key that is not the certificate's is refused without quoting it
    Given the caller "ada" holds a certificate of "callers" with the key of another and trusts "servers"
    When "ada" asks "vault" who they are through the SDK
    Then "ada" is refused as invalid_argument
    And the refusal given to "ada" quotes no PEM text
    And the server "vault" saw 0 requests

  @state:error
  Scenario: A certificate with no authority to trust the server under is refused
    Given the caller "ada" holds a certificate of "callers" and trusts no authority
    When "ada" asks "vault" who they are through the SDK
    Then "ada" is refused with "UNUSABLE_ANCHOR"
    And the refusal given to "ada" quotes no PEM text
    And the server "vault" saw 0 requests

  @state:error
  Scenario: A certificate is never presented over plain HTTP
    Given the caller "ada" holds a certificate of "callers" and trusts "servers"
    When "ada" asks "vault" over plain HTTP who they are through the SDK
    Then "ada" is refused with "INSECURE_ANCHORED_PEER"
    And the server "vault" saw 0 requests

  @state:happy
  Scenario: A new certificate is a new session and the server sees it on the next call
    Given the caller "ada" holds a certificate of "callers" and trusts "servers"
    When "ada" asks "vault" who they are through the SDK
    And "ada" opens a new session with a new certificate of "callers"
    And "ada" asks "vault" who they are through the SDK
    Then "ada" is answered by "vault"
    And the server "vault" saw the certificate of "ada" on its last request
    And the server "vault" saw 2 different certificates
