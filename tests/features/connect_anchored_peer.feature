# SPDX-License-Identifier: MIT
@library @connect @rust-sdk-only
Feature: Anchored peer

  A Rust caller that must reach a peer outside the fleet, one that holds no
  SVID of the caller's trust domain, supplies the CA certificates that vouch
  for that peer. Those certificates are the only trust of the connection: the
  peer's chain must lead to a live one of them, and a subjectAltName of its
  leaf must name the host of the URL. No client certificate and none of the
  caller's credentials leave the process, TLS sessions are never resumed, and
  an address that is loopback, link-local or a cloud metadata address is
  refused before any connection is made. A refusal names its code.

  A workload of the fleet is called only over a transport holding a client
  certificate; any other refuses it before any connection is made. The one
  exception is a bootstrap transport, for the call made before the caller has
  an identity: it admits one exact SPIFFE ID and sends no credential.

  Scenario: A peer the anchor vouches for is served over one connection
    Given the CA "root"
    And a peer "the peer" presenting a certificate for its address issued by the CA "root"
    And an HTTP transport on the server anchor of the CAs "root"
    When the workload sends 20 concurrent calls to the peer "the peer"
    Then every call succeeds
    And the peer "the peer" accepted 1 connection

  Scenario: A chain the anchor does not vouch for is refused
    Given the CA "served by"
    And the CA "unrelated"
    And a peer "the peer" presenting a certificate for its address issued by the CA "served by"
    And an HTTP transport on the server anchor of the CAs "unrelated"
    When the workload calls the peer "the peer"
    Then the call is refused with "PEER_ANCHOR_REFUSED" as "unavailable"
    And the peer "the peer" handled no request

  Scenario: A certificate naming a DNS host does not serve an address URL
    Given the CA "root"
    And a peer "the peer" presenting a certificate for the DNS name "peer.test" issued by the CA "root"
    And an HTTP transport on the server anchor of the CAs "root"
    When the workload calls the peer "the peer"
    Then the call is refused with "PEER_ANCHOR_REFUSED" as "unavailable"
    And the peer "the peer" handled no request

  Scenario: A certificate that allows any usage but not server authentication is refused
    Given the CA "root"
    And a peer "the peer" presenting a certificate for any usage but not server authentication issued by the CA "root"
    And an HTTP transport on the server anchor of the CAs "root"
    When the workload calls the peer "the peer"
    Then the call is refused with "PEER_ANCHOR_REFUSED" as "unavailable"
    And the peer "the peer" handled no request

  Scenario Outline: A loopback or link-local destination is refused before any connection is made
    Given the CA "root"
    And a peer "the peer" on loopback presenting a certificate for 127.0.0.1 issued by the CA "root"
    And an HTTP transport on the server anchor of the CAs "root"
    When the workload calls the peer "the peer" at "<url>"
    Then the call is refused with "PEER_DESTINATION_REFUSED" as "failed_precondition"
    And the peer "the peer" accepted 0 connections

    Examples: destinations that are never dialed
      | url                                          |
      | https://127.0.0.1:$PORT/test.v1.Echo/Call    |
      | https://localhost:$PORT/test.v1.Echo/Call    |
      | https://[::1]:$PORT/test.v1.Echo/Call        |
      | https://169.254.169.254:$PORT/test.v1.Echo/Call |
      | https://0.0.0.0:$PORT/test.v1.Echo/Call      |

  Scenario Outline: A cleartext URL or one with userinfo is refused before any socket is opened
    Given the CA "root"
    And a peer "the peer" presenting a certificate for its address issued by the CA "root"
    And an HTTP transport on the server anchor of the CAs "root"
    When the workload calls the peer "the peer" at "<url>"
    Then the call is refused with "INSECURE_ANCHORED_PEER" as "failed_precondition"
    And the peer "the peer" accepted 0 connections

    Examples: URLs that are not an anchored peer
      | url                                         |
      | http://$IP:$PORT/test.v1.Echo/Call          |
      | https://user:secret@$IP:$PORT/test.v1.Echo/Call |

  Scenario: An anchor with no live certificate is unusable when the call is made
    Given the CA "expired" that expired in 2001
    And the CA "root"
    And a peer "the peer" presenting a certificate for its address issued by the CA "root"
    And an HTTP transport on the server anchor of the CAs "expired"
    When the workload calls the peer "the peer"
    Then the call is refused with "UNUSABLE_ANCHOR" as "failed_precondition"
    And the peer "the peer" accepted 0 connections

  Scenario: An anchor holding both generations serves either, and a rotated anchor drops the old
    Given the CA "old"
    And the CA "new"
    And a peer "old peer" presenting a certificate for its address issued by the CA "old"
    And a peer "new peer" presenting a certificate for its address issued by the CA "new"
    And an HTTP transport on the server anchor of the CAs "old,new"
    When the workload calls the peer "old peer"
    Then every call succeeds
    When the workload calls the peer "new peer"
    Then every call succeeds
    When the workload rotates its HTTP transport to the server anchor of the CAs "new"
    And the workload calls the peer "old peer"
    Then the call is refused with "PEER_ANCHOR_REFUSED" as "unavailable"
    When the workload calls the peer "new peer"
    Then every call succeeds

  Scenario: None of the caller's credentials reach the peer
    Given the CA "root"
    And a peer "the peer" presenting a certificate for its address issued by the CA "root"
    And an HTTP transport on the server anchor of the CAs "root"
    When the workload calls the peer "the peer" carrying its credentials
    Then every call succeeds
    And the peer "the peer" received none of the caller's credentials
    And the peer "the peer" received the header "x-request-id"

  Scenario: A session is never resumed
    Given the CA "root"
    And a peer "the peer" presenting a certificate for its address issued by the CA "root"
    And the peer "the peer" closes each connection after one call
    And an HTTP transport on the server anchor of the CAs "root"
    When the workload calls the peer "the peer" 3 times in sequence
    Then every call succeeds
    And the peer "the peer" completed at least 2 full handshakes and no resumed one

  Scenario: A decoy root that only carries the issuer's name does not make an anchor
    Given the CA "root"
    And an intermediate CA "mid" issued by the CA "root"
    And a CA "decoy" that only carries the subject name of the CA "root"
    When the workload builds a server anchor from the CAs "mid,decoy"
    Then the anchor is refused as unusable

  Scenario: An intermediate is an anchor together with the root that signed it
    Given the CA "root"
    And an intermediate CA "mid" issued by the CA "root"
    When the workload builds a server anchor from the CAs "mid,root"
    Then the anchor is accepted

  Scenario: An intermediate alone is not an anchor
    Given the CA "root"
    And an intermediate CA "mid" issued by the CA "root"
    When the workload builds a server anchor from the CAs "mid"
    Then the anchor is refused as unusable

  Scenario: A peer under an intermediate is served when the anchor holds the intermediate and its root
    Given the CA "root"
    And an intermediate CA "mid" issued by the CA "root"
    And a peer "the peer" presenting a certificate for its address issued by the CA "mid"
    And an HTTP transport on the server anchor of the CAs "mid,root"
    When the workload calls the peer "the peer"
    Then every call succeeds

  Scenario: An expired root takes its live intermediate with it
    Given the CA "expired" that expired in 2001
    And an intermediate CA "mid" issued by the CA "expired"
    And a peer "the peer" presenting a certificate for its address issued by the CA "mid"
    And an HTTP transport on the server anchor of the CAs "mid,expired"
    When the workload calls the peer "the peer"
    Then the call is refused with "UNUSABLE_ANCHOR" as "failed_precondition"
    And the peer "the peer" accepted 0 connections

  Scenario: The address range a root vouches for binds the chain below its intermediates
    Given the CA "root" that only vouches for addresses within the range 192.0.2.0 to 192.0.2.255
    And an intermediate CA "mid" issued by the CA "root"
    And a peer "the peer" presenting a certificate for its address issued by the CA "mid"
    And an HTTP transport on the server anchor of the CAs "mid,root"
    When the workload calls the peer "the peer"
    Then the call is refused with "PEER_ANCHOR_REFUSED" as "unavailable"
    And the peer "the peer" handled no request

  Scenario: A root limited to no intermediate refuses a peer under its intermediate
    Given the CA "root" that allows 0 intermediates below it
    And an intermediate CA "mid" issued by the CA "root"
    And a peer "the peer" presenting a certificate for its address issued by the CA "mid"
    And an HTTP transport on the server anchor of the CAs "mid,root"
    When the workload calls the peer "the peer"
    Then the call is refused with "PEER_ANCHOR_REFUSED" as "unavailable"
    And the peer "the peer" handled no request

  Scenario: A root limited to one intermediate serves a peer under one intermediate
    Given the CA "root" that allows 1 intermediate below it
    And an intermediate CA "mid" issued by the CA "root"
    And a peer "the peer" presenting a certificate for its address issued by the CA "mid"
    And an HTTP transport on the server anchor of the CAs "mid,root"
    When the workload calls the peer "the peer"
    Then every call succeeds

  Scenario: A request presenting another client identity is refused before any connection is made
    Given the CA "root"
    And a peer "the peer" presenting a certificate for its address issued by the CA "root"
    And the client identity "own"
    And the client identity "another"
    And an HTTP transport presenting the client identity "own" to the server anchor of the CAs "root"
    When the workload's http transport calls the peer "the peer" presenting the client identity "another" to the server anchor of the CAs "root"
    Then the http transport refuses the request as "failed_precondition"
    And the peer "the peer" accepted 0 connections

  Scenario: A request presenting the transport's own anchor and client identity is served
    Given the CA "root"
    And a peer "the peer" presenting a certificate for its address issued by the CA "root"
    And the client identity "own"
    And an HTTP transport presenting the client identity "own" to the server anchor of the CAs "root"
    When the workload's http transport calls the peer "the peer" presenting the client identity "own" to the server anchor of the CAs "root"
    Then every call succeeds
    And the peer "the peer" accepted 1 connection

  @state:happy
  Scenario: A peer policy serves a peer presenting an accepted SPIFFE ID
    Given the CA "root"
    And a peer "the peer" presenting a certificate for its address and the SPIFFE ID "spiffe://prod/svc/ledger" issued by the CA "root"
    And an HTTP transport on the server anchor of the CAs "root" with a peer policy accepting "spiffe://prod/svc/ledger"
    When the workload calls the peer "the peer"
    Then every call succeeds

  @state:happy
  Scenario: A presenting transport's peer policy serves a peer presenting an accepted SPIFFE ID
    Given the CA "root"
    And a peer "the peer" presenting a certificate for its address and the SPIFFE ID "spiffe://prod/svc/ledger" issued by the CA "root"
    And the client identity "own"
    And an HTTP transport presenting the client identity "own" to the server anchor of the CAs "root" with a peer policy accepting "spiffe://prod/svc/ledger"
    When the workload calls the peer "the peer"
    Then every call succeeds

  @state:happy
  Scenario: A connection opened ahead of any request sends nothing
    Given the CA "root"
    And a peer "the peer" presenting a certificate for its address issued by the CA "root"
    And an HTTP transport on the server anchor of the CAs "root"
    When the workload preconnects to the peer "the peer"
    Then the preconnect succeeds
    And the peer "the peer" accepted 1 connection
    And the peer "the peer" handled no request

  @state:happy
  Scenario: The next call reuses the connection opened ahead of it
    Given the CA "root"
    And a peer "the peer" presenting a certificate for its address issued by the CA "root"
    And an HTTP transport on the server anchor of the CAs "root"
    When the workload preconnects to the peer "the peer", then calls it
    Then every call succeeds
    And the peer "the peer" accepted 1 connection

  @state:error
  Scenario: A peer outside the pinned set is refused when the connection is opened ahead
    Given the CA "root"
    And a peer "the peer" presenting a certificate for its address and the SPIFFE ID "spiffe://prod/svc/ledger" issued by the CA "root"
    And an HTTP transport on the server anchor of the CAs "root" with a peer policy accepting "spiffe://prod/svc/other"
    When the workload preconnects to the peer "the peer"
    Then the call is refused with "PEER_IDENTITY_REFUSED" as "unavailable"
    And the peer "the peer" handled no request

  @state:error
  Scenario: A peer policy refuses a peer presenting a SPIFFE ID outside the accepted set
    Given the CA "root"
    And a peer "the peer" presenting a certificate for its address and the SPIFFE ID "spiffe://prod/svc/ledger" issued by the CA "root"
    And an HTTP transport on the server anchor of the CAs "root" with a peer policy accepting "spiffe://prod/svc/other"
    When the workload calls the peer "the peer"
    Then the call is refused with "PEER_IDENTITY_REFUSED" as "unavailable"
    And the peer "the peer" handled no request

  @state:happy
  Scenario: A predicate peer policy serves a peer whose SPIFFE ID it admits
    Given the CA "root"
    And a peer "the peer" presenting a certificate for its address and the SPIFFE ID "spiffe://prod/o/7/svc/ledger" issued by the CA "root"
    And an HTTP transport on the server anchor of the CAs "root" with a peer policy admitting SPIFFE IDs under "spiffe://prod/o/"
    When the workload calls the peer "the peer"
    Then every call succeeds

  @state:error
  Scenario: A predicate peer policy refuses a peer it does not admit though the URL host names it
    Given the CA "root"
    And a peer "the peer" presenting a certificate for its address and the SPIFFE ID "spiffe://prod/svc/ledger" issued by the CA "root"
    And an HTTP transport on the server anchor of the CAs "root" with a peer policy admitting SPIFFE IDs under "spiffe://prod/o/"
    When the workload calls the peer "the peer"
    Then the call is refused with "PEER_IDENTITY_REFUSED" as "unavailable"
    And the peer "the peer" handled no request

  @state:error
  Scenario: A predicate peer policy is never asked about a leaf with two SPIFFE IDs
    Given the CA "root"
    And a peer "the peer" presenting a certificate for its address and the two SPIFFE IDs "spiffe://prod/o/7/svc/ledger" and "spiffe://prod/o/7/svc/other" issued by the CA "root"
    And an HTTP transport on the server anchor of the CAs "root" with a peer policy admitting SPIFFE IDs under "spiffe://prod/o/"
    When the workload calls the peer "the peer"
    Then the call is refused with "PEER_IDENTITY_REFUSED" as "unavailable"
    And the peer policy was never asked
    And the peer "the peer" handled no request

  @state:error
  Scenario: A peer policy accepting no SPIFFE ID refuses a peer that names the URL host
    Given the CA "root"
    And a peer "the peer" presenting a certificate for its address and the SPIFFE ID "spiffe://prod/svc/ledger" issued by the CA "root"
    And an HTTP transport on the server anchor of the CAs "root" with a peer policy accepting no SPIFFE ID
    When the workload calls the peer "the peer"
    Then the call is refused with "PEER_IDENTITY_REFUSED" as "unavailable"
    And the peer "the peer" handled no request

  @state:error
  Scenario: A peer policy that refuses the verified chain refuses the call
    Given the CA "root"
    And a peer "the peer" presenting a certificate for its address and the SPIFFE ID "spiffe://prod/svc/ledger" issued by the CA "root"
    And an HTTP transport on the server anchor of the CAs "root" with a peer policy accepting "spiffe://prod/svc/ledger" that refuses the chain
    When the workload calls the peer "the peer"
    Then the call is refused with "UNUSABLE_ANCHOR" as "failed_precondition"
    And the peer "the peer" handled no request

  @state:error
  Scenario: A peer policy states why it refuses the verified chain
    Given the CA "root"
    And a peer "the peer" presenting a certificate for its address and the SPIFFE ID "spiffe://prod/svc/ledger" issued by the CA "root"
    And an HTTP transport on the server anchor of the CAs "root" with a peer policy accepting "spiffe://prod/svc/ledger" that refuses the chain because "the issuer is revoked"
    When the workload calls the peer "the peer"
    Then the call is refused with "PEER_CHAIN_REFUSED" as "unavailable"
    And the cause of the refusal reads "the issuer is revoked"
    And the refusal's message names "the issuer is revoked"
    And the peer "the peer" handled no request

  @state:error
  Scenario: A peer policy cannot admit a chain the anchor does not vouch for
    Given the CA "served by"
    And the CA "unrelated"
    And a peer "the peer" presenting a certificate for its address and the SPIFFE ID "spiffe://prod/svc/ledger" issued by the CA "served by"
    And an HTTP transport on the server anchor of the CAs "unrelated" with a peer policy accepting "spiffe://prod/svc/ledger"
    When the workload calls the peer "the peer"
    Then the call is refused with "PEER_ANCHOR_REFUSED" as "unavailable"
    And the peer policy was never asked
    And the peer "the peer" handled no request

  @state:error
  Scenario: A decoy intermediate named like the issuer never reaches the peer policy
    Given the CA "root"
    And a peer "the peer" presenting the SPIFFE ID "spiffe://td/o/B/w" with a decoy of its issuing intermediate, issued under the CA "root"
    And an HTTP transport on the server anchor of the CAs "root" with a peer policy holding "spiffe://td/o/B/w" to its issuer's scope
    When the workload calls the peer "the peer"
    Then the call is refused with "PEER_IDENTITY_REFUSED" as "unavailable"
    And the peer policy was shown the issuing intermediate and no decoy
    And the peer "the peer" handled no request

  @state:happy
  Scenario: A peer within its issuer's scope is served past a decoy intermediate
    Given the CA "root"
    And a peer "the peer" presenting the SPIFFE ID "spiffe://td/o/A/w" with a decoy of its issuing intermediate, issued under the CA "root"
    And an HTTP transport on the server anchor of the CAs "root" with a peer policy holding "spiffe://td/o/A/w" to its issuer's scope
    When the workload calls the peer "the peer"
    Then every call succeeds
    And the peer policy was shown the issuing intermediate and no decoy

  # "trusting" re-anchors an environment that already presents an identity;
  # "policed" states the rule on the presentation the environment is given.
  @state:happy
  Scenario Outline: A client environment's peer policy serves a peer whose certificate does not name the URL host
    Given the CA "root"
    And a peer "the peer" presenting a certificate for the SPIFFE ID "spiffe://prod/svc/ledger" alone issued by the CA "root"
    And the client identity "own"
    And a "<way>" client environment of the client identity "own" on the CAs "root" with a peer policy accepting "spiffe://prod/svc/ledger"
    When the workload gets a widget from the peer "the peer"
    Then every call succeeds

    Examples:
      | way      |
      | trusting |
      | policed  |

  @state:error
  Scenario Outline: A client environment's peer policy refuses a SPIFFE ID it does not accept
    Given the CA "root"
    And a peer "the peer" presenting a certificate for the SPIFFE ID "spiffe://prod/svc/ledger" alone issued by the CA "root"
    And the client identity "own"
    And a "<way>" client environment of the client identity "own" on the CAs "root" with a peer policy accepting "spiffe://prod/svc/other"
    When the workload gets a widget from the peer "the peer"
    Then the call is refused with "PEER_IDENTITY_REFUSED" as "unavailable"
    And the peer "the peer" handled no request

    Examples:
      | way      |
      | trusting |
      | policed  |

  @state:error
  Scenario Outline: A client environment's peer policy states why it refuses the verified chain
    Given the CA "root"
    And a peer "the peer" presenting a certificate for the SPIFFE ID "spiffe://prod/svc/ledger" alone issued by the CA "root"
    And the client identity "own"
    And a "<way>" client environment of the client identity "own" on the CAs "root" with a peer policy accepting "spiffe://prod/svc/ledger" that refuses the chain because "the issuer is revoked"
    When the workload gets a widget from the peer "the peer"
    Then the call is refused with "PEER_CHAIN_REFUSED" as "unavailable"
    And the refusal's message names "the issuer is revoked"
    And the peer "the peer" handled no request

    Examples:
      | way      |
      | trusting |
      | policed  |

  @state:error
  Scenario Outline: A client environment that replaced its credentials still refuses what its peer policy does not accept
    Given the CA "root"
    And a peer "the peer" presenting a certificate for the SPIFFE ID "spiffe://prod/svc/ledger" alone issued by the CA "root"
    And the client identity "own"
    And a "<way>" client environment of the client identity "own" on the CAs "root" with a peer policy accepting "spiffe://prod/svc/other"
    And the client environment replaces its credentials
    When the workload gets a widget from the peer "the peer"
    Then the call is refused with "PEER_IDENTITY_REFUSED" as "unavailable"
    And the peer "the peer" handled no request

    Examples:
      | way      |
      | trusting |
      | policed  |

  @state:happy
  Scenario Outline: A client environment that replaced its credentials sends the replacement's authorization to its declared peer
    Given the CA "root"
    And a peer "the peer" presenting a certificate for the SPIFFE ID "spiffe://prod/svc/ledger" alone issued by the CA "root"
    And the client identity "own"
    And a "<way>" client environment of the client identity "own" on the CAs "root" declaring the peer "spiffe://prod/svc/ledger" and writing the authorization "Bearer first-not-a-token"
    And the client environment replaces its credentials with ones declaring the peer "spiffe://prod/svc/ledger" and writing the authorization "Bearer second-not-a-token"
    When the workload gets a widget from the peer "the peer"
    Then every call succeeds
    And the peer "the peer" received the authorization "Bearer second-not-a-token" and no other

    Examples:
      | way      |
      | trusting |
      | policed  |

  @state:happy
  Scenario Outline: A client environment sends a relayed credential beside its own to its declared peer
    Given the CA "root"
    And a peer "the peer" presenting a certificate for the SPIFFE ID "spiffe://prod/svc/ledger" alone issued by the CA "root"
    And the client identity "own"
    And a "<way>" client environment of the client identity "own" on the CAs "root" declaring the peer "spiffe://prod/svc/ledger" and writing the authorization "Bearer own-not-a-token" beside the relayed credential "relayed-not-a-token"
    When the workload gets a widget from the peer "the peer"
    Then every call succeeds
    And the peer "the peer" received the authorization "Bearer own-not-a-token" and no other
    And the peer "the peer" received the relayed credential "relayed-not-a-token" and no other

    Examples:
      | way      |
      | trusting |
      | policed  |

  @state:error
  Scenario Outline: A client environment sends neither credential to a server that is not its declared peer
    Given the CA "root"
    And a peer "the peer" presenting a certificate for the SPIFFE ID "spiffe://prod/svc/other" alone issued by the CA "root"
    And the client identity "own"
    And a "<way>" client environment of the client identity "own" on the CAs "root" declaring the peer "spiffe://prod/svc/ledger" and writing the authorization "Bearer own-not-a-token" beside the relayed credential "relayed-not-a-token"
    When the workload gets a widget from the peer "the peer"
    Then the call is refused with "PEER_IDENTITY_REFUSED" as "unavailable"
    And the peer "the peer" handled no request

    Examples:
      | way      |
      | trusting |
      | policed  |

  @state:error
  Scenario Outline: A client environment refuses a relayed credential it cannot send
    Given the CA "root"
    And a peer "the peer" presenting a certificate for the SPIFFE ID "spiffe://prod/svc/ledger" alone issued by the CA "root"
    And the client identity "own"
    And a "trusting" client environment of the client identity "own" on the CAs "root" declaring the peer "spiffe://prod/svc/ledger" and writing a relayed credential <written>
    When the workload gets a widget from the peer "the peer"
    Then the call is refused before it is sent as "<class>" because "<reason>"
    And the peer "the peer" handled no request

    Examples:
      | written                                      | class               | reason                                                                 |
      | beside no authorization                      | failed_precondition | the credential relays a credential beside no authorization of its own |
      | twice beside one authorization               | invalid_argument    | duplicate credential header                                            |
      | no header can carry beside one authorization | unauthenticated     | the caller identity changed during the call                            |

  @state:error
  Scenario Outline: A client environment refuses replacement credentials that declare another peer set
    Given the CA "root"
    And a peer "the peer" presenting a certificate for the SPIFFE ID "spiffe://prod/svc/ledger" alone issued by the CA "root"
    And the client identity "own"
    And a "<way>" client environment of the client identity "own" on the CAs "root" declaring the peer "spiffe://prod/svc/ledger" and writing the authorization "Bearer first-not-a-token"
    And the client environment replaces its credentials with ones declaring the peer "spiffe://prod/svc/other" and writing the authorization "Bearer second-not-a-token"
    When the workload gets a widget from the peer "the peer"
    Then the call is refused before it is sent with "PEER_SET_CHANGED"
    And the peer "the peer" handled no request

    Examples:
      | way      |
      | trusting |
      | policed  |

  @state:happy
  Scenario Outline: A transport holding a client certificate serves a generated client calling the fleet
    Given the CA "root"
    And a fleet peer "the peer" requiring a client certificate issued by the CA "root"
    And the transport "<transport>" trusting the CA "root"
    When a generated client gets a widget from the fleet peer "the peer" through a layer
    Then every call succeeds
    And the peer "the peer" accepted 1 connection

    Examples:
      | transport                               |
      | fleet with a client certificate         |
      | TLS with a client certificate           |
      | presenting                              |
      | layered over a preconditioned transport |

  @state:error
  Scenario: A transport not built on the platform transport is refused the fleet before any connection
    Given the CA "root"
    And a fleet peer "the peer" requiring a client certificate issued by the CA "root"
    When a generated client gets a widget from the fleet peer "the peer" through a transport of its own
    Then the call is refused with "WORKLOAD_IDENTITY_UNAVAILABLE" as "unavailable"
    And the peer "the peer" accepted 0 connections

  @state:error
  Scenario Outline: A transport without a client certificate refuses the fleet before any connection
    Given the CA "root"
    And a fleet peer "the peer" requiring a client certificate issued by the CA "root"
    And the transport "<transport>" trusting the CA "root"
    When the wire client alone gets a widget from the fleet peer "the peer" over "<scheme>"
    Then the call is refused with "<code>" as "<class>"
    And the peer "the peer" accepted 0 connections

    Examples:
      | transport                          | scheme | code                          | class               |
      | fleet without a client certificate | https  | WORKLOAD_IDENTITY_UNAVAILABLE | unavailable         |
      | TLS without a client certificate   | https  | WORKLOAD_IDENTITY_UNAVAILABLE | unavailable         |
      | anchored                           | https  | WORKLOAD_IDENTITY_UNAVAILABLE | unavailable         |
      | cleartext                          | http   | INSECURE_IN_FLEET             | failed_precondition |

  Scenario: A bootstrap transport is served by the fleet peer with the exact SPIFFE ID
    Given the CA "root"
    And a fleet peer "the peer" presenting the SPIFFE IDs "spiffe://prod/ns/auth/svc/origin" issued by the CA "root"
    And a bootstrap transport for "spiffe://prod/ns/auth/svc/origin" on the server anchor of the CAs "root"
    When the workload calls the fleet peer "the peer" over "https"
    Then every call succeeds
    And the peer "the peer" received none of the caller's credentials

  @state:error
  Scenario Outline: A bootstrap transport refuses a fleet peer without exactly that SPIFFE ID
    Given the CA "root"
    And a fleet peer "the peer" presenting the SPIFFE IDs "<presented>" issued by the CA "root"
    And a bootstrap transport for "spiffe://prod/ns/auth/svc/origin" on the server anchor of the CAs "root"
    When the workload calls the fleet peer "the peer" over "https"
    Then the call is refused with "PEER_IDENTITY_REFUSED" as "unavailable"
    And the peer "the peer" handled no request

    Examples:
      | presented                                    |
      | spiffe://prod/ns/auth/svc/other              |
      | spiffe://prod/ns/auth/svc/origin,spiffe://prod/ns/auth/svc/other |

  @state:error
  Scenario: A bootstrap transport refuses cleartext
    Given the CA "root"
    And a fleet peer "the peer" presenting the SPIFFE IDs "spiffe://prod/ns/auth/svc/origin" issued by the CA "root"
    And a bootstrap transport for "spiffe://prod/ns/auth/svc/origin" on the server anchor of the CAs "root"
    When the workload calls the fleet peer "the peer" over "http"
    Then the call is refused with "INSECURE_ANCHORED_PEER" as "failed_precondition"
    And the peer "the peer" accepted 0 connections

  @state:error
  Scenario Outline: A bootstrap transport refuses a request that identifies its caller
    Given the CA "root"
    And the client identity "the caller"
    And a fleet peer "the peer" presenting the SPIFFE IDs "spiffe://prod/ns/auth/svc/origin" issued by the CA "root"
    And a bootstrap transport for "spiffe://prod/ns/auth/svc/origin" on the server anchor of the CAs "root"
    When the workload calls the fleet peer "the peer" carrying "<credential>"
    Then the call is refused as the client's own verdict
    And the peer "the peer" accepted 0 connections

    Examples:
      | credential                 |
      | authorization              |
      | cookie                     |
      | brefwiz-relayed-credential |
      | x-csrf-token               |
      | a cookie jar               |
      | a client presentation      |
      | a pinned peer set          |

  @state:happy
  Scenario: A bootstrap transport under a peer policy is served by the fleet peer it admits
    Given the CA "root"
    And a fleet peer "the peer" presenting the SPIFFE IDs "spiffe://prod/ns/auth/svc/origin" issued by the CA "root"
    And a bootstrap transport admitting "spiffe://prod/ns/auth/svc/origin" by peer policy on the server anchor of the CAs "root"
    When the workload calls the fleet peer "the peer" over "https"
    Then every call succeeds
    And the peer "the peer" received none of the caller's credentials

  @state:error
  Scenario: A bootstrap transport refuses a fleet peer whose chain its peer policy refuses
    Given the CA "root"
    And a fleet peer "the peer" presenting the SPIFFE IDs "spiffe://prod/ns/auth/svc/origin" issued by the CA "root"
    And a bootstrap transport refusing the chain of "spiffe://prod/ns/auth/svc/origin" by peer policy on the server anchor of the CAs "root"
    When the workload calls the fleet peer "the peer" over "https"
    Then the call is refused with "PEER_IDENTITY_REFUSED" as "unavailable"
    And the peer "the peer" handled no request

  @state:error
  Scenario: A bootstrap transport under a peer policy refuses a request that identifies its caller
    Given the CA "root"
    And a fleet peer "the peer" presenting the SPIFFE IDs "spiffe://prod/ns/auth/svc/origin" issued by the CA "root"
    And a bootstrap transport admitting "spiffe://prod/ns/auth/svc/origin" by peer policy on the server anchor of the CAs "root"
    When the workload calls the fleet peer "the peer" carrying "authorization"
    Then the call is refused as the client's own verdict
    And the peer "the peer" accepted 0 connections

  @state:happy
  Scenario: A call env's presenting transport is served by the server of its SPIFFE ID
    Given the CA "root"
    And the client identity "the caller"
    And a fleet peer "the peer" presenting the SPIFFE IDs "spiffe://prod/ns/auth/svc/origin" issued by the CA "root"
    And a call env presenting "the caller" on the CAs "root"
    When the call env's presenting transport pinned to "spiffe://prod/ns/auth/svc/origin" under the CAs "root" calls the fleet peer "the peer"
    Then every call succeeds

  @state:happy
  Scenario: A call env's presenting transport is pinned to a peer its credential declares
    Given the CA "root"
    And the client identity "the caller"
    And a fleet peer "the peer" presenting the SPIFFE IDs "spiffe://prod/ns/auth/svc/origin" issued by the CA "root"
    And a call env presenting "the caller" on the CAs "root" declaring the peer "spiffe://prod/ns/auth/svc/origin"
    When the call env's presenting transport pinned to "spiffe://prod/ns/auth/svc/origin" under the CAs "root" calls the fleet peer "the peer"
    Then every call succeeds

  @state:error
  Scenario: A call env's presenting transport refuses a peer its credential does not declare
    Given the CA "root"
    And the client identity "the caller"
    And a fleet peer "the peer" presenting the SPIFFE IDs "spiffe://prod/ns/auth/svc/origin" issued by the CA "root"
    And a call env presenting "the caller" on the CAs "root" declaring the peer "spiffe://prod/ns/auth/svc/other"
    When the call env's presenting transport pinned to "spiffe://prod/ns/auth/svc/origin" under the CAs "root" calls the fleet peer "the peer"
    Then the call is refused with "PEER_SET_CONFLICT" as "invalid_argument"
    And the peer "the peer" accepted 0 connections

  @state:error
  Scenario: A call env's presenting transport refuses a server of another SPIFFE ID
    Given the CA "root"
    And the client identity "the caller"
    And a fleet peer "the peer" presenting the SPIFFE IDs "spiffe://prod/ns/auth/svc/other" issued by the CA "root"
    And a call env presenting "the caller" on the CAs "root"
    When the call env's presenting transport pinned to "spiffe://prod/ns/auth/svc/origin" under the CAs "root" calls the fleet peer "the peer"
    Then the call is refused with "PEER_IDENTITY_REFUSED" as "unavailable"
    And the peer "the peer" handled no request

  @state:error
  Scenario: A peer policy for the same SPIFFE ID does not admit the fleet without a client certificate
    Given the CA "root"
    And a fleet peer "the peer" presenting the SPIFFE IDs "spiffe://prod/ns/auth/svc/origin" issued by the CA "root"
    And an HTTP transport admitting "spiffe://prod/ns/auth/svc/origin" by peer policy on the server anchor of the CAs "root"
    When the workload calls the fleet peer "the peer" over "https"
    Then the call is refused with "WORKLOAD_IDENTITY_UNAVAILABLE" as "unavailable"
    And the peer "the peer" accepted 0 connections

  # An operator holds a credential and no workload identity. Its transport
  # sends the request's authorization, and no other credential, to a workload
  # of the fleet that either a certificate naming the URL host vouches for
  # without any workload authority between it and the anchor, or a root of the
  # anchor certified directly under the exact SPIFFE ID.

  @state:happy
  Scenario: An operator sends its authorization to the fleet peer a root certified with the SPIFFE ID
    Given the CA "root"
    And a fleet peer "the peer" presenting the SPIFFE IDs "spiffe://prod/ns/auth/svc/origin" issued by the CA "root"
    And an operator transport for "spiffe://prod/ns/auth/svc/origin" on the server anchor of the CAs "root"
    When the workload calls the fleet peer "the peer" carrying "authorization"
    Then every call succeeds
    And the peer "the peer" received the authorization "opaque-test-value" and no other

  @state:happy
  Scenario: An operator sends its authorization to the fleet peer whose certificate names the host
    Given the CA "root"
    And an intermediate CA "issuing" issued by the CA "root"
    And a fleet peer "the peer" presenting a certificate for its host name issued by the CA "issuing"
    And an operator transport for "spiffe://prod/ns/auth/svc/origin" on the server anchor of the CAs "root,issuing"
    When the workload calls the fleet peer "the peer" carrying "authorization"
    Then every call succeeds
    And the peer "the peer" received the authorization "opaque-test-value" and no other

  @state:error
  Scenario: An operator refuses a host name certified under a workload authority
    Given the CA "root"
    And an intermediate CA "workloads" naming "spiffe://prod" issued by the CA "root"
    And a fleet peer "the peer" presenting a certificate for its host name issued by the CA "workloads"
    And an operator transport for "spiffe://prod/ns/auth/svc/origin" on the server anchor of the CAs "root,workloads"
    When the workload calls the fleet peer "the peer" carrying "authorization"
    Then the call is refused with "PEER_IDENTITY_REFUSED" as "unavailable"
    And the peer "the peer" handled no request

  @state:error
  Scenario: An operator refuses the SPIFFE ID certified below an intermediate
    Given the CA "root"
    And an intermediate CA "workloads" naming "spiffe://prod" issued by the CA "root"
    And a fleet peer "the peer" presenting the SPIFFE IDs "spiffe://prod/ns/auth/svc/origin" issued by the CA "workloads"
    And an operator transport for "spiffe://prod/ns/auth/svc/origin" on the server anchor of the CAs "root,workloads"
    When the workload calls the fleet peer "the peer" carrying "authorization"
    Then the call is refused with "PEER_IDENTITY_REFUSED" as "unavailable"
    And the peer "the peer" handled no request

  @state:error
  Scenario Outline: An operator refuses a fleet peer with no host name and not exactly the SPIFFE ID
    Given the CA "root"
    And a fleet peer "the peer" presenting the SPIFFE IDs "<presented>" issued by the CA "root"
    And an operator transport for "spiffe://prod/ns/auth/svc/origin" on the server anchor of the CAs "root"
    When the workload calls the fleet peer "the peer" carrying "authorization"
    Then the call is refused with "PEER_IDENTITY_REFUSED" as "unavailable"
    And the peer "the peer" handled no request

    Examples:
      | presented                                                        |
      | spiffe://prod/ns/auth/svc/other                                  |
      | spiffe://prod/ns/auth/svc/origin,spiffe://prod/ns/auth/svc/other |

  @state:error
  Scenario: An operator refuses cleartext
    Given the CA "root"
    And a fleet peer "the peer" presenting the SPIFFE IDs "spiffe://prod/ns/auth/svc/origin" issued by the CA "root"
    And an operator transport for "spiffe://prod/ns/auth/svc/origin" on the server anchor of the CAs "root"
    When the workload calls the fleet peer "the peer" over "http"
    Then the call is refused with "INSECURE_ANCHORED_PEER" as "failed_precondition"
    And the peer "the peer" accepted 0 connections

  @state:error
  Scenario Outline: An operator refuses a destination outside the fleet or with userinfo
    Given the CA "root"
    And a fleet peer "the peer" presenting the SPIFFE IDs "spiffe://prod/ns/auth/svc/origin" issued by the CA "root"
    And an operator transport for "spiffe://prod/ns/auth/svc/origin" on the server anchor of the CAs "root"
    When the workload calls the peer "the peer" at "<url>"
    Then the call is refused with "<code>" as "failed_precondition"
    And the peer "the peer" accepted 0 connections

    Examples:
      | url                                               | code                     |
      | https://example.com:$PORT/test.v1.Echo/Call       | PEER_DESTINATION_REFUSED |
      | https://$IP:$PORT/test.v1.Echo/Call               | PEER_DESTINATION_REFUSED |
      | https://user:secret@$FLEET:$PORT/test.v1.Echo/Call | INSECURE_ANCHORED_PEER   |

  @state:error
  Scenario Outline: An operator refuses a request that carries another credential
    Given the CA "root"
    And the client identity "the caller"
    And a fleet peer "the peer" presenting the SPIFFE IDs "spiffe://prod/ns/auth/svc/origin" issued by the CA "root"
    And an operator transport for "spiffe://prod/ns/auth/svc/origin" on the server anchor of the CAs "root"
    When the workload calls the fleet peer "the peer" carrying "<credential>"
    Then the call is refused as the client's own verdict
    And the peer "the peer" accepted 0 connections

    Examples:
      | credential                 |
      | cookie                     |
      | brefwiz-relayed-credential |
      | x-csrf-token               |
      | a cookie jar               |
      | a client presentation      |
      | a pinned peer set          |
