# SPDX-License-Identifier: MIT
@library @connect
Feature: Anonymous public writes over the product's write lane

  A method the generated policy declares a public write is served to an
  anonymous caller only on the product's public lane. The transport does what
  the lane asks of a caller from the policy alone: it posts to the lane path,
  carries no credential, names the calling site, keys the submission, proves
  work, and answers one demand for another proof with the same key. Every
  other answer is the caller's to act on.

  Background:
    Given a policy declaring "Book" as a "SUBMISSION" public write needing 8 bits
    And the client is mounted at "/api"

  Scenario Outline: A submission travels on the lane with a key and a proof
    When the client calls "Book" for organization "acme" as <encoding>
    Then 1 request reached the lane
    And request 1 is a POST to "/public/api/pkg.v1.Svc/Book"
    And request 1 carries a new idempotency key
    And request 1 carries a proof of 8 bits for that key and organization "acme"

    Examples:
      | encoding |
      | protobuf |
      | JSON     |

  Scenario Outline: A key the caller chose is kept
    When the client calls "Book" for organization "acme" as <encoding> with key "q7Hc0m2kR3yP9sVbN1xZ_w"
    Then request 1 carries the idempotency key "q7Hc0m2kR3yP9sVbN1xZ_w"

    Examples:
      | encoding |
      | protobuf |
      | JSON     |

  Scenario: Nothing that identifies the caller travels
    When the client calls "Book" with a bearer, a cookie and a proxy credential
    Then request 1 has no "authorization" header
    And request 1 has no "cookie" header
    And request 1 has no "proxy-authorization" header
    And request 1 has the "origin" header "https://book.example"

  Scenario: An origin that is not https is refused
    Then a transport for the origin "http://book.example" cannot be built

  Scenario: A method that needs no work is sent without a proof
    Given a policy declaring "Status" as a "TOKEN_READ" public write needing 0 bits
    When the client calls "Status" for organization "acme" as JSON
    Then request 1 is a POST to "/public/api/pkg.v1.Svc/Status"
    And request 1 has no "public-write-proof" header

  Scenario: A demand for a proof is answered once, against the lane's clock
    Given the lane asks for a proof of 10 bits at time 600
    When the client calls "Book" for organization "acme" as protobuf
    Then 2 requests reached the lane
    And request 2 carries the idempotency key of request 1
    And request 2 carries a proof of 10 bits in bucket 2
    And the call is answered with status 200

  Scenario: A proof still required after the retry comes back to the caller
    Given the lane asks for a proof of 8 bits at time 600
    And the lane asks for a proof of 8 bits at time 600
    When the client calls "Book" for organization "acme" as JSON
    Then 2 requests reached the lane
    And the call is answered with status 400
    And the answer carries the detail "envelope.v1.PublicWriteProofRequired"

  Scenario: More work than any lane may ask is not done
    Given the lane asks for a proof of 25 bits at time 600
    When the client calls "Book" for organization "acme" as JSON
    Then 1 request reached the lane
    And the answer carries the detail "envelope.v1.PublicWriteProofRequired"

  Scenario Outline: Any other refusal is not retried
    Given the lane refuses with status <status> and code "<code>"
    When the client calls "Book" for organization "acme" as JSON
    Then 1 request reached the lane
    And the call is answered with status <status>

    Examples:
      | status | code                |
      | 429    | resource_exhausted  |
      | 400    | failed_precondition |
      | 403    | permission_denied   |
      | 503    | unavailable         |

  Scenario: A rate limit keeps its retry-after
    Given the lane refuses with status 429, code "resource_exhausted" and retry-after 30
    When the client calls "Book" for organization "acme" as JSON
    Then 1 request reached the lane
    And the answer has the "retry-after" header "30"

  Scenario: A method the policy does not declare is not sent
    When the client calls "Delete" for organization "acme" as JSON
    Then the call is refused as "invalid_argument"
    And 0 requests reached the lane

  Scenario: A submission naming no organization is not sent
    When the client calls "Book" for organization "" as protobuf
    Then the call is refused as "invalid_argument"
    And 0 requests reached the lane

  @state:error
  Scenario Outline: A call that is not a unary POST is not sent
    When the client calls "Book" as a "<verb>" of "<content type>"
    Then the call is refused as "invalid_argument"
    And 0 requests reached the lane

    Examples:
      | verb | content type             |
      | GET  | application/json         |
      | PUT  | application/proto        |
      | POST | application/connect+json |
      | POST | application/grpc         |

  @state:error
  Scenario: A compressed request is not sent
    When the client calls "Book" with a body compressed as "gzip"
    Then the call is refused as "invalid_argument"
    And 0 requests reached the lane

  @state:error
  Scenario Outline: A refusal too long to search for a demand is unavailable
    Given the lane refuses with status <status> and a body of 65537 bytes
    When the client calls "Book" for organization "acme" as JSON
    Then 1 request reached the lane
    And the call is refused as "unavailable"

    Examples:
      | status |
      | 400    |
      | 412    |
