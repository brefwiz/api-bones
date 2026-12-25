# SPDX-License-Identifier: MIT
@library @connect
Feature: Paged lists without batch siblings

  A service that declares unary List RPCs and no batch method binds to the
  platform client and pages through the generated iterator. A service that
  declares neither batch nor paging methods has nothing the platform client
  can drive and is refused before any request is sent.

  Scenario: A list-only service pages through every page without a batch method
    Given a list-only service whose pages are "1,2|3,4|5"
    When the caller reads every item of the list-only service through its platform client
    Then the caller receives the numbers "1,2,3,4,5"
    And the list-only service answered 3 list requests

  Scenario: A service with neither batch nor paging methods is refused
    Given a service with neither batch nor paging methods
    When the SDK constructs a platform client for that service
    Then platform client construction fails with "empty batch policy discovery"

  Scenario: A credential-carrying client pages without the platform client
    Given a list-only service whose pages are "1,2|3,4|5"
    And a client whose transport carries the credential of "ada"
    When the caller walks the paged list-only service through that client
    Then the caller receives the numbers "1,2,3,4,5"
    And the list-only service answered 3 list requests
    And the list requests carried the credentials "ada,ada,ada"
    And no list request asked for list caching

  Scenario: A caller cache never replays across identities
    Given a list-only service whose pages are "1,2|3,4|5"
    And a client whose transport carries the credential of "ada" and whose caller holds a list cache
    When the caller walks the paged list-only service through that client
    And the credential of that client changes to "bob"
    And the caller walks the paged list-only service through that client
    Then the caller receives the numbers "1,2,3,4,5"
    And no page was replayed from the cache
    And the list-only service answered 6 list requests
    And the list requests carried the credentials "ada,ada,ada,bob,bob,bob"
    And every list request asked for list caching
    And no list request carried if-none-match

  Scenario: A source that cannot answer fails a paged list closed as unavailable at the first page
    Given a list-only service whose pages are "1,2|3,4|5"
    And a client whose transport carries the credential of "ada" and whose caller holds a list cache
    And the caller's list cache holds the pages of an earlier walk
    When the caller walks the paged list-only service while its identity source stops answering after 0 pages
    Then the paged walk fails as unavailable after 0 pages
    And the list-only service answered 0 list requests
    And the caller's list cache holds no pages

  Scenario: A source that cannot answer fails a paged list closed as unavailable at a later page boundary
    Given a list-only service whose pages are "1,2|3,4|5"
    And a client whose transport carries the credential of "ada" and whose caller holds a list cache
    And the caller's list cache holds the pages of an earlier walk
    When the caller walks the paged list-only service while its identity source stops answering after 1 pages
    Then the paged walk fails as unavailable after 1 pages
    And the caller receives the numbers "1,2"
    And the caller's list cache holds no pages

  Scenario: A write that answers a list keeps its single response
    Given a journal service holding "1,2" whose write answers its entries
    When the caller appends 6 to the journal
    And the caller then pages the journal through its platform client
    Then the write answers the numbers "1,2,6" in one response
    And the caller receives the numbers "1,2,6"
    And the journal service answered 1 write requests and 1 list requests
