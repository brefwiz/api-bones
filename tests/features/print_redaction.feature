# SPDX-License-Identifier: MIT
@library @protos @rust-sdk-only
Feature: A redacted field is marked to be left out of printed output

  A contract author marks a `debug_redact` field with the field option
  `bones.v1.omit_from_print` to leave it out of printed output altogether. The
  mark is read back from the compiled contract, per field; a field without it
  is not left out. The surface is Rust alone: the option ships in
  api-bones-protos.

  @state:happy
  Scenario: A redacted field marked as omitted is read back as omitted
    Given a redacted field "token" marked to be left out of print
    When the field is read back from the compiled contract
    Then the field "token" is left out of print

  @state:happy
  Scenario: A redacted field with no mark is read back as not omitted
    Given a redacted field "secret" with no omission mark
    When the field is read back from the compiled contract
    Then the field "secret" is not left out of print
