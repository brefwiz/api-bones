# SPDX-License-Identifier: MIT
@library @connect @ts-sdk-only @locale
Feature: Platform clients send the viewer's chosen language

  A page publishes the locale its viewer picked once, and every platform
  client names it in Accept-Language, so what the server writes for that
  viewer matches what the page shows. With no published locale the header is
  left to the browser.

  Scenario Outline: A platform client names the published locale
    Given a page that publishes the locale "<published>"
    When its platform client makes a call
    Then the call asks for the language "<asked>"

    Examples:
      | published | asked |
      | fr        | fr    |
      | pt_BR     | pt-BR |

  Scenario: A changed locale applies to the next call
    Given a page that publishes the locale "fr"
    And its platform client has made a call
    And the viewer has switched to the locale "de"
    When the same platform client makes another call
    Then the call asks for the language "de"

  Scenario: With no published locale the browser keeps its own language
    Given a page that publishes no locale
    When its platform client makes a call
    Then the call sets no language

  Scenario: A language the caller sets on a call is kept
    Given a page that publishes the locale "fr"
    When its platform client makes a call asking for the language "it"
    Then the call asks for the language "it"

  Scenario: A public read carries the published locale to the lane
    Given a page that publishes the locale "fr"
    When its platform client makes a public read
    Then the call asks for the language "fr"
    And the call reached the public lane without credentials

  Scenario: A withdrawn locale is no longer sent
    Given a page that publishes the locale "fr"
    And the page has withdrawn its locale
    When its platform client makes a call
    Then the call sets no language

  Scenario: A malformed locale tag is not sent
    Given a page that publishes the locale "fr, en;q=0.5"
    When its platform client makes a call
    Then the call sets no language

  Scenario: A client built another way names the published locale
    Given a page that publishes the locale "es"
    And a client built another way with the locale interceptor
    When that client makes a call
    Then the call asks for the language "es"

  Scenario: A list cached in one language is not replayed in another
    Given a page that publishes the locale "en"
    And its platform client has read a cached list
    And the viewer has switched to the locale "fr"
    When the same list is read again
    Then the list is answered in "fr" and not from the cache

  Scenario: A client built another way keeps its cached lists per language
    Given a page that publishes the locale "es"
    And a client built another way with the locale interceptor
    And that client has read a cached list
    And the viewer has switched to the locale "it"
    When the same list is read again
    Then the list is answered in "it" and not from the cache
