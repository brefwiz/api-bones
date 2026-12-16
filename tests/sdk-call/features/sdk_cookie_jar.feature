# SPDX-License-Identifier: MIT
@library @sdk-call
Feature: A session outside a browser keeps its cookies in a jar of its own

  A host that is no browser gives its session a cookie jar bound to the origin
  of the server. What the server sets on one call goes with the next call of
  that session, and with no call of another session.

  @state:happy
  Scenario: A session cookie set on sign-in authenticates the next call
    Given the caller "ada" holds a cookie jar of their own
    When "ada" opens a session through the SDK
    And "ada" asks who they are through the SDK
    Then "ada" is answered the session "ada" opened
    And the server saw the last request carry the cookie of the session "ada" opened from the page origin of the server

  @state:happy
  Scenario: A jar taken from the SDK package keeps the session's cookies for the next call
    Given the caller "ada" takes a cookie jar from the SDK package
    When "ada" opens a session through the SDK over the jar taken from the SDK package
    And "ada" asks who they are through the SDK
    Then "ada" is answered the session "ada" opened
    And the server saw the last request carry the cookie of the session "ada" opened from the page origin of the server

  @state:happy
  Scenario: Two sessions with jars of their own see only their own session
    Given the caller "ada" holds a cookie jar of their own
    And the caller "bob" holds a cookie jar of their own
    When "ada" opens a session through the SDK
    And "bob" asks who they are through the SDK
    Then "bob" is answered no session
    When "bob" opens a session through the SDK
    And "ada" asks who they are through the SDK
    Then "ada" is answered the session "ada" opened

  @state:happy
  Scenario: A session with a jar of its own never replays another's cached pages
    Given the numbers server behind the jars has the pages "1,2"
    And the caller "ada" holds a cookie jar of their own over a page cache the callers share
    And the caller "bob" holds a cookie jar of their own over a page cache the callers share
    When "ada" reads the first page of numbers twice over one client through the SDK
    Then "ada" is answered the page "1,2"
    And the last request offered the server a page revision
    When "bob" reads the first page of numbers through the SDK
    Then "bob" is answered the page "1,2"
    And the last request offered the server no page revision

  @state:happy
  Scenario: A call refused for a stale CSRF token succeeds on one replay with the new one
    Given the caller "ada" holds a cookie jar of their own
    When "ada" opens a session through the SDK
    And the server asks the next session request for a new CSRF token
    And "ada" opens a session through the SDK
    Then the server saw 3 requests over the jar
    And the server saw the last two requests carry the CSRF tokens "csrf-s1" and then "csrf-rotated"
    When "ada" asks who they are through the SDK
    Then "ada" is answered the session "ada" opened

  @state:happy
  Scenario: A call the server never processed is sent once more
    Given the caller "ada" holds a cookie jar of their own
    When the server refuses the next stream without processing it
    And "ada" opens a session through the SDK
    Then the server refused 1 stream unprocessed
    And the server saw 1 requests over the jar
    When "ada" asks who they are through the SDK
    Then "ada" is answered the session "ada" opened

  @state:error
  Scenario: A call never processed and then refused for a stale CSRF token is sent twice at most
    Given the caller "ada" holds a cookie jar of their own
    When the server asks the next session request for a new CSRF token
    And the server refuses the next stream without processing it
    And "ada" tries to open a session through the SDK
    Then "ada" is refused the session as permission_denied
    And the server refused 1 stream unprocessed
    And the server saw 1 requests over the jar

  @state:error
  Scenario: A client that chose no jar is not given the session the host's jar holds
    Given the caller "ada" holds a cookie jar of their own
    When "ada" opens a session through the SDK
    And "ada" asks who they are through the SDK with no cookie jar
    Then "ada" is answered no session
    And the server saw the last request carry no cookie
    When "ada" asks who they are through the SDK
    Then "ada" is answered the session "ada" opened

  @state:error
  Scenario: A jar holding a session opens no client of the same host over another port
    Given the caller "ada" holds a cookie jar of their own
    When "ada" opens a session through the SDK
    And "ada" asks through the SDK for a client of the server's other address over the jar they hold
    Then "ada" is refused the client as invalid_argument
    And the server saw 1 requests over the jar

  @state:error
  Scenario: A jar of an https page origin opens no client of the same host over http
    When "ada" asks through the SDK for a client of the server over a jar of its address under https
    Then "ada" is refused the client as invalid_argument
    And the refusal given to "ada" names the https origin of the server
    And no request reached the jar's server

  @state:error
  Scenario: A jar admits no client of a server off its page origin
    When "ada" asks through the SDK for a client of the server over a jar of the page origin "https://elsewhere.example.test"
    Then "ada" is refused the client as invalid_argument
    And the refusal given to "ada" names the page origin "https://elsewhere.example.test"
    And no request reached the jar's server

  @state:error
  Scenario: A jar admits no client of an empty base address
    When "ada" asks through the SDK for a client of an empty base address over a jar of the server's origin
    Then "ada" is refused the client as invalid_argument
    And no request reached the jar's server

  @state:happy
  Scenario: A session the opener package opens over a jar authenticates the SDK package's next call
    Given the caller "ada" holds a cookie jar of their own
    And "ada" has opened a session through the opener package
    When "ada" asks who they are through the SDK
    Then "ada" is answered the session "ada" opened
    And the server saw the last request carry the cookie of the session "ada" opened from the page origin of the server
