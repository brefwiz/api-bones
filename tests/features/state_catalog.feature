# SPDX-License-Identifier: MIT
@library @i18n @rust-sdk-only
Feature: The canonical scenario states have a phrase in every platform locale

  A scenario state is `happy` or one of the sixteen Connect error codes, a
  closed set. Each has one developer-facing phrase per platform locale in the
  `@state` catalog, describing the situation the scenario puts the call in. A
  phrase is read for the exact locale asked: there is no fallback, so a locale
  without a catalog, a regional tag of a locale that has one, and a code
  outside the set all have no phrase, and a caller that wants English asks for
  `en`. The surface is Rust alone: the catalog ships in api-bones-i18n.

  @state:happy
  Scenario Outline: A state reads back its phrase in the locale asked
    Given the scenario state "<state>"
    When its phrase is read for the locale "<locale>"
    Then the phrase is "<phrase>"

    Examples:
      | state             | locale | phrase                                            |
      | happy             | en     | The request is valid and the call returns its result |
      | unauthenticated   | en     | The caller is not signed in                       |
      | permission_denied | en     | The caller is signed in but is not allowed to do this |
      | not_found         | en     | The requested resource does not exist             |

  @state:happy
  Scenario: The shipped catalogs give every state a phrase in every platform locale
    When the state catalog check runs over the shipped catalogs
    Then the state catalog check passes

  @state:error
  Scenario Outline: A locale without a catalog never answers with English
    Given the scenario state "not_found"
    When its phrase is read for the locale "<locale>"
    Then there is no phrase

    Examples:
      | locale |
      | fr-CA  |
      | de-AT  |
      | xx     |

  @state:error
  Scenario: A code outside the closed set has no phrase
    Given the scenario state "teapot"
    When its phrase is read for the locale "en"
    Then there is no phrase
