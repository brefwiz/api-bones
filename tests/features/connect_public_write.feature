# SPDX-License-Identifier: MIT
@library @connect
Feature: Connect public writes reach the anonymous write lane

  A method whose generated policy declares publicWrite is served by the
  product BFF on its public lane, beside the session mount, to callers with
  no session at all. The public write transport sends it there as an
  anonymous POST that carries a proof of work and nothing that identifies the
  caller, and a refusal reaches the caller as a Connect error.

  Scenario: A public write goes to the lane as an anonymous POST with a proof
    Given a public write transport for "https://app.example.com/shop" whose caller also sets a session credential
    And the caller also sets the header "accept-language" to "fr"
    And the caller also sets the header "x-product-flag" to "1"
    When it calls "Join"
    Then the write request is a POST to "https://app.example.com/public/shop/pkg.v1.PublicService/Join"
    And the write request sends no credentials
    And the write request carries a proof of work
    And the write request carries no "authorization", "x-csrf-token" or "brefwiz-relayed-credential" header
    And the write request carries the header "accept-language" set to "fr"
    And the write request carries no "x-product-flag" header
    And the write call succeeded

  Scenario: A public write through a platform client is one anonymous POST with a proof
    Given a public write transport for "https://app.example.com/shop" whose caller also sets a session credential
    And the caller also sets the header "accept-language" to "fr"
    And it is used through a platform client
    When it calls "Join"
    Then the write request is a POST to "https://app.example.com/public/shop/pkg.v1.PublicService/Join"
    And the write request sends no credentials
    And the write request carries a proof of work
    And the write request carries no "authorization", "x-csrf-token" or "brefwiz-relayed-credential" header
    And the write request carries the header "accept-language" set to "fr"
    And the write call succeeded

  @state:error
  Scenario: A method that is not a public write is refused through a platform client before anything is sent
    Given a public write transport for "https://app.example.com/shop" whose policy declares "Join" as an ordinary write
    And it is used through a platform client
    When it calls "Join"
    Then the write call failed with "invalid_argument"
    And the lane saw no request

  Scenario: A lane that demands a proof is answered once with the same key
    Given a public write transport for "https://app.example.com/shop" whose lane demands a proof the first time
    When it calls "Join"
    Then the lane saw the request 2 times with one idempotency key
    And the write call succeeded

  Scenario: Any other refusal reaches the caller untouched
    Given a public write transport for "https://app.example.com/shop" whose lane refuses with "permission_denied"
    When it calls "Join"
    Then the lane saw the request 1 times with one idempotency key
    And the write call failed with "permission_denied"

  @state:error
  Scenario: A method that is not a public write is refused before anything is sent
    Given a public write transport for "https://app.example.com/shop" whose policy declares "Join" as an ordinary write
    When it calls "Join"
    Then the write call failed with "invalid_argument"
    And the lane saw no request

  @state:error
  Scenario: A public write the policy cannot trust never reaches the lane
    Given a public write transport for "https://app.example.com/shop" whose public write names no organization
    When it calls "Join"
    Then the write call failed with "invalid_argument"
    And the lane saw no request

  @state:error
  Scenario: A caller naming no organization never reaches the lane
    Given a public write transport for "https://app.example.com/shop" whose caller names no organization
    When it calls "Join"
    Then the write call failed with "invalid_argument"
    And the lane saw no request

  @state:error
  Scenario: A policy of a schema the transport does not know sends nothing
    Given a public write transport for "https://app.example.com/shop" whose policy declares schema version 999
    When it builds the public write transport
    Then the transport is refused for an unsupported schema
    And the lane saw no request

  Scenario: An unreachable lane fails as a Connect error
    Given a public write transport for "https://app.example.com/shop" whose lane is unreachable
    When it calls "Join"
    Then the write call failed with "unavailable"

  @state:error
  Scenario: A second demand for a proof is not retried
    Given a public write transport for "https://app.example.com/shop" whose lane demands a proof the first two times
    When it calls "Join"
    Then the lane saw the request 2 times with one idempotency key
    And the write call failed with "failed_precondition"

  @state:happy
  Scenario: The answer to a demand is proven against the lane's clock and difficulty
    Given a public write transport for "https://app.example.com/shop" whose lane demands a proof of 12 bits at unix time 600
    When it calls "Join"
    Then the lane saw the request 2 times with one idempotency key
    And the retried request carries the core's proof of 12 bits at unix time 600
    And the write call succeeded

  @state:error
  Scenario: A demand for more than 24 bits of work is not retried
    Given a public write transport for "https://app.example.com/shop" whose lane demands a proof of 25 bits at unix time 600
    When it calls "Join"
    Then the lane saw the request 1 times with one idempotency key
    And the write call failed with "failed_precondition"

  @state:happy
  Scenario: An idempotency key the caller chose is kept
    Given a public write transport for "https://app.example.com/shop" whose caller chose the idempotency key "q7Hc0m2kR3yP9sVbN1xZ_w"
    When it calls "Join"
    Then the write request carries the idempotency key "q7Hc0m2kR3yP9sVbN1xZ_w"
    And the write call succeeded

  @state:happy
  Scenario: A public write declaring 0 bits of work is sent without a proof
    Given a public write transport for "https://app.example.com/shop" whose public write declares 0 bits
    When it calls "Join"
    Then the write request carries no proof of work
    And the write call succeeded

  @state:happy
  Scenario: A token read goes to the lane with no key and no proof
    Given a public write transport for "https://app.example.com/shop" whose public write is a token read
    When it calls "Join"
    Then the write request is a POST to "https://app.example.com/public/shop/pkg.v1.PublicService/Join"
    And the write request carries no idempotency key
    And the write request carries no proof of work
    And the write call succeeded

  @state:happy
  Scenario: A token read answers a demand for a proof once, bound to no key
    Given a public write transport for "https://app.example.com/shop" whose token read is demanded a proof the first time
    When it calls "Join"
    Then the lane saw the request 2 times with no idempotency key
    And the write request carries no proof of work
    And the retried request carries the core's proof of 4 bits at unix time 600
    And the write call succeeded

  @state:error
  Scenario Outline: A write declaring no idempotency key never reaches the lane
    Given a public write transport for "https://app.example.com/shop" whose "<kind>" public write declares no idempotency key
    When it calls "Join"
    Then the write call failed with "invalid_argument"
    And the lane saw no request

    Examples:
      | kind       |
      | SUBMISSION |
      | SIGNAL     |

  @state:error
  Scenario: A write declaring more than 24 bits of work never reaches the lane
    Given a public write transport for "https://app.example.com/shop" whose public write declares 25 bits
    When it calls "Join"
    Then the write call failed with "invalid_argument"
    And the lane saw no request

  @state:happy
  Scenario: A token read beside a submission leaves the submission callable
    Given a public write transport for "https://app.example.com/shop" whose policy also declares the token read "Status"
    When it calls "Join"
    Then the write request is a POST to "https://app.example.com/public/shop/pkg.v1.PublicService/Join"
    And the write request carries a proof of work
    And the write call succeeded
