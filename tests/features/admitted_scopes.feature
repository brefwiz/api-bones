# SPDX-License-Identifier: MIT
@library @protos @rust-sdk-only
Feature: Scopes a handler admits beyond what the gate requires

  A contract author lists, in `bones.v1.authz` under `admits`, the scopes a
  method's handler reads to widen what it does. They are read back from the
  compiled contract apart from the required scopes: the gate never requires
  them. The surface is Rust alone: the option ships in api-bones-protos.

  @state:happy
  Scenario: Admitted scopes are read back apart from the required ones
    Given a method requiring the scope "booking:read" and admitting the scope "booking:read_all"
    When the authorization rule is read back from the compiled contract
    Then the rule requires exactly "booking:read"
    And the rule admits exactly "booking:read_all"

  @state:happy
  Scenario: A method that admits nothing reads back no admitted scope
    Given a method requiring the scope "booking:read" and admitting no scope
    When the authorization rule is read back from the compiled contract
    Then the rule requires exactly "booking:read"
    And the rule admits no scope
