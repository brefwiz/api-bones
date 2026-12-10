# SPDX-License-Identifier: MIT
@library @sdk-call
Feature: An export runs as an npm bin

  The TypeScript lane runs the command installed from the packed package; the
  Rust lane calls the function the command runs.

  @state:happy
  Scenario: The bin writes what the export answers and exits with its code
    When the caller runs the echo bin with "one two"
    Then the bin exits with 0
    And the bin writes "one" to stdout
    And the bin writes "two" to stdout
    And the bin writes "echoed 2 argument(s)" to stderr

  @state:error
  Scenario: The bin run with no argument answers its usage
    When the caller runs the echo bin with ""
    Then the bin exits with 2
    And the bin writes "usage: api-bones-test-echo ARG..." to stderr

  @state:error
  Scenario: A rejection of the export is its message on stderr and exit 1
    When the caller runs the echo bin with "--refuse"
    Then the bin exits with 1
    And the bin writes "the echo refuses --refuse" to stderr
