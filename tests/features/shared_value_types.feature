# SPDX-License-Identifier: MIT
@library @protos @rust-sdk-only
Feature: A contract reuses the shared postal address, structured-data fragment and structured event

  A contract author types a field with a shared `bones.v1` value instead of
  declaring its own copy: `bones.v1.PostalAddress` for a postal address and
  `bones.v1.StructuredDataFragment` for a structured-data fragment and
  `bones.v1.StructuredEvent` for an event's typed twin, which names the
  series it belongs to only when it belongs to one and says whether attending
  is free. The shape
  is read back from the compiled contract. Every part of a postal address is
  optional, because addresses differ by country, and an address carries no
  label. The surface is Rust alone: all three messages ship in api-bones-protos.

  @state:happy
  Scenario: A field typed as the shared postal address reads back every optional part
    Given a contract field "address" typed "bones.v1.PostalAddress" from "bones/v1/address.proto"
    When the field "address" is read back from the compiled contract
    Then its type carries exactly 6 fields
    And its field "line1" is an optional string
    And its field "line2" is an optional string
    And its field "locality" is an optional string
    And its field "region" is an optional string
    And its field "postal_code" is an optional string
    And its field "country" is an optional string

  @state:happy
  Scenario: A field typed as the shared structured-data fragment reads back its document and indexability
    Given a contract field "fragment" typed "bones.v1.StructuredDataFragment" from "bones/v1/structured_data.proto"
    When the field "fragment" is read back from the compiled contract
    Then its type carries exactly 2 fields
    And its field "json_ld" is a string
    And its field "indexable" is a bool

  @state:happy
  Scenario: A field typed as the shared structured event reads back its identity, timing, capacity, status, series and free access
    Given a contract field "event" typed "bones.v1.StructuredEvent" from "bones/v1/structured_data.proto"
    When the field "event" is read back from the compiled contract
    Then its type carries exactly 8 fields
    And its field "id" is a string
    And its field "organizer_org_id" is a string
    And its field "demand_closes_at" is a timestamp
    And its field "remaining_attendee_capacity" is an int32
    And its field "status" is the enum "bones.v1.StructuredEventStatus" with values "STRUCTURED_EVENT_STATUS_UNSPECIFIED,STRUCTURED_EVENT_STATUS_SCHEDULED,STRUCTURED_EVENT_STATUS_CANCELLED,STRUCTURED_EVENT_STATUS_RESCHEDULED"
    And its field "previous_starts_at" is a repeated timestamp
    And its field "series_id" is an optional string
    And its field "is_accessible_for_free" is a bool

  @state:error
  Scenario: The shared postal address carries no label
    Given a contract field "address" typed "bones.v1.PostalAddress" from "bones/v1/address.proto"
    When the field "address" is read back from the compiled contract
    Then reading its field "label" is refused
