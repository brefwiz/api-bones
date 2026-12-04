# SPDX-License-Identifier: MIT
@library @sdk-call
Feature: A stateful object is the credential of a session

  An export returns an object that answers for a caller. A session takes the
  object as its credential: the core asks it before each send, and asks it to
  renew when a server refuses what it answered.

  Background:
    Given the caller holds the credential object of "ada" in "acme"

  @state:happy
  Scenario: An object the core can ask for a credential authenticates a call
    Then the credential object speaks for "ada"
    When a session over the credential object asks who the caller is through the SDK
    Then the session over the credential object is answered
    And the server saw the requests of the credential object carry "ada" of "acme" at the renewals "0"

  @state:happy
  Scenario: A credential object asked to refresh renews before answering
    Given the server refuses the next session request of the credential object as unauthenticated
    When a session over the credential object asks who the caller is through the SDK
    Then the session over the credential object is answered
    And the server saw the requests of the credential object carry "ada" of "acme" at the renewals "0,1"

  @state:error
  Scenario: A credential object refused again after renewing leaves the call unauthenticated
    Given the server refuses the next session request of the credential object and its renewed replay as unauthenticated
    When a session over the credential object asks who the caller is through the SDK
    Then the session over the credential object is refused as unauthenticated
    And the server saw the requests of the credential object carry "ada" of "acme" at the renewals "0,1"
