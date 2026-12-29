# SPDX-License-Identifier: MIT
@library @connect
Feature: Operator peer

  An operator holds a credential and no workload identity. Its transport sends
  the request's authorization, and no other credential, to a workload of the
  fleet. Where a server ID is given, only a peer certified under that exact
  SPIFFE ID is admitted, whatever host it names: by a root of the anchor, or
  through intermediates naming the bare trust domain or the organization that
  holds the ID. Origin's names pass no intermediate and the edge's name only
  trust domain ones. With
  no server ID, only a certificate naming the URL host, without any workload
  authority between it and the anchor, is admitted. No client certificate is
  sent and TLS sessions are never resumed. A refusal names its code.

  The Rust operator transport speaks HTTP/2 only, so the HTTP/1.1 rows are
  TypeScript's.

  @state:happy
  Scenario Outline: An operator sends its authorization to the fleet peer a root certified with the SPIFFE ID
    Given the CA "root"
    And a fleet peer "the peer" presenting the SPIFFE IDs "spiffe://prod/ns/auth/svc/origin" issued by the CA "root"
    And an operator transport for "spiffe://prod/ns/auth/svc/origin" on the server anchor of the CAs "root"
    And the operator speaks HTTP "<http>"
    When the workload calls the fleet peer "the peer" carrying "authorization"
    Then every call succeeds
    And the peer "the peer" received the authorization "opaque-test-value" and no other

    Examples:
      | http |
      | 2    |

    @typescript
    Examples:
      | http |
      | 1.1  |

  @state:happy
  Scenario Outline: An operator with no server ID sends its authorization to a fleet peer certified for its host name through an intermediate
    Given the CA "root"
    And an intermediate CA "issuing" issued by the CA "root"
    And a fleet peer "the peer" presenting a certificate for its host name issued by the CA "issuing"
    And an operator transport with no server ID on the server anchor of the CAs "root,issuing"
    And the operator speaks HTTP "<http>"
    When the workload calls the fleet peer "the peer" carrying "authorization"
    Then every call succeeds
    And the peer "the peer" received the authorization "opaque-test-value" and no other

    Examples:
      | http |
      | 2    |

    @typescript
    Examples:
      | http |
      | 1.1  |

  @state:happy
  Scenario Outline: An operator with no server ID sends its authorization to the fleet peer whose certificate names the host
    Given the CA "root"
    And a fleet peer "the peer" presenting a certificate for its host name issued by the CA "root"
    And an operator transport with no server ID on the server anchor of the CAs "root"
    And the operator speaks HTTP "<http>"
    When the workload calls the fleet peer "the peer" carrying "authorization"
    Then every call succeeds
    And the peer "the peer" received the authorization "opaque-test-value" and no other

    Examples:
      | http |
      | 2    |

    @typescript
    Examples:
      | http |
      | 1.1  |

  @state:error
  Scenario Outline: An operator with no server ID refuses a certificate naming another host
    Given the CA "root"
    And a fleet peer "the peer" presenting a certificate for the host name "elsewhere" issued by the CA "root"
    And an operator transport with no server ID on the server anchor of the CAs "root"
    And the operator speaks HTTP "<http>"
    When the workload calls the fleet peer "the peer" carrying "authorization"
    Then the call is refused with "PEER_IDENTITY_REFUSED" as "unavailable"
    And the peer "the peer" handled no request
    And the peer "the peer" accepted 1 connection

    Examples:
      | http |
      | 2    |

    @typescript
    Examples:
      | http |
      | 1.1  |

  @state:error
  Scenario Outline: An operator with no server ID refuses a host name certified by a CA outside its server anchor
    Given the CA "root"
    And the CA "unrelated"
    And a fleet peer "the peer" presenting a certificate for its host name issued by the CA "unrelated"
    And an operator transport with no server ID on the server anchor of the CAs "root"
    And the operator speaks HTTP "<http>"
    When the workload calls the fleet peer "the peer" carrying "authorization"
    Then the call is refused because the anchor does not vouch for the peer
    And the peer "the peer" handled no request
    And the peer "the peer" accepted 1 connection

    Examples:
      | http |
      | 2    |

    @typescript
    Examples:
      | http |
      | 1.1  |

  @state:error
  Scenario Outline: An operator with no server ID refuses a host name certified under a workload authority
    Given the CA "root"
    And an intermediate CA "workloads" naming "spiffe://prod" issued by the CA "root"
    And a fleet peer "the peer" presenting a certificate for its host name issued by the CA "workloads"
    And an operator transport with no server ID on the server anchor of the CAs "root,workloads"
    And the operator speaks HTTP "<http>"
    When the workload calls the fleet peer "the peer" carrying "authorization"
    Then the call is refused with "PEER_IDENTITY_REFUSED" as "unavailable"
    And the peer "the peer" handled no request
    And the peer "the peer" accepted 1 connection

    Examples:
      | http |
      | 2    |

    @typescript
    Examples:
      | http |
      | 1.1  |

  @state:happy
  Scenario: An operator reaches the fleet peer on the transport's default HTTP version
    Given the CA "root"
    And a fleet peer "the peer" presenting the SPIFFE IDs "spiffe://prod/ns/auth/svc/origin" issued by the CA "root"
    And an operator transport for "spiffe://prod/ns/auth/svc/origin" on the server anchor of the CAs "root"
    When the workload calls the fleet peer "the peer" carrying "authorization" on the default HTTP version
    Then every call succeeds
    And the peer "the peer" received the authorization "opaque-test-value" and no other
    And the peer "the peer" was reached over h2

  @state:happy
  Scenario Outline: An operator never resumes a TLS session
    Given the CA "root"
    And a fleet peer "the peer" presenting the SPIFFE IDs "spiffe://prod/ns/auth/svc/origin" issued by the CA "root"
    And the peer "the peer" closes each connection after one call
    And an operator transport for "spiffe://prod/ns/auth/svc/origin" on the server anchor of the CAs "root"
    And the operator speaks HTTP "<http>"
    And the workload has called the fleet peer "the peer" 2 times
    When the workload calls the fleet peer "the peer" carrying "authorization"
    Then every call succeeds
    And the peer "the peer" completed at least 2 full handshakes and no resumed one

    Examples:
      | http |
      | 2    |

    @typescript
    Examples:
      | http |
      | 1.1  |

  @state:error
  Scenario Outline: An operator refuses a fleet name that resolves only to an address never dialed
    Given the CA "root"
    And a fleet peer "the peer" presenting the SPIFFE IDs "spiffe://prod/ns/auth/svc/origin" issued by the CA "root"
    And an operator transport for "spiffe://prod/ns/auth/svc/origin" on the server anchor of the CAs "root"
    And the operator speaks HTTP "<http>"
    When the workload calls the peer "the peer" at a fleet name resolving only to "<address>"
    Then the call is refused with "PEER_DESTINATION_REFUSED" as "failed_precondition"
    And the peer "the peer" accepted 0 connections

    Examples:
      | address         | http |
      | 127.0.0.1       | 2    |
      | 169.254.169.254 | 2    |

    @typescript
    Examples:
      | address         | http |
      | 127.0.0.1       | 1.1  |
      | 169.254.169.254 | 1.1  |

  @state:error
  Scenario Outline: An operator refuses a host name certified under a workload authority
    Given the CA "root"
    And an intermediate CA "workloads" naming "spiffe://prod" issued by the CA "root"
    And a fleet peer "the peer" presenting a certificate for its host name issued by the CA "workloads"
    And an operator transport for "spiffe://prod/ns/auth/svc/origin" on the server anchor of the CAs "root,workloads"
    And the operator speaks HTTP "<http>"
    When the workload calls the fleet peer "the peer" carrying "authorization"
    Then the call is refused with "PEER_IDENTITY_REFUSED" as "unavailable"
    And the peer "the peer" handled no request
    And the peer "the peer" accepted 1 connection

    Examples:
      | http |
      | 2    |

    @typescript
    Examples:
      | http |
      | 1.1  |

  @state:happy
  Scenario Outline: An operator admits a fleet peer whose first offered chain passes the rule
    Given the CA "root"
    And an intermediate CA "workloads" naming "spiffe://prod" issued by the CA "root"
    And an intermediate CA "plain" holding the name and key of the CA "workloads", issued by the CA "root"
    And a fleet peer "the peer" presenting a certificate for its host name and then the CAs "plain,workloads"
    And an operator transport with no server ID on the server anchor of the CAs "root"
    And the operator speaks HTTP "<http>"
    When the workload calls the fleet peer "the peer" carrying "authorization"
    Then every call succeeds
    And the peer "the peer" received the authorization "opaque-test-value" and no other

    Examples:
      | http |
      | 2    |

    @typescript
    Examples:
      | http |
      | 1.1  |

  # A TLS stack that walks one path hands the rule that path alone. It may refuse
  # what a judge of every path admits, never the reverse.
  @state:error
  Scenario Outline: An operator whose first offered chain is refused is admitted only where every path is judged
    Given the CA "root"
    And an intermediate CA "workloads" naming "spiffe://prod" issued by the CA "root"
    And an intermediate CA "plain" holding the name and key of the CA "workloads", issued by the CA "root"
    And a fleet peer "the peer" presenting a certificate for its host name and then the CAs "workloads,plain"
    And an operator transport with no server ID on the server anchor of the CAs "root"
    And the operator speaks HTTP "<http>"
    When the workload calls the fleet peer "the peer" carrying "authorization"
    Then a host judging every path admits the call and a host judging one path refuses it with "PEER_IDENTITY_REFUSED"

    Examples:
      | http |
      | 2    |

    @typescript
    Examples:
      | http |
      | 1.1  |

  @state:happy
  Scenario Outline: An operator admits the SPIFFE ID certified below an intermediate that may vouch for it
    Given the CA "root"
    And an intermediate CA "issuing" naming "<authority>" issued by the CA "root"
    And a fleet peer "the peer" presenting the SPIFFE IDs "<id>" issued by the CA "issuing"
    And an operator transport for "<id>" on the server anchor of the CAs "root,issuing"
    And the operator speaks HTTP "<http>"
    When the workload calls the fleet peer "the peer" carrying "authorization"
    Then every call succeeds
    And the peer "the peer" received the authorization "opaque-test-value" and no other

    Examples:
      | authority            | id                                | http |
      | spiffe://prod        | spiffe://prod/ns/auth/svc/origin  | 2    |
      | spiffe://prod/o/acme | spiffe://prod/o/acme/svc/api      | 2    |
      | spiffe://prod        | spiffe://prod/svc/quorumauth-edge | 2    |

    @typescript
    Examples:
      | authority            | id                                | http |
      | spiffe://prod        | spiffe://prod/ns/auth/svc/origin  | 1.1  |
      | spiffe://prod/o/acme | spiffe://prod/o/acme/svc/api      | 1.1  |
      | spiffe://prod        | spiffe://prod/svc/quorumauth-edge | 1.1  |

  @state:error
  Scenario Outline: An operator refuses the SPIFFE ID certified below an intermediate that may not vouch for it
    Given the CA "root"
    And an intermediate CA "issuing" naming "<authority>" issued by the CA "root"
    And a fleet peer "the peer" presenting the SPIFFE IDs "<id>" issued by the CA "issuing"
    And an operator transport for "<id>" on the server anchor of the CAs "root,issuing"
    And the operator speaks HTTP "<http>"
    When the workload calls the fleet peer "the peer" carrying "authorization"
    Then the call is refused with "PEER_IDENTITY_REFUSED" as "unavailable"
    And the peer "the peer" handled no request
    And the peer "the peer" accepted 1 connection

    Examples:
      | authority             | id                                       | http |
      | spiffe://prod/o/other | spiffe://prod/o/acme/svc/api             | 2    |
      | spiffe://elsewhere    | spiffe://prod/o/acme/svc/api             | 2    |
      | spiffe://prod/svc/ca  | spiffe://prod/o/acme/svc/api             | 2    |
      | spiffe://prod         | spiffe://prod/svc/quorumauth             | 2    |
      | spiffe://prod         | spiffe://prod/svc/quorumauth-origin      | 2    |
      | spiffe://prod/o/acme  | spiffe://prod/o/acme/svc/quorumauth-edge | 2    |

    @typescript
    Examples:
      | authority             | id                                       | http |
      | spiffe://prod/o/other | spiffe://prod/o/acme/svc/api             | 1.1  |
      | spiffe://elsewhere    | spiffe://prod/o/acme/svc/api             | 1.1  |
      | spiffe://prod/svc/ca  | spiffe://prod/o/acme/svc/api             | 1.1  |
      | spiffe://prod         | spiffe://prod/svc/quorumauth             | 1.1  |
      | spiffe://prod         | spiffe://prod/svc/quorumauth-origin      | 1.1  |
      | spiffe://prod/o/acme  | spiffe://prod/o/acme/svc/quorumauth-edge | 1.1  |

  @state:error
  Scenario Outline: An operator refuses the SPIFFE ID certified below an intermediate with no scope
    Given the CA "root"
    And an intermediate CA "issuing" issued by the CA "root"
    And a fleet peer "the peer" presenting the SPIFFE IDs "<id>" issued by the CA "issuing"
    And an operator transport for "<id>" on the server anchor of the CAs "root,issuing"
    And the operator speaks HTTP "<http>"
    When the workload calls the fleet peer "the peer" carrying "authorization"
    Then the call is refused with "PEER_IDENTITY_REFUSED" as "unavailable"
    And the peer "the peer" handled no request
    And the peer "the peer" accepted 1 connection

    Examples:
      | id                           | http |
      | spiffe://prod/o/acme/svc/api | 2    |

    @typescript
    Examples:
      | id                           | http |
      | spiffe://prod/o/acme/svc/api | 1.1  |

  @state:error
  Scenario Outline: An operator refuses another SPIFFE ID certified below the organization's intermediate
    Given the CA "root"
    And an intermediate CA "issuing" naming "spiffe://prod/o/acme" issued by the CA "root"
    And a fleet peer "the peer" presenting the SPIFFE IDs "<id>-other" issued by the CA "issuing"
    And an operator transport for "<id>" on the server anchor of the CAs "root,issuing"
    And the operator speaks HTTP "<http>"
    When the workload calls the fleet peer "the peer" carrying "authorization"
    Then the call is refused with "PEER_IDENTITY_REFUSED" as "unavailable"
    And the peer "the peer" handled no request
    And the peer "the peer" accepted 1 connection

    Examples:
      | id                           | http |
      | spiffe://prod/o/acme/svc/api | 2    |

    @typescript
    Examples:
      | id                           | http |
      | spiffe://prod/o/acme/svc/api | 1.1  |

  @state:error
  Scenario Outline: An operator refuses the SPIFFE ID certified by a CA outside its server anchor
    Given the CA "root"
    And the CA "unrelated"
    And a fleet peer "the peer" presenting the SPIFFE IDs "<id>" issued by the CA "unrelated"
    And an operator transport for "<id>" on the server anchor of the CAs "root"
    And the operator speaks HTTP "<http>"
    When the workload calls the fleet peer "the peer" carrying "authorization"
    Then the call is refused because the anchor does not vouch for the peer
    And the peer "the peer" handled no request
    And the peer "the peer" accepted 1 connection

    Examples:
      | id                           | http |
      | spiffe://prod/o/acme/svc/api | 2    |

    @typescript
    Examples:
      | id                           | http |
      | spiffe://prod/o/acme/svc/api | 1.1  |

  @state:error
  Scenario Outline: An operator refuses a fleet peer with no host name and not exactly the SPIFFE ID
    Given the CA "root"
    And a fleet peer "the peer" presenting the SPIFFE IDs "<presented>" issued by the CA "root"
    And an operator transport for "spiffe://prod/ns/auth/svc/origin" on the server anchor of the CAs "root"
    And the operator speaks HTTP "<http>"
    When the workload calls the fleet peer "the peer" carrying "authorization"
    Then the call is refused with "PEER_IDENTITY_REFUSED" as "unavailable"
    And the peer "the peer" handled no request
    And the peer "the peer" accepted 1 connection

    Examples:
      | presented                                                        | http |
      | spiffe://prod/ns/auth/svc/other                                  | 2    |
      | spiffe://prod/ns/auth/svc/origin,spiffe://prod/ns/auth/svc/other | 2    |

    @typescript
    Examples:
      | presented                                                        | http |
      | spiffe://prod/ns/auth/svc/other                                  | 1.1  |
      | spiffe://prod/ns/auth/svc/origin,spiffe://prod/ns/auth/svc/other | 1.1  |

  @state:error
  Scenario Outline: An operator with a server ID refuses a certificate that names the host without the SPIFFE ID
    Given the CA "root"
    And a fleet peer "the peer" presenting a certificate for its host name issued by the CA "root"
    And an operator transport for "spiffe://prod/ns/auth/svc/origin" on the server anchor of the CAs "root"
    And the operator speaks HTTP "<http>"
    When the workload calls the fleet peer "the peer" carrying "authorization"
    Then the call is refused with "PEER_IDENTITY_REFUSED" as "unavailable"
    And the peer "the peer" handled no request
    And the peer "the peer" accepted 1 connection

    Examples:
      | http |
      | 2    |

    @typescript
    Examples:
      | http |
      | 1.1  |

  @state:error
  Scenario Outline: An operator refuses cleartext
    Given the CA "root"
    And a fleet peer "the peer" presenting the SPIFFE IDs "spiffe://prod/ns/auth/svc/origin" issued by the CA "root"
    And an operator transport for "spiffe://prod/ns/auth/svc/origin" on the server anchor of the CAs "root"
    And the operator speaks HTTP "<http>"
    When the workload calls the fleet peer "the peer" over "http"
    Then the call is refused with "INSECURE_ANCHORED_PEER" as "failed_precondition"
    And the peer "the peer" accepted 0 connections

    Examples:
      | http |
      | 2    |

    @typescript
    Examples:
      | http |
      | 1.1  |

  @state:error
  Scenario Outline: An operator refuses a destination outside the fleet or with userinfo
    Given the CA "root"
    And a fleet peer "the peer" presenting the SPIFFE IDs "spiffe://prod/ns/auth/svc/origin" issued by the CA "root"
    And an operator transport for "spiffe://prod/ns/auth/svc/origin" on the server anchor of the CAs "root"
    And the operator speaks HTTP "<http>"
    When the workload calls the peer "the peer" at "<url>"
    Then the call is refused with "<code>" as "failed_precondition"
    And the peer "the peer" accepted 0 connections

    Examples:
      | url                                               | code                     | http |
      | https://example.com:$PORT/test.v1.Echo/Call       | PEER_DESTINATION_REFUSED | 2    |
      | https://$IP:$PORT/test.v1.Echo/Call               | PEER_DESTINATION_REFUSED | 2    |
      | https://user:secret@$FLEET:$PORT/test.v1.Echo/Call | INSECURE_ANCHORED_PEER   | 2    |
      | https://@$FLEET:$PORT/test.v1.Echo/Call            | INSECURE_ANCHORED_PEER   | 2    |
      | https:user:secret@$FLEET:$PORT                     | INSECURE_ANCHORED_PEER   | 2    |
      | https://$FLEET:0/test.v1.Echo/Call                 | PEER_DESTINATION_REFUSED | 2    |
      | https://127.1:$PORT/test.v1.Echo/Call              | PEER_DESTINATION_REFUSED | 2    |
      | https://0x7f000001:$PORT/test.v1.Echo/Call         | PEER_DESTINATION_REFUSED | 2    |
      | https:$FLEET                                       | INSECURE_ANCHORED_PEER   | 2    |
      | https:@$FLEET:$PORT                                | INSECURE_ANCHORED_PEER   | 2    |
      | https://$FLEET:65536/test.v1.Echo/Call             | PEER_DESTINATION_REFUSED | 2    |
      | https://$FLEET:abc/test.v1.Echo/Call               | PEER_DESTINATION_REFUSED | 2    |

    @typescript
    Examples:
      | url                                               | code                     | http |
      | https://example.com:$PORT/test.v1.Echo/Call       | PEER_DESTINATION_REFUSED | 1.1  |
      | https://$IP:$PORT/test.v1.Echo/Call               | PEER_DESTINATION_REFUSED | 1.1  |
      | https://user:secret@$FLEET:$PORT/test.v1.Echo/Call | INSECURE_ANCHORED_PEER   | 1.1  |
      | https://@$FLEET:$PORT/test.v1.Echo/Call            | INSECURE_ANCHORED_PEER   | 1.1  |
      | https:user:secret@$FLEET:$PORT                     | INSECURE_ANCHORED_PEER   | 1.1  |
      | https://$FLEET:0/test.v1.Echo/Call                 | PEER_DESTINATION_REFUSED | 1.1  |
      | https://127.1:$PORT/test.v1.Echo/Call              | PEER_DESTINATION_REFUSED | 1.1  |
      | https://0x7f000001:$PORT/test.v1.Echo/Call         | PEER_DESTINATION_REFUSED | 1.1  |
      | https:$FLEET                                       | INSECURE_ANCHORED_PEER   | 1.1  |
      | https:@$FLEET:$PORT                                | INSECURE_ANCHORED_PEER   | 1.1  |
      | https://$FLEET:65536/test.v1.Echo/Call             | PEER_DESTINATION_REFUSED | 1.1  |
      | https://$FLEET:abc/test.v1.Echo/Call               | PEER_DESTINATION_REFUSED | 1.1  |

  @state:error
  Scenario Outline: An operator whose anchor roots have all expired refuses every call
    Given the CA "old" that expired in 2001
    And a fleet peer "the peer" presenting a certificate for its host name issued by the CA "old"
    And an operator transport with no server ID on the server anchor of the CAs "old"
    And the operator speaks HTTP "<http>"
    When the workload calls the fleet peer "the peer" carrying "authorization"
    Then the call is refused with "UNUSABLE_ANCHOR" as "failed_precondition"
    And the peer "the peer" accepted 0 connections

    Examples:
      | http |
      | 2    |

    @typescript
    Examples:
      | http |
      | 1.1  |

  @state:error
  Scenario Outline: An operator judges another credential before the destination
    Given the CA "root"
    And a fleet peer "the peer" presenting the SPIFFE IDs "spiffe://prod/ns/auth/svc/origin" issued by the CA "root"
    And an operator transport for "spiffe://prod/ns/auth/svc/origin" on the server anchor of the CAs "root"
    And the operator speaks HTTP "<http>"
    When the workload calls the peer "the peer" at "https://example.com:$PORT/test.v1.Echo/Call" carrying "cookie"
    Then the call is refused as the client's own verdict
    And the peer "the peer" accepted 0 connections

    Examples:
      | http |
      | 2    |

    @typescript
    Examples:
      | http |
      | 1.1  |

  @state:error
  Scenario Outline: An operator refuses a request that carries another credential
    Given the CA "root"
    And a fleet peer "the peer" presenting the SPIFFE IDs "spiffe://prod/ns/auth/svc/origin" issued by the CA "root"
    And an operator transport for "spiffe://prod/ns/auth/svc/origin" on the server anchor of the CAs "root"
    And the operator speaks HTTP "<http>"
    When the workload calls the fleet peer "the peer" carrying "<credential>"
    Then the call is refused as the client's own verdict
    And the peer "the peer" accepted 0 connections

    Examples:
      | credential                 | http |
      | cookie                     | 2    |
      | brefwiz-relayed-credential | 2    |
      | x-csrf-token               | 2    |

    @typescript
    Examples:
      | credential                 | http |
      | cookie                     | 1.1  |
      | brefwiz-relayed-credential | 1.1  |
      | x-csrf-token               | 1.1  |

  @state:error
  Scenario Outline: An operator transport refuses a second identity beside its own
    Given the CA "root"
    And the client identity "the caller"
    And a fleet peer "the peer" presenting the SPIFFE IDs "spiffe://prod/ns/auth/svc/origin" issued by the CA "root"
    And an operator transport for "spiffe://prod/ns/auth/svc/origin" on the server anchor of the CAs "root"
    And the operator speaks HTTP "<http>"
    When the workload calls the fleet peer "the peer" carrying "<identity>"
    Then the second identity is refused
    And the peer "the peer" accepted 0 connections

    Examples:
      | identity              | http |
      | a client presentation | 2    |
      | a pinned peer set     | 2    |

    @typescript
    Examples:
      | identity              | http |
      | a client presentation | 1.1  |
      | a pinned peer set     | 1.1  |

  @state:error
  Scenario Outline: An operator refuses a fleet peer whose chain does not verify
    Given the CA "root"
    And a fleet peer "the peer" presenting a host name certificate that "<fault>" under the CA "root"
    And an operator transport with no server ID on the server anchor of the CAs "root"
    And the operator speaks HTTP "<http>"
    When the workload calls the fleet peer "the peer" carrying "authorization"
    Then the call is refused with "PEER_ANCHOR_REFUSED" as "unavailable"
    And the peer "the peer" handled no request
    And the peer "the peer" accepted 1 connection

    Examples:
      | fault                                    | http |
      | has expired                              | 2    |
      | is not yet valid                         | 2    |
      | has a forged signature                   | 2    |
      | is self-signed                           | 2    |
      | is not for server authentication         | 2    |
      | exceeds a path length                    | 2    |
      | is outside a name constraint             | 2    |
      | is issued by a certificate that is no CA | 2    |
      | is itself a CA                           | 2    |
      | lacks the digitalSignature key usage     | 2    |
      | is issued by a CA lacking keyCertSign    | 2    |
      | carries only the Microsoft SGC usage     | 2    |

    @typescript
    Examples:
      | fault                                    | http |
      | has expired                              | 1.1  |
      | is not yet valid                         | 1.1  |
      | has a forged signature                   | 1.1  |
      | is self-signed                           | 1.1  |
      | is not for server authentication         | 1.1  |
      | exceeds a path length                    | 1.1  |
      | is outside a name constraint             | 1.1  |
      | is issued by a certificate that is no CA | 1.1  |
      | is itself a CA                           | 1.1  |
      | lacks the digitalSignature key usage     | 1.1  |
      | is issued by a CA lacking keyCertSign    | 1.1  |
      | carries only the Microsoft SGC usage     | 1.1  |

  @state:error
  Scenario Outline: An operator refuses a SPIFFE ID that is not exact before any connection
    Given the CA "root"
    And a fleet peer "the peer" presenting a certificate for its host name issued by the CA "root"
    And an operator transport for "<id>" on the server anchor of the CAs "root"
    And the operator speaks HTTP "<http>"
    When the workload calls the fleet peer "the peer" carrying "authorization"
    Then the operator's SPIFFE ID is refused
    And the peer "the peer" accepted 0 connections

    Examples:
      | id                                | http |
      | spiffe://prod/ns/auth/svc/*       | 2    |
      | spiffe://*/ns/auth/svc/origin     | 2    |
      | https://prod/ns/auth/svc/origin   | 2    |
      | spiffe:///ns/auth/svc/origin      | 2    |
      | spiffe://prod/ns//svc/origin      | 2    |
      | spiffe://prod/ns/auth/svc/origin/ | 2    |
      | spiffe://prod/ns/./svc/origin     | 2    |
      | spiffe://prod/ns/../svc/origin    | 2    |
      | spiffe://prod/ns/auth/svc/a?b=c   | 2    |
      | spiffe://prod/ns/auth/svc/a#b     | 2    |
      | spiffe://prod/ns/auth/svc/a%2Fb   | 2    |
      | spiffe://Prod/ns/auth/svc/origin  | 2    |
      | spiffe://prod:443/ns/auth/origin  | 2    |
      | spiffe://user@prod/ns/origin      | 2    |
      |                                   | 2    |

    @typescript
    Examples:
      | id                                | http |
      | spiffe://prod/ns/auth/svc/*       | 1.1  |
      | spiffe://*/ns/auth/svc/origin     | 1.1  |
      | https://prod/ns/auth/svc/origin   | 1.1  |
      | spiffe:///ns/auth/svc/origin      | 1.1  |
      | spiffe://prod/ns//svc/origin      | 1.1  |
      | spiffe://prod/ns/auth/svc/origin/ | 1.1  |
      | spiffe://prod/ns/./svc/origin     | 1.1  |
      | spiffe://prod/ns/../svc/origin    | 1.1  |
      | spiffe://prod/ns/auth/svc/a?b=c   | 1.1  |
      | spiffe://prod/ns/auth/svc/a#b     | 1.1  |
      | spiffe://prod/ns/auth/svc/a%2Fb   | 1.1  |
      | spiffe://Prod/ns/auth/svc/origin  | 1.1  |
      | spiffe://prod:443/ns/auth/origin  | 1.1  |
      | spiffe://user@prod/ns/origin      | 1.1  |
      |                                   | 1.1  |

  @state:error
  Scenario Outline: An operator refuses a bundle that is not a set of CAs before any connection
    Given the CA "root"
    When the workload builds an operator transport on a server anchor from a bundle holding "<content>"
    Then the operator's bundle is refused

    Examples:
      | content                                |
      | nothing                                |
      | only a leaf certificate                |
      | the CA and a leaf certificate          |
      | a certificate with no basicConstraints |
      | seventeen certificates                 |
      | more than 64 KiB                       |
      | the CA and a private key block         |
      | the CA and a truncated block           |
      | an intermediate CA without its root    |
