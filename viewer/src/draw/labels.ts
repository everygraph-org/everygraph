// SPDX-License-Identifier: Apache-2.0 OR MIT
// The labels, on a 2D canvas above the map: the places are the file's (docs/spec/egmap.md
// § 3.4), so nothing is moved here, and nothing left out from zoom 0 on.

import type { Label } from "../scene/scene.ts";
import {
  fade, NODE_PX, quarterOf, scaleOf, toScreen, zoomIn, type Camera, type Disc, type Entity, type Size,
} from "../view/view.ts";

export interface LabelStyle {
  readonly canvas: string;
  readonly ink: string;
  /** For what is beside a name: a count, the name of a node. */
  readonly soft: string;
  /** The fonts, as CSS writes them: of a region's name, of a node's, of figures. */
  readonly name: string;
  readonly node: string;
  readonly figure: string;
}

interface Box {
  readonly left: number;
  readonly top: number;
  readonly width: number;
  readonly height: number;
}

/** Where a label is on the screen, and how much of it is there. */
export interface LabelPlace extends Box {
  readonly label: Label;
  /** How many of its lines are there. */
  readonly lines: number;
  /** A node's name, over its disc and maybe others. */
  readonly isOnBox: boolean;
  readonly part: number;
}

/** What is under the pointer, as far as the labels lie over it. */
export interface Under extends Entity, Disc {}

/** The size of the text, for which the writer counted. */
const EM_PX = 12;
const LINE_PX = 14;
/** From the highest point of a region to its label. */
const TOP_PX = 6;
/** Around its text a label has so much for its box, or for the edge of its letters. The writer reserves it (§ 3.4). */
const MARGIN_PX = 2;
/** From the edge of a node to the outer one of the ring around it. */
const RING_PX = 3;

/** Whether a text is a number, an address or the like. The writer gave these their room (§ 3.4). */
const isFigure = (text: string): boolean => /[0-9]/.test(text) && !text.includes(" ");

const widths = new Map<string, number>();
/**
 * How wide a line is drawn: as wide as its text, and no wider than its writer counted. A character
 * that the font does not have counts 1 em there (§ 3.4), and the system draws it at any width: an
 * emoji has 1.25 em. Such a one is as wide without the font as with it.
 */
function widthOf(on: CanvasRenderingContext2D, font: string, text: string): number {
  const key = `${font}\n${text}`;
  const known = widths.get(key);
  if (known !== undefined) return known;
  if (widths.size > 20_000) widths.clear();
  const measured = (font: string, texts: readonly string[]): number[] => {
    on.font = font;
    return texts.map((text) => on.measureText(text).width);
  };
  let [width] = measured(font, [text]) as [number];
  if (!/^[ -~]*$/.test(text)) {
    const without = measured(font.replace(/("[^"]*"|[^ ,"]+), */, ""), [...text]);
    const room = measured(font, [...text]).map((w, i) => w === without[i] ? Math.min(w, EM_PX) : w);
    width = Math.min(width, room.reduce((sum, w) => sum + w, 0));
  }
  widths.set(key, width);
  return width;
}

const overlap = (a: Box, b: Box): boolean =>
  a.left < b.left + b.width && b.left < a.left + a.width && a.top < b.top + b.height && b.top < a.top + a.height;

/** Forgets the widths that were measured before a font was there. */
export const forgetWidths = (): void => widths.clear();

/** How a label is written: with so many lines, in one of its two places. */
interface Form {
  readonly label: Label;
  readonly lines: number;
  readonly isAtEdge: boolean;
  /** How much of it is there. */
  part: number;
  isGoing: boolean;
}

/**
 * At rest a label is there or it is not, by the zoom alone: a box that fits at one quarter of a
 * zoom may lie on another before it, so none is there in part. When its form changes, the one
 * goes while the other comes.
 */
export class Labels {
  readonly #on: CanvasRenderingContext2D;
  readonly #forms = new Map<string, Form>();
  /** The labels and the quarter that the forms are of. */
  #of: { readonly labels: readonly Label[]; readonly quarter: number } | null = null;
  #last = 0;
  /** Whether a form comes or goes, so that another picture must follow. */
  isMoving = false;

  constructor(on: CanvasRenderingContext2D) {
    this.#on = on;
  }

