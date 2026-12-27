// SPDX-License-Identifier: Apache-2.0 OR MIT
// The two ways to read the bytes of a map, in a browser, held to the log of the server.

import { expect } from "@playwright/test";
import { gunzipSync, gzipSync } from "node:zlib";
import type { Fault } from "../../src/page/viewer.ts";
import { withMetadata } from "../made.ts";
import { answerRange, mapBytes, rangeOf, type Server } from "../server.ts";
import { test } from "./page.ts";

const MAP = "directed.egmap";

/** Opens a map in the page; gives the class of the error and what it says, or "opened". */
const opening = (url: string): Promise<string> =>
  window.viewer.openMap(url, 1 << 20).then(() => "opened", (e: Error & { fault?: string }) => `${e.fault ?? e.name}`);

test("a map reads the same from a server that answers only ranges and from a file", async ({ viewer, server }) => {
  const read = async ({ url, bytes }: { url: string; bytes: number[] | null }): Promise<string[]> => {
    const from = bytes === null ? url : new File([new Uint8Array(bytes)], "x.egmap");
    const map = await window.viewer.openMap(from, 1 << 20);
    const out: unknown[] = [map.about.metadata.name];
    for (let z = 0; z <= map.about.maxZoom; z++) {
      for (let x = 0; x < 2 ** z; x++) for (let y = 0; y < 2 ** z; y++) out.push(await map.tile(z, x, y));
    }
    for (const { name, count } of map.about.arrays.values()) out.push(name, await map.values(name, 0, count));
    const plain = (_: string, v: unknown): unknown =>
      typeof v === "bigint" ? `${v}n` : ArrayBuffer.isView(v) ? [...(v as Uint8Array)] : v;
    return out.map((v) => JSON.stringify(v, plain));
  };
  const url = `${server.url}/maps/${MAP}`;
  const remote = await viewer.evaluate(read, { url, bytes: null });
  const requests = server.asked.length;
  const local = await viewer.evaluate(read, { url, bytes: [...mapBytes(MAP)] });
  expect(local).toEqual(remote);
  expect(remote.length).toBeGreaterThan(100);
  expect(requests, "the file is read from the disk alone").toBe(server.asked.length);
  // Each byte is asked for at most once: what is in the cache is not read again.
  const spans = server.asked.slice(1).map(({ from, to }) => [from, to] as const).sort(([a], [b]) => a - b);
  for (const [i, [from]] of spans.entries()) if (i > 0) expect(from).toBeGreaterThanOrEqual(spans[i - 1]![1]);
});

test("a map opens with two requests: its first 16 KiB, then its tables with its metadata", async ({ viewer, server }) => {
  expect(await viewer.evaluate(opening, `${server.url}/maps/${MAP}`)).toBe("opened");
  // The writer puts the metadata last, right after the second-level table of the measures.
  const { length } = mapBytes(MAP);
  expect(server.asked).toMatchObject([{ from: 0, to: 16384 }, { to: length }]);
  expect(server.asked[1]!.from, "the metadata alone would start later")
    .toBeLessThan(Number(mapBytes(MAP).readBigUInt64LE(24)));
});

test("chunks that touch are one request, and one that is kept is none", async ({ viewer, server }) => {
  const counts = await viewer.evaluate(async (url) => {
    const map = await window.viewer.openMap(url, 1 << 20);
    const { chunk, count } = map.about.arrays.get("adjacency.targets")!;
    const all = (await map.values("adjacency.targets", 0, count)) as Uint32Array;
    const part = (await map.values("adjacency.targets", chunk - 1, chunk + 1)) as Uint32Array;
    return { chunks: Math.ceil(count / chunk), isPart: part[0] === all[chunk - 1] && part[1] === all[chunk] && part.length === 2 };
  }, `${server.url}/maps/later.egmap`);
  expect(counts).toEqual({ chunks: 2, isPart: true });
  // Two to open the map, the index of the chunks, then both chunks.
  expect(server.asked).toHaveLength(4);
});

const answers: [name: string, fault: Fault, answer: Server["answer"]][] = [
  ["sends the whole file", "no-ranges", (_, response, map) => void response.writeHead(200).end(map)],
  ["does not have the file", "status", (_, response) => void response.writeHead(404).end()],
  ["closes the connection", "unreachable", (_, response) => void response.destroy()],
  ["sends another range", "incomplete", (request, response, map) => {
    answerRange(request, response, map, { "Content-Range": `bytes 1-16384/${map.length}` });
  }],
  ["sends fewer bytes than the range has", "incomplete", (request, response, map) => {
    const [from, to] = rangeOf(request, map.length);
    response.writeHead(206, { "Content-Range": `bytes ${from}-${to - 1}/${map.length}` }).end(map.subarray(from, to - 1));
  }],
  ["gives the file another ETag after the first answer", "changed", (request, response, map) => {
    answerRange(request, response, map, rangeOf(request, map.length)[0] === 0 ? {} : { ETag: '"2"' });
  }],
  ["gives the file another length after the first answer", "changed", (request, response, map) => {
    answerRange(request, response, rangeOf(request, map.length)[0] === 0 ? map : Buffer.concat([map, Buffer.alloc(1)]));
  }],
];
for (const [name, fault, answer] of answers) {
  test(`a server that ${name} is the fault "${fault}"`, async ({ viewer, server }) => {
    server.answer = answer;
    expect(await viewer.evaluate(opening, `${server.url}/maps/${MAP}`)).toBe(fault);
  });
}

