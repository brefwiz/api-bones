# SPDX-License-Identifier: MIT
@library @connect @rust-sdk-only
Feature: Fleet connection bound

  A workload that opens a channel to a peer inside the fleet gives up on
  establishing the connection after a fixed bound, well inside a one second
  call budget, instead of waiting out a transport default measured in
  seconds. The failure says it happened while connecting, so a caller can tell
  it from one that happened after the request was on the wire. The failure
  message does not name the peer's address, so a message that reaches a
  caller's log or a host application never carries a fleet-internal address;
  the address goes to a debug log of the transport.

  A connection the peer ends with a GOAWAY that carries no error is replaced
  before the next call needs it, so that call opens no connection of its own.
  A GOAWAY that carries an error code is the peer refusing the connection, so
  no successor is dialed ahead of a call: the next call opens its own under
  the same bound.

  Scenario: A peer that accepts the connection and never answers is given up on within the budget
    Given a fleet peer that accepts connections and never answers
    When the workload calls it over a fleet client
    Then the call fails within one second
    And the failure is reported as a failure to connect
    And the failure message names no peer address

  Scenario: The failure names the phase that was still running when the bound was reached
    Given a fleet peer that accepts connections and never answers
    When the workload calls it over a fleet client
    Then the failure names the dns and tcp phases by their cost
    And the failure names the tls phase as still running
    And the failure is reported as a failure to connect

  Scenario: The failure says how long the establishment waited to be scheduled and how loaded the driver was
    Given a fleet peer that accepts connections and never answers
    When the workload calls it over a fleet client
    Then the failure names when the establishment was first run and the driver's load
    And the failure is reported as a failure to connect

  Scenario: A peer that refuses the connection fails fast
    Given a fleet peer that refuses connections
    When the workload calls it over a fleet client
    Then the call fails within one second
    And the failure is reported as a failure to connect
    And the failure message names no peer address

  Scenario: A failure that is not about connecting is not reported as one
    Given a fleet peer that answers every call with a failure
    When the workload calls it over a fleet client
    Then the failure is not reported as a failure to connect

  Scenario: Giving up on a peer is logged as a warning that names the peer without its credentials
    Given a fleet peer that accepts connections and never answers
    And the peer is addressed by a URL carrying credentials and a path
    When the workload calls it over a fleet client
    Then the failure is reported as a failure to connect
    And the bound-exceeded event is a warning naming the peer, the bound and the phases
    And the bound-exceeded event carries the scheduling report the failure carries
    And no event carries the credentials or the path

  Scenario: Establishing a connection is logged at debug level without the peer's credentials
    Given a fleet peer that answers every call with a failure
    And the peer is addressed by a URL carrying credentials and a path
    When the workload calls it over a fleet client
    Then the failure is not reported as a failure to connect
    And the established event is a debug event naming the peer and the phases
    And no event carries the credentials or the path

  Scenario: A peer that ends its connection is replaced before the next call needs it
    Given a fleet peer that ends its first connection with a GOAWAY after its first call
    And the peer is addressed by a URL carrying credentials and a path
    And the workload has called it once over a fleet http transport
    And the peer has accepted a successor connection with no call in flight
    And the client has logged that it replaced the connection
    When the workload calls it again over the same fleet http transport
    Then the call succeeds
    And the peer accepted no connection while the call ran
    And a connection_replaced event names the peer with reason drain
    And no event carries the credentials or the path

  Scenario: A GOAWAY carrying an error code is not answered by a successor ahead of the next call
    Given a fleet peer that ends its first connection with an error-coded GOAWAY after its first call
    And the workload has called it once over a fleet http transport
    And the client has logged that the peer refused its connection with a GOAWAY
    When the workload calls it again over the same fleet http transport
    Then the call succeeds
    And the peer accepted one connection while the call ran
    And the peer accepted no successor connection ahead of the call
    And a connection_refused_by_goaway event names the peer and says the replacement was suppressed
    And the connection was established once for each call
