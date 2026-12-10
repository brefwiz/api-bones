// SPDX-License-Identifier: MIT
/**
 * The Postgres scenarios of `tests/sdk-call/features/sdk_runtime_sql.feature`, against the
 * server `DATABASE_URL` names. Each call goes through the test service's
 * wrapper, so the wasm core asks the exchange the package's Node entry
 * installs.
 */

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

import { After, Given, Then, When, type World } from "@cucumber/cucumber";
import { init, sqlSession, type SqlOutcome, type SqlSession } from "@brefwiz/api-bones-test-service-sdk";

/** Long enough for any statement that is meant to answer. */
const WITHIN_MS = 5000;
/** Short enough that `pg_sleep(30)` cannot answer. */
const LATE_MS = 200;

interface SqlWorld extends World {
  session?: SqlSession;
  /** What the call of the When answered. */
  outcome?: SqlOutcome;
  /** What the host wrote to stderr while that call ran. */
  hostReports?: string;
}

function serverUrl(): string {
  const url = process.env.DATABASE_URL;
  assert.ok(url, "DATABASE_URL names the Postgres server these scenarios run against");
  return url;
}

function answer(world: SqlWorld): SqlOutcome {
  assert.ok(world.outcome, "a When made a call");
  return world.outcome;
}

function cellsOf(params: string) {
  return { cells: (JSON.parse(params) as Array<string | null>).map((text) => (text === null ? {} : { text })) };
}

After({ tags: "@sdk-runtime-sql" }, async function (this: SqlWorld) {
  await this.session?.endSql();
});

Given("a Postgres session holding no connection", async function (this: SqlWorld) {
  await init();
  this.session = sqlSession();
});

Given("an open Postgres connection", async function (this: SqlWorld) {
  await init();
  this.session = sqlSession();
  assert.equal((await this.session.connectSql(serverUrl(), "contract")).failure, "");
});

Given("a Postgres connection lost to a late statement", async function (this: SqlWorld) {
  await init();
  this.session = sqlSession();
  assert.equal((await this.session.connectSql(serverUrl(), "contract")).failure, "");
  assert.equal((await this.session.querySql("SELECT pg_sleep(30)", { cells: [] }, LATE_MS)).failure, "TIMEOUT");
});

When("the core opens a Postgres connection labelled {string} to the server", async function (this: SqlWorld, label: string) {
  this.outcome = await this.session!.connectSql(serverUrl(), label);
});

When("the core opens a Postgres connection to a database the server does not hold", async function (this: SqlWorld) {
  const url = new URL(serverUrl());
  url.pathname = "/api_bones_absent_database";
  this.outcome = await this.session!.connectSql(url.href, "contract");
});

When("the core opens a Postgres connection to a port no server listens on", async function (this: SqlWorld) {
  this.outcome = await this.session!.connectSql("postgres://postgres@127.0.0.1:1/postgres", "contract");
});

When("the core runs {string} with the parameters {string}", async function (this: SqlWorld, sql: string, params: string) {
  this.outcome = await this.session!.querySql(sql, cellsOf(params), WITHIN_MS);
});

When("the core runs {string} and allows it {int} milliseconds", async function (this: SqlWorld, sql: string, withinMs: number) {
  const write = process.stderr.write;
  let reports = "";
  process.stderr.write = ((chunk: string | Uint8Array) => {
    reports += String(chunk);
    return true;
  }) as typeof process.stderr.write;
  try {
    this.outcome = await this.session!.querySql(sql, { cells: [] }, withinMs);
  } finally {
    process.stderr.write = write;
    this.hostReports = reports;
  }
});

When("the core ends the connection", async function (this: SqlWorld) {
  this.outcome = await this.session!.endSql();
});

Then("the core's call succeeds", function (this: SqlWorld) {
  assert.ok(this.outcome, "a When made a call");
  assert.equal(this.outcome.failure, "", this.outcome.detail);
});

Then("the package declares {string} as an optional peer", function (peer: string) {
  const manifest = JSON.parse(
    readFileSync(new URL("../node_modules/@brefwiz/api-bones-test-service-sdk/package.json", import.meta.url), "utf8"),
  ) as { peerDependencies?: Record<string, string>; peerDependenciesMeta?: Record<string, { optional?: boolean }> };
  assert.ok(manifest.peerDependencies?.[peer], `the package declares no peer ${peer}`);
  assert.equal(manifest.peerDependenciesMeta?.[peer]?.optional, true);
});

Then("the statement answers {string}", function (this: SqlWorld, expected: string) {
  const { failure, detail, columns, rows, affected } = answer(this);
  assert.equal(failure, "", detail);
  assert.deepEqual(
    {
      columns: [...columns],
      rows: rows.map((row) => row.cells.map((cell) => cell.text ?? null)),
      affected: affected === undefined ? null : Number(affected),
    },
    JSON.parse(expected),
  );
});

Then("the core's call fails with {string}", function (this: SqlWorld, failure: string) {
  assert.equal(answer(this).failure, failure, answer(this).detail);
});

Then("the host reports the connection {string} lost because {string}", function (this: SqlWorld, label: string, cause: string) {
  assert.ok(this.hostReports?.includes(`[pg-connection] ${label} lost: ${cause}\n`), `the host reported ${String(this.hostReports)}`);
});

Then("the core reports no loss", function (this: SqlWorld) {
  const { failure, detail, lost } = answer(this);
  assert.equal(failure, "", detail);
  assert.equal(lost, undefined);
});

Then("the core reports the loss {string}", function (this: SqlWorld, cause: string) {
  assert.equal(answer(this).lost, cause);
});