test("more bytes than the range has are not taken", async ({ viewer, server }) => {
  server.answer = (request, response, map) => {
    const [from, to] = rangeOf(request, map.length);
    response.writeHead(206, { "Content-Range": `bytes ${from}-${to - 1}/${map.length}` }).end(map.subarray(from, to + 1));
  };
  // Chromium breaks such an answer off itself.
  expect(await viewer.evaluate(opening, `${server.url}/maps/${MAP}`)).toMatch(/^(?:incomplete|unreachable)$/);
});

test("a file that was replaced since the last visit opens, whatever the browser kept", async ({ viewer, server }) => {
  const nodes = (url: string): Promise<number> => window.viewer.openMap(url, 1 << 20).then(({ about }) => about.nodes);
  const kept = { "Cache-Control": "max-age=3600" };
  const url = `${server.url}/maps/${MAP}`;
  server.answer = (...args) => answerRange(...args, kept);
  const old = await viewer.evaluate(nodes, url);
  const other = mapBytes("summary.egmap");
  server.answer = (request, response) => answerRange(request, response, other, { ...kept, ETag: '"2"' });
  const now = await viewer.evaluate(nodes, url);
  expect(now).toBe(Number(other.readBigUInt64LE(127 + Number(other.readBigUInt64LE(16)) + 16)));
  expect(now).not.toBe(old);
});

test("parts that do not touch are asked for at once", async ({ viewer, server }) => {
  await viewer.evaluate(async (url) => {
    Object.assign(window, { map: await window.viewer.openMap(url, 1 << 20) });
  }, `${server.url}/maps/${MAP}`);
  const held: Parameters<Server["answer"]>[] = [];
  server.answer = (...args) => void held.push(args);
  const read = viewer.evaluate(async () => {
    const { map } = window as unknown as { map: Awaited<ReturnType<typeof window.viewer.openMap>> };
    const parts = await Promise.all([map.tile(0, 0, 0), map.values("adjacency.targets", 0, 1)]);
    return parts.length;
  });
  // Neither is answered before the server has both.
  await expect.poll(() => held.length).toBe(2);
  server.answer = answerRange;
  for (const args of held) answerRange(...args);
  expect(await read).toBe(2);
});

test("another origin must let the page read Content-Range, and is read when it does", async ({ viewer, server }) => {
  const url = `${server.elsewhere}/maps/${MAP}`;
  expect(await viewer.evaluate(opening, url)).toBe("unreachable");
  server.answer = (...args) => answerRange(...args, { "Access-Control-Allow-Origin": "*" });
  expect(await viewer.evaluate(opening, url)).toBe("hidden");
  server.answer = (...args) =>
    answerRange(...args, { "Access-Control-Allow-Origin": "*", "Access-Control-Expose-Headers": "Content-Range, ETag" });
  expect(await viewer.evaluate(opening, url)).toBe("opened");
});

test("a request that nobody waits for any more is cancelled", async ({ viewer, server }) => {
  const url = `${server.url}/maps/${MAP}`;
  await viewer.evaluate(async (url) => {
    const map = await window.viewer.openMap(url, 1 << 20);
    Object.assign(window, { map, first: new AbortController(), second: new AbortController() });
  }, url);
  const opened = server.asked.length;
  // No answer from here on, so a request ends only when the browser goes away.
  server.answer = () => {};
  const ask = viewer.evaluate(async () => {
    const { map, first, second } = window as unknown as {
      map: Awaited<ReturnType<typeof window.viewer.openMap>>; first: AbortController; second: AbortController;
    };
    return Promise.all([first, second].map(({ signal }) =>
      map.values("regions.nodes", 0, 1, signal).then(() => "read", (e: Error) => e.name)));
  });
  await expect.poll(() => server.asked.length).toBe(opened + 1);
  let isDone = false;
  const { done } = server.asked[opened]!;
  void done.then(() => { isDone = true; });
  await viewer.evaluate(() => (window as unknown as { first: AbortController }).first.abort());
  // A round trip to the server: had the first to leave ended the request, it would be known.
  await viewer.evaluate(() => fetch("/").then((r) => r.text()));
  expect(isDone, "one of the two still waits").toBe(false);
  await viewer.evaluate(() => (window as unknown as { second: AbortController }).second.abort());
  expect(await done).toBe(false);
  expect(await ask).toEqual(["AbortError", "AbortError"]);
});

