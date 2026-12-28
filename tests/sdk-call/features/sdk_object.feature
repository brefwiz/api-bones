# SPDX-License-Identifier: MIT
@library @sdk-call
Feature: A Layer 2 export returns and accepts a stateful object

  An export of a client returns an object, and the object's own exports run
  through the generated wrapper of every target. Rust owns the object; a
  caller in another language holds a handle to it. The object holds the call
  environment of the client that made it, so its async methods carry the
  client's budget, trace and identity checks, and a sub-object it returns
  outlives the handle it came from. An object the caller drops without
  releasing is freed when the host collects its garbage. The object ends its
  streams when it closes them.

  Background:
    Given the caller is anonymous

  @state:happy
  Scenario: An export returns an object whose methods read what its call answered
    Given the widgets server has the widget "w1" named "Anvil" of kind "tool"
    When the caller opens the view of the widget "w1" through the SDK
    Then the server served 1 request(s) to GetWidget
    And the name of the view is "Anvil"

  @state:happy
  Scenario: A method of an object returns a sub-object whose own method answers
    Given the widgets server has the widget "w1" named "Anvil" of kind "tool"
    When the caller opens the view of the widget "w1" through the SDK
    Then the label of the view reads "Anvil (tool)"

  @state:happy
  Scenario: A decision method of an object answers from the object's own state
    Given the widgets server has the widget "w1" named "Anvil" of kind "tool"
    When the caller opens the view of the widget "w1" through the SDK
    Then the view is of the kind "tool"
    And the view is not of the kind "toy"
    And the server served 1 request(s) to GetWidget

  @state:happy
  Scenario: An async method of an object calls the server through the client's call environment
    Given the widgets server has the widget "w1" named "Anvil" of kind "tool"
    And the caller is inside the trace "0af7651916cd43dd8448eb211c80319c" at the span "b7ad6b7169203331"
    When the caller opens the view of the widget "w1" through the SDK
    And the caller reloads the view
    Then the reloaded view is named "Anvil"
    And the server served 2 request(s) to GetWidget
    And every request the server saw carried a traceparent in the trace "0af7651916cd43dd8448eb211c80319c" under a span other than "b7ad6b7169203331"

  @state:happy
  Scenario: An export accepts the objects the caller holds
    Given the widgets server has the widget "w1" named "Anvil" of kind "tool"
    And the widgets server has the widget "w2" named "Hammer" of kind "tool"
    When the caller opens the view of the widget "w1" through the SDK
    And the caller opens a second view of the widget "w1" through the SDK
    And the caller opens a third view of the widget "w2" through the SDK
    Then the first and second views show the same widget
    And the first and third views do not show the same widget

  @state:happy
  Scenario: A sub-object keeps answering after the caller let go of the object it came from
    Given the widgets server has the widget "w1" named "Anvil" of kind "tool"
    And the caller has opened the view of the widget "w1" through the SDK
    And the caller has read the label of the view
    When the caller lets go of the view
    Then the label read before still reads "Anvil (tool)"
    And the live views are 0

  @isolated @state:happy
  Scenario: Objects the caller dropped are freed once the host collects its garbage
    Given the widgets server has the widget "w1" named "Anvil" of kind "tool"
    And the caller has opened the view of the widget "w1" through the SDK
    And the caller has opened a second view of the widget "w1" through the SDK
    And the live views are 2
    When the caller drops the views without releasing them and the host collects its garbage
    Then the live views are 0

  @state:happy
  Scenario: A stream of an object ends when the object closes it, and leaving a stream leaves the object open
    Given the widgets server has the widget "w1" named "Anvil" of kind "tool"
    And the events server streams 3 ticks
    And the events server waits 1000 ms before each tick
    And the caller has opened the view of the widget "w1" through the SDK
    And the caller has watched the view and left after 1 ticks
    And the caller has opened a watch of the view through the SDK
    And the caller has read the first tick of the watch
    When the caller closes the watches of the view
    And the caller reads the next tick of the watch
    Then the caller received the ticks "0"
    And the watch was not refused
    And the watch has ended
    And the name of the view is "Anvil"
