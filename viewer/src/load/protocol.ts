// SPDX-License-Identifier: Apache-2.0 OR MIT
// What the page and the worker say to each other. Every question has a number, which its
// answer has too. Questions of one turn go in one message, an array of them: the source joins
// what is asked for together (`source/bytes.ts`).

import { EgmapError, VersionError, type Wrong } from "../format/bytes.ts";
import type { Values } from "../format/arrays.ts";
import type { NodeHits } from "../format/search.ts";
import type { Tile } from "../format/tile.ts";
import { SourceError, type Fault } from "../source/bytes.ts";
import type { About } from "../source/source.ts";

export type Question =
  | { readonly ask: "open"; readonly from: string | Blob; readonly cacheBytes: number }
  | { readonly ask: "tile"; readonly at: readonly [z: number, x: number, y: number] }
  | { readonly ask: "values"; readonly array: string; readonly from: number; readonly to: number }
  | { readonly ask: "find"; readonly text: string; readonly most: number };

/** `null`: whoever asked it has left. */
export type Asked = { readonly id: number; readonly question: Question | null };

export type Answer = About | Tile | null | Values | NodeHits;

/** An error as data: its class does not cross to the page. */
export type Failure =
  | { readonly is: "version"; readonly found: string; readonly message: string }
  | { readonly is: "egmap"; readonly wrong: Wrong; readonly message: string }
  | { readonly is: "other"; readonly message: string }
  | { readonly is: "source"; readonly fault: Fault; readonly message: string };

export type Answered =
  | { readonly id: number; readonly answer: Answer }
  | { readonly id: number; readonly failure: Failure };

export function toFailure(e: unknown): Failure {
  const message = e instanceof Error ? e.message : String(e);
  if (e instanceof VersionError) return { is: "version", found: e.found, message };
  if (e instanceof EgmapError) return { is: "egmap", wrong: e.wrong, message };
  if (e instanceof SourceError) return { is: "source", fault: e.fault, message };
  return { is: "other", message };
}

export function toError(failure: Failure): Error {
  switch (failure.is) {
    case "version": return Object.assign(new VersionError(failure.found, ""), { message: failure.message });
    case "egmap": return new EgmapError(failure.message, failure.wrong);
    case "source": return new SourceError(failure.fault, failure.message);
    case "other": return new Error(failure.message);
  }
}
