# SPDX-License-Identifier: MIT
@library @automation @rust-sdk-only
Feature: An automation declares the records it is a procedure for

  A contract author lists in an automation document the tasks it handles, so
  that a person or the layer can start it on a task about a record. The release
  compiler checks the matches, lets a step read a subject only when every match
  takes that kind, and marks a manifest that takes tasks with the newer format
  so an older reader refuses it instead of ignoring the matches. The surface is
  Rust alone: the field ships in api-bones-protos and the compiler in
  api-bones-automation.

  A product also marks the read that checks one kind of subject, so that a
  person can be asked whether they may see what a task is about. The compiler
  refuses a mark that could not answer that.

  @state:happy
  Scenario: A procedure that takes order tasks compiles into a format 2 manifest
    Given a shipping automation that takes order tasks
    When the shipping release is compiled
    Then the shipping manifest has format 2

  @state:happy
  Scenario: An automation that takes no task keeps format 1
    Given a shipping automation that only reacts to an event
    When the shipping release is compiled
    Then the shipping manifest has format 1

  @state:error
  Scenario Outline: A document that cannot take its tasks is refused
    Given a shipping automation with <defect>
    When the shipping release is compiled
    Then the shipping release is refused under rule "<rule>" because "<reason>"

    Examples:
      | defect                             | rule | reason                              |
      | neither a trigger nor a task match | D1   | neither a trigger nor handles       |
      | a match that names nothing         | D7   | no label and no subject             |
      | a match without a start mode       | D7   | start is unspecified or unknown     |
      | a subject one match does not take  | D8   | is not a subject of every match     |

  @state:happy
  Scenario: A read marked as a subject check compiles into a format 3 manifest
    Given a shipping contract that marks a read as a subject check
    When the shipping release is compiled
    Then the shipping manifest has format 3

  @state:error
  Scenario Outline: A read that cannot check its subject is refused
    Given a shipping contract whose marked read <defect>
    When the shipping release is compiled
    Then the shipping release is refused under rule "<rule>" because "<reason>"

    Examples:
      | defect                        | rule | reason                                   |
      | names no subject              | S1   | subject is unset                         |
      | may have side effects         | S2   | idempotency_level is not NO_SIDE_EFFECTS |
      | demands a consumer permission | S3   | declares a consumer_permission           |
