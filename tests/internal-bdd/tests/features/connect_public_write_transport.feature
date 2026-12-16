# SPDX-License-Identifier: MIT
@library @connect
Feature: What the Rust public write transport alone does

  The behaviour every target shares is stated by the public write contract.
  What is left is the Rust transport's own: it names the calling site itself,
  so it takes only an https origin; it sends nothing but an uncompressed unary
  POST; and it hands back, or answers itself, what a lane says instead of an
  answer.

  Background:
    Given a policy declaring "Book" as a "SUBMISSION" public write needing 8 bits
    And the client is mounted at "/api"

  Scenario: An origin that is not https is refused
    Then a transport for the origin "http://book.example" cannot be built

  Scenario: A rate limit keeps its retry-after
    Given the lane refuses with status 429, code "resource_exhausted" and retry-after 30
    When the client calls "Book" for organization "acme" as JSON
    Then 1 request reached the lane
    And request 1 carries a new idempotency key
    And request 1 has the "origin" header "https://book.example"
    And the answer has the "retry-after" header "30"

  Scenario: A JSON body carrying the caller's idempotency key is sent as written
    When the client calls "Book" for organization "acme" as JSON with the idempotency key "caller-key"
    Then 1 request reached the lane
    And request 1 has the body the caller wrote

  @state:error
  Scenario: A precondition refusal without a proof demand is handed back
    Given the lane refuses with status 400, code "failed_precondition" and no proof demand
    When the client calls "Book" for organization "acme" as JSON
    Then 1 request reached the lane
    And the answer has status 400 and code "failed_precondition"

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
