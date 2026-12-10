# SPDX-License-Identifier: MIT
@library @sdk-call
Feature: A synchronous function takes the caller's env

  Rust passes its env; the TypeScript package passes the page's own session.

  @state:happy
  Scenario: A function that takes an env answers
    When the caller asks the package a question that takes its env
    Then the static answer is 7
