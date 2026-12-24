# SPDX-License-Identifier: MIT
@library @protos @rust-sdk-only
Feature: A form looks a saved entity up again

  A contract author declares on a read action how a person's search text finds
  candidates, and in `lookup_method` which batch get finds them again from the
  values already saved, so a form shows their labels. The declarations are
  checked before the action is offered: the lookup answers the same candidates
  to the same callers, and no request or response is an untyped payload. The
  surface is Rust alone: the option ships in api-bones-protos and the check in
  api-bones-automation.

  @state:happy
  Scenario: A search whose saved values are looked up through a batch get is accepted
    Given a departure search whose saved values are looked up through "BatchGetDepartures"
    When the departure declarations are checked
    Then the declarations are accepted with the departure search action
    And the compiled search looks saved values up through "BatchGetDepartures"

  @state:happy
  Scenario: A search that declares no lookup is accepted
    Given a departure search that declares no lookup of saved values
    When the departure declarations are checked
    Then the declarations are accepted with the departure search action
    And the compiled search looks saved values up through ""

  @state:error
  Scenario Outline: A lookup that does not find the same candidates for the same callers is refused
    Given a departure search whose lookup is declared with <defect>
    When the departure declarations are checked
    Then the declarations are refused under rule "A5" because "<reason>"

    Examples:
      | defect                                   | reason                                      |
      | an RPC that is not a batch get           | carries no batch_of                         |
      | a batch get that may have side effects   | is not NO_SIDE_EFFECTS                      |
      | a batch get under another scope          | does not keep the authorization of the action |
      | a batch get with a consumer permission   | does not keep the authorization of the action |
      | a batch get that admits another scope    | does not keep the authorization of the action |
      | a batch get that admits a relayed person | does not keep the authorization of the action |
      | a saved value that is not text           | cannot take it as a key                     |

  @state:error
  Scenario: A search that takes an untyped payload as its whole request is refused
    Given a departure search whose whole request is an untyped payload
    When the departure declarations are checked
    Then the declarations are refused under rule "A6" because "google.protobuf.Any is untyped"
