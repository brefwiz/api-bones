# SPDX-License-Identifier: MIT
@library @sdk-call
Feature: A desk opened over something that is no lobby of the package is refused

  The TypeScript static that opens a desk takes the wrapper of a lobby of the
  package's own wasm module. An argument that is none, a plain object, a client
  that is no lobby, or a lobby of another instance of the module, is refused
  with the typed error HANDLE_FOREIGN before any call into the module, and no
  desk is built. A bundle that imports only the lobby holds no code of the
  desk.

  @state:error
  Scenario: A desk opened over a plain object is refused as a foreign handle
    When the caller opens a desk over a plain object through the SDK
    Then the desk is refused with the code "HANDLE_FOREIGN" as a typed error
    And no desk is built

  @state:error
  Scenario: A desk opened over a client that is no lobby is refused as a foreign handle
    Given the caller holds a desk of the SDK
    When the caller opens a desk over that desk through the SDK
    Then the desk is refused with the code "HANDLE_FOREIGN" as a typed error
    And no desk is built

  @state:error
  Scenario: A desk opened over a lobby of another instance of the module is refused as a foreign handle
    Given the caller holds a lobby of a second instance of the SDK module
    When the caller opens a desk over the lobby of the second instance through the SDK
    Then the desk is refused with the code "HANDLE_FOREIGN" as a typed error
    And no desk is built

  @state:happy
  Scenario: A bundle that imports only the lobby holds no code of the desk
    Given the caller holds a lobby of the SDK that has entered a session
    When the caller bundles the lobby alone as a browser application would
    Then the bundle declares the lobby and no desk
