# SPDX-License-Identifier: MIT
@library @sdk-call @sdk-runtime-sql
Feature: The core reaches Postgres through the Node exchange

  A wasm core opens one Postgres connection through the exchange the
  package's Node entry installs, against the server DATABASE_URL names. Each
  call answers an outcome that carries the failure code, or the columns, rows
  and count. The surface is TypeScript only: a native process brings its own
  Postgres client.

  @state:happy
  Scenario: The core opens a Postgres connection through the exchange
    Given a Postgres session holding no connection
    When the core opens a Postgres connection labelled "contract" to the server
    Then the core's call succeeds

  @state:happy
  Scenario: The package names the Postgres client its exchange loads as an optional peer
    Given a Postgres session holding no connection
    When the core opens a Postgres connection labelled "contract" to the server
    Then the core's call succeeds
    And the package declares "pg" as an optional peer

  @state:happy
  Scenario: A statement answers its column names, text cells, null and count
    Given an open Postgres connection
    When the core runs "SELECT $1::int AS n, $2::text AS none, true AS yes" with the parameters '["7", null]'
    Then the statement answers '{"columns": ["n", "none", "yes"], "rows": [["7", null, "t"]], "affected": 1}'

  @state:happy
  Scenario: Ending a healthy connection reports no loss
    Given an open Postgres connection
    When the core ends the connection
    Then the core reports no loss

  @state:error
  Scenario: A statement the server refuses carries its SQLSTATE
    Given an open Postgres connection
    When the core runs "SELECT 1; SELECT 2" with the parameters '[]'
    Then the core's call fails with "42601"

  @state:error
  Scenario: A connection the server refuses carries its SQLSTATE
    Given a Postgres session holding no connection
    When the core opens a Postgres connection to a database the server does not hold
    Then the core's call fails with "3D000"

  @state:error
  Scenario: A connection nothing listens for is refused as unconnected
    Given a Postgres session holding no connection
    When the core opens a Postgres connection to a port no server listens on
    Then the core's call fails with "CONNECT"

  @state:error
  Scenario: A statement with no answer in time is a timeout that loses the connection
    Given an open Postgres connection
    When the core runs "SELECT pg_sleep(30)" and allows it 200 milliseconds
    Then the core's call fails with "TIMEOUT"
    And the host reports the connection "contract" lost because "the call was aborted"

  @state:error
  Scenario: A statement on a lost connection is refused as closed
    Given a Postgres connection lost to a late statement
    When the core runs "SELECT 1" with the parameters '[]'
    Then the core's call fails with "CLOSED"

  @state:error
  Scenario: Ending a connection a late statement lost reports the loss
    Given a Postgres connection lost to a late statement
    When the core ends the connection
    Then the core reports the loss "the call was aborted"
