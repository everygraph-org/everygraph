// SPDX-License-Identifier: Apache-2.0 OR MIT

import assert from "node:assert/strict";
import test from "node:test";
import { Cache } from "../../src/source/cache.ts";
import { Turns } from "../../src/source/turns.ts";

/** Loads that end when the test says so, with a log of what was asked for and what was stopped. */
class Loads {
  readonly started: string[] = [];
  readonly stopped: string[] = [];
  readonly answers = new Map<string, PromiseWithResolvers<string>>();
  readonly cache = new Cache<string>(10, (value) => value.length);

  get(key: string, signal?: AbortSignal): Promise<string> {
    return this.cache.get(key, (stop) => {
      this.started.push(key);
      const answer = Promise.withResolvers<string>();
      this.answers.set(key, answer);
      stop.addEventListener("abort", () => {
        this.stopped.push(key);
        answer.reject(stop.reason);
      });
      return answer.promise;
    }, signal);
  }

  /** Asks for a value that comes at once. */
  async load(key: string, value: string): Promise<void> {
    const got = this.get(key);
    this.answers.get(key)!.resolve(value);
    assert.equal(await got, value);
  }
}

test("those who ask at once share one load, which stops when the last has gone", async () => {
  const loads = new Loads();
  const [first, second] = [new AbortController(), new AbortController()];
  const asked = [loads.get("a", first.signal), loads.get("a", second.signal)];
  assert.deepEqual(loads.started, ["a"]);
  first.abort();
  await assert.rejects(asked[0]!, { name: "AbortError" });
  assert.deepEqual(loads.stopped, [], "one still waits");
  second.abort();
  await assert.rejects(asked[1]!, { name: "AbortError" });
  assert.deepEqual(loads.stopped, ["a"]);

  // A load that was stopped leaves nothing behind.
  const again = loads.get("a");
  assert.deepEqual(loads.started, ["a", "a"]);
  loads.answers.get("a")!.resolve("x");
  assert.equal(await again, "x");
});

test("one who leaves takes nothing from one who stays", async () => {
  const loads = new Loads();
  const leaver = new AbortController();
  const [left, stayed] = [loads.get("a", leaver.signal), loads.get("a")];
  leaver.abort();
  await assert.rejects(left, { name: "AbortError" });
  loads.answers.get("a")!.resolve("x");
  assert.equal(await stayed, "x");
  await assert.rejects(loads.get("a", leaver.signal), { name: "AbortError" }, "also when it is kept");
});

test("a load that failed is started again", async () => {
  const loads = new Loads();
  const failed = loads.get("a");
  loads.answers.get("a")!.reject(new Error("no"));
  await assert.rejects(failed, { message: "no" });
  await loads.load("a", "x");
  assert.deepEqual(loads.started, ["a", "a"]);
});

test("a load that ends after all have left is not kept, nor counted", async () => {
  // Loads that do not look at their signal, in a cache with room for one value.
  const answers: PromiseWithResolvers<string>[] = [];
  const cache = new Cache<string>(4, (value) => value.length);
  const get = (signal?: AbortSignal): Promise<string> => cache.get("a", () => {
    answers.push(Promise.withResolvers());
    return answers.at(-1)!.promise;
  }, signal);
  const leaver = new AbortController();
  const left = get(leaver.signal);
  leaver.abort();
  await assert.rejects(left, { name: "AbortError" });
  const stayed = get();
  answers[0]!.resolve("late");
  answers[1]!.resolve("new ");
  assert.equal(await stayed, "new ");
  const kept = get();
  assert.equal(answers.length, 2, "it is asked for again");
  assert.equal(await kept, "new ");
});

test("past its size, the cache drops what was used longest ago", async () => {
  const loads = new Loads();
  await loads.load("a", "1234");
  await loads.load("b", "1234");
  assert.equal(await loads.get("a"), "1234", "kept, and used later than b");
  await loads.load("c", "123");
  assert.deepEqual(loads.started, ["a", "b", "c"]);
  await loads.get("a");
  await loads.get("c");
  assert.deepEqual(loads.started, ["a", "b", "c"], "a and c are kept");
  await loads.load("b", "123");
  assert.deepEqual(loads.started, ["a", "b", "c", "b"], "b was dropped");
  await loads.load("d", "more than ten");
  await loads.load("e", "1234567890");
  await loads.get("e");
  assert.deepEqual(loads.started.slice(4), ["d", "e"], "one that is too large is not counted for ever");
});

const settle = (): Promise<void> => new Promise((resolve) => setImmediate(resolve));

test("two at once: the third waits for the first to end, well or not, and one that left does nothing in its turn", async () => {
  const turns = new Turns(2);
  const stay = new AbortController().signal;
  const leaver = new AbortController();
  const begun: { name: string; end: PromiseWithResolvers<void> }[] = [];
  const take = (name: string, stop = stay): Promise<string> => turns.take(async () => {
    const end = Promise.withResolvers<void>();
    begun.push({ name, end });
    await end.promise;
    return name;
  }, stop);
  const all = Promise.allSettled([take("a"), take("b"), take("c", leaver.signal), take("d"), take("e")]);
  const names = (): string => begun.map(({ name }) => name).join("");
  await settle();
  assert.equal(names(), "ab");
  leaver.abort();
  begun[0]!.end.reject(new Error("no"));
  await settle();
  assert.equal(names(), "abd");
  begun[1]!.end.resolve();
  await settle();
  assert.equal(names(), "abde");
  for (const { end } of begun) end.resolve();
  assert.deepEqual((await all).map(({ status }) => status), ["rejected", "fulfilled", "rejected", "fulfilled", "fulfilled"]);
  const [f, g, h] = ["f", "g", "h"].map((name) => take(name));
  await settle();
  assert.equal(names(), "abdefg", "as many as at the start");
  for (let i = 4; i < 7; i++) {
    begun[i]!.end.resolve();
    await settle();
  }
  assert.deepEqual(await Promise.all([f, g, h]), ["f", "g", "h"]);
});
