// SPDX-License-Identifier: Apache-2.0 OR MIT
// The page's side of the worker: a source like any other.

import type { Values } from "../format/arrays.ts";
import type { NodeHits } from "../format/search.ts";
import type { Tile } from "../format/tile.ts";
import type { About, Source } from "../source/source.ts";
import { toError, type Answer, type Answered, type Asked, type Question } from "./protocol.ts";

/** The script of `worker.ts`, which scripts/build.ts puts here. */
declare const WORKER_SCRIPT: string;

/** A map that is open in a worker of its own, until it is closed. */
export interface OpenMap extends Source {
  close(): void;
}

/**
 * Opens a map at a URL or from a file of the user, and checks its head. The source keeps at
 * most `cacheBytes` of what it decoded.
 */
export async function openMap(from: string | Blob, cacheBytes: number, signal?: AbortSignal): Promise<OpenMap> {
  const script = URL.createObjectURL(new Blob([WORKER_SCRIPT], { type: "text/javascript" }));
  const worker = new Worker(script);
  const link = new Link(worker);
  // The worker has another base for a relative address than the page.
  const place = typeof from === "string" ? new URL(from, document.baseURI).href : from;
  try {
    const about = await link.ask({ ask: "open", from: place, cacheBytes }, signal) as About;
    return {
      about,
      tile: (z, x, y, signal) => link.ask({ ask: "tile", at: [z, x, y] }, signal) as Promise<Tile | null>,
      values: (array, from, to, signal) => link.ask({ ask: "values", array, from, to }, signal) as Promise<Values>,
      ...(about.arrays.has("search.0") && {
        find: (text: string, most: number, signal?: AbortSignal) => link.ask({ ask: "find", text, most }, signal) as Promise<NodeHits>,
      }),
      close: () => link.end(new Error("the map was closed")),
    };
  } catch (e) {
    link.end(e);
    throw e;
  } finally {
    URL.revokeObjectURL(script);
  }
}

class Link {
  readonly #worker: Worker;
  readonly #waiting = new Map<number, PromiseWithResolvers<Answer>>();
  /** What was asked in this turn. */
  #said: Asked[] = [];
  #ended: { readonly why: unknown } | undefined;
  #last = 0;

  constructor(worker: Worker) {
    this.#worker = worker;
    worker.onmessage = ({ data }: MessageEvent<Answered>): void => {
      const answer = this.#waiting.get(data.id);
      if ("failure" in data) answer?.reject(toError(data.failure));
      else answer?.resolve(data.answer);
    };
    // The page may not start a worker, or the worker broke: nobody else would say so.
    worker.onerror = (e): void => this.end(new Error(`the worker of the map stopped (${e.message ?? "it did not start"})`));
  }

  async ask(question: Question, signal?: AbortSignal): Promise<Answer> {
    signal?.throwIfAborted();
    if (this.#ended !== undefined) throw this.#ended.why;
    const id = ++this.#last;
    const answer = Promise.withResolvers<Answer>();
    const leave = (): void => {
      this.#send({ id, question: null });
      answer.reject(signal?.reason);
    };
    this.#waiting.set(id, answer);
    signal?.addEventListener("abort", leave);
    this.#send({ id, question });
    try {
      return await answer.promise;
    } finally {
      signal?.removeEventListener("abort", leave);
      this.#waiting.delete(id);
    }
  }

  end(why: unknown): void {
    this.#ended = { why };
    this.#worker.terminate();
    for (const { reject } of this.#waiting.values()) reject(why);
  }

  #send(asked: Asked): void {
    if (this.#said.push(asked) > 1) return;
    queueMicrotask(() => {
      this.#worker.postMessage(this.#said);
      this.#said = [];
    });
  }
}
