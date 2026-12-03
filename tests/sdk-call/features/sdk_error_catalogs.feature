# SPDX-License-Identifier: MIT
@library @sdk-call
Feature: A service refusal renders from the service's own error catalog

  A Layer 2 crate names its service error catalogs once. The Rust core
  registers them before anything renders, and every target renders a refusal
  from them through the one negotiation and fallback chain written in Rust.

  Background:
    Given the caller is anonymous

  @state:happy
  Scenario: A service refusal renders from the service's own catalog
    Given the widgets server refuses the widget "w1" as "WIDGET_LOCKED" with the holder "ada"
    When the caller gets the widget "w1" through the SDK
    Then the call is refused with the code "WIDGET_LOCKED" from the emitter "api-bones-test-service" with the platform code "CONFLICT" and the Connect code "aborted"
    And the refusal renders in "en" as "Widget locked by ada" with the hint "Ask ada to release it."
    And the refusal renders in "fr" as "Widget verrouillé par ada" with the hint "Demandez à ada de le libérer."
    And the server saw 1 request(s)

  @state:happy
  Scenario: The viewer's locale is negotiated over the platform locales
    Given the widgets server refuses the widget "w1" as "WIDGET_LOCKED" with the holder "ada"
    When the caller gets the widget "w1" through the SDK
    Then the refusal renders in "fr-CA" as "Widget verrouillé par ada" with the hint "Demandez à ada de le libérer."
    And the refusal renders in "tlh" as "Widget locked by ada" with the hint "Ask ada to release it."

  @state:happy
  Scenario: A service code its catalog does not carry renders from its platform code
    Given the widgets server refuses the widget "w1" as "WIDGET_RETIRED"
    When the caller gets the widget "w1" through the SDK
    Then the refusal renders in "en" as "Conflict" with the hint "This change conflicts with another update. Please refresh and try again."
    And the refusal renders in "fr" as "Conflit" with the hint "Ce changement est en conflit avec une autre mise à jour. Veuillez actualiser et réessayer."

  @state:happy
  Scenario: A timestamp argument renders in the requested time zone, UTC by default
    Given the widgets server refuses the widget "w1" as "WIDGET_EMBARGOED" until "2026-03-01T23:30:00Z"
    When the caller gets the widget "w1" through the SDK
    Then the refusal renders in "en" as "Widget embargoed until Mar 1, 2026" with no hint
    And the refusal renders in "en" in the time zone "Asia/Tokyo" as "Widget embargoed until Mar 2, 2026" with no hint
    And the refusal renders in "fr" as "Widget sous embargo jusqu’au 1 mars 2026" with no hint

  @state:happy
  Scenario Outline: Every platform locale renders the service's own text
    Given the widgets server refuses the widget "w1" as "WIDGET_LOCKED" with the holder "ada"
    When the caller gets the widget "w1" through the SDK
    Then the refusal renders in "<locale>" as the catalog title of "WIDGET_LOCKED" with the holder "ada"

    Examples:
      | locale |
      | en |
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
  Scenario: A code the service's ty-PF catalog lacks renders the service's English text
    Given the widgets server refuses the widget "w1" as "WIDGET_LOCKED" with the holder "ada"
    When the caller gets the widget "w1" through the SDK
    Then the refusal renders in "ty-PF" as "Widget locked by ada" with the hint "Ask ada to release it."

  @state:happy
  Scenario: A ty-PF text formats its date as fr-PF
    Given the widgets server refuses the widget "w1" as "WIDGET_EMBARGOED" until "2026-03-01T23:30:00Z"
    When the caller gets the widget "w1" through the SDK
    Then the refusal renders in "ty-PF" as "[ty-PF] Widget embargoed until 1 mars 2026" with no hint
