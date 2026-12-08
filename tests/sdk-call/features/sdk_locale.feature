# SPDX-License-Identifier: MIT
@library @sdk-call @locale
Feature: Clients send the language their session names

  A session names the locale its viewer picked, and every client opened over it
  names it in Accept-Language, so what the server writes for that viewer matches
  what the page shows. With no locale named the SDK sets no language.

  Background:
    Given the widgets server has the widget "w1" named "Anvil"
    And the numbers server has the pages "1,2|3"
    And the SDK caller is "ada" of organization "acme"

  @state:happy
  Scenario Outline: A client names the locale its session names
    Given the session names the locale "<named>"
    When the caller gets the widget "w1" through the SDK
    Then the response is the widget "w1" named "Anvil"
    And the last request the server saw asked for the language "<asked>"

    Examples:
      | named | asked |
      | fr    | fr    |
      | pt_BR | pt-BR |

  @state:happy
  Scenario: A changed locale applies to the next call
    Given the session names the locale "fr"
    And the caller got the widget "w1" once
    And the viewer has switched to the locale "de"
    When the caller gets the widget "w1" through the SDK
    Then the response is the widget "w1" named "Anvil"
    And the last request the server saw asked for the language "de"

  @state:happy
  Scenario: With no locale named the call sets no language
    When the caller gets the widget "w1" through the SDK
    Then the response is the widget "w1" named "Anvil"
    And the last request the server saw set no language

  @state:happy
  Scenario: A client opened over a session naming its own language asks for it while a client over the page's session keeps the page's
    Given the session names the locale "fr"
    And a client over a session naming the locale "it" got the widget "w1"
    When the caller gets the widget "w1" through the SDK
    Then the response is the widget "w1" named "Anvil"
    And the requests the server saw asked for the languages "it,fr"

  @state:happy
  Scenario: A public read carries the session's locale to the public lane without credentials
    Given the session names the locale "fr"
    And the caller is anonymous
    When the caller gets a widget from the public lane
    Then the response is the widget "w1" named "Anvil"
    And the public lane was asked for the language "fr" without credentials

  @state:happy
  Scenario: A session that stops naming a locale no longer sends one
    Given the session names the locale "fr"
    And the caller got the widget "w1" once
    And the session has stopped naming a locale
    When the caller gets the widget "w1" through the SDK
    Then the response is the widget "w1" named "Anvil"
    And the last request the server saw set no language

  @state:edge
  Scenario: A malformed locale tag is not sent
    Given the session names the locale "fr, en;q=0.5"
    When the caller gets the widget "w1" through the SDK
    Then the response is the widget "w1" named "Anvil"
    And the last request the server saw set no language

  @state:happy
  Scenario: Another service's client opened over the same session names its locale
    Given the session names the locale "es"
    And the caller got the widget "w1" once
    When the caller reads the first page of the numbers list through the SDK
    Then the first page holds the numbers "1,2"
    And the last request the server saw asked for the language "es"

  @state:happy
  Scenario: A list cached in one language is not replayed in another
    Given the session names the locale "en"
    And the revision cache holds the numbers list
    And the viewer has switched to the locale "fr"
    And the caller has opened a list of the numbers through the SDK
    When the caller reads the next page of the list
    Then no page the caller received came from the revision cache
    And the last request the server saw asked for the language "fr"

  @state:happy
  Scenario: Another service's client over the same session keeps its cached lists per language
    Given the session names the locale "es"
    And the caller got the widget "w1" once
    And the revision cache holds the numbers list
    And the viewer has switched to the locale "it"
    And the caller has opened a list of the numbers through the SDK
    When the caller reads the next page of the list
    Then no page the caller received came from the revision cache
    And the last request the server saw asked for the language "it"

  @state:edge
  Scenario: A list walk keeps the language it started in
    Given the session names the locale "fr"
    And the caller has opened a list of the numbers without fetching ahead through the SDK
    And the caller has read the first page of the list
    And the viewer has switched to the locale "de"
    When the caller reads the next page of the list
    Then the caller received the pages "1,2|3"
    And the requests the server saw asked for the languages "fr,fr"
