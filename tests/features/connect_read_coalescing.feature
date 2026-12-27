# SPDX-License-Identifier: MIT
@library @connect
Feature: Identical reads already on the wire are sent once

  A caller often asks for the same thing from several places at once. When a
  call to a method the contract declares free of side effects is identical to
  one still on the wire -- same method, same request, same caller headers and
  timeout, same caller -- it waits for that call's answer instead of sending
  its own request. Each caller gets its own copy of the answer or the error. A
  caller that gives up leaves alone; the request is cancelled only when every
  caller has given up. Nothing is kept once the answer arrives, and a write, a
  call made as someone else, or a call whose caller is unknown is always sent
  on its own.

  A read on the wire may have been answered before a change. Once a write has
  finished, or the caller says the reads on the wire are retired, a later read
  is sent on its own; whoever was already waiting still gets the earlier answer.

  Scenario: A read made after the reads on the wire were retired is sent again
    Given a client whose server holds its answers
    And the caller has a read of the widget "w1" on the wire
    And the reads on the wire were retired
    When the caller reads the widget "w1" again
    Then the server was sent 2 requests
    And the read got the answer
    And once the server answers, the first read gets the answer

  Scenario: A read made after a write finished is sent again
    Given a client whose server holds its answers
    And the caller has a read of the widget "w1" on the wire
    And the caller has written the widget "w1" and got the answer
    When the caller reads the widget "w1" again
    Then the server was sent 3 requests
    And the read got the answer
    And once the server answers, the first read gets the answer

  @state:error
  Scenario: A read made after a write was refused is sent again
    Given a client whose server holds its answers
    And the caller has a read of the widget "w1" on the wire
    And the caller has written the widget "w1" and been refused
    When the caller reads the widget "w1" again
    Then the server was sent 3 requests
    And the read got the answer
    And once the server answers, the first read gets the answer

  @state:error
  Scenario: A read made after a write was abandoned is sent again
    Given a client whose server holds its answers
    And the caller has a read of the widget "w1" on the wire
    And the caller has given up on a write of the widget "w1"
    When the caller reads the widget "w1" again
    Then the server was sent 3 requests
    And the read got the answer
    And once the server answers, the first read gets the answer

  Scenario: Two identical reads on the wire together are sent once
    Given a client whose server holds its answers
    And the caller has a read of the widget "w1" on the wire
    When the caller reads the widget "w1" again
    Then the server was sent 1 request
    And both reads got the answer, each its own copy

  Scenario: A read made after the answer arrived is sent again
    Given a client whose server holds its answers
    And the caller has read the widget "w1" and got the answer
    When the caller reads the widget "w1" again
    Then the server was sent 2 requests
    And the read got the answer

  Scenario: Identical writes are each sent
    Given a client whose server holds its answers
    And the caller has a write of the widget "w1" on the wire
    When the caller writes the widget "w1" again
    Then the server was sent 2 requests
    And the write got the answer

  Scenario: Reads made as different people are each sent
    Given a client whose server holds its answers
    And "ada" has a read of the widget "w1" on the wire
    When "grace" reads the widget "w1"
    Then the server was sent 2 requests
    And the read got the answer

  Scenario: Reads made with no known caller are each sent
    Given a client that knows no caller, whose server holds its answers
    And the caller has a read of the widget "w1" on the wire
    When the caller reads the widget "w1" again
    Then the server was sent 2 requests
    And the read got the answer

  Scenario: Identical reads that fail each get the error
    Given a client whose server holds its answers
    And the server will refuse the widget "w9" as not found
    And the caller has a read of the widget "w9" on the wire
    When the caller reads the widget "w9" again
    Then the server was sent 1 request
    And both reads failed as not found, each with its own copy of the error

  @state:error
  Scenario: Identical reads refused for rate limiting each get the rate limit
    Given a client whose server holds its answers
    And the server will refuse the widget "w9" as rate limited for 6 seconds
    And the caller has a read of the widget "w9" on the wire
    When the caller reads the widget "w9" again
    Then the server was sent 1 request
    And both reads failed as rate limited for 6000 ms, each with its own copy of the error

  Scenario: One reader giving up leaves the other's read on the wire
    Given a client whose server holds its answers
    And the caller has a read of the widget "w1" on the wire
    When the caller reads the widget "w1" again and gives up before the answer
    Then that read was cancelled
    And the server was sent 1 request
    And once the server answers, the first read gets the answer

  Scenario: The request is cancelled once every reader gave up
    Given a client whose server holds its answers
    And the caller has a read of the widget "w1" on the wire
    When the caller reads the widget "w1" again and every reader gives up before the answer
    Then that read was cancelled
    And the first read was cancelled
    And the request the server was sent was cancelled
