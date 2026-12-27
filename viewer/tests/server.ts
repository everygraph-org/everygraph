// SPDX-License-Identifier: Apache-2.0 OR MIT
// A server on 127.0.0.1 for one test: the built module, an empty page, and the maps of
// viewer/check.sh behind a static server that answers only ranges, with a log of them.

import { readFileSync } from "node:fs";
import { createServer, type IncomingMessage, type ServerResponse } from "node:http";
import type { AddressInfo } from "node:net";

const ROOT = new URL("../", import.meta.url);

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
  readonly close: () => Promise<unknown>;
}

export const mapBytes = (name: string): Buffer => readFileSync(new URL(`out/maps/${name}`, ROOT));

/** The range that a request asks for, cut at the end of a file of `size` bytes. */
export function rangeOf(request: IncomingMessage, size = Infinity): [from: number, to: number] {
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

export async function serve(): Promise<Server> {
  const asked: Asked[] = [];
  const http = createServer((request, response) => {
    const path = new URL(request.url!, "http://x").pathname;
    if (path === "/") response.setHeader("Content-Type", "text/html").end("<!doctype html><title>viewer</title>");
    else if (/^\/(?:viewer\.(?:js|html)|fonts\/\w+(?:-\w+)?\.woff2)$/.test(path)) {
      const type = { js: "text/javascript", html: "text/html", woff2: "font/woff2" }[path.split(".").at(-1)!]!;
      response.setHeader("Content-Type", type).end(readFileSync(new URL(`dist${path}`, ROOT)));
    } else if (path.startsWith("/maps/")) {
      const map = mapBytes(path.slice("/maps/".length));
      const [from, to] = rangeOf(request);
      const { promise: done, resolve } = Promise.withResolvers<boolean>();
      response.on("finish", () => resolve(true)).on("close", () => resolve(false));
      asked.push({ from, to, done });
      server.answer(request, response, map);
    } else response.writeHead(404).end();
  });
  await new Promise<void>((resolve) => http.listen(0, "127.0.0.1", resolve));
  const { port } = http.address() as AddressInfo;
  const server: Server = {
    url: `http://127.0.0.1:${port}`, elsewhere: `http://localhost:${port}`, asked, answer: answerRange,
    close: () => {
      http.closeAllConnections();
      return new Promise((resolve) => http.close(resolve));
    },
  };
  return server;
}
