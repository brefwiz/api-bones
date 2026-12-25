# SPDX-License-Identifier: MIT
@library @connect @ts-sdk-only
Feature: Connect replays requests that never left the client

  A call is replayed only when its method is declared safe to replay, because
  a failure can reach the client after the server already acted. One class of
  failure is exempt: when the connection itself proves no byte of the request
  was ever sent -- the connection never opened, or the TLS handshake had not
  completed, or an HTTP/2 peer refused the stream or announced a shutdown
  below it -- no server saw the call, so it is replayed whatever the method declares. The replay stays within
  the same bounded number of retries as any other. Interceptor-pipeline
  concept, so this surface is TypeScript-only: Rust has no client interceptor
  pipeline, and a Rust caller owns its own replay decision.

  Scenario: A failure before the handshake is replayed for an undeclared method
    Given a method declared "UNSPECIFIED"
    And its connection fails 2 times before the TLS handshake completed
    When the call is sent through the retry interceptor
    Then the call succeeds on attempt 3

  Scenario Outline: A connection that never opened is replayed for an undeclared method
    Given a method declared "UNSPECIFIED"
    And its connection never opened 1 times with "<failure>"
    When the call is sent through the retry interceptor
    Then the call succeeds on attempt 2

    Examples:
      | failure                          |
      | connect ECONNREFUSED 10.0.0.1:443 |
      | getaddrinfo ENOTFOUND svc         |
      | getaddrinfo EAI_AGAIN svc         |
      | connect ETIMEDOUT 10.0.0.1:443    |
      | connect EHOSTUNREACH 10.0.0.1:443 |
      | connect ENETUNREACH 10.0.0.1:443  |

  Scenario: An HTTP/2 stream the peer refused is replayed for an undeclared method
    Given a method declared "UNSPECIFIED"
    And the peer refuses its stream 2 times with REFUSED_STREAM
    When the call is sent through the retry interceptor
    Then the call succeeds on attempt 3

  Scenario: An HTTP/2 stream above the GOAWAY last stream id is replayed for an undeclared method
    Given a method declared "UNSPECIFIED"
    And the peer shuts its session down 2 times below its stream
    When the call is sent through the retry interceptor
    Then the call succeeds on attempt 3

  Scenario: An HTTP/2 stream the peer already processed is not replayed for an undeclared method
    Given a method declared "UNSPECIFIED"
    And its stream fails 1 times after the peer processed it
    When the call is sent through the retry interceptor
    Then the call fails on attempt 1

  Scenario: A reset after the request was sent is not replayed for an undeclared method
    Given a method declared "UNSPECIFIED"
    And its connection fails 1 times after the request was sent
    When the call is sent through the retry interceptor
    Then the call fails on attempt 1

  Scenario: A write failure on an established connection since destroyed is not replayed for an undeclared method
    Given a TLS peer that has answered one call on a pooled connection
    And the next write on that connection fails with EPIPE and destroys it
    When the next call is sent over the Node transport for a method declared "UNSPECIFIED"
    Then the call fails with "write EPIPE"
    And the peer has received 1 request

  Scenario: A declared idempotent method keeps replaying any connection failure
    Given a method declared "IDEMPOTENT"
    And its connection fails 1 times after the request was sent
    When the call is sent through the retry interceptor
    Then the call succeeds on attempt 2

  Scenario: The retry budget still bounds replays of undelivered requests
    Given a method declared "UNSPECIFIED"
    And its connection fails 10 times before the TLS handshake completed
    When the call is sent through the retry interceptor
    Then the call fails on attempt 4

  Scenario: A reset before any response byte is replayed once for a read with no side effects
    Given a method declared "NO_SIDE_EFFECTS"
    And its connection is reset 1 times before any response byte
    When the call is sent through the retry interceptor
    Then the call succeeds on attempt 2

  Scenario: A second reset before any response byte is not replayed again
    Given a method declared "NO_SIDE_EFFECTS"
    And its connection is reset 2 times before any response byte
    When the call is sent through the retry interceptor
    Then the call fails on attempt 2

  Scenario Outline: A reset before any response byte is not replayed for a method that may have side effects
    Given a method declared "<idempotency>"
    And its connection is reset 1 times before any response byte
    When the call is sent through the retry interceptor
    Then the call fails on attempt 1

    Examples:
      | idempotency |
      | IDEMPOTENT  |
      | UNSPECIFIED |

  Scenario: A reset after the response began is not replayed for a read with no side effects
    Given a method declared "NO_SIDE_EFFECTS"
    And its connection is reset 1 times after the response began
    When the call is sent through the retry interceptor
    Then the call fails on attempt 1

  Scenario: Undelivered evidence from another bundled package copy permits replay
    Given a method declared "UNSPECIFIED"
    And its connection fails 1 times before the TLS handshake completed
    And another bundled package copy marks the undelivered failure
    When the call is sent through the retry interceptor
    Then the call succeeds on attempt 2
