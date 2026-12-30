// SPDX-License-Identifier: MIT
/**
 * "The organization's plan lacks this", read from a refused call.
 *
 * A product action a person cannot use because the plan does not include it, or
 * because a limit is reached, is refused with a `bones.v1.PlanRequirement`
 * detail. A caller reads it with {@link planRequirementOf} and leads the person
 * to the plans of the product. It is never retried.
 *
 * This is the TypeScript half of `src/connect/plan_requirement.rs`; both answer
 * `tests/features/connect_plan_requirement.feature`. The values arrive from the
 * remote peer and reach a link, so a detail whose product code or item breaks
 * the grammar is treated as absent.
 */

import type { ConnectError } from "@connectrpc/connect";

import { wireFields } from "./wire.js";

/** The fully-qualified protobuf name of the detail message. */
export const PLAN_REQUIREMENT_TYPE = "bones.v1.PlanRequirement";

/** The most `PlanRequirement` details of one error that are examined. */
export const MAX_PLAN_REQUIREMENTS = 4;

const TYPE_URL_PREFIX = "type.googleapis.com/";
const PRODUCT_CODE_PATTERN = /^[a-z0-9][a-z0-9-]{0,127}$/;
const ITEM_PATTERN = /^[a-z0-9][a-z0-9._-]{0,127}$/;

/** The wire shape of `bones.v1.PlanRequirement`, its kind already told apart. */
export interface PlanRequirementDetail {
  /** The product as it is sold. */
  productCode: string;
  /** The product's own key for what is short. */
  item: string;
  /** Whether the item is not included or its limit is reached. */
  kind: "not_included" | "limit_reached";
  /** For a reached limit, how much of the item is used. */
  used?: bigint;
  /** For a reached limit, how much of the item the plan allows. */
  allowed?: bigint;
}

function textOf(payload: Uint8Array): string | undefined {
  try {
    return new TextDecoder("utf-8", { fatal: true }).decode(payload);
  } catch {
    return undefined;
  }
}

/**
 * Decode protobuf wire bytes. Unknown fields are skipped; malformed input, or a
 * kind this reader does not know, yields `undefined`. The amounts of a
 * requirement that is not a reached limit are dropped.
 */
export function decodePlanRequirement(bytes: Uint8Array): PlanRequirementDetail | undefined {
  const fields = wireFields(bytes);
  if (!fields) return undefined;
  let productCode = "";
  let item = "";
  let kind = 0n;
  let used: bigint | undefined;
  let allowed: bigint | undefined;
  for (const [field, wire] of fields) {
    if (wire.type === "len" && (field === 1 || field === 2)) {
      const value = textOf(wire.value);
      if (value === undefined) return undefined;
      if (field === 1) productCode = value;
      else item = value;
    } else if (wire.type === "varint") {
      if (field === 3) kind = wire.value;
      else if (field === 4) used = BigInt.asUintN(64, wire.value);
      else if (field === 5) allowed = BigInt.asUintN(64, wire.value);
    }
  }
  if (kind === 1n) return { productCode, item, kind: "not_included" };
  if (kind !== 2n) return undefined;
  return {
    productCode,
    item,
    kind: "limit_reached",
    ...(used === undefined ? {} : { used }),
    ...(allowed === undefined ? {} : { allowed }),
  };
}

function planRequirementDetail(detail: unknown): Uint8Array | undefined {
  const { type, value } = detail as { type?: unknown; value?: unknown };
  if (typeof type !== "string" || !(value instanceof Uint8Array)) return undefined;
  const name = type.startsWith(TYPE_URL_PREFIX) ? type.slice(TYPE_URL_PREFIX.length) : type;
  return name === PLAN_REQUIREMENT_TYPE ? value : undefined;
}

/**
 * Whether a Connect error carries a `bones.v1.PlanRequirement` detail, readable
 * or not. Such a refusal is never replayed.
 */
export function carriesPlanRequirement(err: ConnectError): boolean {
  return err.details.some((detail) => planRequirementDetail(detail) !== undefined);
}

/** The first well-formed `bones.v1.PlanRequirement` detail of a Connect error. */
export function planRequirementOf(err: ConnectError): PlanRequirementDetail | undefined {
  let examined = 0;
  for (const detail of err.details) {
    const value = planRequirementDetail(detail);
    if (!value) continue;
    if (examined++ >= MAX_PLAN_REQUIREMENTS) break;
    const requirement = decodePlanRequirement(value);
    if (
      requirement &&
      PRODUCT_CODE_PATTERN.test(requirement.productCode) &&
      ITEM_PATTERN.test(requirement.item)
    ) {
      return requirement;
    }
  }
  return undefined;
}
