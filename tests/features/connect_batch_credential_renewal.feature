# SPDX-License-Identifier: MIT
@library @connect @batch @rust-sdk-only
Feature: Batched reads renew a refused credential once

  A server that refuses the credential a batch call carried does not end the
  call at once: the client asks its token source to renew that credential and
  sends the call again, once. The renewed credential must still speak for the
  caller the call started as. A source that cannot renew, or that renews to
  another caller, fails the call closed with nothing more sent; a source with
  nothing newer, or a server that refuses the renewed credential too, leaves
  the caller with the server's own refusal. TypeScript is not part of this
  contract: its batch client holds a synchronous session snapshot and has no
  renewing service credential.

  The source says which refusals name its credential. One it does not claim is
  the call's own error: nothing is renewed and nothing is sent again.

  Scenario: A refusal the token source does not claim reaches the caller after one request
    Given the organization "acme" has widgets "w1,w2"
    And the caller is "ada" of organization "acme"
    And the server refuses every credential as unauthenticated
    And the token source renews the caller's credential to another of the same caller
    And the token source claims no refusal as its credential's
    When the caller batch-gets "w1,w2"
    Then every position carries the server's refusal "credential refused"
    And the server was sent 1 request in all
    And the token source was asked to renew 0 times

  Scenario: A refusal the token source does not claim keeps a paged list's cache
    Given the organization "acme" has the widget "w1" with parts "a,b,c,d,e"
    And the part lists page 2 at a time
    And the caller is "ada" of organization "acme"
    And the caller has listed the parts of "w1" through the platform list call
    And the server refuses every credential as unauthenticated
    And the token source renews the caller's credential to another of the same caller
    And the token source claims no refusal as its credential's
    When the caller lists the parts of "w1" through the platform list call
    Then group 1 fails with "unauthenticated"
    And the server was sent 4 requests in all
    And the token source was asked to renew 0 times

  Scenario: A paged list refused for something else is offered its cached revision again
    Given the organization "acme" has the widget "w1" with parts "a,b,c,d,e"
    And the part lists page 2 at a time
    And the caller is "ada" of organization "acme"
    And the caller has listed the parts of "w1" through the platform list call
    And the server refuses every credential as unauthenticated
    And the token source claims no refusal as its credential's
    And the caller's list of the parts of "w1" was refused
    And the server accepts every credential again
    When the caller lists the parts of "w1" through the platform list call
    Then group 1 is for "w1" and lists the parts "a,b,c,d,e"
    And the server received 4 "ListWidgetParts" requests
    And the last "ListWidgetParts" request offered the cached revision

  Scenario: A paged list refused for its credential is read in full again
    Given the organization "acme" has the widget "w1" with parts "a,b,c,d,e"
    And the part lists page 2 at a time
    And the caller is "ada" of organization "acme"
    And the caller has listed the parts of "w1" through the platform list call
    And the server refuses every credential as unauthenticated
    And the token source has nothing newer than the caller's credential
    And the caller's list of the parts of "w1" was refused
    And the server accepts every credential again
    When the caller lists the parts of "w1" through the platform list call
    Then group 1 is for "w1" and lists the parts "a,b,c,d,e"
    And the server received 6 "ListWidgetParts" requests

  Scenario: A refused credential is renewed once and the batch is sent again
    Given the organization "acme" has widgets "w1,w2"
    And the caller is "ada" of organization "acme"
    And the server refuses the credential the caller holds as unauthenticated
    And the token source renews the caller's credential to another of the same caller
    When the caller batch-gets "w1,w2"
    Then the results are the widgets "w1,w2"
    And the server was sent 2 requests in all
    And the first request carried the credential the server refused
    And the second request carried the renewed credential
    And the token source was asked to renew 1 time

  Scenario Outline: A source that cannot answer fails the call closed
    Given the organization "acme" has widgets "w1,w2"
    And the caller is "ada" of organization "acme"
    And the server refuses the credential the caller holds as unauthenticated
    And the token source <failure>
    When the caller batch-gets "w1,w2"
    Then every position fails with "<code>"
    And no position carries the token source's own words
    And the server was sent <sent> in all

    Examples:
      | failure                                    | sent       | code            |
      | cannot answer                              | 0 requests | unavailable     |
      | cannot renew the caller's credential       | 1 request  | unavailable     |

  Scenario: A credential renewed to another caller is refused and nothing more is sent
    Given the organization "acme" has widgets "w1,w2"
    And the caller is "ada" of organization "acme"
    And the server refuses the credential the caller holds as unauthenticated
    And the token source renews the caller's credential to one of subject "bob" of organization "acme"
    When the caller batch-gets "w1,w2"
    Then every position fails with "unauthenticated"
    And every position carries the ErrorInfo "BATCH_IDENTITY_CHANGED"
    And the server was sent 1 request in all

  Scenario: A refusal that outlives the renewal reaches the caller after two requests
    Given the organization "acme" has widgets "w1,w2"
    And the caller is "ada" of organization "acme"
    And the server refuses every credential as unauthenticated
    And the token source renews the caller's credential to another of the same caller
    When the caller batch-gets "w1,w2"
    Then every position carries the server's refusal "credential refused"
    And the server was sent 2 requests in all
    And the token source was asked to renew 1 time

  Scenario: A coalesced single get is renewed once and sent again
    Given the organization "acme" has widgets "w1"
    And the caller is "ada" of organization "acme"
    And the server refuses the credential the caller holds as unauthenticated
    And the token source renews the caller's credential to another of the same caller
    When the callers get "w1" at the same time
    Then the results are the widgets "w1"
    And the server received 1 "GetWidget" request
    And the server was sent 2 requests in all
    And the last request carried the renewed credential
    And the token source was asked to renew 1 time

  Scenario: A grouped continuation is renewed once and its page sent again
    Given the organization "acme" has the widget "w1" with parts "a,b,c,d,e"
    And the part lists page 2 at a time
    And the caller is "ada" of organization "acme"
    And the caller has batch-listed the parts of "w1"
    And the server refuses the credential the caller holds as unauthenticated
    And the token source renews the caller's credential to another of the same caller
    When the consumer continues the list call of parts group 1
    Then group 1 is for "w1" and lists the parts "a,b,c,d,e"
    And the server was sent 4 requests in all
    And the last request carried the renewed credential
    And the token source was asked to renew 1 time

  Scenario: A paged list is renewed once and its page sent again
    Given the organization "acme" has the widget "w1" with parts "a,b,c,d,e"
    And the part lists page 2 at a time
    And the caller is "ada" of organization "acme"
    And the server refuses the credential the caller holds as unauthenticated
    And the token source renews the caller's credential to another of the same caller
    When the caller lists the parts of "w1" through the platform list call
    Then group 1 is for "w1" and lists the parts "a,b,c,d,e"
    And the server was sent 4 requests in all
    And the last request carried the renewed credential
    And the token source was asked to renew 1 time

  Scenario: A source with nothing newer leaves the caller with the server's refusal
    Given the organization "acme" has widgets "w1,w2"
    And the caller is "ada" of organization "acme"
    And the server refuses the credential the caller holds as unauthenticated
    And the token source has nothing newer than the caller's credential
    When the caller batch-gets "w1,w2"
    Then every position carries the server's refusal "credential refused"
    And the server was sent 1 request in all
