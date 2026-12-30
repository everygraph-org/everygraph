// SPDX-License-Identifier: Apache-2.0 OR MIT
// The sheet of a figure: the picture with its title above it, and below it the key, the scale and
// the caption. A figure is copied without its page, so all that it needs is in it.

import type { Size } from "../view/view.ts";
import { element, escaped, textAt } from "./figure.ts";
import type { LabelStyle } from "./labels.ts";

/** A text with what stands before it: a colour, or a circle of the scale with its radius. */
export interface Item {
  readonly text: string;
  /** The colour, a token of the design, or null for what is hollow. */
  readonly hue?: string | null;
  readonly r?: number;
}
export interface SheetSaid {
  readonly title: string;
  readonly counts: string;
  /** Between the picture and the caption, each row on lines of its own. */
  readonly rows: readonly (readonly Item[])[];
  readonly caption: string;
}
export interface Sheet extends Size {
  readonly svg: string;
}

const PAD = 16;
const GAP = { mark: 6, items: 20, rows: 8 } as const;
const LINE = 16;
/** From the top of a line to the base of its letters. */
const BASE = 12;
const SWATCH = 5;

export type Measure = (text: string, font: string) => number;

/** A text in lines no wider than `room`; a word that is wider is cut into parts. */
export function wrapped(text: string, room: number, widthOf: (text: string) => number): string[] {
  const lines = [""];
  for (const word of text.split(" ")) {
    const last = lines.at(-1)!;
    const longer = last === "" ? word : `${last} ${word}`;
    if (widthOf(longer) <= room) {
      lines[lines.length - 1] = longer;
      continue;
    }
    if (last !== "") lines.push("");
    for (const letter of word) {
      const part = lines.at(-1)! + letter;
      if (part === letter || widthOf(part) <= room) lines[lines.length - 1] = part;
      else lines.push(letter);
    }
  }
  return lines;
}

/** The sheet around a picture of this size. `faces` are the rules of its fonts, where it is drawn alone. */
export function sheetOf(picture: string, size: Size, { title, counts, rows, caption }: SheetSaid, style: LabelStyle, colourOf: (hue: string | null) => string, measure: Measure, faces: string): Sheet {
  const room = size.width;
  const parts: string[] = [];
  let y = PAD;
  const write = (line: string, x: number, top: number, font: string, fill: string): void => {
    const width = measure(line, font);
    if (line !== "") parts.push(textAt(line, x + width / 2, top + BASE, width, font, { fill }));
  };
  const lines = (text: string, font: string, fill: string): void => {
    for (const line of wrapped(text, room, (part) => measure(part, font))) {
      write(line, PAD, y, font, fill);
      y += LINE;
    }
  };
  lines(title, style.name, style.ink);
  lines(counts, style.node, style.soft);
  y += GAP.rows;
  parts.push(
    element("svg", { class: "map", x: PAD, y, width: size.width, height: size.height, viewBox: `0 0 ${size.width} ${size.height}`, overflow: "hidden" }, picture),
    element("rect", { x: PAD, y, width: size.width, height: size.height, fill: "none", stroke: style.soft, "stroke-width": 0.5 }),
  );
  y += size.height;
  for (const row of rows) {
    y += GAP.rows;
    let [x, tall] = [0, 0];
    const most = Math.max(...row.map(({ hue, r }) => r ?? (hue === undefined ? 0 : SWATCH)));
    for (const { text, hue, r = hue === undefined ? 0 : SWATCH } of row) {
      const mark = r === 0 ? 0 : 2 * r + GAP.mark;
      const said = wrapped(text, room - mark, (part) => measure(part, style.node));
      const wide = mark + Math.max(...said.map((line) => measure(line, style.node)));
      if (x > 0 && x + wide > room) [x, y, tall] = [0, y + tall, 0];
      // The first line of each is beside the middle of the largest mark.
      const middle = y + Math.max(most + 1, LINE / 2);
      if (r > 0) {
        const colour = hue === undefined ? style.ink : colourOf(hue);
        parts.push(element("circle", { cx: PAD + x + r, cy: middle, r, fill: hue === undefined || hue === null ? "none" : colour, stroke: colour, "stroke-width": 1 }));
      }
      for (const [i, line] of said.entries()) write(line, PAD + x + mark, middle - LINE / 2 + i * LINE, style.node, style.ink);
      tall = Math.max(tall, 2 * most + 2, middle - y - LINE / 2 + said.length * LINE);
      x += wide + GAP.items;
    }
    y += tall;
  }
  y += GAP.rows;
  lines(caption, style.node, style.soft);
  const [width, height] = [size.width + 2 * PAD, y + PAD - (LINE - BASE)];
  return {
    // Else a picture of twice the size has narrower letters than were measured.
    width, height, svg: element("svg", { xmlns: "http://www.w3.org/2000/svg", width, height, viewBox: `0 0 ${width} ${height}`, style: "font-optical-sizing:none" }, [
      element("title", {}, escaped(title)), element("desc", {}, escaped(caption)), ...(faces === "" ? [] : [element("style", {}, faces)]),
      element("rect", { width, height, fill: style.canvas }), ...parts,
    ].join("")),
  };
}
