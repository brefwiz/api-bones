# SPDX-License-Identifier: MIT
@library @protos @rust-sdk-only
Feature: A contract declares what an agent may receive and what a tool does

  A contract author declares, on a field, what an agent acting under a person's
  delegation may receive of it; on a permission label, the copy an
  administrator reads before letting agents hold the permission; and on an MCP
  tool, that the write only adds state. Each declaration is read back from the
  compiled contract. An unset declaration, an empty scope and `open: false`
  stay distinct from the two declarations that release a field, so a check can
  refuse them. The surface is Rust alone: the options ship in api-bones-protos.

  @state:happy
  Scenario: A field released under a permission reads back the scope
    Given a field declaring the agent disclosure "{ requires: 'guest-contact:read' }"
    When the contract is compiled against the shipped vocabulary
    Then the field's agent disclosure requires the scope "guest-contact:read"

  @state:happy
  Scenario: A field released to every agent reads back open
    Given a field declaring the agent disclosure "{ open: true }"
    When the contract is compiled against the shipped vocabulary
    Then the field's agent disclosure is open

  @state:happy
  Scenario: A field with no declaration reads back none
    Given a field with no agent disclosure
    When the contract is compiled against the shipped vocabulary
    Then the field carries no agent disclosure

  @state:happy
  Scenario: An empty declaration selects neither release
    Given a field declaring the agent disclosure "{}"
    When the contract is compiled against the shipped vocabulary
    Then the field's agent disclosure selects nothing

  @state:happy
  Scenario: An empty scope reads back as a requirement of no scope
    Given a field declaring the agent disclosure "{ requires: '' }"
    When the contract is compiled against the shipped vocabulary
    Then the field's agent disclosure requires the scope ""

  @state:happy
  Scenario: A declaration of not open never reads back as open
    Given a field declaring the agent disclosure "{ open: false }"
    When the contract is compiled against the shipped vocabulary
    Then the field's agent disclosure is not open

  @state:error
  Scenario: A field declared both under a permission and open is refused at compile
    Given a field declaring the agent disclosure "{ requires: 'guest-contact:read', open: true }"
    When compiling the contract against the shipped vocabulary is attempted
    Then the contract is refused at compile because "requires" and "open" are mutually exclusive

  @state:happy
  Scenario: A disclosure permission reads back its administrator copy
    Given a permission labelled for agents with "Phone numbers of your guests" and "Sent to the AI provider that runs the agent"
    When the contract is compiled against the shipped vocabulary
    Then the permission's disclosure text is "Phone numbers of your guests"
    And the permission's data destination note is "Sent to the AI provider that runs the agent"

  @state:happy
  Scenario: A permission with a label alone is not a disclosure permission
    Given a permission with no agent disclosure label
    When the contract is compiled against the shipped vocabulary
    Then the permission is not a disclosure permission

  @state:happy
  Scenario: A tool declared additive reads back additive
    Given an MCP tool declared as "{ additive: true }"
    When the contract is compiled against the shipped vocabulary
    Then the tool is additive

  @state:happy
  Scenario: A tool that says nothing is not additive
    Given an MCP tool declared as "{}"
    When the contract is compiled against the shipped vocabulary
    Then the tool is not additive
