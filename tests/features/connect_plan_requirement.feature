# SPDX-License-Identifier: MIT
@library @connect
Feature: Connect plan requirement

  A product action a person cannot use because the organization's plan lacks it
  is refused with a `bones.v1.PlanRequirement` detail beside the `ErrorInfo`, so
  a client can lead the person to the plans of the product. Api-bones reads it
  in Rust and in TypeScript. A client never retries such a refusal: waiting does
  not change the plan.

  Scenario Outline: A refusal says what the plan lacks
    Given a refusal "<connect_code>" saying "<kind>" for item "<item>" of product "scheduling" with "<used>" used of "<allowed>"
    When the refused call is made
    Then the requirement read is "<kind>" for item "<item>" of product "scheduling" with "<used>" used of "<allowed>"

    Examples:
      | connect_code        | kind          | item          | used | allowed |
      | failed_precondition | not_included  | custom_domain | none | none    |
      | resource_exhausted  | limit_reached | seats         | 5    | 5       |
      | resource_exhausted  | limit_reached | drafts        | 0    | 0       |

  Scenario: A plan refusal is not retried even when it names a wait
    Given a refusal "resource_exhausted" saying "limit_reached" for item "seats" of product "scheduling" with "5" used of "5"
    And the refusal names a wait of 1 second
    When the refused call is made
    Then the requirement read is "limit_reached" for item "seats" of product "scheduling" with "5" used of "5"
    And the service was called 1 time

  Scenario: A requirement of an unknown kind is not retried either
    Given a refusal "resource_exhausted" carrying a requirement of an unknown kind
    And the refusal names a wait of 1 second
    When the refused call is made
    Then no requirement is read
    And the service was called 1 time

  Scenario Outline: A detail that would not make a safe link is ignored
    Given a refusal "failed_precondition" saying "not_included" for item "seats" of product "<product>" with "none" used of "none"
    When the refused call is made
    Then no requirement is read

    Examples:
      | product     |
      | ../sign-out |
      | Scheduling  |
