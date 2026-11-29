import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { generateClient } from "./generate-client.mjs";

const fixture = JSON.parse(readFileSync(new URL("./fixtures/user.describe.json", import.meta.url), "utf8"));

test("generator emits typed fields, operators, values and metadata", () => {
  const output = generateClient(fixture, "User");
  assert.match(output, /export type UserField = "id" \| "name" \| "score";/);
  assert.match(output, /"id": "eq" \| "bt" \| "il" \| "nl";/);
  assert.match(output, /"name": "eq" \| "sw";/);
  assert.match(output, /"score": number;/);
  assert.match(output, /schemaFingerprint: "0000000000000001"/);
  assert.match(output, /export function createUserQuery/);
  assert.match(output, /export function assertUserFresh/);
});

test("generator rejects malformed documents instead of emitting unsafe code", () => {
  assert.throws(() => generateClient({ version: 2, fields: [] }, "User"), /version 1/);
  assert.throws(() => generateClient(fixture, "user name"), /identifier/);
  const badField = structuredClone(fixture);
  badField.fields[0].name = "x'; DROP";
  assert.throws(() => generateClient(badField, "User"), /identifier/);
  const badOperator = structuredClone(fixture);
  badOperator.fields[0].operators[0].name = "eq\"injection";
  assert.throws(() => generateClient(badOperator, "User"), /operator/);
  const badType = structuredClone(fixture);
  badType.fields[0].valueType = "Xml";
  assert.throws(() => generateClient(badType, "User"), /value type/);
});

test("generated module executes against the runtime with guards intact", async () => {
  const directory = mkdtempSync(join(tmpdir(), "sift-client-"));
  const runtime = readFileSync(new URL("./sift-query.ts", import.meta.url), "utf8");
  writeFileSync(join(directory, "sift-query.ts"), runtime);
  writeFileSync(join(directory, "user.client.ts"), generateClient(fixture, "User"));
  const module = await import(join(directory, "user.client.ts"));

  const query = module.createUserQuery().where("id", 1, "eq").where("name", "a", "sw").size(10);
  assert.equal(query.toQueryString(), "id=1&name=a&name-op=sw&size=10");
  assert.throws(() => module.createUserQuery().where("name", "a", "il"), RangeError);
  assert.throws(() => module.createUserQuery().where("name", "a", "ge"), RangeError);
  assert.throws(
    () => module.assertUserFresh({ schemaFingerprint: "drifted", policyFingerprint: "be411798b6380bb2" }),
    /schema drifted/,
  );
  module.assertUserFresh({ schemaFingerprint: "0000000000000001", policyFingerprint: "be411798b6380bb2" });
});

test("CLI writes the same output as the library function", () => {
  const directory = mkdtempSync(join(tmpdir(), "sift-client-cli-"));
  const input = join(directory, "describe.json");
  const output = join(directory, "out.ts");
  writeFileSync(input, JSON.stringify(fixture));
  execFileSync(process.execPath, [
    new URL("./generate-client.mjs", import.meta.url).pathname,
    input,
    "User",
    "--out",
    output,
  ]);
  assert.equal(readFileSync(output, "utf8"), generateClient(fixture, "User"));
});
