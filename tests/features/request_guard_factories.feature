# SPDX-License-Identifier: MIT
@library @protos @rust-sdk-only
Feature: A requirement oneof names the request-guard factory of each case

  A contract author names, with the field option `bones.v1.guard_factory`, the
  factory a guard package exports for each case of a requirement oneof. The
  name is read back from the compiled contract, per case; a case with no marker
  names none. The surface is Rust alone: the option ships in api-bones-protos.

  @state:happy
  Scenario: Every case of a requirement oneof names its factory
    Given a requirement case "authenticated" of type "bool" naming the factory "requireAuth"
    And a requirement case "org_scope" of type "string" naming the factory "requireOrgScope"
    When the requirement is read back from the compiled contract
    Then the case "authenticated" names the factory "requireAuth"
    And the case "org_scope" names the factory "requireOrgScope"

  @state:happy
  Scenario: A requirement case with no marker names no factory
    Given a requirement case "anonymous" of type "bool" naming no factory
    When the requirement is read back from the compiled contract
    Then the case "anonymous" names no factory
