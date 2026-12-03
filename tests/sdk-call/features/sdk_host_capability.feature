# SPDX-License-Identifier: MIT
@library @sdk-call
Feature: An export that needs a host capability the host lacks is refused before anything is sent

  A Layer 2 export that keeps a value across calls asks the call environment
  for the host's store before it sends anything. A host that supplies no
  store, or whose store refuses access, is refused in Rust with one typed
  error on every target, so a caller never learns of a missing capability
  from a half-finished call.

  Background:
    Given the caller is anonymous on a host with no store

  @state:error
  Scenario: An export that needs storage on a host that provides none is refused before anything is sent
    Given the widgets server has the widget "w1" named "Anvil" of kind "tool"
    When the caller remembers the widget "w1" through the SDK
    Then the call is refused with the code "HOST_CAPABILITY_UNAVAILABLE"
    And the call is refused by the emitter "bones" as "failed_precondition" with the platform code "PRECONDITION_FAILED"
    And the refusal names the capability "storage"
    And the refusal renders as "Out of date" in "en" and as "Données obsolètes" in "fr"
    And the server served 0 request(s) to GetWidget
