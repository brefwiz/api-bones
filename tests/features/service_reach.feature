# SPDX-License-Identifier: MIT
@library @protos @rust-sdk-only
Feature: A service declares who may call it

  A contract author declares with the service option `bones.v1.reach` who may
  call a service's RPCs. The declaration is read back from the compiled
  contract; a service without it is consumer-facing. The surface is Rust
  alone: the option ships in api-bones-protos.

  @state:happy
  Scenario Outline: A declared reach is read back from the service
    Given a service declaring the reach "<reach>"
    When the reach is read back from the compiled contract
    Then the service reach is "<reach>"

    Examples:
      | reach           |
      | REACH_COMPONENT |
      | REACH_DISPATCH  |

  @state:happy
  Scenario: A service with no reach declaration is consumer-facing
    Given a service with no reach declaration
    When the reach is read back from the compiled contract
    Then the service reach is "REACH_UNSPECIFIED"
