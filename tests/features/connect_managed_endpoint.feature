# SPDX-License-Identifier: MIT
@library @connect @rust-sdk-only
Feature: Managed endpoint

  A Rust caller that reaches a managed provider names its endpoint and the
  source of the bearer each call carries. A source with no credential presents
  no bearer, so the provider refuses the call as unauthenticated and nothing
  stale or empty goes out as a credential. A source with a fixed credential
  cannot renew it, so a refused call is answered once. The endpoint never
  shows its bearer or its TLS configuration when it is printed. TypeScript has
  no managed endpoint, so this surface is Rust alone.

  Scenario: A source with no credential presents no bearer
    Given a bearer source with no credential
    When the source is asked for its bearer
    Then no bearer is presented

  Scenario: A source with a fixed credential cannot renew it
    Given a bearer source holding the credential "fixed-token"
    When the provider refuses the bearer "fixed-token"
    Then the source holds no different credential

  Scenario: The endpoint never shows its bearer or its TLS configuration
    Given a managed endpoint at "https://host.example:8443" with the bearer "super-secret-bearer"
    When the endpoint is printed for debugging
    Then the output names the URL "https://host.example:8443"
    And the output does not contain "super-secret-bearer"
    And the output shows no TLS configuration
    And the endpoint still presents the bearer "super-secret-bearer"

  Scenario: A closure source yields its bearer
    Given a bearer source holding the credential "closure-token"
    When the source is asked for its bearer
    Then the bearer "closure-token" is presented
