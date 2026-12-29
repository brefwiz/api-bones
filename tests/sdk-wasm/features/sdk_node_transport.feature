# SPDX-License-Identifier: MIT
@library @sdk-call @node-transport @ts-sdk-only
Feature: The SDK under Node reaches the fleet with its workload identity and the public net without it

  Under Node the SDK's wasm core sends a call that needs an identity or a trust
  of its own through a host exchange that holds the sockets while the core
  decides the policy; every other call goes to the host's global `fetch`, with
  the dispatcher and the proxy the application configured. A URL that names a
  workload of the fleet (a single DNS label, or one ending in `.svc` or
  `.svc.cluster.local`) is called over https with the caller's workload
  identity, or not at all: no call to the fleet falls back to the public net.
  Any other URL is called with the host's default roots and never presents a
  client certificate. Aborting a call the exchange carries resets its stream
  with CANCEL; aborting a public call closes its request. The SDK never holds
  its host process: a response body the caller dropped unread, a session left
  idle after the last call, or a watch made in the background does not keep the
  process from exiting.

  @state:error
  Scenario: A call to the fleet over plain http is refused before it is sent
    Given the caller is anonymous
    And the SDK is opened at "http://billing.prod.svc"
    When the caller gets the widget "w1" through the SDK
    Then the call is refused with the code "INSECURE_IN_FLEET"
    And the call is refused with the platform code "PRECONDITION_FAILED"
    And the call is refused with the Connect code "failed_precondition"
    And the call is refused by the emitter "bones"

  @state:error
  Scenario: A call to the fleet with no Workload API at the platform socket is refused
    Given the caller is anonymous
    And there is no Workload API at the platform socket
    And the SDK is opened at "https://billing.prod.svc"
    When the caller gets the widget "w1" through the SDK
    Then the call is refused with the code "WORKLOAD_IDENTITY_UNAVAILABLE"
    And the call is refused with the platform code "SERVICE_UNAVAILABLE"
    And the call is refused with the Connect code "unavailable"
    And the call is refused by the emitter "bones"

  @state:error
  Scenario: A call to the fleet whose Workload API socket nothing listens on is refused
    Given the caller is anonymous
    And nothing listens on the platform Workload API socket
    And the SDK is opened at "https://billing.prod.svc"
    When the caller gets the widget "w1" through the SDK
    Then the call is refused with the code "WORKLOAD_IDENTITY_UNAVAILABLE"
    And the call is refused with the platform code "SERVICE_UNAVAILABLE"
    And the call is refused with the Connect code "unavailable"
    And the call is refused by the emitter "bones"

  @state:error
  Scenario: The Workload API agent is sent the token the platform projects
    Given the caller is anonymous
    And an agent at the platform Workload API socket that answers 503
    And the platform projects a workload token
    And the SDK is opened at "https://billing.prod.svc"
    When the caller gets the widget "w1" through the SDK
    Then the call is refused with the code "WORKLOAD_IDENTITY_UNAVAILABLE"
    And the refusal does not state the workload token
    And the agent was sent the projected workload token

  @state:error
  Scenario: The Workload API agent is sent no token where the platform projects none
    Given the caller is anonymous
    And an agent at the platform Workload API socket that answers 503
    And the platform projects no workload token
    And the SDK is opened at "https://billing.prod.svc"
    When the caller gets the widget "w1" through the SDK
    Then the call is refused with the code "WORKLOAD_IDENTITY_UNAVAILABLE"
    And the agent was sent no workload token

  @state:error
  Scenario Outline: A call to the fleet whose Workload API agent refuses the stream states the refusal
    Given the caller is anonymous
    And an agent at the platform Workload API socket that refuses the stream in its <place>
    And the SDK is opened at "https://billing.prod.svc"
    When the caller gets the widget "w1" through the SDK
    Then the call is refused with the code "WORKLOAD_IDENTITY_UNAVAILABLE"
    And the call is refused with the platform code "SERVICE_UNAVAILABLE"
    And the call is refused with the Connect code "unavailable"
    And the call is refused by the emitter "bones"
    And the refusal says "permission_denied (grpc-status 7): workload not registered"

    Examples:
      | place    |
      | headers  |
      | trailers |

  @state:error
  Scenario Outline: A host that is not Node refuses a call to the fleet
    Given the caller is anonymous
    And the host defines the global "<global>"
    And the SDK is opened at "https://billing.prod.svc"
    When the caller gets the widget "w1" through the SDK
    Then the call is refused with the code "WORKLOAD_IDENTITY_UNAVAILABLE"
    And the call is refused by the emitter "bones"

    Examples:
      | global            |
      | Deno              |
      | Bun               |
      | window            |
      | WorkerGlobalScope |

  @state:error
  Scenario: A host that is not Node refuses a call to the fleet over plain http
    Given the caller is anonymous
    And the host defines the global "Deno"
    And the SDK is opened at "http://billing.prod.svc"
    When the caller gets the widget "w1" through the SDK
    Then the call is refused with the code "INSECURE_IN_FLEET"

  @state:happy
  Scenario: A host that is not Node still reaches the public net
    Given the caller is anonymous
    And the host defines the global "Deno"
    And a public HTTP/1.1 peer that answers every request with 404
    When the caller gets the widget "w1" through the SDK
    Then the peer served 1 request
    And the call is refused with the Connect code "unimplemented"

  @state:error
  Scenario: A Node host without crypto.getRandomValues refuses a call to the fleet
    Given the caller is anonymous
    And the tracer does not record
    And the SDK is opened at "https://billing.prod.svc"
    And the host loses crypto.getRandomValues
    When the caller gets the widget "w1" through the SDK
    Then the call is refused with the platform code "PRECONDITION_FAILED"
    And the call is refused with the Connect code "failed_precondition"
    And the call is refused by the emitter ""
    And the refusal says "getRandomValues"

  @state:error
  Scenario: A host that loses its secure random source mid-call does not replay the call
    Given the caller is anonymous
    And a public peer that answers unavailable once and then the host loses its random source
    When the caller gets the widget "w1" through the SDK
    Then the peer served 1 request
    And the call is refused with the Connect code "failed_precondition"
    And the call is refused by the emitter ""
    And the refusal says "getRandomValues"

  @state:error
  Scenario: A public call whose connection is refused carries no socket facts
    Given the caller is anonymous
    And the SDK is opened at a public https address nothing listens on
    When the caller gets the widget "w1" through the SDK
    Then the call is refused with the Connect code "unavailable"
    And the refusal carries no socket facts

  @state:happy
  Scenario: A call to the public net presents no client certificate
    Given the caller is anonymous
    And a public https peer that asks every client for a certificate
    When the caller gets the widget "w1" through the SDK
    Then the peer served one connection
    And the peer saw no client certificate
    And the call is refused with the Connect code "unimplemented"

  @state:error
  Scenario: A CSRF token one public call is handed goes with no later caller's call
    Given the caller is anonymous
    And a public peer that refuses every request and hands it a new CSRF token
    And a first caller's call was refused and handed a CSRF token
    When a second caller gets the widget "w1" through the SDK
    Then the peer served 2 requests
    And the peer saw no CSRF token
    And the call is refused with the Connect code "permission_denied"

  @state:happy
  Scenario: Aborting a call resets its stream with CANCEL
    Given the caller is anonymous
    And a peer that never answers and takes the caller's client identity
    And the caller has opened a list of the numbers through the SDK
    And a read of the first page of the list from that peer is pending
    When the caller cancels the list
    Then the peer saw its stream reset with CANCEL
    And the abandoned read gives no page

  @state:happy
  Scenario: Aborting a public call closes its request before the response ends
    Given the caller is anonymous
    And a public HTTP/1.1 peer that never answers
    And the caller has opened a list of the numbers through the SDK
    And a read of the first page of the list from that peer is pending
    When the caller cancels the list
    Then the peer saw its request closed before the response ended
    And the abandoned read gives no page

  @state:happy
  Scenario: A response body dropped unread leaves the SDK holding no handle that keeps the host process alive
    Given the caller is anonymous
    And a public peer that answers every call with a body it never ends
    And the caller has opened a list of the numbers without fetching ahead through the SDK
    And a read of the first page of the list from that peer is pending
    When the caller cancels the list
    Then the peer served 1 request
    And the abandoned read gives no page
    And the SDK holds no handle that keeps the host process alive

  @state:happy
  Scenario: A session left idle after the last call leaves the SDK holding no handle that keeps the host process alive
    Given the caller is anonymous
    And a public peer that answers every call with 404
    When the caller gets the widget "w1" through the SDK
    Then the peer served 1 request
    And the call is refused with the Connect code "unimplemented"
    And the SDK holds no handle that keeps the host process alive

  @state:happy
  Scenario: A Node process whose only open work is a background watch exits
    Given a peer that takes the caller's client identity and sends one tick of a watch it never ends
    When a Node process presenting that identity is left with only a background watch open
    Then the process received the tick 1
    And the process exited on its own
    And the peer was served 1 HTTP/2 stream over the exchange

  @state:happy
  Scenario: A public call goes through the application's global dispatcher
    Given the caller is anonymous
    And a public peer behind a forwarding proxy that answers every request with 404 and two cookies
    And the application sets a proxy agent as its global dispatcher
    When the caller gets the widget "w1" through the SDK
    Then the proxy forwarded the calls to the peer
    And the peer served 1 request
    And the call is refused with the Connect code "unimplemented"

  @state:happy
  Scenario: A public call honours NODE_USE_ENV_PROXY
    Given the caller is anonymous
    And a public peer behind a forwarding proxy that answers every request with 404 and two cookies
    When a Node process started with NODE_USE_ENV_PROXY naming the proxy gets the widget "w1" through the SDK
    Then the proxy forwarded the calls to the peer
    And the peer served 1 request
    And the call is refused with the Connect code "unimplemented"

  @state:happy
  Scenario: A call that presents a client identity never reaches the application's global dispatcher
    Given the caller is anonymous
    And a public peer behind a forwarding proxy that answers every request with 404 and two cookies
    And the application sets a proxy agent as its global dispatcher
    And a peer that never answers and takes the caller's client identity
    And the caller has opened a list of the numbers through the SDK
    And a read of the first page of the list from that peer is pending
    When the caller cancels the list
    Then the peer was served 1 HTTP/2 stream over the exchange
    And the proxy forwarded 0 requests
    And the abandoned read gives no page

  @state:happy
  Scenario: A cookie jar is the session of a call made with the host's fetch
    Given the caller is anonymous
    And a public peer behind a forwarding proxy that answers every request with 404 and two cookies
    And the application sets a proxy agent as its global dispatcher
    And the SDK is opened for the peer behind the proxy with a cookie jar
    And the caller got the widget "w1" once
    When the caller gets the widget "w1" through the SDK
    Then the proxy forwarded the calls to the peer
    And the peer saw the second request carry both cookies

  @state:error
  Scenario: A call with a cookie jar that the peer drops unanswered is not sent again over the host's fetch
    Given the caller is anonymous
    And a public peer that drops every request unanswered, opened with a cookie jar
    When the caller tries to open a session through the SDK
    Then the call is refused with the Connect code "unavailable"
    And the peer served 1 request
    And the request the peer saw was sent over the jar

  @state:happy
  Scenario: A call under a server trust sends the bearer with no client certificate over one connection
    Given a fleet peer that asks for a client certificate and answers with the widget "w1"
    When the caller gets the widget "w1" through a SDK opened under a server trust
    And the caller gets the widget "w1" through a SDK opened under a server trust
    Then the caller received the widget "w1"
    And the peer saw the caller's bearer on 2 requests and no client certificate
    And the peer served one connection

  @state:happy
  Scenario: A call under a server trust naming no server ID verifies the URL host and sends the bearer with no client certificate
    Given a fleet peer whose certificate names its URL host and no SPIFFE ID
    When the caller gets the widget "w1" through a SDK opened under a server trust naming no server ID
    Then the caller received the widget "w1"
    And the peer saw the caller's bearer on 1 requests and no client certificate

  @state:error
  Scenario: A server trust naming no server ID refuses a peer that does not name its URL host
    Given a fleet peer that asks for a client certificate and answers with the widget "w1"
    When the caller gets the widget "w1" through a SDK opened under a server trust naming no server ID
    Then the call is refused with the code "PEER_IDENTITY_REFUSED"
    And the peer served 0 requests

  @state:error
  Scenario: A server trust naming no server ID refuses a peer its anchor does not prove
    Given a fleet peer whose certificate names its URL host and no SPIFFE ID
    When the caller gets the widget "w1" through a SDK opened under a server trust of another authority naming no server ID
    Then the call is refused with the code "PEER_ANCHOR_REFUSED"
    And the peer served 0 requests

  @state:error
  Scenario: A server trust naming no server ID refuses a URL host certified under a workload authority
    Given a fleet peer whose certificate names its URL host under an intermediate naming a SPIFFE ID
    When the caller gets the widget "w1" through a SDK opened under a server trust naming no server ID
    Then the call is refused with the code "PEER_IDENTITY_REFUSED"
    And the peer served 0 requests

  @state:error
  Scenario: A server trust misspelling its server ID is refused before anything is sent
    Given a fleet peer whose certificate names its URL host and no SPIFFE ID
    When the caller gets the widget "w1" through a SDK opened under a server trust misspelling its server ID
    Then the call is refused with the Connect code "invalid_argument"
    And the peer served 0 requests

  @state:error
  Scenario: A server trust whose server ID is undefined is refused before anything is sent
    Given a fleet peer whose certificate names its URL host and no SPIFFE ID
    When the caller gets the widget "w1" through a SDK opened under a server trust holding an undefined server ID
    Then the call is refused with the Connect code "invalid_argument"
    And the peer served 0 requests

  @state:error
  Scenario: A server trust stating an empty server ID is refused before anything is sent
    Given a fleet peer whose certificate names its URL host and no SPIFFE ID
    When the caller gets the widget "w1" through a SDK opened under a server trust stating an empty server ID
    Then the call is refused with the Connect code "failed_precondition"
    And the peer served 0 requests

  @state:error
  Scenario: A server trust naming another server ID refuses the peer before anything is sent
    Given a fleet peer that asks for a client certificate and answers with the widget "w1"
    When the caller gets the widget "w1" through a SDK opened under a server trust naming another server
    Then the call is refused with the code "PEER_IDENTITY_REFUSED"
    And the peer served 0 requests

  @state:error
  Scenario: A server trust refuses a peer that names the URL host and no SPIFFE ID
    Given a fleet peer whose certificate names its URL host and no SPIFFE ID
    When the caller gets the widget "w1" through a SDK opened under a server trust
    Then the call is refused with the code "PEER_IDENTITY_REFUSED"
    And the peer served 0 requests

  @state:error
  Scenario Outline: A server trust stated beside <other> is refused
    Given a fleet peer that asks for a client certificate and answers with the widget "w1"
    When the caller gets the widget "w1" through a SDK opened under a server trust beside <other>
    Then the call is refused with the Connect code "<code>"
    And the peer served 0 requests

    Examples:
      | other                           | code                |
      | a client identity               | invalid_argument    |
      | a cookie jar                    | invalid_argument    |
      | a client identity in one member | invalid_argument    |
      | a credential naming its peers   | failed_precondition |

  @state:happy
  Scenario: A session under a server trust never replays another's cached pages
    Given a fleet peer that asks for a client certificate and answers with the widget "w1"
    And the caller has read the first page of numbers over a client under a server trust
    When the caller reads the first page of numbers again over that client
    Then the caller read the numbers "1,2" under a server trust
    And the fleet peer was last offered a page revision
    When the caller reads the first page of numbers over another client under a server trust
    Then the caller read the numbers "1,2" under a server trust
    And the fleet peer was last offered no page revision

  @state:error
  Scenario: A server trust reaches no host outside the fleet
    Given a fleet peer that asks for a client certificate and answers with the widget "w1"
    When the caller gets the widget "w1" through a SDK opened under a server trust at "https://widgets.example.test"
    Then the call is refused with the code "PEER_DESTINATION_REFUSED"
    And the peer served 0 requests

  @state:happy
  Scenario: A call waiting on its handshake is answered after the workload identity rotated
    Given the caller is anonymous
    And a fleet peer that holds its first handshake and answers with the widget "w1"
    And an agent at the platform Workload API socket that issues the caller's identity
    And a get of the widget "w1" with the workload identity is waiting on the handshake
    When the agent rotates the caller's identity
    And the caller gets the widget "w1" with the rotated identity
    And the peer completes the handshake it held
    Then the caller received the widget "w1"
    And every call the caller kept is answered with the widget "w1"
    And the peer accepted 2 connections

  @state:happy
  Scenario: Aborting a call during its handshake after the workload identity rotated leaves the Node process running
    Given the caller is anonymous
    And a fleet peer that holds its first handshake and answers with the widget "w1"
    And an agent at the platform Workload API socket that issues the caller's identity
    And a get of the widget "w1" with the workload identity is waiting on the handshake
    When the agent rotates the caller's identity
    And the caller gets the widget "w1" with the rotated identity
    And the peer's half of the handshake arrives as the caller aborts the waiting call
    Then the peer saw the held connection close
    And the process saw no uncaught error
    And the caller received the widget "w1"

  @state:happy
  Scenario: A call waiting on its handshake is answered after the caller let go of the SDK
    Given a fleet peer that holds its first handshake and answers with the widget "w1"
    And once a get waits on the handshake the caller opens SDKs under 8 other server trusts, lets go of its own and lets the handshake complete
    When the caller gets the widget "w1" under a server trust through a SDK it does not keep
    Then the caller received the widget "w1"
    And the peer accepted 1 connection
    And the peer saw the held connection close

  @state:happy
  Scenario: Letting go of the SDK after aborting a call during its handshake leaves the Node process running
    Given a fleet peer that holds its first handshake and answers with the widget "w1"
    And once a get waits on the handshake the caller opens SDKs under 8 other server trusts, aborts the get and lets go of its own
    When the caller gets the widget "w1" under a server trust through a SDK it does not keep
    Then the call is refused with the code "CANCELED"
    And the peer saw the held connection close
    And the process saw no uncaught error

  @state:happy
  Scenario: Letting go of the SDK after aborting a call before its connection is up leaves the Node process running
    Given a fleet peer that holds its first handshake and answers with the widget "w1"
    And once a get is resolving the peer's name the caller opens SDKs under 8 other server trusts, aborts the get and lets go of its own before the name resolves
    When the caller gets the widget "w1" under a server trust through a SDK it does not keep
    Then the call is refused with the code "CANCELED"
    And the process saw no uncaught error
    And the peer accepted 0 connections
