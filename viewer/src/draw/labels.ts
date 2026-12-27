// SPDX-License-Identifier: Apache-2.0 OR MIT
// The labels, on a 2D canvas above the map: the places are the file's (docs/spec/egmap.md
// § 3.4), so nothing is moved or left out here.

import type { Label } from "../scene/scene.ts";
import { fade, NODE_PX, scaleOf, toScreen, type Camera, type Size } from "../view/view.ts";

export interface LabelStyle {
  readonly canvas: string;
  readonly ink: string;
  /** For what is beside a name: a count, the name of a node. */
  readonly soft: string;
  /** The fonts, as CSS writes them. */
  readonly name: string;
  readonly figure: string;
}

/** Where a label is on the screen, and how much of it is there. */
export interface LabelPlace {
  readonly label: Label;
  readonly left: number;
  readonly top: number;
  readonly width: number;
  readonly height: number;
  readonly part: number;
}

const LINE_PX = 14;
/** From the highest point of a region to its label. */
const TOP_PX = 6;

type Row = { readonly text: string; readonly font: string; readonly colour: string; readonly part: number };

const widths = new Map<string, number>();
function widthOf(on: CanvasRenderingContext2D, font: string, text: string): number {
  const key = `${font}\n${text}`;
  const known = widths.get(key);
  if (known !== undefined) return known;
  if (widths.size > 20_000) widths.clear();
  on.font = font;
  const { width } = on.measureText(text);
  widths.set(key, width);
  return width;
}

/** Forgets the widths that were measured before a font was there. */
export const forgetWidths = (): void => widths.clear();

/** Draws those in the view, and says where they are. */
export function drawLabels(
  on: CanvasRenderingContext2D, labels: readonly Label[], style: LabelStyle,
  { camera, size, ratio, minZoom }: { camera: Camera; size: Size; ratio: number; minZoom: number },
): LabelPlace[] {
  const [width, height] = [Math.round(size.width * ratio), Math.round(size.height * ratio)];
  if (on.canvas.width !== width || on.canvas.height !== height) Object.assign(on.canvas, { width, height });
  on.setTransform(ratio, 0, 0, ratio, 0, 0);
  on.clearRect(0, 0, size.width, size.height);
  Object.assign(on, { textAlign: "center", textBaseline: "alphabetic", lineJoin: "round" });

  const zoom = Math.max(camera.zoom, minZoom);
  const drawn: LabelPlace[] = [];
  for (const label of labels) {
    const { kind, lines, count, off, top } = label;
    const first = lines[0]!.on;
    // It is gone when the view takes the tiles that do not have it, half a zoom before.
    const there = 1 - fade(zoom + 0.5, off);
    if (there === 0 || fade(zoom, first) === 0) continue;
    const isNode = kind === "node";
    const rows: Row[] = lines.map(({ text, on }) => ({
      text, part: fade(zoom, on), font: isNode ? style.figure : style.name, colour: isNode ? style.soft : style.ink,
    }));
    if (count !== null) rows.push({ text: count, part: rows[0]!.part, font: style.figure, colour: style.soft });
    const shown = rows.filter(({ part }) => part > 0);
    // A line that comes makes its room as it comes.
    const tall = shown.reduce((sum, { part }) => sum + part * LINE_PX, 0);
    const [x, y] = toScreen(camera, size, label.x, label.y);
    const r = label.r * scaleOf(camera.zoom);

    // At the centre, then at the top: the one goes while the other comes.
    const isMoved = top <= first ? 1 : fade(zoom, top);
    const places = isNode ? [[y + Math.min(r, NODE_PX), there]] as const
      : [[y - tall / 2, there * (1 - isMoved)], [y - r + TOP_PX, there * isMoved]] as const;
    for (const [from, part] of places) {
      if (part === 0 || from > size.height || from + tall < 0) continue;
      const wide = Math.max(...shown.map(({ font, text }) => widthOf(on, font, text)));
      if (x + wide / 2 < 0 || x - wide / 2 > size.width) continue;
      const plate = 1 - fade(zoom, label.hatched);
      if (plate > 0 && label.hatched > 0) {
        on.globalAlpha = plate * part;
        on.fillStyle = style.canvas;
        on.beginPath();
        on.roundRect(x - wide / 2 - 4, from - 1, wide + 8, tall + 2, 3);
        on.fill();
      }
      let at = from;
      for (const { text, font, colour, part: ofRow } of shown) {
        at += ofRow * LINE_PX;
        on.globalAlpha = part * ofRow;
        on.font = font;
        on.lineWidth = 3;
        on.strokeStyle = style.canvas;
        on.strokeText(text, x, at - 3);
        on.fillStyle = colour;
        on.fillText(text, x, at - 3);
      }
      drawn.push({ label, left: x - wide / 2, top: from, width: wide, height: tall, part });
    }
  }
  on.globalAlpha = 1;
  return drawn;
}
