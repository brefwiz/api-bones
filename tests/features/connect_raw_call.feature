# SPDX-License-Identifier: MIT
@library @connect @rust-sdk-only
Feature: Raw calls carry the caller's bytes

  The raw unary and stream entries name the RPC in an envelope and leave the
  message as the caller encoded it. A raw call has no budget unless the caller
  gives it one, and can be aborted. These entries ship in the Rust core and the
  web artifact built from it; the TypeScript packages export none, so
  TypeScript is not part of this contract.

  @state:happy
  Scenario: A unary call answers the server's message byte for byte
    Given a fetch server a raw client is bound to
    When the caller reads "as sent" through the raw unary entry
    Then the raw call answers the message "as sent"

  @state:happy
  Scenario: A stream delivers each message and ends
    Given a fetch server a raw client is bound to
    When the caller reads a raw stream of 3 ticks to its end
    Then the raw stream delivered 3 ticks in order
    And the raw stream ended cleanly

  @state:error
  Scenario: A timeout bounds a unary call
    Given a fetch server a raw client is bound to
    When the caller makes a 5000 ms raw unary call with a timeout of 100 ms
    Then the raw call fails with its budget elapsed

  @state:error
  Scenario: A timeout bounds a whole stream
    Given a fetch server a raw client is bound to
    When the caller reads a raw stream of 1000 ticks with a timeout of 200 ms
    Then the raw call fails with its budget elapsed

  @state:error
  Scenario: An abort cancels a call in flight
    Given a fetch server a raw client is bound to
    When the caller aborts a 5000 ms raw unary call after 100 ms
    Then the raw call fails as canceled

  @state:error
  Scenario: A header the caller may not state is refused
    Given a fetch server a raw client is bound to
    When the caller makes a raw unary call stating the header "authorization"
    Then the raw call is refused as an invalid argument
