// SPDX-License-Identifier: Apache-2.0 OR MIT
// When what is missing is asked for again, by a clock that the test moves.

import assert from "node:assert/strict";
import { test, type TestContext } from "node:test";
import { Tries } from "../../src/load/tries.ts";

/** Tries that all fail, at the seconds that are told, while `isMissing`. */
function started(t: TestContext) {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const at: number[] = [];
  let now = 0;
  const tries = new Tries(() => {
    at.push(now);
    // It is asked for now, and then it has failed.
    tries.see(false);
    tries.see(true);
  });
  return {
    tries, at,
    pass(seconds: number): void {
      for (let i = 0; i < seconds; i++) {
        now++;
        t.mock.timers.tick(1000);
      }
    },
  };
}

test("what is missing is asked for after 1, 4 and 16 seconds, and then no more", (t) => {
  const { tries, at, pass } = started(t);
  tries.see(true);
  pass(1000);
  assert.deepEqual(at, [1, 5, 21]);
  tries.see(true);
  pass(1000);
  assert.deepEqual(at, [1, 5, 21], "also when another part of it fails");
});

test("while a wait runs, more that fails changes nothing", (t) => {
  const { tries, at, pass } = started(t);
  tries.see(true);
  pass(2);
  for (let i = 0; i < 3; i++) {
    tries.see(true);
    pass(1);
  }
  pass(10);
  assert.deepEqual(at, [1, 5]);
});

test("a restart in a wait, and one after the last try, begin with the first wait", (t) => {
  const { tries, at, pass } = started(t);
  tries.see(true);
  pass(10);
  tries.restart(true);
  tries.restart(true);
  pass(1000);
  assert.deepEqual(at, [1, 5, 11, 15, 31]);
  tries.restart(true);
  pass(1);
  assert.deepEqual(at.slice(5), [1011]);
});

test("nothing is asked for when nothing is missing, nor after the stop", (t) => {
  const { tries, at, pass } = started(t);
  tries.restart(false);
  pass(100);
  tries.see(true);
  tries.see(false);
  pass(100);
  assert.deepEqual(at, []);
  tries.see(true);
  tries.stop();
  tries.see(true);
  pass(100);
  assert.deepEqual(at, []);
});
