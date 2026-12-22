# SPDX-License-Identifier: MIT
@library @sdk-runtime @ts-sdk-only
Feature: The built TypeScript SDK package holds every file its module imports

  A wasm-bindgen module that binds inline JavaScript imports it from a
  `snippets` directory beside its glue. The package's `build` script puts that
  directory into `dist` with the module, so a consumer of the built package
  loads it and calls the SDK.

  @state:happy
  Scenario: A package whose module imports a snippet answers a call once built
    Given a generated SDK package whose module imports a JavaScript snippet, built with its own build script
    When the built package echoes the name "Ada" with the note "first"
    Then the echoed answer reads the name "Ada" and the note "first"
    And the built package holds the snippet beside its module
    And the built package holds the glue declarations beside its module
