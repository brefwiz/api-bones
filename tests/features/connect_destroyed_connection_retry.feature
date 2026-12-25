# SPDX-License-Identifier: MIT
@library @connect
Feature: A write failure on a destroyed connection is not replayed

  A write that fails on an established connection the transport has since
  destroyed does not prove the request never left, so it is not replayed for an
  undeclared method. The failure is one only the Node transport reports.

  Scenario: A write failure on an established connection since destroyed is not replayed for an undeclared method
    Given a TLS peer that has answered one call on a pooled connection
    And the next write on that connection fails with EPIPE and destroys it
    When the next call is sent over the Node transport for a method declared "UNSPECIFIED"
    Then the call fails with "write EPIPE"
    And the peer has received 1 request

  Scenario: A transport whose connection was destroyed answers a later call
    Given a TLS peer that has answered one call on a pooled connection
    And the next write on that connection fails with EPIPE and destroys it
    And the next call on that transport failed with "write EPIPE"
    When a later call is sent over the same Node transport
    Then the later call is answered
    And the peer has received 2 requests
