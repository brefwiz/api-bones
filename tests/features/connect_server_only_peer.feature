# SPDX-License-Identifier: MIT
@library @connect @rust-sdk-only
Feature: Server-only transport

  A Rust caller that holds an `authorization` and no client certificate reaches
  the one server its transport was built for, under the platform's root
  certificates. It sends nothing anywhere else and no other credential but the
  cookie jar of its own origin.

  @state:happy
  Scenario: The bound server receives the authorization and no client certificate
    Given a server "secrets" under a platform root
    And a server-only transport for the server "secrets"
    When the caller calls the server "secrets" with its authorization
    Then the server-only call succeeds
    And the server "secrets" received the caller's authorization
    And the server "secrets" was presented no client certificate

  @state:happy
  Scenario: A TLS session is never resumed
    Given a server "secrets" under a platform root
    And a server-only transport for the server "secrets"
    When the caller calls the server "secrets" with its authorization
    And a new server-only transport for the server "secrets" calls it
    Then the server-only call succeeds
    And the server "secrets" completed 2 full handshakes and no resumed one

  @state:error
  Scenario Outline: A peer that is not the server of the platform is refused
    Given a server "secrets" certified <certificate>
    And a server-only transport for the server "secrets"
    When the caller calls the server "secrets" with its authorization
    Then the server-only call is refused with "<code>"
    And the server "secrets" received no request

    Examples:
      | certificate                                           | code                  |
      | by a CA outside the platform roots                    | PEER_ANCHOR_REFUSED   |
      | under a platform root for another host                | PEER_IDENTITY_REFUSED |
      | under a platform root for its host and a SPIFFE ID    | PEER_IDENTITY_REFUSED |
      | under an intermediate that names a SPIFFE ID          | PEER_IDENTITY_REFUSED |

  @state:error
  Scenario Outline: A URL that is not https without userinfo is refused
    Given a server "secrets" under a platform root
    And a server-only transport for the server "secrets"
    When the caller calls <destination>
    Then the server-only call is refused with "INSECURE_ANCHORED_PEER"
    And the server "secrets" accepted no connection

    Examples:
      | destination                        |
      | the server "secrets" over http     |
      | the server "secrets" with userinfo |

  @state:error
  Scenario: A loopback destination is refused
    Given a server "local" on the loopback under a platform root
    And a server-only transport for the loopback server "local"
    When the caller calls the loopback server "local"
    Then the server-only call is refused with "PEER_DESTINATION_REFUSED"
    And the server "local" accepted no connection

  @state:error
  Scenario: An authority that is no host and port refuses every call
    Given a server "secrets" under a platform root
    And a server-only transport for the authority "user@peer"
    When the caller calls the server "secrets" with its authorization
    Then the server-only call is refused with "PEER_DESTINATION_REFUSED"
    And the server "secrets" accepted no connection

  @state:error
  Scenario Outline: Another host or port is refused
    Given a server "secrets" under a platform root
    And a server "other" under a platform root
    And a server-only transport for the server "secrets"
    When the caller calls <destination>
    Then the server-only call is refused with "PEER_DESTINATION_REFUSED"
    And the server "secrets" accepted no connection
    And the server "other" accepted no connection

    Examples:
      | destination                              |
      | the server "other" with its authorization |
      | another host on the port of "secrets"    |

  @state:error
  Scenario Outline: A request carrying another credential is refused
    Given a server "secrets" under a platform root
    And a server-only transport for the server "secrets"
    When the caller calls the server "secrets" also carrying "<credential>"
    Then the server-only call fails its precondition
    And the server "secrets" accepted no connection

    Examples:
      | credential                 |
      | cookie                     |
      | brefwiz-relayed-credential |
      | x-csrf-token               |
      | client presentation        |
      | pinned peer set            |
      | cookie jar of another origin |
