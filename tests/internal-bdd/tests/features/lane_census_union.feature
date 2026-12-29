# SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
Feature: A lane run split into passes is judged on their union

  Each partial pass answers for its own commands and scenarios. The exports,
  idioms and guard factories are owed by the passes together, and are judged
  when their evidence is closed.

  Scenario: Passes that together cover the contract close green
    Given a pass that carried the export "a__get" and every owed idiom
    And a pass that carried the export "a__list"
    When the evidence of the passes is closed
    Then the union is green over 2 passes

  Scenario: A contract with no batch export owes no batch idiom
    Given a pass that carried the export "a__get" and every owed idiom
    And a pass that carried the export "a__list"
    When the evidence of the passes is closed
    Then the contract owes no idiom "batch"
    And the union is green over 2 passes

  Scenario: A batch export whose batch is never read is red
    Given the contract also declares the batch export "a__batch"
    And a pass that carried the export "a__get" and every owed idiom but "batch"
    And a pass that carried the export "a__list"
    And a pass that carried the export "a__batch"
    When the evidence of the passes is closed
    Then the union is red with "idioms no command exercised: batch"

  Scenario: An export no pass carried is red
    Given a pass that carried the export "a__get" and every owed idiom
    When the evidence of the passes is closed
    Then the union is red with "exports no command called: a__list"

  Scenario: A pass that started and never finished is red
    Given a pass that carried the export "a__get" and every owed idiom
    And a pass that carried the export "a__list"
    And a pass that started and never finished
    When the evidence of the passes is closed
    Then the union is red with "passes started and never finished"

  Scenario: Passes of different package versions are red
    Given a pass that carried the export "a__get" and every owed idiom
    And a pass of version "9.9.9" that carried the export "a__list"
    When the evidence of the passes is closed
    Then the union is red with "package version: 1.0.0, 9.9.9"

  Scenario: No evidence is red
    When the evidence of the passes is closed
    Then the union is red with "holds no pass"

  Scenario: A partial pass is not judged on coverage
    Given a lane configured as a partial pass with an evidence directory
    When the lane harness runs
    And the evidence of the passes is closed
    Then the pass exits with code 0
    And the union is red with "exports no command called: a__get, a__list"

  Scenario: A partial pass with a command the lane never answered is red
    Given a lane configured as a partial pass with an evidence directory
    And a command of the step "a get" that the lane never answers
    When the lane harness runs
    Then the pass exits with code 1

  Scenario: A partial pass with no evidence directory is refused
    Given a lane configured as a partial pass with no evidence directory
    When the lane harness runs
    Then the pass exits with code 2
