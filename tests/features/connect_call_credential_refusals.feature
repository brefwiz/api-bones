# SPDX-License-Identifier: MIT
@library @connect @rust-sdk-only
Feature: A refusal the credential source does not claim is the call's own

  A server's unauthenticated answer does not always name the credential the
  call carried, and the source says which refusals do. One it does not claim
  reaches the caller as it came: one send, nothing renewed, the host is not
  told its session ended and the pages cached for the caller stay. TypeScript
  is not part of this contract: its credential host answers no such question.

  Scenario: A unary call refused for something else is sent once
    Given a server that refuses a call as unauthenticated saying "wrong password"
    And a caller whose credential source claims no refusal and whose cache holds a list
    When the caller makes a unary call
    Then the call fails with the server's refusal "wrong password"
    And the server was sent the refused call 1 time
    And the credential source was asked to renew 0 times
    And the host was not told the session ended
    And the caller's cached list is still held

  Scenario: A stream refused at its open for something else is opened once
    Given a server that refuses a call as unauthenticated saying "wrong password"
    And a caller whose credential source claims no refusal and whose cache holds a list
    When the caller opens a stream and reads it
    Then the call fails with the server's refusal "wrong password"
    And the server was sent the refused call 1 time
    And the credential source was asked to renew 0 times
    And the host was not told the session ended
    And the caller's cached list is still held

  Scenario: A list page refused for something else keeps the cached list
    Given a server that refuses a call as unauthenticated saying "wrong password"
    And a caller whose credential source claims no refusal and whose cache holds a list
    When the caller lists again
    Then the call fails with the server's refusal "wrong password"
    And the server was sent the refused call 1 time
    And the credential source was asked to renew 0 times
    And the host was not told the session ended
    And the caller's cached list is still held
