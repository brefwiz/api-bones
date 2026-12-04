# SPDX-License-Identifier: MIT
@library @sdk-call @ts-sdk-only
Feature: An object belongs to the wasm module that made it

  The TypeScript wrapper keeps a handle table per wasm module, and a handle
  carries the owner token of the module that issued it. An export of a second
  instance of the package's wasm module that is given a handle of the first
  refuses it as HANDLE_FOREIGN, and the first module's object stays usable.
  Rust decides the refusal; the wrapper checks nothing.

  @state:error
  Scenario: An object passed to a client of another SDK module is refused as HANDLE_FOREIGN
    Given the widgets server has the widget "w1" named "Anvil" of kind "tool"
    And the caller is anonymous
    And the caller has opened the view of the widget "w1" through the SDK
    And the caller has opened the SDK again as a second module instance
    When the second module's client asks whether the view and itself show the same widget
    Then the call is refused with the code "HANDLE_FOREIGN"
    And the refusal is from the emitter "bones" with the Connect code "failed_precondition"
    And the view still answers its name "Anvil" through the first module

  @state:happy
  Scenario: An object the core can ask for a credential authenticates a call through the Node host
    Given the caller holds the credential object of "ada" in "acme"
    When a session over the credential object asks who the caller is through the SDK
    Then the session over the credential object is answered
    And the server saw the requests of the credential object carry "ada" of "acme" at the renewals "0"
