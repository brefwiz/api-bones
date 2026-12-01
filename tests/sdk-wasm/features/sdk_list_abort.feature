# SPDX-License-Identifier: MIT
@library @sdk-call @ts-sdk-only
Feature: A list of the generated SDK ends when the caller aborts its signal

  A list call of the generated TypeScript SDK takes an abort signal as a call
  option. Aborting it ends the walk as cancelling the list does, except that
  the next read is refused as CANCELED once, never an empty end; a first page
  asked for after that is refused as CANCELED too, and every later read gives
  nothing. Rust decides each answer; the wrapper decides nothing. No other
  target takes a per-call abort signal: a Rust caller cancels or drops the
  list, and a Go caller's done context is its host's own cancellation, so this
  surface is TS alone.

  @state:error
  Scenario: A list whose signal is aborted between reads refuses the next read as CANCELED
    Given the numbers server has the pages "1,2|3,4|5"
    And the SDK caller is "ada" of organization "acme"
    And the caller has opened a list of the numbers with an abort signal without fetching ahead through the SDK
    And the caller has read the first page of the list
    And the caller has aborted the signal of the list
    When the caller reads the next page of the list
    Then the call is refused with the code "CANCELED"
    And the caller received the pages "1,2"
    And the server saw 1 request(s)

  @state:error
  Scenario: The first page of a list that has refused its abort is refused as CANCELED
    Given the numbers server has the pages "1,2|3,4|5"
    And the SDK caller is "ada" of organization "acme"
    And the caller has opened a list of the numbers with an abort signal without fetching ahead through the SDK
    And the caller has read the first page of the list
    And the caller has aborted the signal of the list
    And the read after the abort has been refused as CANCELED
    When the caller reads the first page of the opened list
    Then the call is refused with the code "CANCELED"
    And the server saw 1 request(s)

  @state:happy
  Scenario: A list that has refused its abort gives no page after that
    Given the numbers server has the pages "1,2|3,4|5"
    And the SDK caller is "ada" of organization "acme"
    And the caller has opened a list of the numbers with an abort signal without fetching ahead through the SDK
    And the caller has read the first page of the list
    And the caller has aborted the signal of the list
    And the read after the abort has been refused as CANCELED
    When the caller reads the next page of a new walk of the opened list
    Then the walk is over
    And the server saw 1 request(s)