test("a tile that nobody waits for ends at once, and takes nothing from the one it shares a request with", async ({ viewer, server }) => {
  await viewer.evaluate(async (url) => {
    Object.assign(window, { map: await window.viewer.openMap(url, 1 << 20), leaver: new AbortController() });
  }, `${server.url}/maps/${MAP}`);
  const opened = server.asked.length;
  const held: Parameters<Server["answer"]>[] = [];
  server.answer = (...args) => void held.push(args);
  type Page = { map: Awaited<ReturnType<typeof window.viewer.openMap>>; leaver: AbortController; stays: Promise<unknown> };
  // Tiles 1 and 2, whose bytes touch.
  const left = viewer.evaluate(() => {
    const page = window as unknown as Page;
    const leaves = page.map.tile(1, 0, 0, page.leaver.signal).then(() => "read", (e: Error) => e.name);
    page.stays = page.map.tile(1, 0, 1);
    return leaves;
  });
  await expect.poll(() => held.length).toBe(1);
  await viewer.evaluate(() => (window as unknown as Page).leaver.abort());
  expect(await left, "the server has not answered yet").toBe("AbortError");
  answerRange(...held[0]!);
  expect(await viewer.evaluate(async () => {
    const { z, x, y } = (await (window as unknown as Page).stays) as { z: number; x: number; y: number };
    return [z, x, y];
  })).toEqual([1, 0, 1]);
  expect(server.asked).toHaveLength(opened + 1);
});

test("a decoder is given little more than the cap needs, whatever the item holds", async ({ viewer, server }) => {
  // 100 MiB of zeros in 100 KB: the cap is reached after 1 KB of it.
  const bomb = withMetadata(mapBytes(MAP), gzipSync(Buffer.alloc(100 << 20)));
  server.answer = (request, response) => answerRange(request, response, bomb);
  const said = await viewer.evaluate(async (url) => {
    // In the worker of the map: its decoders count what they are given, and its answer says it.
    const counting = (): void => {
      let given = 0;
      const Decoder = DecompressionStream;
      self.DecompressionStream = class {
        readonly readable: DecompressionStream["readable"];
        readonly writable: DecompressionStream["writable"];
        constructor(format: CompressionFormat) {
          const { readable, writable } = new Decoder(format);
          const writer = writable.getWriter();
          this.readable = readable;
          this.writable = new WritableStream({
            write: (part) => {
              // Those of the root directory and of the tables count too: they are small.
              given += part.byteLength;
              return writer.write(part);
            },
            close: () => writer.close(),
            abort: (reason) => writer.abort(reason),
          });
        }
      };
      const post = self.postMessage.bind(self);
      self.postMessage = (said: { failure?: { message: string } }): void => {
        if (said.failure !== undefined) said.failure.message += `; given ${given}`;
        post(said);
      };
    };
    const toUrl = URL.createObjectURL;
    URL.createObjectURL = (script) => toUrl(new Blob([`(${counting})();`, script as Blob], { type: "text/javascript" }));
    return window.viewer.openMap(url, 1 << 20).then(() => "opened", (e: Error) => e.message);
  }, `${server.url}/maps/${MAP}`);
  const [, given] = /decodes to more than .*; given (\d+)$/.exec(said) ?? [];
  expect(Number(given), said).toBeGreaterThan(0);
  expect(Number(given)).toBeLessThan(32 << 10);
});

// Here and not in Node, which decodes two members as one, against the Compression Standard.
test("metadata that is not one gzip member of at most 1 MiB is refused", async ({ viewer, server }) => {
  const map = mapBytes(MAP);
  const [at, length] = [24, 32].map((field) => Number(map.readBigUInt64LE(field))) as [number, number];
  const metadata = map.subarray(at, at + length);
  for (const [what, packed, said] of [
    ["as it is", metadata, "opened"],
    ["packed again, with spaces up to the cap", gzipSync(gunzipSync(metadata).toString().padEnd(1 << 20)), "opened"],
    ["one space more", gzipSync(gunzipSync(metadata).toString().padEnd((1 << 20) + 1)), "EgmapError"],
    ["a second member", Buffer.concat([metadata, gzipSync("")]), "EgmapError"],
    ["bytes after it", Buffer.concat([metadata, Buffer.alloc(8)]), "EgmapError"],
    ["cut", metadata.subarray(0, -9), "EgmapError"],
  ] as const) {
    const changed = withMetadata(map, packed);
    server.answer = (request, response) => answerRange(request, response, changed, { ETag: `"${what}"` });
    expect(await viewer.evaluate(opening, `${server.url}/maps/${MAP}`), what).toBe(said);
  }
});
