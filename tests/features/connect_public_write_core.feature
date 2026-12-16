# SPDX-License-Identifier: MIT
@library @connect
Feature: The caller's half of an anonymous public write

  A caller of a public write proves work bound to the method, the organization
  and the idempotency key of its submission, mints one key per submission, and
  reads the work and the clock a lane asks for when it refuses. One Rust core
  computes all three. Rust calls it natively; TypeScript calls the same core as
  the wasm `@brefwiz/api-bones-connect/core` ships. Both answer this file.

  Scenario Outline: A submission's proof is the pinned header
    Given a public write to "<rpc>" for organization "<organization>" with key "<key>"
    When the core proves it with <bits> bits at unix time <now>
    Then the proof header is "<header>"

    Examples:
      | rpc                                                  | organization | key                    | bits | now        | header                    |
      | /x.v1.Public/Book                                    | org          | AAAAAAAAAAAAAAAAAAAAAA | 8    | 600        | v1.2.AAAAAAAAAIc.         |
      | /itinerwiz.v1.GuestCheckoutService/StartGuestCheckout | acme         | q7Hc0m2kR3yP9sVbN1xZ_w | 16   | 1800000000 | v1.6000000.AAAAAAAANLg.   |

  Scenario: A lane's demand names the work and the clock
    Given a refusal detail of bytes "081410ac02"
    When the core reads the proof demand
    Then the demand is 20 bits at unix time 300

  Scenario: A detail that is cut short is no demand
    Given a refusal detail of bytes "081410"
    When the core reads the proof demand
    Then there is no proof demand

  Scenario: A detail without the lane's clock is no demand
    Given a refusal detail of bytes "0814"
    When the core reads the proof demand
    Then there is no proof demand

  @state:happy
  Scenario: Every submission gets its own key
    Given the core minted an idempotency key
    When the core mints another idempotency key
    Then each key is 22 URL-safe characters
    And the two keys differ

  @state:error
  Scenario: More work than any lane may ask is not proven
    Given a public write to "/x.v1.Public/Book" for organization "org" with key "AAAAAAAAAAAAAAAAAAAAAA"
    When the core proves it with 25 bits at unix time 600
    Then there is no proof header

  @state:happy
  Scenario: A proof given no time is made against the host's clock
    Given a public write to "/x.v1.Public/Book" for organization "org" with key "AAAAAAAAAAAAAAAAAAAAAA"
    When the core proves it with 8 bits and no time
    Then the proof header names the current bucket of 300 seconds

  @state:error
  Scenario Outline: Only a failed precondition carrying the proof detail is a demand
    Given a refusal with code "<code>" and a detail of type "<type>" of bytes "081410ac02"
    When the core reads the proof demand
    Then there is no proof demand

    Examples:
      | code                | type                                 |
      | resource_exhausted  | envelope.v1.PublicWriteProofRequired |
      | invalid_argument    | envelope.v1.PublicWriteProofRequired |
      | failed_precondition | other.v1.Detail                      |

  @state:happy
  Scenario Outline: A trusted declaration is indexed with its fields and its default work
    Given a method policy declaring a "<kind>" public write with organization field "orgId" and idempotency key field "<key>"
    When the core reads the public write policy
    Then the method needs <bits> bits of work
    And the method's organization field is "orgId"
    And the method's idempotency key field is "<key>"

    Examples:
      | kind       | key        | bits |
      | SUBMISSION | requestKey | 18   |
      | SIGNAL     | requestKey | 16   |
      | TOKEN_READ |            | 0    |

  @state:error
  Scenario Outline: A declaration that cannot be trusted grants no method
    Given a method policy declaring a "<kind>" public write with organization field "orgId" and idempotency key field "<key>"
    And the declaration names <bits> bits of work
    And the policy also declares a trusted public write
    When the core reads the public write policy
    Then the policy grants no method

    Examples:
      | kind        | key        | bits |
      | SUBMISSION  |            | 18   |
      | TOKEN_READ  | requestKey | 0    |
      | SIGNAL      | requestKey | 25   |
      | UNSPECIFIED | requestKey | 16   |

  @state:error
  Scenario: A policy of a schema the core does not know is refused
    Given a method policy at schema version 999
    When the core reads the public write policy
    Then the policy is refused for an unsupported schema
