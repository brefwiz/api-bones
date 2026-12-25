# SPDX-License-Identifier: MIT
@library @connect
Feature: A client given another identity starts with a full retry budget

  A client given other credentials or another cookie jar starts with a full
  budget and no pause. Only the Rust client takes either change.

  @state:error
  Scenario: A client taking other credentials starts with a full budget
    Given a server that answers every budgeted call unavailable
    And two earlier calls of one client spent its retry budget in 6 sends
    When the client, taking other credentials, makes a later budgeted call
    Then the later budgeted call fails as unavailable
    And the later budgeted call reached the server 3 times

  @state:happy
  Scenario: A client given a cookie jar is not held by an earlier pause
    Given an origin that refuses one call with a Retry-After of 2 seconds
    And a client whose first call to the refusing origin is waiting out that refusal
    When the client, given a cookie jar, makes a later call to the refusing origin
    Then both calls succeed
    And the refusing origin was next called while the refusal's wait was running
