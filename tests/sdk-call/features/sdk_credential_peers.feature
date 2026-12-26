# SPDX-License-Identifier: MIT
@library @sdk-call
Feature: A credential object names the peers it may be sent to

  A credential object declares the SPIFFE IDs one of which every server it is
  sent to must present. The session chooses the trust root; the set stands in
  place of the host name of the URL.

  Background:
    Given the peer authorities "servers" and "callers"

  @state:happy
  Scenario: A credential naming the server's SPIFFE ID is answered
    Given the peer session holds a certificate of "callers" and trusts "servers"
    And the peer server "vault" of "servers" identified as "spiffe://example.test/svc/vault"
    And the pinned credential of "ada" in "acme" names "spiffe://example.test/svc/vault"
    When a session over the pinned credential of "ada" asks "vault" who the caller is through the SDK
    Then the pinned session is answered by "vault"
    And the peer server "vault" saw 1 request
    And the peer server "vault" saw the bearer of "ada" in "acme" on its last request

  @state:error
  Scenario: A server of another SPIFFE ID than the credential names is refused
    Given the peer session holds a certificate of "callers" and trusts "servers"
    And the peer server "vault" of "servers" identified as "spiffe://example.test/svc/vault"
    And the pinned credential of "ada" in "acme" names "spiffe://example.test/svc/other"
    When a session over the pinned credential of "ada" asks "vault" who the caller is through the SDK
    Then the pinned session is refused with "PEER_IDENTITY_REFUSED"
    And the peer server "vault" saw 0 requests
    And the peer server "vault" accepted 1 connection

  @state:error
  Scenario: A server named by the URL host but by no SPIFFE ID of the credential is refused
    Given the peer session holds a certificate of "callers" and trusts "servers"
    And the peer server "vault" of "servers" named by its address alone
    And the pinned credential of "ada" in "acme" names "spiffe://example.test/svc/vault"
    When a session over the pinned credential of "ada" asks "vault" who the caller is through the SDK
    Then the pinned session is refused with "PEER_IDENTITY_REFUSED"
    And the peer server "vault" saw 0 requests
    And the peer server "vault" accepted 1 connection

  @state:error
  Scenario: A credential naming an empty set is refused, never verified by host name
    Given the peer session holds a certificate of "callers" and trusts "servers"
    And the peer server "vault" of "servers" identified as "spiffe://example.test/svc/vault"
    And the pinned credential of "ada" in "acme" names no SPIFFE ID
    When a session over the pinned credential of "ada" asks "vault" who the caller is through the SDK
    Then the pinned session is refused with "PEER_SET_EMPTY"
    And the peer server "vault" accepted 0 connections

  @state:error
  Scenario: A credential naming a malformed SPIFFE ID is refused
    Given the peer session holds a certificate of "callers" and trusts "servers"
    And the peer server "vault" of "servers" identified as "spiffe://example.test/svc/vault"
    And the pinned credential of "ada" in "acme" names "example.test/svc/vault"
    When a session over the pinned credential of "ada" asks "vault" who the caller is through the SDK
    Then the pinned session is refused with "PEER_SET_INVALID"
    And the peer server "vault" accepted 0 connections

  @state:error
  Scenario: A credential whose set disagrees with the client identity's is refused
    Given the peer session holds a certificate of "callers", trusts "servers" and expects "spiffe://example.test/svc/other"
    And the peer server "vault" of "servers" identified as "spiffe://example.test/svc/vault"
    And the pinned credential of "ada" in "acme" names "spiffe://example.test/svc/vault"
    When a session over the pinned credential of "ada" asks "vault" who the caller is through the SDK
    Then the pinned session is refused with "PEER_SET_CONFLICT"
    And the peer server "vault" accepted 0 connections

  @state:happy
  Scenario: A credential and client identity naming the same set are answered
    Given the peer session holds a certificate of "callers", trusts "servers" and expects "spiffe://example.test/svc/vault"
    And the peer server "vault" of "servers" identified as "spiffe://example.test/svc/vault"
    And the pinned credential of "ada" in "acme" names "spiffe://example.test/svc/vault"
    When a session over the pinned credential of "ada" asks "vault" who the caller is through the SDK
    Then the pinned session is answered by "vault"
    And the peer server "vault" saw 1 request

  @state:error
  Scenario: A credential naming peers in a session with no trust root is refused
    Given the peer session holds no certificate
    And the peer server "vault" of "servers" identified as "spiffe://example.test/svc/vault"
    And the pinned credential of "ada" in "acme" names "spiffe://example.test/svc/vault"
    When a session over the pinned credential of "ada" asks "vault" who the caller is through the SDK
    Then the pinned session is refused with "PEER_SET_UNANCHORED"
    And the peer server "vault" accepted 0 connections

  @state:error
  Scenario: A connection admitted for one credential's peer is not reused for a credential naming another
    Given the peer session holds a certificate of "callers" and trusts "servers"
    And the peer server "vault" of "servers" identified as "spiffe://example.test/svc/vault"
    And the pinned credential of "ada" in "acme" names "spiffe://example.test/svc/vault"
    And the pinned credential of "bob" in "acme" names "spiffe://example.test/svc/other"
    When a session over the pinned credential of "ada" asks "vault" who the caller is through the SDK
    Then the pinned session is answered by "vault"
    When a session over the pinned credential of "bob" asks "vault" who the caller is through the SDK
    Then the pinned session is refused with "PEER_IDENTITY_REFUSED"
    And the peer server "vault" accepted 2 connections
    And the peer server "vault" saw 1 request

  @state:error
  Scenario: A credential whose peers change after the session opened is refused at the next send
    Given the peer session holds a certificate of "callers" and trusts "servers"
    And the peer server "vault" of "servers" identified as "spiffe://example.test/svc/vault"
    And the pinned credential of "ada" in "acme" names "spiffe://example.test/svc/vault"
    When a session over the pinned credential of "ada" asks "vault" who the caller is through the SDK
    Then the pinned session is answered by "vault"
    When the pinned credential of "ada" is repinned to "spiffe://example.test/svc/other"
    And the session over the pinned credential of "ada" asks again through the SDK
    Then the pinned session is refused with "PEER_SET_CHANGED"
    And the peer server "vault" saw 1 request

  @state:happy
  Scenario: A credential relaying another beside its own sends both to the server it names
    Given the peer session holds a certificate of "callers" and trusts "servers"
    And the peer server "vault" of "servers" identified as "spiffe://example.test/svc/vault"
    And the pinned credential of "ada" in "acme" names "spiffe://example.test/svc/vault" and relays the credential of "grace"
    When a session over the pinned credential of "ada" asks "vault" who the caller is through the SDK
    Then the pinned session is answered by "vault"
    And the peer server "vault" saw 1 request
    And the peer server "vault" saw the bearer of "ada" in "acme" on its last request
    And the peer server "vault" saw the relayed credential of "grace" in "acme" on its last request

  @state:error
  Scenario: A credential relaying another beside no authorization of its own is refused
    Given the peer session holds a certificate of "callers" and trusts "servers"
    And the peer server "vault" of "servers" identified as "spiffe://example.test/svc/vault"
    And the pinned credential of "ada" in "acme" names "spiffe://example.test/svc/vault" and relays the credential of "grace" with no authorization of its own
    When a session over the pinned credential of "ada" asks "vault" who the caller is through the SDK
    Then the pinned session is refused with "PRECONDITION_FAILED"
    And the peer server "vault" saw 0 requests
