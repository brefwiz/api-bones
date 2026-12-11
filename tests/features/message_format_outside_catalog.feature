# SPDX-License-Identifier: MIT

@library @connect
Feature: A message formatted outside the catalog rules

  # Copy a page owns, outside any catalog, may leave a date or time without a
  # style or name its fields with a `::` skeleton, takes `selectordinal` and
  # every time style, and renders a style with the default formats of
  # `intl-messageformat`. Rust renders catalog messages only and has no such
  # mode.
  Scenario Outline: Outside the catalog rules a date or time takes no style or a field skeleton
    Given the message pattern "<pattern>" with args "at=timestamp:2026-11-20T14:05:00Z"
    When the message is formatted for "en" in time zone "UTC" outside the catalog rules
    Then the formatted message is "<text>"

    Examples:
      | pattern             | text         |
      | {at, date}          | 11/20/2026   |
      | {at, time}          | 2:05:00 PM   |
      | {at, date, ::yMMMd} | Nov 20, 2026 |
      | {at, time, ::Hm}    | 14:05        |

  Scenario Outline: Outside the catalog rules a style names the default date and time fields
    Given the message pattern "<pattern>" with args "at=timestamp:2026-11-20T14:05:00Z"
    When the message is formatted for "en" in time zone "UTC" outside the catalog rules
    Then the formatted message is "<text>"

    Examples:
      | pattern            | text                      |
      | {at, date, short}  | 11/20/26                  |
      | {at, date, medium} | Nov 20, 2026              |
      | {at, date, long}   | November 20, 2026         |
      | {at, date, full}   | Friday, November 20, 2026 |
      | {at, time, short}  | 2:05 PM                   |
      | {at, time, medium} | 2:05:00 PM                |
      | {at, time, long}   | 2:05:00 PM UTC            |
      | {at, time, full}   | 2:05:00 PM UTC            |

  Scenario Outline: Outside the catalog rules selectordinal selects by the ordinal rules
    Given the message pattern "{n, selectordinal, one {#st} two {#nd} few {#rd} other {#th}}" with args "n=int64:<n>"
    When the message is formatted for "en" in time zone "UTC" outside the catalog rules
    Then the formatted message is "<text>"

    Examples:
      | n  | text |
      | 1  | 1st  |
      | 2  | 2nd  |
      | 3  | 3rd  |
      | 4  | 4th  |
      | 11 | 11th |
      | 21 | 21st |

  Scenario: A medium German date outside the catalog rules
    Given the message pattern "{at, date, medium}" with args "at=timestamp:2026-11-20T14:05:00Z"
    When the message is formatted for "de" in time zone "UTC" outside the catalog rules
    Then the formatted message is "20. Nov. 2026"

  Scenario: A medium German date under the catalog rules
    Given the message pattern "{at, date, medium}" with args "at=timestamp:2026-11-20T14:05:00Z"
    When the message is formatted for "de" in time zone "UTC" under the catalog rules
    Then the formatted message is "20.11.2026"
