# SPDX-License-Identifier: MIT
@library
Feature: A hand-built Connect client names itself to the server

  A request sent through the shared client states an SDK in `x-client-sdk`:
  the value the caller set, or else the shared client package itself.

  @state:happy
  Scenario: A caller that states no SDK is named as the shared client package
    Given a server that records the SDK each request names
    When the caller sends a request through the shared client naming no SDK
    Then the server read the SDK of the shared client package

  @state:happy
  Scenario: The SDK a caller states is sent as written
    Given a server that records the SDK each request names
    When the caller sends a request through the shared client naming the SDK "typescript/9.9.9;core=8.8.8;runtime=node"
    Then the server read the SDK "typescript/9.9.9;core=8.8.8;runtime=node"
