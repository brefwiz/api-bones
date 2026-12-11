# SPDX-License-Identifier: MIT
@library @protos @rust-sdk-only
Feature: A user-facing string field is marked as text to translate

  A contract author marks a string field with the field option
  `bones.v1.translatable` to say it is user-facing text to translate. The mark
  is read back from the compiled contract, per field; a field without it is not
  marked. The surface is Rust alone: the option ships in api-bones-protos.

  @state:happy
  Scenario: A marked field is read back as translatable
    Given a string field "title" marked as translatable
    When the translation mark is read back from the compiled contract
    Then the field "title" is translatable

  @state:happy
  Scenario: A field with no mark is read back as not translatable
    Given a string field "slug" with no translation mark
    When the translation mark is read back from the compiled contract
    Then the field "slug" is not translatable
