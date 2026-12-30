// SPDX-License-Identifier: Apache-2.0 OR MIT

import assert from "node:assert/strict";
import { test } from "node:test";
import type { NodeHits } from "../../src/format/search.ts";
import type { Answered, Asked } from "../../src/load/protocol.ts";
import { mapFile } from "./expected.ts";

test("a question that was answered is forgotten, and one that waits can be left", async (t) => {
  let said = Promise.withResolvers<Answered>();
  const scope = { postMessage: (answer: Answered) => said.resolve(answer), onmessage: (_: { data: Asked[] }): void => {} };
  Object.assign(globalThis, { self: scope });
  t.after(() => Reflect.deleteProperty(globalThis, "self"));
  await import("../../src/load/worker.ts");
  const send = (...data: Asked[]): void => scope.onmessage({ data });
  const settle = (): Promise<void> => new Promise((resolve) => setImmediate(resolve));

  send({ id: 1, question: { ask: "open", from: await mapFile("full.egmap"), cacheBytes: 1 << 20 } });
  assert.equal((await said.promise).id, 1);
  await settle();
  // To leave a question ends what was started for it, and of one that is forgotten there is nothing to end.
  const { mock } = t.mock.method(AbortController.prototype, "abort");
  send({ id: 1, question: null });
  assert.equal(mock.callCount(), 0, "the answered one");

  said = Promise.withResolvers();
  send({ id: 2, question: { ask: "tile", at: [0, 0, 0] } }, { id: 2, question: null }, { id: 3, question: { ask: "tile", at: [0, 0, 0] } });
  assert.ok(mock.callCount() > 0, "the one that waits");
  assert.equal((await said.promise).id, 3, "nobody is told of what was left");

  said = Promise.withResolvers();
  send({ id: 4, question: { ask: "open", from: await mapFile("searched.egmap"), cacheBytes: 1 << 20 } });
  await said.promise;
  said = Promise.withResolvers();
  send({ id: 5, question: { ask: "find", text: "Roma", most: 2 } });
  const { answer } = (await said.promise) as { answer: NodeHits };
  assert.deepEqual([answer.total, ...answer.hits.map(({ text }) => text)], [2, "Roma", "Romania"]);
});
