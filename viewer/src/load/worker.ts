// SPDX-License-Identifier: Apache-2.0 OR MIT
// The worker: the source of one map, away from the thread that draws. It is built as a classic
// script, which starts from a `Blob` also in a page that was opened from a disk.

import type { Source } from "../source/source.ts";
import { openMap } from "../source/static.ts";
import { toFailure, type Answer, type Answered, type Asked, type Question } from "./protocol.ts";

let source: Promise<Source> | undefined;
const asked = new Map<number, AbortController>();

async function answer(question: Question, signal: AbortSignal): Promise<Answer> {
  if (question.ask === "open") {
    source = openMap(question.from, question.cacheBytes, signal);
    return (await source).about;
  }
  const map = await source!;
  switch (question.ask) {
    case "tile": return map.tile(...question.at, signal);
    case "values": return map.values(question.array, question.from, question.to, signal);
    case "find": return map.find!(question.text, question.most, signal);
  }
}

async function take({ id, question }: Asked): Promise<void> {
  if (question === null) return asked.get(id)?.abort();
  const stop = new AbortController();
  asked.set(id, stop);
  let said: Answered;
  try {
    said = { id, answer: await answer(question, stop.signal) };
  } catch (e) {
    said = { id, failure: toFailure(e) };
  }
  asked.delete(id);
  // Nobody waits for what was left.
  if (!stop.signal.aborted) self.postMessage(said);
}

self.onmessage = ({ data }: MessageEvent<readonly Asked[]>): void => {
  for (const one of data) void take(one);
};
