// SPDX-License-Identifier: MIT
/**
 * The TypeScript half of `tests/features/connect_plan_requirement.feature`.
 *
 * The refused call goes over loopback HTTP: a real Connect node handler throws
 * the refusal, and a real Connect web transport carrying the shipped retry
 * interceptor reads it back from the server's response.
 */

import assert from "node:assert/strict";
import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";

import { After, Given, Then, When, World } from "@cucumber/cucumber";

import {
  Code,
  ConnectError,
  makeRetryInterceptor,
  planRequirementOf,
  type PlanRequirementDetail,
} from "@brefwiz/api-bones-connect";
import { create } from "@bufbuild/protobuf";
import { connectNodeAdapter } from "@connectrpc/connect-node";
import { createConnectTransport } from "@connectrpc/connect-web";

import { PlanRequirementKind, PlanRequirementSchema } from "../generated/bones/v1/plan_requirement_pb.js";
import { CONNECT_CODES, unaryMethodFixture } from "./support.ts";

interface PlanRequirementWorld extends World {
  refusal?: ConnectError;
  failure?: ConnectError;
  server?: Server;
  calls?: number;
}

const amount = (text: string): bigint | undefined => (text === "none" ? undefined : BigInt(text));

function expected(
  kind: string,
  item: string,
  productCode: string,
  used: string,
  allowed: string,
): PlanRequirementDetail {
  const amounts = {
    ...(used === "none" ? {} : { used: BigInt(used) }),
    ...(allowed === "none" ? {} : { allowed: BigInt(allowed) }),
  };
  return { productCode, item, kind: kind as PlanRequirementDetail["kind"], ...amounts };
}

After(async function (this: PlanRequirementWorld) {
  const server = this.server;
  if (server?.listening) {
    await new Promise<void>((resolve) => {
      server.close(() => resolve());
      server.closeAllConnections();
    });
  }
});

Given(
  /^a refusal "([^"]*)" saying "([^"]*)" for item "([^"]*)" of product "([^"]*)" with "([^"]*)" used of "([^"]*)"$/,
  function (
    this: PlanRequirementWorld,
    codeName: string,
    kind: string,
    item: string,
    productCode: string,
    used: string,
    allowed: string,
  ) {
    const code = CONNECT_CODES[codeName];
    assert.ok(code !== undefined, `unknown code ${codeName}`);
    const value = create(PlanRequirementSchema, {
      productCode,
      item,
      kind: kind === "limit_reached" ? PlanRequirementKind.LIMIT_REACHED : PlanRequirementKind.NOT_INCLUDED,
      used: amount(used),
      allowed: amount(allowed),
    });
    this.refusal = new ConnectError("the plan lacks it", code, undefined, [
      { desc: PlanRequirementSchema, value },
    ]);
  },
);

Given(
  'a refusal "resource_exhausted" carrying a requirement of an unknown kind',
  function (this: PlanRequirementWorld) {
    const value = create(PlanRequirementSchema, {
      productCode: "scheduling",
      item: "seats",
      kind: 7 as PlanRequirementKind,
    });
    this.refusal = new ConnectError("the plan lacks it", Code.ResourceExhausted, undefined, [
      { desc: PlanRequirementSchema, value },
    ]);
  },
);

Given("the refusal names a wait of 1 second", function (this: PlanRequirementWorld) {
  assert.ok(this.refusal);
  this.refusal.metadata.set("retry-after", "1");
});

When("the refused call is made", async function (this: PlanRequirementWorld) {
  const refusal = this.refusal;
  assert.ok(refusal);
  this.calls = 0;
  const method = unaryMethodFixture("pkg.v1.PlanService", "Method");
  const handler = connectNodeAdapter({
    routes: (router) => {
      router.rpc(method, async () => {
        this.calls = (this.calls ?? 0) + 1;
        throw refusal;
      });
    },
  });
  const server = createServer(handler);
  this.server = server;
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address() as AddressInfo;
  const transport = createConnectTransport({
    baseUrl: `http://127.0.0.1:${port}`,
    interceptors: [makeRetryInterceptor({ policyByRpc: new Map() })],
  });
  try {
    await transport.unary(method, undefined, 5_000, undefined, {});
  } catch (error) {
    this.failure = ConnectError.from(error);
  }
  assert.ok(this.failure, "the call was not refused");
});

Then(
  /^the requirement read is "([^"]*)" for item "([^"]*)" of product "([^"]*)" with "([^"]*)" used of "([^"]*)"$/,
  function (
    this: PlanRequirementWorld,
    kind: string,
    item: string,
    productCode: string,
    used: string,
    allowed: string,
  ) {
    assert.ok(this.failure);
    assert.deepEqual(planRequirementOf(this.failure), expected(kind, item, productCode, used, allowed));
  },
);

Then("no requirement is read", function (this: PlanRequirementWorld) {
  assert.ok(this.failure);
  assert.equal(planRequirementOf(this.failure), undefined);
});

Then(/^the service was called (\d+) time$/, function (this: PlanRequirementWorld, calls: string) {
  assert.equal(this.calls, Number(calls));
});
