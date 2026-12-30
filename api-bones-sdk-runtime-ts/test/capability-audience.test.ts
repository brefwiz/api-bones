// SPDX-License-Identifier: MIT
// The audience numbers a compiled contract carries are wire values: a reader matches a value,
// never an order, so each name keeps its number.
import { describe, expect, it } from "vitest";
import { CapabilityAudience, CapabilityAudienceSchema } from "../src/generated/bones/v1/annotations_pb.js";

describe("bones.v1.CapabilityAudience", () => {
  it("declares each audience under its fixed number", () => {
    expect(CapabilityAudienceSchema.values.map((value) => [value.name, value.number])).toEqual([
      ["CAPABILITY_AUDIENCE_UNSPECIFIED", 0],
      ["CAPABILITY_AUDIENCE_ADMINISTRATORS", 1],
      ["CAPABILITY_AUDIENCE_MEMBERS", 2],
      ["CAPABILITY_AUDIENCE_EVERYONE", 3],
      ["CAPABILITY_AUDIENCE_MEMBERS_RELAYED", 4],
      ["CAPABILITY_AUDIENCE_PLATFORM_OPERATORS", 5],
      ["CAPABILITY_AUDIENCE_PURCHASERS", 6],
      ["CAPABILITY_AUDIENCE_ORGANIZATION_PEOPLE", 7],
      ["CAPABILITY_AUDIENCE_ORGANIZATION_ADMINISTRATORS", 8],
    ]);
  });

  it("generates the organization administrators audience as its own value", () => {
    expect(CapabilityAudience.ORGANIZATION_ADMINISTRATORS).toBe(8);
    expect(CapabilityAudience.ADMINISTRATORS).toBe(1);
  });
});
