# SPDX-License-Identifier: MIT
@library @connect @rust-sdk-only
Feature: Connect reports each rate-limit repeat as a tracing event

  Each repeat of a rate-limited call is reported to the operator as a
  `connect.throttle_retry` tracing event stating the attempt, the server's
  retry-after, the wait taken and the refusal's request id. TypeScript reports
  its repeats through `onRetry` (connect_retry_observability.feature), so this
  contract is Rust alone.

  Scenario: A repeated call reports the wait it is about to take
    Given a throttled method declared "NO_SIDE_EFFECTS"
    And the refusal names the request id "req-7"
    And the server refuses it 1 times with Retry-After "1"
    When the throttled list call is sent
    Then the throttled call succeeds on attempt 2
    And 1 throttle retry event observed
    And throttle retry event 1 states attempt 1 and a retry-after of 1000 ms
    And throttle retry event 1 states a wait between 1000 and 1100 ms
    And throttle retry event 1 names the request id "req-7"

  Scenario: Every repeat of one call is reported in order, without a request id the server did not state
    Given a throttled method declared "UNSPECIFIED"
    And the server refuses it 2 times with Retry-After "0"
    When the throttled list call is sent
    Then the throttled call succeeds on attempt 3
    And 2 throttle retry events observed
    And throttle retry event 1 states attempt 1 and a retry-after of 0 ms
    And throttle retry event 2 states attempt 2 and a retry-after of 0 ms
    And throttle retry event 2 names no request id

  Scenario: A generated client over the transport reports its repeat the same way
    Given a throttled method declared "NO_SIDE_EFFECTS"
    And the refusal names the request id "req-9"
    And the server refuses it 1 times with Retry-After "0"
    When the throttled call is sent through a generated client straight over the throttle retry transport
    Then the throttled call succeeds on attempt 2
    And 1 throttle retry event observed
    And throttle retry event 1 states attempt 1 and a retry-after of 0 ms
    And throttle retry event 1 names the request id "req-9"

  Scenario: A call served on its first attempt reports no repeat
    Given a throttled method declared "NO_SIDE_EFFECTS"
    And the server refuses it 0 times with Retry-After "0"
    When the throttled list call is sent
    Then the throttled call succeeds on attempt 1
    And 0 throttle retry events observed

  Scenario: A refusal that names no wait reports no repeat
    Given a throttled method declared "UNSPECIFIED"
    And the server refuses it 1 times without Retry-After
    When the throttled list call is sent
    Then the throttled call is rejected as a plain refusal on attempt 1
    And 0 throttle retry events observed

  Scenario: A refusal still standing after the last repeat is not reported as another repeat
    Given a throttled method declared "IDEMPOTENT"
    And the server refuses it 9 times with Retry-After "0"
    When the throttled list call is sent
    Then the call ends with the refusal handed back
    And the throttled call is rejected as a rate limit after 0 ms on attempt 4
    And 3 throttle retry events observed
    And throttle retry event 3 states attempt 3 and a retry-after of 0 ms
