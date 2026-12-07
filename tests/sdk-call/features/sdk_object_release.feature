# SPDX-License-Identifier: MIT
@library @sdk-call
Feature: A released object refuses every use of it

  An object the caller releases is freed at once, without waiting for the
  host's garbage collection. A method of the released object, and an export
  that takes it, are refused as HANDLE_RELEASED, and an async method or the
  first read of a stream sends nothing. Releasing it again is a no-op. Rust and Swift have no target here:
  Rust ownership makes use after drop a compile error and Swift frees an
  object only when nothing can reach it.

  Background:
    Given the caller is anonymous

  @state:error
  Scenario: A released object refuses its methods as HANDLE_RELEASED
    Given the widgets server has the widget "w1" named "Anvil" of kind "tool"
    And the caller has opened the view of the widget "w1" through the SDK
    And the caller has released the view
    When the caller calls the name, the label and the kind check of the view
    Then each of the three calls is refused with the code "HANDLE_RELEASED"

  @state:error
  Scenario: A released object refuses an async method as HANDLE_RELEASED and sends nothing
    Given the widgets server has the widget "w1" named "Anvil" of kind "tool"
    And the caller has opened the view of the widget "w1" through the SDK
    And the caller has released the view
    When the caller reloads the view
    Then the call is refused with the code "HANDLE_RELEASED"
    And the server served 1 request(s) to GetWidget

  @state:error
  Scenario: An export given a released object refuses as HANDLE_RELEASED
    Given the widgets server has the widget "w1" named "Anvil" of kind "tool"
    And the caller has opened the view of the widget "w1" through the SDK
    And the caller has opened a second view of the widget "w1" through the SDK
    And the caller has released the view
    When the caller asks whether the first and second views show the same widget
    Then the call is refused with the code "HANDLE_RELEASED"

  @isolated @state:happy
  Scenario: Releasing an object twice is a no-op
    Given the widgets server has the widget "w1" named "Anvil" of kind "tool"
    And the caller has opened the view of the widget "w1" through the SDK
    And the live views are 1
    When the caller releases the view
    And the caller releases the view
    Then no call is refused
    And the live views are 0

  @isolated @state:happy
  Scenario: Releasing an object frees it at once
    Given the widgets server has the widget "w1" named "Anvil" of kind "tool"
    And the caller has opened the view of the widget "w1" through the SDK
    And the live views are 1
    When the caller releases the view
    Then the live views are 0

  @state:error
  Scenario: The first read of a stream after its object was released is refused as HANDLE_RELEASED
    Given the widgets server has the widget "w1" named "Anvil" of kind "tool"
    And the events server streams 3 ticks
    And the caller has opened the view of the widget "w1" through the SDK
    And the caller has opened a watch that takes the view through the SDK
    And the caller has released the view
    When the caller reads the next tick of the watch
    Then the call is refused with the code "HANDLE_RELEASED" from the emitter "bones" with the platform code "GONE" and the Connect code "failed_precondition"
    And the server saw 1 request(s)
