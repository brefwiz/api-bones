# SPDX-License-Identifier: MIT
@library @connect @ts-sdk-only
Feature: The browser transport shares identical reads already on the wire

  A page often asks for the same thing from several places at once. When a
  call to a method the contract declares free of side effects is identical to
  one still on the wire -- same method, same request, same caller headers and
  timeout, same caller -- it waits for that call's answer instead of sending
  its own request. Each caller gets its own copy of the answer. A caller that
  gives up leaves alone; the request is cancelled only when every caller has
  given up. Nothing is kept once the answer arrives, and a write or a call made
  as someone else is always sent on its own.

  Scenario: Two identical reads on the wire together are sent once
    Given a browser transport whose server holds its answers
    And the page has a read of the widget "w1" on the wire
    When the page reads the widget "w1" again
    Then the server was sent 1 request
    And both reads got the answer, each its own copy

  Scenario: A read made after the answer arrived is sent again
    Given a browser transport whose server holds its answers
    And the page has read the widget "w1" and got the answer
    When the page reads the widget "w1" again
    Then the server was sent 2 requests
    And the read got the answer

  Scenario: Identical writes are each sent
    Given a browser transport whose server holds its answers
    And the page has a write of the widget "w1" on the wire
    When the page writes the widget "w1" again
    Then the server was sent 2 requests
    And the write got the answer

  Scenario: Reads made as different people are each sent
    Given a browser transport whose server holds its answers
    And "ada" has a read of the widget "w1" on the wire
    When "grace" reads the widget "w1"
    Then the server was sent 2 requests
    And the read got the answer

  Scenario: One reader giving up leaves the other's read on the wire
    Given a browser transport whose server holds its answers
    And the page has a read of the widget "w1" on the wire
    When the page reads the widget "w1" again and gives up before the answer
    Then that read was cancelled
    And the server was sent 1 request
    And once the server answers, the first read gets the answer

  Scenario: The request is cancelled once every reader gave up
    Given a browser transport whose server holds its answers
    And the page has a read of the widget "w1" on the wire
    When the page reads the widget "w1" again and every reader gives up before the answer
    Then that read was cancelled
    And the first read was cancelled
    And the request the server was sent was cancelled
