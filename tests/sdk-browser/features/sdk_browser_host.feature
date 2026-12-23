# SPDX-License-Identifier: MIT
@library @sdk-browser
Feature: The TypeScript browser host provides storage, the cookie session and session signals

  In a browser the TypeScript host supplies the core with raw I/O only: the
  durable and tab stores, the BroadcastChannel and the resume signals. Rust
  decides every key, partition, credentials mode and signal. The BFF cookie
  session is the browser's own jar; the SDK never reads or writes a cookie.
  Each scenario starts from a new browser context, and the caller is
  anonymous.

  Background:
    Given the caller is anonymous in a new browser context

  @state:happy
  Scenario: An SDK opened on a page without a base address reaches the page origin
    Given the page origin has the widget "w1" named "Anvil" of kind "tool"
    When the caller opens the SDK with no base address and gets the widget "w1"
    Then the name of the widget is "Anvil"
    And the page origin served 1 request(s)

  @state:happy
  Scenario: A remembered value outlives a reload of the page
    Given the page origin has the widget "w1" named "Anvil" of kind "tool"
    When the caller remembers the widget "w1" through the SDK
    And the page reloads
    Then the remembered name of the widget "w1" is "Anvil"
    And the page origin served 1 request(s)

  @state:happy
  Scenario: Storage is partitioned by service origin
    Given the page origin has the widget "w1" named "Anvil" of kind "tool"
    And the second origin serves no widget
    When the caller remembers the widget "w1" through an SDK for the page origin
    Then the remembered name of the widget "w1" through an SDK for the second origin on the same page is ""
    And the page origin served 1 request(s)
    And the second origin served 0 request(s)

  @state:happy
  Scenario: A tab store is seen by a reload of its tab and by no other tab
    When tab A remembers the draft "hello"
    And tab B is opened afterwards
    Then the draft of tab B is ""
    When tab A reloads
    Then the draft of tab A is "hello"

  @state:happy
  Scenario: A BFF cookie set by one call goes with the next call to the page origin
    Given the caller has opened a session
    When the caller asks who they are
    Then the answer is the session that was opened
    And the second request carried the "bw_session" cookie
    And the second request carried no "Authorization" header
    And the second request named an SDK running in the "browser" runtime

  @state:happy
  Scenario: A call on the public path carries no cookie and no caller header
    Given the caller has opened a session
    When the caller asks who they are through an SDK opened at the public path of the page origin
    Then the answer is ""
    And the server saw no "Cookie" header and no caller header

  @state:error
  Scenario: A session that ends in one tab ends in every tab of the origin
    Given tabs A and B each hold an SDK on the same cookie session
    And the server revoked that session
    When tab A asks who it is
    Then the call is refused as unauthenticated
    And the unauthenticated notice of tab A was called 1 time(s)
    And the unauthenticated notice of tab B was called 1 time(s)
    And the next question of tab B sends no CSRF token of the old session
    And the call is refused as unauthenticated

  @state:error
  Scenario: A tab that was frozen when the session ended learns it once on resuming
    Given tabs A and B each hold an SDK on the same cookie session
    And tab B is frozen
    And the server revoked that session
    When tab A asks who it is and tab B is then set active and made visible
    Then the call is refused as unauthenticated
    And the unauthenticated notice of tab B was called 1 time(s)

  @state:happy
  Scenario: A store the caller passes replaces the browser's
    Given the page origin has the widget "w1" named "Anvil" of kind "tool"
    And the SDK is opened with an in-memory durable store
    When the caller remembers the widget "w1" through the SDK
    Then the browser's localStorage holds no "brefwiz.api-bones/v1/" key
    When the page reloads and the SDK is opened with an in-memory durable store
    Then the remembered name of the widget "w1" is ""

  @state:happy
  Scenario: A backend-for-frontend session in a browser uses the browser's own cookies
    Given the SDK is opened with a backend-for-frontend session
    And the caller has opened a session
    When the caller asks who they are
    Then the answer is the session that was opened
    And the second request carried the "bw_session" cookie
    And the second request carried no "Authorization" header

  @state:error
  Scenario: A session naming a cookie jar is refused in a browser before anything is sent
    When the caller opens the SDK with a session naming a cookie jar
    Then the call is refused with the code "VALIDATION_FAILED" from the emitter "bones" with the platform code "VALIDATION_FAILED" and the Connect code "invalid_argument"
    And the page origin served 0 request(s)

  @state:error
  Scenario: A session naming a client identity is refused in a browser before anything is sent
    When the caller opens the SDK with a session naming a client identity
    Then the call is refused with the code "VALIDATION_FAILED" from the emitter "bones" with the platform code "VALIDATION_FAILED" and the Connect code "invalid_argument"
    And the page origin served 0 request(s)

  @state:error
  Scenario: A session naming a server trust is refused in a browser before anything is sent
    When the caller opens the SDK with a session naming a server trust
    Then the call is refused with the code "VALIDATION_FAILED" from the emitter "bones" with the platform code "VALIDATION_FAILED" and the Connect code "invalid_argument"
    And the page origin served 0 request(s)
