// SPDX-License-Identifier: Apache-2.0 OR MIT
// The two ways to read the bytes of a map file: over HTTP and from a disk.

import { readAtMost, type Span } from "../format/bytes.ts";
import { Shared } from "./shared.ts";

/** Why bytes could not be read; the viewer has a sentence for each. */
export type Fault =
  | "unreachable" // no answer, or one that the page may not read
  | "busy" // the server answered with an error that may pass
  | "status" // it answered with another error
  | "no-ranges" // the server sends whole files only
  | "hidden" // it sends ranges, and does not let a page of another origin read their headers
  | "incomplete" // an answer that is not the range asked for
  | "changed"; // the file is not the one that was opened

export class SourceError extends Error {
  override name = "SourceError";
  readonly fault: Fault;

  constructor(fault: Fault, message: string) {
    super(message);
    this.fault = fault;
  }
}

/** Whether a new request may bring what this one did not: the file and its place are not at fault. */
export const mayPass = (e: unknown): boolean => e instanceof SourceError && (e.fault === "unreachable" || e.fault === "busy");
/** Too slow a request, too many of them; every error of the server's own is one too. */
const BUSY = [408, 429];

type Bytes = Uint8Array<ArrayBuffer>;
type Body = ReadableStream<Bytes> | null;

/** A signal stops the reading, where that can be: who waits has left by then (`Shared`). */
export interface FileBytes {
  /** At most the first `most` bytes, and the size of the file. Asked for once, before all else. */
  first(most: number, signal?: AbortSignal): Promise<{ bytes: Bytes; size: number }>;
  /** The bytes of a span that lies inside the file. */
  read(span: Span, signal?: AbortSignal): Promise<Bytes>;
}

/** A file that the user gave to the page. */
export class LocalFile implements FileBytes {
  readonly #file: Blob;

  constructor(file: Blob) {
    this.#file = file;
  }

  async first(most: number): Promise<{ bytes: Bytes; size: number }> {
    const { size } = this.#file;
    return { bytes: await this.read({ offset: 0, length: Math.min(most, size) }), size };
  }

  async read({ offset, length }: Span): Promise<Bytes> {
    try {
      return new Uint8Array(await this.#file.slice(offset, offset + length).arrayBuffer());
    } catch (e) {
      throw new SourceError("changed", `the file cannot be read any more (${String(e)})`);
    }
  }
}

/** A joined request answers nobody before all of it is there, so it has a largest size. */
const MOST_JOINED = 1 << 20;
/**
 * A request ends after so many beats in a row in which the server sent nothing, to it or to
 * another one. Chromium and Firefox wait for ever. Beats, since a page that slept wakes with
 * one, however long that was, and may get it before the answer.
 */
const BEATS = 6;
const BEAT_MS = 10_000;

interface Ask {
  readonly span: Span;
  readonly signal: AbortSignal | undefined;
  readonly answer: PromiseWithResolvers<Bytes>;
}

/** A file on a server that answers byte ranges. */
export class RemoteFile implements FileBytes {
  readonly #url: string;
  /** What the first answer said, which every later one must say too. */
  #opened: { readonly size: number; readonly version: string } | undefined;
  #asked: Ask[] = [];
  /** How often the server has sent something. */
  #heard = 0;

  constructor(url: string) {
    this.#url = url;
  }

  async first(most: number, signal?: AbortSignal): Promise<{ bytes: Bytes; size: number }> {
    return this.#watched(async (stop) => {
      const { size, version, body } = await this.#request({ offset: 0, length: most }, stop);
      this.#opened = { size, version };
      return { bytes: await this.#body(body, Math.min(most, size)), size };
    }, signal);
  }

