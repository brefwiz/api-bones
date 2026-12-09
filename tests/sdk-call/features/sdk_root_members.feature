# SPDX-License-Identifier: MIT
@library @sdk-call
Feature: A module's functions are members of the SDK's entry

  Rust calls the module; TypeScript calls the object the entry opened.

  @state:happy
  Scenario: A root member answers from the opened SDK
    When the caller halves 43 through the SDK entry
    Then the static answer is 21
