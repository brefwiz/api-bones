# SPDX-License-Identifier: MIT
@library @sdk-call
Feature: The TypeScript package loads each non-English error catalog lazily

  The generated TypeScript package ships one chunk per locale and per emitter.
  English renders with nothing loaded, any other platform locale renders only
  after `loadErrorCatalog` imported its chunks, and a locale that is not loaded
  is refused, never answered in English. Each scenario uses a fresh module
  instance of the package.

  Background:
    Given the caller is anonymous

  @state:happy
  Scenario: English renders with no catalog loaded
    Given the widgets server refuses the widget "w1" as "WIDGET_LOCKED" with the holder "ada"
    When the caller gets the widget "w1" through the SDK
    Then the refusal renders in "en" as "Widget locked by ada" with the hint "Ask ada to release it."
    And no catalog chunk was imported

  @state:unhappy
  Scenario: A platform locale not loaded is refused, not rendered in English
    Given the widgets server refuses the widget "w1" as "WIDGET_LOCKED" with the holder "ada"
    When the caller gets the widget "w1" through the SDK
    Then rendering the refusal in "de" is refused with the rule "locale_not_loaded"

  @state:happy
  Scenario Outline: Loading a locale imports exactly that locale's chunks and renders it
    Given the widgets server refuses the widget "w1" as "WIDGET_LOCKED" with the holder "ada"
    And the caller has got the widget "w1" through the SDK
    When the caller loads the error catalog "<locale>"
    Then the catalog chunks imported are the "bones" and "api-bones-test-service" chunks of "<locale>" and nothing else
    And the refusal renders in "<locale>" as the catalog title of "WIDGET_LOCKED" with the holder "ada"

    Examples:
      | locale |
      | fr |
      | de |
      | es |
      | it |
      | pt-BR |
      | nl |
      | sv |
      | da |
      | fi |
      | nb |
      | pl |
      | cs |
      | sk |
      | sl |
      | hr |
      | hu |
      | ro |
      | bg |
      | el |
      | et |
      | lv |
      | lt |
      | tr |
      | ja |
      | ko |
      | zh-Hans |
      | he |
      | ar |

  @state:happy
  Scenario: Concurrent loads of one locale share one import
    Given the caller is loading the error catalog "de"
    When the caller loads the error catalog "de" while that load is pending
    Then each catalog chunk of "de" was imported once

  @state:happy
  Scenario: A locale tag loads its negotiated platform locale
    Given the widgets server refuses the widget "w1" as "WIDGET_LOCKED" with the holder "ada"
    And the caller has got the widget "w1" through the SDK
    When the caller loads the error catalog "fr-CA"
    Then the catalog chunks imported are the "bones" and "api-bones-test-service" chunks of "fr" and nothing else
    And the refusal renders in "fr-CA" as "Widget verrouillé par ada" with the hint "Demandez à ada de le libérer."
