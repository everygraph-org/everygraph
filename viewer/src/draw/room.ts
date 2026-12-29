// SPDX-License-Identifier: Apache-2.0 OR MIT
// How wide a line may be: what the writer of the file counted for it (docs/spec/egmap.md § 3.4).

import { INTER, MONO } from "./table.ts";

/** The size of the text of a label. */
const PX = 12;
/** The parts of a pixel that a width counts. */
const PARTS = 16;

/** The width of each character that the font of names has, in thousandths of its size. */
const advances = new Map(INTER.trim().split("\n").flatMap((run) => {
  const [first, ...widths] = run.split(" ").map((n) => parseInt(n, 36)) as [number, ...number[]];
  return widths.map((width, i): [number, number] => [first + i, width]);
}));

/** Whether a text is a number, an address or the like, which has the font of figures. */
export const isFigure = (text: string): boolean => /[0-9]/.test(text) && !text.includes(" ");

/**
 * The room of a line, in pixels. The writer took the wider of the two fonts for a figure, and the
 * size of the text for a character that the font of names does not have: the system draws it, at
 * any width. A count has the font of figures.
 */
export function room(text: string, isCount = false): number {
  const chars = [...text];
  if (isCount) return Math.ceil(MONO * chars.length * PX * PARTS / 1000) / PARTS;
  const names = chars.reduce((sum, char) => sum + (advances.get(char.codePointAt(0)!) ?? 1000), 0);
  const most = Math.max(names, isFigure(text) ? MONO * chars.length : 0);
  return Math.max(Math.ceil(most * PX * PARTS / 1000) / PARTS, new TextEncoder().encode(text).length);
}