  /** Draws those in the view at a time, and says where they are. A change takes `ms`. */
  draw(
    labels: readonly Label[], style: LabelStyle, now: number, ms: number,
    { camera, size, ratio }: { camera: Camera; size: Size; ratio: number }, under: Under | null,
  ): LabelPlace[] {
    const on = this.#on;
    const [width, height] = [Math.round(size.width * ratio), Math.round(size.height * ratio)];
    if (on.canvas.width !== width || on.canvas.height !== height) Object.assign(on.canvas, { width, height });
    on.setTransform(ratio, 0, 0, ratio, 0, 0);
    on.clearRect(0, 0, size.width, size.height);
    Object.assign(on, {
      textAlign: "center", textBaseline: "alphabetic", lineJoin: "round",
      // Else an advance is rounded to a pixel, and a line is wider than its writer counted (§ 3.4).
      textRendering: "geometricPrecision",
    });

    const [k, zoom] = [scaleOf(camera.zoom), zoomIn(camera)];
    this.#change(labels, quarterOf(zoom), now, ms);
    const drawn: LabelPlace[] = [];
    for (const { label, lines, isAtEdge, part } of this.#forms.values()) {
      if (part === 0) continue;
      const { kind, count } = label;
      const [x, y] = toScreen(camera, size, label.x, label.y);
      const r = label.r * k;
      const isNode = kind === "node";
      const [font, colour] = isNode ? [style.node, style.soft] : [style.name, style.ink];
      const rows = label.lines.slice(0, lines).map(({ text }) => ({ text, font: isFigure(text) ? style.figure : font, colour }));
      if (count !== null) rows.push({ text: count, font: style.figure, colour: style.soft });
      const tall = rows.length * LINE_PX;
      const top = !isAtEdge ? y - tall / 2 : isNode ? y + Math.min(r, NODE_PX) : y - r + TOP_PX;
      if (top > size.height || top + tall < 0) continue;
      const wides = rows.map(({ font, text }) => widthOf(on, font, text));
      const wide = Math.max(...wides);
      if (x + wide / 2 < 0 || x - wide / 2 > size.width) continue;
      const place = { left: x - wide / 2, top, width: wide, height: tall };
      // The places of the file have room from zoom 0 on, and a small element has its whole map before it.
      if (camera.zoom < 0 && drawn.some((other) => overlap(place, other))) continue;
      const isOnBox = isNode && !isAtEdge;
      const box = isOnBox ? 1 : label.hatched > 0 ? 1 - fade(zoom, label.hatched) : 0;
      const around = new Path2D();
      around.roundRect(place.left - MARGIN_PX, top - MARGIN_PX, wide + 2 * MARGIN_PX, tall + 2 * MARGIN_PX, 3);
      if (box > 0) {
        on.globalAlpha = box * part;
        on.fillStyle = style.canvas;
        on.fill(around);
      }
      on.globalAlpha = part;
      on.lineWidth = 3;
      on.strokeStyle = style.canvas;
      for (const [i, { text, font, colour }] of rows.entries()) {
        const at = top + (i + 1) * LINE_PX - 3;
        on.font = font;
        on.strokeText(text, x, at, wides[i]);
        on.fillStyle = colour;
        on.fillText(text, x, at, wides[i]);
      }
      if (isOnBox && under?.kind === "node" && under.id !== label.id) {
        // The node under the pointer is seen above the box, with its ring: there the box has a hole.
        on.save();
        on.clip(around);
        on.globalAlpha = 1;
        on.globalCompositeOperation = "destination-out";
        on.beginPath();
        on.arc(...toScreen(camera, size, under.x, under.y), Math.min(under.r * k, NODE_PX) + RING_PX, 0, 2 * Math.PI);
        on.fill();
        on.restore();
      }
      drawn.push({ label, lines, isOnBox, ...place, part });
    }
    on.globalAlpha = 1;
    return drawn;
  }

  /** Takes the forms to a time, on their way to those of this quarter. */
  #change(labels: readonly Label[], quarter: number, now: number, ms: number): void {
    const step = ms === 0 ? 1 : this.isMoving ? Math.max(now - this.#last, 0) / ms : 0;
    this.#last = now;
    if (this.#of?.labels !== labels || this.#of.quarter !== quarter) {
      this.#of = { labels, quarter };
      for (const form of this.#forms.values()) form.isGoing = true;
      for (const label of labels) {
        const lines = label.off > quarter ? label.lines.filter(({ on }) => on <= quarter).length : 0;
        if (lines === 0) continue;
        const isAtEdge = label.atEdge <= quarter;
        const name = `${label.kind} ${label.id} ${lines} ${isAtEdge}`;
        const part = this.#forms.get(name)?.part ?? 0;
        // In the order of the labels, whatever was there before.
        this.#forms.delete(name);
        this.#forms.set(name, { label, lines, isAtEdge, part, isGoing: false });
      }
    }
    this.isMoving = false;
    for (const [name, form] of this.#forms) {
      form.part = Math.min(Math.max(form.part + (form.isGoing ? -step : step), 0), 1);
      if (form.isGoing && form.part === 0) this.#forms.delete(name);
      else if (form.isGoing || form.part < 1) this.isMoving = true;
    }
  }
}
