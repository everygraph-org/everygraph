// SPDX-License-Identifier: Apache-2.0 OR MIT
// What every part of the reader needs: the refusal, the cap, and gzip that stops at it.
// § numbers in this directory are those of docs/spec/egmap.md.

/** What is wrong with a file: it is no map at all, it ends before the map does, or it breaks a rule. */
export type Wrong = "no-map" | "cut" | "broken";

/** The bytes are not a map that this reader accepts. The message says which rule they break. */
export class EgmapError extends Error {
  override name = "EgmapError";
  readonly wrong: Wrong;

  constructor(message: string, wrong: Wrong = "broken") {
    super(message);
    this.wrong = wrong;
  }
}

/** The one format that this reader reads. */
export const FORMAT = "0.5";

/** The map is of another format than `FORMAT`, which does not make it a damaged one (§ 8). */
export class VersionError extends EgmapError {
  override name = "VersionError";
  readonly found: string;

  constructor(found: string, what: string) {
    super(`another version of Everygraph wrote this map: its ${what} is of format ${found}, and this reader reads ` +
      `${FORMAT}; build the map again, or open it with the viewer that came with it`);
    this.found = found;
  }
}

/** Asked before any other rule of `what`. */
export function needFormat(found: string, what: string): void {
  if (found !== FORMAT) throw new VersionError(found, what);
}

export function refuse(message: string, wrong?: Wrong): never {
  throw new EgmapError(message, wrong);
}

export function need(holds: boolean, message: string, wrong?: Wrong): asserts holds {
  if (!holds) refuse(message, wrong);
}

/** No tile, directory, metadata or chunk decodes to more (§ 1). */
export const CAP = 1 << 20;

/** Deflate stores what it cannot compress at 5 bytes for 65,535, so an item of the cap fits. */
const PACKED_CAP = CAP + 4096;

export const pad8 = (n: number): number => Math.ceil(n / 8) * 8;

/** Whether `bytes` have `magic` at `at`. */
export const hasMagic = (bytes: Uint8Array, at: number, magic: string): boolean =>
  [...magic].every((c, i) => bytes[at + i] === c.charCodeAt(0));

/** The CRC-32 of gzip, of these bytes after those of `before`. */
export function crc32(bytes: Uint8Array, before = 0): number {
  let crc = ~before;
  for (const byte of bytes) {
    crc ^= byte;
    for (let bit = 0; bit < 8; bit++) crc = (crc >>> 1) ^ (crc & 1 ? 0xedb88320 : 0);
  }
  return ~crc >>> 0;
}

/** The major and the minor number at `at`, as the metadata writes them. */
export const formatAt = (view: DataView, at: number): string =>
  `${view.getUint16(at, true)}.${view.getUint16(at + 2, true)}`;

export const viewOf = (bytes: Uint8Array): DataView =>
  new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);

/**
 * A stored u64 as a number. From 2^53 it is rounded, and is then still above every size and
 * place in a file: a test against one of those is exact, whatever the file says.
 */
export const u64 = (view: DataView, at: number): number => Number(view.getBigUint64(at, true));

/** Unsigned integers in LEB128, one after the other, from the place `at` of some bytes. */
export class Varints {
  at: number;
  /** The one read last, exactly: its lowest 49 bits, those of seven bytes, and the others. */
  low = 0;
  high = 0;
  readonly #bytes: Uint8Array;
  readonly #what: string;

  constructor(bytes: Uint8Array, what: string, at = 0) {
    this.#bytes = bytes;
    this.#what = what;
    this.at = at;
  }

  read(): void {
    let [low, high] = [0, 0];
    for (let i = 0; i < 10; i++) {
      need(this.at < this.#bytes.length, `${this.#what}: it ends inside a number`);
      const byte = this.#bytes[this.at++]!;
      if (i < 7) low += (byte & 0x7f) * 2 ** (7 * i);
      else high += (byte & 0x7f) * 2 ** (7 * (i - 7));
      if (byte >= 0x80) continue;
      need(high < 2 ** 15, `${this.#what}: varint above 64 bits`);
      [this.low, this.high] = [low, high];
      return;
    }
    refuse(`${this.#what}: varint too long`);
  }

  /** From 2^53 it is rounded, as in `u64`. */
  next(): number {
    this.read();
    return this.high * 2 ** 49 + this.low;
  }
}

export const isZero = (bytes: Uint8Array): boolean => bytes.every((b) => b === 0);

/** An item's place among others in the file. */
export interface Span {
  readonly offset: number;
  readonly length: number;
}

export function needInFile({ offset, length }: Span, size: number, what: string): void {
  need(offset + length <= size, `${what} lies outside the file`, "cut");
}

/** Asked before the bytes of an item are read. */
export function needPackedFits(length: number, what: string): void {
  need(length <= PACKED_CAP, `${what}: its ${length} bytes are more than the cap plus 4 KiB`);
}

/**
 * How much the decoder is given at once. It decodes all that it was given, up to 1,032 times
 * as much, before the reader can stop it; and a browser reads a `Blob` far ahead.
 */
const GIVEN = 4096;

/** The bytes in parts, each given only when the decoder has none left. */
function inParts(bytes: Uint8Array<ArrayBuffer>): ReadableStream<Uint8Array<ArrayBuffer>> {
  let at = 0;
  return new ReadableStream({
    pull(controller) {
      if (at >= bytes.length) return controller.close();
      controller.enqueue(bytes.subarray(at, at + GIVEN));
      at += GIVEN;
    },
  });
}

/** Decodes one gzip member of at most the cap, into a buffer of its own. */
export async function inflate(packed: Uint8Array<ArrayBuffer>, what: string): Promise<Uint8Array<ArrayBuffer>> {
  const stream = inParts(packed).pipeThrough(new DecompressionStream("gzip"));
  let bytes: Uint8Array<ArrayBuffer> | null;
  try {
    bytes = await readAtMost(stream, CAP);
  } catch {
    refuse(`${what}: not one gzip member`);
  }
  need(bytes !== null, `${what} decodes to more than ${CAP} bytes`);
  return bytes;
}

/**
 * Reads a stream to its end, or stops it and gives null when it has more than `most` bytes.
 * `heard` is called for each part that comes.
 */
export async function readAtMost(
  stream: ReadableStream<Uint8Array<ArrayBuffer>>, most: number, heard: () => void = () => {},
): Promise<Uint8Array<ArrayBuffer> | null> {
  const reader = stream.getReader();
  const parts: Uint8Array[] = [];
  let length = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    heard();
    length += value.length;
    if (length > most) {
      await reader.cancel();
      return null;
    }
    parts.push(value);
  }
  const out = new Uint8Array(length);
  let at = 0;
  for (const part of parts) {
    out.set(part, at);
    at += part.length;
  }
  return out;
}

// Fatal: other bytes than UTF-8 are refused. `ignoreBOM` keeps a mark at the start as text.
const utf8 = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });

const encoder = new TextEncoder();
export const utf8Length = (text: string): number => encoder.encode(text).length;

export function text(bytes: Uint8Array, message: string): string {
  try {
    return utf8.decode(bytes);
  } catch {
    refuse(message);
  }
}
