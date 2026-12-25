# SPDX-License-Identifier: MIT
@library @connect
Feature: The calls of one client share a retry budget and an origin's pause

  Calls that keep failing draw on one budget, and once half of it is gone a
  later call is sent once and not retried. An origin that refuses a call for
  rate limiting holds the calls that follow to that origin until its wait is
  over, and no call to another origin. A throttle retry transport holds its
  calls the same way, as does every transport sharing its retry state.

  @state:error
  Scenario: A spent budget stops retries of later calls
    Given a server that answers every budgeted call unavailable
    And two earlier calls of one client spent its retry budget in 6 sends
    When the client makes a later budgeted call
    Then the later budgeted call fails as unavailable
    And the later budgeted call reached the server 1 time

  @state:happy
  Scenario: A throttle holds a later call to its origin
    Given an origin that refuses one call with a Retry-After of 2 seconds
    And a client whose first call to the refusing origin is waiting out that refusal
    When the client makes a later call to the refusing origin
    Then both calls succeed
    And the refusing origin was next called no sooner than 2000 ms after the refusal

  @state:happy
  Scenario: A throttle holds no call to another origin
    Given an origin that refuses one call with a Retry-After of 2 seconds
    And a second origin that refuses nothing
    And a client whose first call to the refusing origin is waiting out that refusal
    When the client makes a later call to the second origin
    Then both calls succeed
    And the second origin was called while the refusal's wait was running

  @state:happy
  Scenario: A throttle retry transport holds a later call to the refusing origin
    Given an origin that refuses one call with a Retry-After of 2 seconds
    And a throttle retry transport whose first call to the refusing origin is waiting out that refusal
    When a later call is made through the same throttle retry transport
    Then both calls succeed
    And the refusing origin was next called no sooner than 2000 ms after the refusal

  @state:happy
  Scenario: Throttle retry transports sharing a retry state share an origin's pause
    Given an origin that refuses one call with a Retry-After of 2 seconds
    And a throttle retry transport whose first call to the refusing origin is waiting out that refusal
    When a later call is made through a second throttle retry transport sharing its retry state
    Then both calls succeed
    And the refusing origin was next called no sooner than 2000 ms after the refusal
