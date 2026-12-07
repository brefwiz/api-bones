# SPDX-License-Identifier: MIT
@library @sdk-call
Feature: Collect every item of a list through the SDK

  A caller who wants a whole list asks for it once and receives every item of
  every page, in order.

  @state:happy
  Scenario: A list of several pages is collected whole
    Given the numbers server has the pages "1,2|3,4|5"
    And the SDK caller is "ada" of organization "acme"
    And the caller has opened a list of the numbers through the SDK
    When the caller collects every item of the opened list
    Then the collected numbers are "1,2,3,4,5"

  @state:error
  Scenario: A failed page fails the whole read, no partial list
    Given the numbers server has the pages "1,2|3,4|5"
    And the numbers server refuses the cursor of page 2 as expired
    And the SDK caller is "ada" of organization "acme"
    And the caller has opened a list of the numbers through the SDK
    When the caller collects every item of the opened list
    Then the collect is refused with a PageError of kind "cursor_expired" after 1 pages and 2 items and answers no number
