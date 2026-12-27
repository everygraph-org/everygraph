// SPDX-License-Identifier: Apache-2.0 OR MIT
// A server on 127.0.0.1 for one test: the built module, an empty page, and the maps of
// viewer/check.sh behind a static server that answers only ranges, with a log of them.

import { test as base, type Page } from "@playwright/test";
import { readFileSync } from "node:fs";
import { createServer, type IncomingMessage, type ServerResponse } from "node:http";
import type { AddressInfo } from "node:net";
import type * as Viewer from "../../src/page/viewer.ts";

const ROOT = new URL("../../", import.meta.url);

export interface Asked {
  readonly from: number;
  readonly to: number;
  /** Whether the browser took the whole answer, or went away. */
  done: Promise<boolean>;
}

export interface Server {
  readonly url: string;
  /** Another origin than that of the page: the same server by its other name. */
  readonly elsewhere: string;
  readonly asked: Asked[];
  /** What the server does with a request for a map; the test may put another in its place. */
  answer: (request: IncomingMessage, response: ServerResponse, map: Buffer) => void;
}

export const mapBytes = (name: string): Buffer => readFileSync(new URL(`out/maps/${name}`, ROOT));

/** The range that a request asks for, cut at the end of the file. */
export function rangeOf(request: IncomingMessage, size: number): [from: number, to: number] {
  const [, from, to] = /^bytes=(\d+)-(\d+)$/.exec(request.headers.range ?? "")!;
  return [Number(from), Math.min(Number(to) + 1, size)];
}

export function answerRange(request: IncomingMessage, response: ServerResponse, map: Buffer, headers = {}): void {
  const [from, to] = rangeOf(request, map.length);
  response.writeHead(206, {
    "Content-Range": `bytes ${from}-${to - 1}/${map.length}`, "Content-Length": to - from, ETag: '"1"',
    "Cache-Control": "no-store", ...headers,
  }).end(map.subarray(from, to));
}

export const test = base.extend<{ server: Server; viewer: Page }>({
  server: async ({}, use) => {
    const asked: Asked[] = [];
    const http = createServer((request, response) => {
      const path = new URL(request.url!, "http://x").pathname;
      if (path === "/") response.setHeader("Content-Type", "text/html").end("<!doctype html><title>viewer</title>");
      else if (path === "/viewer.js") {
        response.setHeader("Content-Type", "text/javascript").end(readFileSync(new URL("dist/viewer.js", ROOT)));
      } else if (path.startsWith("/maps/")) {
        const map = mapBytes(path.slice("/maps/".length));
        const [from, to] = rangeOf(request, map.length);
        const { promise: done, resolve } = Promise.withResolvers<boolean>();
        response.on("close", () => resolve(response.writableFinished));
        asked.push({ from, to, done });
        server.answer(request, response, map);
      } else response.writeHead(404).end();
    });
    await new Promise<void>((resolve) => http.listen(0, "127.0.0.1", resolve));
    const { port } = http.address() as AddressInfo;
    const server: Server = {
      url: `http://127.0.0.1:${port}`, elsewhere: `http://localhost:${port}`, asked, answer: answerRange,
    };
    await use(server);
    http.closeAllConnections();
    await new Promise((resolve) => http.close(resolve));
  },
  /** An empty page whose `window.viewer` is the built module. */
  viewer: async ({ page, server }, use) => {
    await page.goto(server.url);
    await page.evaluate(async () => {
      window.viewer = (await import("/viewer.js" as string)) as typeof Viewer;
    });
    await use(page);
  },
});

declare global {
  interface Window {
    viewer: typeof Viewer;
  }
}
