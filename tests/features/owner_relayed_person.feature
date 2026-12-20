# SPDX-License-Identifier: MIT
@library @protos @rust-sdk-only
Feature: An RPC admits a person relayed by the permission's owner

  A contract author sets `owner_relayed_person` in `bones.v1.authz` so that a
  person relayed by the service owning the consumer permission may call the
  method, beside a direct person call. It is read back from the compiled
  contract. The surface is Rust alone: the option ships in api-bones-protos.

  @state:happy
  Scenario: A method that admits the owner's relayed person reads it back
    Given a method requiring the scope "booking:read" and the consumer permission "read", admitting the owner's relayed person
    When the relay admission is read back from the compiled contract
    Then the rule requires the scope "booking:read" and the consumer permission "read"
    And the rule admits a person relayed by the permission's owner

  @state:happy
  Scenario: A method that does not declare it admits no relayed person
    Given a method requiring the scope "booking:read" and the consumer permission "read", declaring nothing about relayed persons
    When the relay admission is read back from the compiled contract
    Then the rule requires the scope "booking:read" and the consumer permission "read"
    And the rule admits no relayed person
