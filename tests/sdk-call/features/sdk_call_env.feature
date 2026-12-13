# SPDX-License-Identifier: MIT
@library @sdk-call
Feature: A synchronous function takes the caller's env

  Rust passes its env; the TypeScript package passes the page's own session.

  @state:happy
  Scenario: A function that takes an env answers
    When the caller asks the package a question that takes its env
    Then the static answer is 7

  @state:happy
  Scenario: A function that takes an env answers a caller holding a cookie jar
    When the caller asks the package a question that takes its env over a cookie jar of the page origin "https://app.example.test"
    Then the static answer is 7

  @state:happy
  Scenario: A function that takes an env names the SDK of this language to the server
    When "ada" asks through the opener package to open a session over a jar of the page origin of the server
    Then "ada" is answered the opener session
    And the server behind the opener session was named the SDK of this language

  @state:error
  Scenario: A jar admits no session of the opener package off its page origin
    When "ada" asks through the opener package to open a session over a jar of the page origin "https://elsewhere.example.test"
    Then "ada" is refused the opener session as invalid_argument
    And the refused opener session of "ada" names the page origin "https://elsewhere.example.test"
    And no request reached the server behind the refused opener session
