# SPDX-License-Identifier: MIT
@library @connect
Feature: A refusal the credential source marks reaches the caller

  A credential source that fails is answered with a fixed refusal, so none of
  its text reaches the caller. A refusal the source marks as meant for its
  caller is the call's own answer instead: nothing further is sent or retried,
  no credential is renewed and the host is told of no ended session. The mark
  is honoured once, so a source that passes on the refusal of a call it made
  itself is answered with the fixed refusal again. Rust and TypeScript answer
  the same file.

  Background:
    Given a server that counts the requests of a caller

  Scenario: A marked refusal reaches the caller and nothing is sent
    Given a credential source that marks its refusal of every read as "permission_denied" saying "finish signing in"
    When the caller reads through the refusing source
    Then the caller is refused as "permission_denied" saying "finish signing in"
    And the server received 0 requests of that caller
    And the refusing source was asked to renew 0 times

  Scenario: A failure the source does not mark stays a source that could not answer
    Given a credential source that fails every read saying "vault sealed at node 7"
    When the caller reads through the refusing source
    Then the caller is told "SERVICE_UNAVAILABLE" without the words "vault sealed"
    And the server received 0 requests of that caller

  Scenario: A marked refusal to renew replaces the server's refusal
    Given the server refuses the next request of that caller as unauthenticated
    And a credential source that marks its refusal to renew as "permission_denied" saying "finish signing in"
    When the caller reads through the refusing source
    Then the caller is refused as "permission_denied" saying "finish signing in"
    And the server received 1 request of that caller
    And the refusing source was asked to renew 1 time
    And the refusing source's host heard of no ended session

  Scenario: A refusal passed on from another source is masked
    Given a credential source that passes on the marked refusal of another source saying "inner sign-in wanted"
    When the caller reads through the refusing source
    Then the caller is told "SERVICE_UNAVAILABLE" without the words "inner sign-in wanted"
    And the server received 0 requests of that caller

  Scenario: A marked unauthenticated refusal renews nothing and ends no session
    Given a credential source that marks its refusal of every read as "unauthenticated" saying "enter your code"
    When the caller reads through the refusing source
    Then the caller is refused as "unauthenticated" saying "enter your code"
    And the server received 0 requests of that caller
    And the refusing source was asked to renew 0 times
    And the refusing source's host heard of no ended session

  Scenario: A marked throttle on a retried read is asked once and keeps its wait
    Given the server is unavailable for the next request of that caller
    And a credential source that marks its refusal, once a request was sent, as "resource_exhausted" saying "try again shortly" with a wait of 1 second
    When the caller reads through the refusing source
    Then the caller is refused as "resource_exhausted" saying "try again shortly"
    And the caller is told to wait 1 second
    And the server received 1 request of that caller
    And the refusing source refused 1 read
    And the refusing source was asked to renew 0 times

  Scenario: A marked refusal to a page fetched ahead reaches the caller and drops the list cache
    Given a cached list of two pages read through a source that marks its refusal, once switched on and 2 requests were sent, as "permission_denied" saying "finish signing in"
    When the caller reads the list a page ahead, its second page once the source refused, after the server turned that page away
    Then the caller is refused as "permission_denied" saying "finish signing in"
    And the server received 2 requests of that caller
    And the caller's list cache holds nothing

  Scenario: A marked refusal reaches every widget of a batched read
    Given a batched widgets client, its list of parts cached, whose credential source marks its refusal, once switched on and the server received 0 requests, as "permission_denied" saying "finish signing in"
    When the caller batch-reads widgets while the source refuses
    Then every batched widget is refused as "permission_denied" saying "finish signing in"
    And the server received 0 requests of that caller

  Scenario: A marked refusal to send a batched list reaches the caller and drops the list cache
    Given a batched widgets client, its list of parts cached, whose credential source marks its refusal, once switched on and the server received 0 requests, as "permission_denied" saying "finish signing in"
    When the caller lists the parts while the source refuses
    Then the list of parts is refused as "permission_denied" saying "finish signing in"
    And the server received 0 requests of that caller
    And the next list of parts carries no if-none-match

  Scenario: A marked refusal to deliver a batched list reaches the caller and drops the list cache
    Given a batched widgets client, its list of parts cached, whose credential source marks its refusal, once switched on and the server received 1 request, as "permission_denied" saying "finish signing in"
    When the caller lists the parts while the source refuses
    Then the list of parts is refused as "permission_denied" saying "finish signing in"
    And the server received 1 request of that caller
    And the next list of parts carries no if-none-match

  Scenario: A marked refusal to a batched page fetched ahead reaches the caller after the source answers again
    Given a batched widgets client, its list of parts cached, whose credential source marks its refusal, once switched on and the server received 2 requests, as "permission_denied" saying "finish signing in"
    When the caller lists two pages of parts a page ahead, reading the second once the source answers again
    Then the list of parts is refused as "permission_denied" saying "finish signing in"
    And the server received 2 requests of that caller
    And the next list of parts carries no if-none-match
