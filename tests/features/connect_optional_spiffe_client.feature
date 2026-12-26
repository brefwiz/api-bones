# SPDX-License-Identifier: MIT
@library @connect @ts-sdk-only
Feature: Only the Node entry of the Connect package needs the SPIFFE client

  The SPIFFE client carries workload identity, which only a Node service has.
  A browser consumer does not declare it, and the packed package installs and
  serves its other entries without it. A Node consumer declares it itself.

  Scenario: The packed package is used without the SPIFFE client
    Given a project that installs the packed Connect package without declaring the SPIFFE client
    Then the project holds no SPIFFE client
    And the entries ".", "./retry", "./web" and "./core" import
    And those entries type-check
    And those entries bundle for the browser
    And no module or declaration those entries reach references the SPIFFE client
    And the web entry there builds a transport with the same operations as the workspace one

  Scenario: The Node entry is refused without the SPIFFE client
    Given a Node project that installs the packed Connect package and its Node transport without declaring the SPIFFE client
    Then the project holds no SPIFFE client
    When the project imports the entry "./node"
    Then the import is refused, naming the SPIFFE client
    And the workspace Node entry, beside its SPIFFE client, builds a transport

  Scenario: A CommonJS caller requires the packed package
    Given a Node project that installs the packed Connect package with the SPIFFE client and both transports
    Then a CommonJS module there requires the entries ".", "./retry", "./web", "./node" and "./core"
    And the web entry required there builds a transport with the same operations as the workspace one
