// SPDX-License-Identifier: Apache-2.0 OR MIT
// The two ways to read the bytes of a map file: over HTTP and from a disk.

import { readAtMost, type Span } from "../format/bytes.ts";

/** Why bytes could not be read; the viewer has a sentence for each. */
export type Fault =
  | "unreachable" // no answer, or one that the page may not read
  | "status" // the server answered with an error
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

type Bytes = Uint8Array<ArrayBuffer>;
type Body = ReadableStream<Bytes> | null;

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

  async first(most: number, signal?: AbortSignal): Promise<{ bytes: Bytes; size: number }> {
    const { size } = this.#file;
    return { bytes: await this.read({ offset: 0, length: Math.min(most, size) }, signal), size };
  }

  async read({ offset, length }: Span, signal?: AbortSignal): Promise<Bytes> {
    signal?.throwIfAborted();
    let buffer: ArrayBuffer;
    try {
      buffer = await this.#file.slice(offset, offset + length).arrayBuffer();
    } catch (e) {
      throw new SourceError("changed", `the file cannot be read any more (${String(e)})`);
    }
    signal?.throwIfAborted();
    return new Uint8Array(buffer);
  }
}

interface Ask {
  readonly span: Span;
  readonly signal: AbortSignal | undefined;
  readonly answer: PromiseWithResolvers<Bytes>;
}

/** A file on a server that answers byte ranges. */
export class RemoteFile implements FileBytes {
  readonly #url: string;
  /** What the first answer said, which every later one must say too. No tag when the server
   * gives none, or does not let the page read it. */
  #opened: { readonly size: number; readonly etag: string | null } | undefined;
  #asked: Ask[] = [];

  constructor(url: string) {
    this.#url = url;
  }

  async first(most: number, signal?: AbortSignal): Promise<{ bytes: Bytes; size: number }> {
    const { size, etag, body } = await this.#request({ offset: 0, length: most }, signal);
    this.#opened = { size, etag };
    return { bytes: await this.#body(body, Math.min(most, size), signal), size };
  }

  /** Spans that touch and are asked for together, before any other code runs, are one request. */
  read(span: Span, signal?: AbortSignal): Promise<Bytes> {
    const answer = Promise.withResolvers<Bytes>();
    this.#asked.push({ span, signal, answer });
    if (this.#asked.length === 1) queueMicrotask(() => this.#send());
    return answer.promise;
  }

  #send(): void {
    const asked = this.#asked.sort((a, b) => a.span.offset - b.span.offset);
    this.#asked = [];
    let end = NaN;
    const groups: Ask[][] = [];
    for (const ask of asked) {
      if (ask.span.offset === end) groups.at(-1)!.push(ask);
      else groups.push([ask]);
      end = ask.span.offset + ask.span.length;
    }
    for (const group of groups) void this.#readGroup(group);
  }

  async #readGroup(group: readonly Ask[]): Promise<void> {
    const stop = new AbortController();
    const leave = (): void => {
      if (group.every(({ signal }) => signal?.aborted)) stop.abort();
    };
    for (const { signal } of group) signal?.addEventListener("abort", leave);
    try {
      leave();
      const { offset } = group[0]!.span;
      const last = group.at(-1)!.span;
      const bytes = await this.#readSpan({ offset, length: last.offset + last.length - offset }, stop.signal);
      for (const { span, answer } of group) {
        answer.resolve(bytes.subarray(span.offset - offset, span.offset - offset + span.length));
      }
    } catch (e) {
      for (const { signal, answer } of group) answer.reject(signal?.aborted ? signal.reason : e);
    } finally {
      for (const { signal } of group) signal?.removeEventListener("abort", leave);
    }
  }

  async #readSpan(span: Span, signal: AbortSignal): Promise<Bytes> {
    const { body } = await this.#request(span, signal);
    return this.#body(body, span.length, signal);
  }

  /** Asks for a span, which may pass the end of the file, and checks the head of the answer. */
  async #request({ offset, length }: Span, signal: AbortSignal | undefined): Promise<{
    size: number; etag: string | null; body: Body;
  }> {
    let response: Response;
    try {
      response = await fetch(this.#url, {
        headers: { Range: `bytes=${offset}-${offset + length - 1}` },
        // The browser may hold the head of an older file, which no other part would fit. So the
        // first request asks the server whether it is still that one.
        cache: this.#opened === undefined ? "no-cache" : "default",
        ...(signal && { signal }),
      });
    } catch (e) {
      signal?.throwIfAborted();
      throw new SourceError("unreachable", `no answer from the server (${String(e)})`);
    }
    const { status, headers, body } = response;
    const refuse = async (fault: Fault, message: string): Promise<never> => {
      await body?.cancel();
      throw new SourceError(fault, message);
    };
    const changed = "the file on the server is not the one that was opened";
    if (status === 200) return refuse("no-ranges", "the server sent the whole file, not the part asked for");
    if (status === 416 && this.#opened !== undefined) return refuse("changed", changed);
    if (status !== 206) return refuse("status", `the server answered with status ${status}`);
    const range = headers.get("Content-Range");
    if (range === null) return refuse("hidden", "the server does not let this page read the header Content-Range");
    const [from, to, size] = (/^bytes (\d+)-(\d+)\/(\d+)$/.exec(range) ?? []).slice(1).map(Number);
    const etag = headers.get("ETag");
    if (size !== undefined && this.#opened !== undefined && (size !== this.#opened.size || etag !== this.#opened.etag)) {
      return refuse("changed", changed);
    }
    if (size === undefined || from !== offset || to !== Math.min(offset + length, size) - 1) {
      return refuse("incomplete", `the server answered with ${range}`);
    }
    return { size, etag, body };
  }

  async #body(body: Body, length: number, signal: AbortSignal | undefined): Promise<Bytes> {
    let bytes: Bytes | null;
    try {
      bytes = body && (await readAtMost(body, length));
    } catch (e) {
      signal?.throwIfAborted();
      throw new SourceError("unreachable", `the answer of the server broke off (${String(e)})`);
    }
    if (bytes?.length !== length) throw new SourceError("incomplete", "the server sent another number of bytes than it said");
    return bytes;
  }
}
