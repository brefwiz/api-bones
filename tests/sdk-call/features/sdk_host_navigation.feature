# SPDX-License-Identifier: MIT
@library @sdk-call
Feature: An export moves the host's page only to a web address

  An export that sends the caller away hands the host an address. The core
  reads it as a browser would and refuses every scheme but http and https, so
  an address cannot run script in the page's origin. A relative address takes
  the scheme of its page.

  @state:happy
  Scenario: An https address reaches the host as it was given
    Given a host that records the addresses it is moved to
    When the caller moves the page to "https://id.example.com/authorize" through the SDK
    Then the host was moved to "https://id.example.com/authorize"

  @state:error
  Scenario: A javascript address is refused before the host is asked
    Given a host that records the addresses it is moved to
    When the caller moves the page to "javascript:alert(1)" through the SDK
    Then the move is refused with the platform code "VALIDATION_FAILED"
    And the host was never moved
