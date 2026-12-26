# SPDX-License-Identifier: MIT
@library @connect @rust-sdk-only
Feature: Connect call-failure reach

  A client that replays a failed call can run it twice, so a failure is
  classified by how far the call got, and only a call proven never to have
  reached the server may be replayed. Anything ambiguous is unanswered and is
  not replayed. The TypeScript package has no fleet transport to classify
  from, so this surface is Rust alone.

  Scenario: A dial failure is unreached and replayable
    Given a peer that refuses connections
    When the workload classifies the failure of a fleet call to it
    Then the failure reach is "unreached"
    And the failure is replayable

  Scenario: A reset after the request was sent is unanswered and not replayable
    Given a peer that resets the connection once it has the request
    When the workload classifies the failure of a fleet call to it
    Then the failure reach is "unanswered"
    And the failure is not replayable

  Scenario: A server error is answered and not replayable
    Given a peer that answers every call with an error
    When the workload classifies the failure of a fleet call to it
    Then the failure reach is "answered"
    And the failure is not replayable

  Scenario: A refused TCP connect is replayed once
    Given a peer that refuses connections
    When the workload makes a fleet call to it through the SDK transport
    Then the transport replays the call once
    And the failure reach is "unreached"

  Scenario: A timed-out TCP connect is replayed once
    Given a peer whose TCP connect times out
    When the workload makes a fleet call to it through the SDK transport
    Then the transport replays the call once
    And the failure reach is "unreached"

  Scenario: A TLS peer the workload does not trust is not replayed
    Given a peer presenting a certificate the workload does not trust
    When the workload makes a fleet call to it through the SDK transport
    Then the transport does not replay the call
    And the peer was dialed once
    And the failure reach is "unreached"
