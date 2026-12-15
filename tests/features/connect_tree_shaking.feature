# SPDX-License-Identifier: MIT
@library @connect @ts-sdk-only
Feature: The Connect package ships only what a page imports

  A browser page that imports one small export from the package must not carry
  the field-validation data (currency codes, validators, units) that only the
  field-validation API needs. The package declares itself free of import-time
  effects, so a bundler keeps just the modules the import reaches. The
  contract is read from the built package, which is what consumers resolve.

  Scenario: Importing the replay check leaves the field-validation data out
    Given a page that imports only "isReplayableTransportFailure" from the "root" entry
    When the page is bundled for the browser
    Then the bundle carries none of the field-validation data
    And the bundle is smaller than 450 bytes
    And the replay check still treats an unavailable failure as replayable

  # The browser transport ceiling is the measured transport-only bundle plus
  # one byte. It carries the always-on sharing of concurrent identical reads,
  # which every webapp transport needs and no other entry would hold.
  Scenario: Importing the browser transport leaves the field-validation data out
    Given a page that imports only "configureConnectTransport" from the "web" entry
    When the page is bundled for the browser
    Then the bundle carries none of the field-validation data
    And the bundle is smaller than 17842 bytes
    And the browser transport still builds a callable transport

  # Rendering reads an error object it is handed, so it needs no transport code.
  # Only English ships in the base module; each other platform locale is a
  # chunk loaded on demand, and the loader table that names them is not part of
  # the entry bundle, so the bundle stays under the size ceiling.
  Scenario: Importing the error renderer carries English and no other platform catalog
    Given a page that imports only "localize" from the "root" entry
    When the page is bundled for the browser
    Then the bundle carries the English platform error strings
    And the bundle carries no other UI locale's error strings
    And the bundle carries no catalog loader table
    And the bundle imports nothing from Connect or protobuf
    And the bundle is smaller than 55627 bytes
    And the error renderer still renders English text

  # The retry entry is a leaf: reading the server pushback pulls in neither the
  # field-validation data nor the catalogs, so the bundle stays under its size ceiling.
  Scenario: Importing the server pushback reader from the retry entry leaves the field-validation data out
    Given a page that imports only "serverPushbackMs" from the "retry" entry
    When the page is bundled for the browser
    Then the bundle carries none of the field-validation data
    And the bundle is smaller than 314 bytes
    And the retry helper still reads the server pushback

  # Batching frames its wire bytes through leaf modules: reaching the batch
  # primitives pulls in neither the error decoders nor the error renderer.
  Scenario: Importing the batch primitives leaves the error decoders out
    Given a page that imports only "itemErrorToConnect" from the "root" entry
    When the page is bundled for the browser
    Then the bundle carries none of the field-validation data
    And the bundle carries none of the error decoders
    And the bundle is smaller than 4628 bytes
    And the batch primitives still turn an item error into a Connect error

  Scenario: Importing the browser transport leaves the error decoders out
    Given a page that imports only "configureConnectTransport" from the "web" entry
    When the page is bundled for the browser
    Then the bundle carries none of the error decoders
    And the bundle is smaller than 17842 bytes
    And the browser transport still builds a callable transport

  # Leaving the data out of small imports must not remove it from the API that
  # needs it.
  Scenario: The field-validation API still carries its data
    Given a page that imports only "validateDefinition" from the "root" entry
    When the page is bundled for the browser
    Then the bundle carries the field-validation data
    And the field-validation API still reports a malformed definition key
