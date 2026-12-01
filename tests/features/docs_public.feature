# SPDX-License-Identifier: MIT
@library @protos @rust-sdk-only
Feature: A public RPC is documented publicly only when its author says so

  A contract author makes an `AUTHZ_KIND_PUBLIC` RPC eligible for public SDK
  docs with the method option `bones.v1.docs_public`. Being public never
  implies it: a public RPC with no marker, or with an explicit `false`, is not
  documented publicly. The marker is read back from the compiled contract. The
  surface is Rust alone: the option ships in api-bones-protos.

  @state:happy
  Scenario: A public RPC marked docs_public reads back as documented publicly
    Given a public RPC "Marked" declaring docs_public "true"
    When the RPC "Marked" is read back from the compiled contract
    Then it is documented publicly

  @state:happy
  Scenario: A public RPC with no marker is not documented publicly
    Given a public RPC "Unmarked" declaring no docs_public
    When the RPC "Unmarked" is read back from the compiled contract
    Then it is not documented publicly

  @state:happy
  Scenario: A public RPC declaring docs_public false is not documented publicly
    Given a public RPC "Declined" declaring docs_public "false"
    When the RPC "Declined" is read back from the compiled contract
    Then it is not documented publicly
