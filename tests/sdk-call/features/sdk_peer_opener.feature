# SPDX-License-Identifier: MIT
@library @sdk-call
Feature: An export opens a peer SDK on its credential object

  A package with no client of its own answers another package's SDK: every
  call made on it presents the credential the export returned.

  @state:happy
  Scenario: The opened peer SDK presents the credential of the export
    Given a peer SDK caller "ada" in "acme"
    When the caller asks the peer SDK who the caller is
    Then the server read the bearer of "ada" in "acme" on "WhoAmI"
    And the peer SDK named itself to the server as the SDK of this language

  @state:error
  Scenario: A base URL the peer SDK refuses reaches the caller of the export
    Given a peer credential of "ada" in "acme" at "not a url"
    When the caller opens the peer SDK on that credential
    Then the opener is refused with the platform code "VALIDATION_FAILED"
