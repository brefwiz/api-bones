// SPDX-License-Identifier: MIT
//
// Which hosts are workloads of the fleet, and the refusal of a call to one that
// no client certificate goes with. The TypeScript half of `in_fleet_label` and
// `unidentified_refusal` in `api-bones-transport`: same hosts, same codes.

import { Code, ConnectError } from "@connectrpc/connect";

import { encodeErrorInfo } from "./error-encode.js";
import { ERROR_INFO_TYPE } from "./error-info.js";
import { DNS_LABEL } from "./workload-identity.js";

/**
 * The workload a URL host names when it is in-fleet: a single DNS label,
 * `<label>.<ns>.svc` or `<label>.<ns>.svc.cluster.local`. Any other host is
 * public, and so is `localhost`. The host must be lower-case.
 */
export function inFleetLabel(host: string): string | undefined {
  const [label = "", ...rest] = host.replace(/\.+$/, "").split(".");
  if (!DNS_LABEL.test(label)) return undefined;
  if (rest.length === 0) return label === "localhost" ? undefined : label;
  const [namespace = "", ...suffix] = rest;
  const zone = suffix.join(".");
  return DNS_LABEL.test(namespace) && (zone === "svc" || zone === "svc.cluster.local") ? label : undefined;
}

export function refusal(code: string, status: Code, detail: string): ConnectError {
  const error = new ConnectError(`${code}: ${detail}`, status);
  error.details = [{ type: ERROR_INFO_TYPE, value: encodeErrorInfo({ code, emitter: "bones" }) }];
  return error;
}

/**
 * The refusal of a call to `host` over `scheme` that no client certificate goes
 * with, `undefined` for a host outside the fleet: `INSECURE_IN_FLEET` over a
 * scheme other than `https`, `WORKLOAD_IDENTITY_UNAVAILABLE` otherwise.
 */
export function unidentifiedRefusal(scheme: string, host: string): ConnectError | undefined {
  if (inFleetLabel(host.toLowerCase()) === undefined) return undefined;
  return scheme === "https"
    ? refusal(
        "WORKLOAD_IDENTITY_UNAVAILABLE",
        Code.Unavailable,
        `${host} is a workload of the fleet and this host has no workload identity`,
      )
    : refusal("INSECURE_IN_FLEET", Code.FailedPrecondition, `${host} is a workload of the fleet and needs https`);
}
