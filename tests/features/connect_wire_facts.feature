# SPDX-License-Identifier: MIT
@library @connect
Feature: Socket facts of a failed call

  A reset line alone does not say whether the request left, over which
  connection, under which TLS session or as which workload. A failure that
  arose after the transport started a dial or picked a pooled connection of its
  own carries those facts, with no setup by the caller. Under Node that is a
  call the host exchange carries; one that goes to the host's `fetch` carries
  none. Each table lists every fact present on the failure; a fact it does not
  list is absent.

  Scenario: S1 A reset after the request was written on a fresh connection
    Given a TLS 1.3 peer that resets the connection once it has read the request
    When the caller calls the peer
    Then the call fails with the Connect code "unavailable"
    And the socket facts are exactly
      | remote        | the peer            |
      | stage         | after_request_write |
      | tls_version   | TLSv1.3             |
      | alpn          | h2                  |
      | bytes_written | positive            |
      | bytes_read    | positive            |
      | error_code    | connection_reset    |
      | presented     | the caller identity |

  Scenario: S2 A reset after the request was written on a reused connection
    Given a TLS 1.3 peer that answers one call and resets the connection on the next
    And the caller's first call to the peer succeeded
    When the caller calls the peer
    Then the call fails with the Connect code "unavailable"
    And the socket facts are exactly
      | remote        | the peer                   |
      | stage         | reused_after_request_write |
      | tls_version   | TLSv1.3                    |
      | alpn          | h2                         |
      | bytes_written | positive                   |
      | bytes_read    | positive                   |
      | error_code    | connection_reset           |
      | presented     | the caller identity        |

  Scenario: S3 A handshake the peer refuses after the client certificate
    Given a TLS 1.2 peer that refuses the client certificate during the handshake
    When the caller calls the peer
    Then the call fails with the Connect code "unavailable"
    And the socket facts are exactly
      | remote        | the peer            |
      | stage         | tls_handshake       |
      | bytes_written | positive            |
      | bytes_read    | positive            |
      | error_code    | tls_alert           |
      | presented     | the caller identity |

  Scenario: S4 A refused TCP connection
    Given a port nothing listens on
    When the caller calls the peer
    Then the call fails with the Connect code "unavailable"
    And the socket facts are exactly
      | remote     | the peer           |
      | stage      | tcp_connect        |
      | error_code | connection_refused |

  Scenario: S5 A server stream reset after the response head
    Given a TLS 1.3 peer that sends one stream item and then resets the stream
    And the caller opens a server stream to the peer
    And the caller reads one item
    When the caller reads past it
    Then the call fails with the Connect code "internal"
    And the socket facts are exactly
      | remote        | the peer            |
      | stage         | after_response_head |
      | tls_version   | TLSv1.3             |
      | alpn          | h2                  |
      | bytes_written | positive            |
      | bytes_read    | positive            |
      | error_code    | h2_internal_error   |
      | presented     | the caller identity |

  Scenario: S6 A failure the server answered carries no facts
    Given a TLS 1.3 peer that denies every call
    When the caller calls the peer
    Then the call fails with the Connect code "permission_denied"
    And the failure carries no socket facts

  Scenario: S6b A hop's own 504 states the hop headers and no credential
    Given a TLS 1.3 peer behind a gateway that times out with HTTP 504
    When the caller calls the peer
    Then the call fails with the Connect code "unavailable"
    And the failure's hop headers are exactly
      | content-type                  | text/html         |
      | server                        | envoy             |
      | via                           | 1.1 fault-gateway |
      | x-request-id                  | req-504           |
      | x-envoy-upstream-service-time | 15000             |

  Scenario: S7 A refusal before any dial carries no facts
    Given an in-fleet peer named over cleartext HTTP
    When the caller calls the peer
    Then the call fails with the Connect code "failed_precondition"
    And the call is refused as "INSECURE_IN_FLEET"
    And the failure carries no socket facts

  Scenario: S8 The facts render as one log line, identical on every target
    Given the socket facts
      | remote        | 192.0.2.10:8443                                                  |
      | stage         | after_request_write                                              |
      | tls_version   | TLSv1.3                                                          |
      | alpn          | h2                                                               |
      | bytes_written | 1024                                                             |
      | bytes_read    | 2048                                                             |
      | error_code    | connection_reset                                                 |
      | spiffe_id     | spiffe://test.local/caller                                       |
      | leaf_sha256   | 0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef |
      | not_after     | 2090-01-01T00:00:00Z                                             |
    When the facts are rendered as a log line
    Then their log line is
      """
      remote=192.0.2.10:8443 stage=after_request_write tls_version=TLSv1.3 alpn=h2 bytes_written=1024 bytes_read=2048 error_code=connection_reset spiffe_id=spiffe://test.local/caller leaf_sha256=0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef not_after=2090-01-01T00:00:00Z
      """

  Scenario: S8b The log line of a failure states its facts in the same order
    Given a TLS 1.3 peer that resets the connection once it has read the request
    When the caller calls the peer
    Then the call fails with the Connect code "unavailable"
    And the log line of the failure states its facts in the same order

  Scenario: S9 A unary response reset after the response head
    Given a TLS 1.3 peer that sends a response head and then resets the stream
    When the caller calls the peer
    Then the call fails with the Connect code "internal"
    And the failure message is "failed to read response body: stream error received: unexpected internal error encountered"
    And the socket facts are exactly
      | remote        | the peer            |
      | stage         | after_response_head |
      | tls_version   | TLSv1.3             |
      | alpn          | h2                  |
      | bytes_written | positive            |
      | bytes_read    | positive            |
      | error_code    | h2_internal_error   |
      | presented     | the caller identity |

  Scenario: S10 A TLS 1.3 peer refuses the client certificate after its Finished
    Given a TLS 1.3 peer that refuses the client certificate after its own Finished
    When the caller calls the peer
    Then the call fails with the Connect code "unavailable"
    And the socket facts are exactly
      | remote        | the peer                                    |
      | stage         | before_request_write or after_request_write |
      | tls_version   | TLSv1.3                                     |
      | alpn          | h2                                          |
      | bytes_written | positive                                    |
      | bytes_read    | positive                                    |
      | error_code    | tls_alert                                   |
      | presented     | the caller identity                         |

  Scenario: S11 A call the caller aborts after the request was written
    Given a TLS 1.3 peer that reads the request and never answers
    When the caller calls the peer and aborts once the peer has read the request
    Then the call fails with the Connect code "canceled"
    And the call's ErrorInfo details have codes "CANCELED"
    And the socket facts are exactly
      | remote        | the peer            |
      | stage         | after_request_write |
      | tls_version   | TLSv1.3             |
      | alpn          | h2                  |
      | bytes_written | positive            |
      | bytes_read    | positive            |
      | error_code    | canceled            |
      | presented     | the caller identity |

  Scenario: S12 A peer whose certificate the caller's trust did not issue
    Given a TLS 1.3 peer whose issuer the caller does not trust
    When the caller calls a peer it cannot authenticate
    Then the certificate is refused as "unknown_issuer"

  Scenario: S13 A peer whose certificate names another address
    Given a TLS 1.3 peer whose certificate names another address
    When the caller calls a peer it cannot authenticate
    Then the certificate is refused as "not_valid_for_name"
