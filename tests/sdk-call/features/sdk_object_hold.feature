# SPDX-License-Identifier: MIT
@library @sdk-call
Feature: A pending method or a stream keeps its object alive

  A caller in another language holds a handle to a Rust object. A method in
  flight holds its own reference, so letting go of the object never cuts it
  short. A stream of an object, or one that takes an object, keeps that object
  alive until the stream ends. Rust has no target here: it has no handle, and
  the borrow checker decides how long an object lives.

  Background:
    Given the caller is anonymous

  @state:happy
  Scenario: An object the caller lets go of while its method is pending lets that method finish
    Given the widgets server has the widget "w1" named "Anvil" of kind "tool"
    And the caller has opened the view of the widget "w1" through the SDK
    And the widgets server takes 500 ms to answer each widget
    When the caller reloads the view and lets go of it while the reload is pending
    Then the reload answers a view named "Anvil"

  @state:happy
  Scenario: A stream of an object keeps the object alive after the caller lets go of it
    Given the widgets server has the widget "w1" named "Anvil" of kind "tool"
    And the events server streams 3 ticks
    And the events server waits 300 ms before each tick
    And the caller has opened the view of the widget "w1" through the SDK
    And the caller has opened a watch of the view through the SDK
    And the caller has read the first tick of the watch
    When the caller lets go of the view
    And the caller reads the next tick of the watch
    Then the live views are 1
    And the caller received the ticks "0,1"

  @state:happy
  Scenario: A stream that takes an object keeps that object alive
    Given the widgets server has the widget "w1" named "Anvil" of kind "tool"
    And the events server streams 3 ticks
    And the events server waits 300 ms before each tick
    And the caller has opened the view of the widget "w1" through the SDK
    And the caller has opened a watch that takes the view through the SDK
    And the caller has read the first tick of the watch
    When the caller lets go of the view
    And the caller reads the next tick of the watch
    Then the live views are 1
    And the caller received the ticks "0,1"
