# SPDX-License-Identifier: MIT
@library @sdk-call
Feature: A client opened over another client shares its connection and state

  A desk is opened over a lobby: it calls over the connection of the lobby, so
  the session the lobby entered is the session the desk reads, and the desk
  keeps working when the caller drops the lobby it was opened over.

  @state:happy
  Scenario: A desk opened over a lobby reads the session the lobby entered
    Given the caller holds a lobby of the SDK over a cookie jar of their own
    And the caller has entered the lobby through the SDK
    And the caller has opened a desk over the lobby through the SDK
    When the caller asks the desk for the session in hand through the SDK
    Then the desk answers the session the lobby entered
    And the server saw the last request carry the cookie of the session the lobby entered

  @state:happy
  Scenario: A desk opened before the lobby enters reads no session until the lobby enters
    Given the caller holds a lobby of the SDK over a cookie jar of their own
    And the caller has opened a desk over the lobby through the SDK
    When the caller asks the desk for the session in hand through the SDK
    Then the desk answers no session

  @state:happy
  Scenario: A desk opened before the lobby enters reads the session the lobby enters after
    Given the caller holds a lobby of the SDK over a cookie jar of their own
    And the caller has opened a desk over the lobby through the SDK
    And the caller has entered the lobby through the SDK
    When the caller asks the desk for the session in hand through the SDK
    Then the desk answers the session the lobby entered

  @state:happy
  Scenario: A desk keeps working when the caller drops the lobby it was opened over
    Given the caller holds a lobby of the SDK over a cookie jar of their own
    And the caller has entered the lobby through the SDK
    And the caller has opened a desk over the lobby through the SDK
    And the caller has dropped the lobby the desk was opened over
    When the caller asks the desk for the session in hand through the SDK
    Then the desk answers the session the lobby entered
    And the server saw the last request carry the cookie of the session the lobby entered