  /** Spans that touch and are asked for together, before any other code runs, are joined. */
  read(span: Span, signal?: AbortSignal): Promise<Bytes> {
    const answer = Promise.withResolvers<Bytes>();
    this.#asked.push({ span, signal, answer });
    if (this.#asked.length === 1) queueMicrotask(() => this.#send());
    return answer.promise;
  }

  #send(): void {
    const asked = this.#asked.sort((a, b) => a.span.offset - b.span.offset);
    this.#asked = [];
    const groups: { offset: number; end: number; asks: Ask[] }[] = [];
    for (const ask of asked) {
      const { offset, length } = ask.span;
      const last = groups.at(-1);
      if (last?.end === offset && offset + length - last.offset <= MOST_JOINED) {
        last.asks.push(ask);
        last.end += length;
      } else groups.push({ offset, end: offset + length, asks: [ask] });
    }
    for (const { offset, end, asks } of groups) {
      const joined = new Shared((stop) => this.#readSpan({ offset, length: end - offset }, stop));
      for (const { span, signal, answer } of asks) {
        const from = span.offset - offset;
        answer.resolve(joined.join(signal).then((bytes) => bytes.subarray(from, from + span.length)));
      }
    }
  }

  #readSpan(span: Span, signal: AbortSignal): Promise<Bytes> {
    return this.#watched(async (stop) => this.#body((await this.#request(span, stop)).body, span.length), signal);
  }

  /** Stops the work when the server is silent. */
  async #watched<T>(work: (stop: AbortSignal) => Promise<T>, signal: AbortSignal | undefined): Promise<T> {
    const silent = new AbortController();
    let [heard, beats] = [this.#heard, 0];
    const watch = setInterval(() => {
      beats = heard === this.#heard ? beats + 1 : 0;
      heard = this.#heard;
      if (beats === BEATS) silent.abort(new Error(`it was silent for ${BEATS * BEAT_MS / 1000} seconds`));
    }, BEAT_MS);
    try {
      return await work(signal === undefined ? silent.signal : AbortSignal.any([signal, silent.signal]));
    } finally {
      clearInterval(watch);
    }
  }

  /** Asks for a span, which may pass the end of the file, and checks the head of the answer. */
  async #request({ offset, length }: Span, signal: AbortSignal): Promise<{
    size: number; version: string; body: Body;
  }> {
    let response: Response;
    try {
      response = await fetch(this.#url, {
        headers: { Range: `bytes=${offset}-${offset + length - 1}` },
        // With its cache a browser sends the requests for one URL one after the other (Chromium).
        cache: "no-store",
        signal,
      });
    } catch (e) {
      throw new SourceError("unreachable", `no answer from the server (${String(e)})`);
    }
    this.#heard += 1;
    const { status, headers, body } = response;
    const refuse = async (fault: Fault, message: string): Promise<never> => {
      await body?.cancel();
      throw new SourceError(fault, message);
    };
    const changed = "the file on the server is not the one that was opened";
    if (status === 200) return refuse("no-ranges", "the server sent the whole file, not the part asked for");
    if (status === 416 && this.#opened !== undefined) return refuse("changed", changed);
    if (status !== 206) return refuse(status >= 500 || BUSY.includes(status) ? "busy" : "status", `the server answered with status ${status}`);
    const range = headers.get("Content-Range");
    if (range === null) return refuse("hidden", "the server does not let this page read the header Content-Range");
    const [from, to, size] = (/^bytes (\d+)-(\d+)\/(\d+)$/.exec(range) ?? []).slice(1).map(Number);
    // Either is null when the server does not give it; the page may read the second one from
    // any origin, and the tag only when the server lets it.
    const version = `${headers.get("ETag")} ${headers.get("Last-Modified")}`;
    if (size !== undefined && this.#opened !== undefined && (size !== this.#opened.size || version !== this.#opened.version)) {
      return refuse("changed", changed);
    }
    if (size === undefined || from !== offset || to !== Math.min(offset + length, size) - 1) {
      return refuse("incomplete", `the server answered with ${range}`);
    }
    return { size, version, body };
  }

  async #body(body: Body, length: number): Promise<Bytes> {
    let bytes: Bytes | null;
    try {
      bytes = body && (await readAtMost(body, length, () => { this.#heard += 1; }));
    } catch (e) {
      throw new SourceError("unreachable", `the answer of the server broke off (${String(e)})`);
    }
    if (bytes?.length !== length) throw new SourceError("incomplete", "the server sent another number of bytes than it said");
    return bytes;
  }
}
