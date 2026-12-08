# SPDX-License-Identifier: MIT
@library @sdk-call
Feature: A test-only export answers in a build made for tests

  An export marked test_only seeds what a test needs. A build made for tests
  carries it and no published package does.

  @state:happy
  Scenario: The seeded page size is read through the SDK
    When the caller reads the seeded page size through the SDK
    Then the answer is 7
