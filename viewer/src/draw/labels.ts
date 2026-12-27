// SPDX-License-Identifier: Apache-2.0 OR MIT
// The labels, on a 2D canvas above the map: the places are the file's (docs/spec/egmap.md
// § 3.4), so nothing is moved or left out here.

import type { Label } from "../scene/scene.ts";
import { fade, NODE_PX, quarterOf, scaleOf, toScreen, zoomIn, type Camera, type Size } from "../view/view.ts";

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

/** Where a label is on the screen, and how much of it is there. */
export interface LabelPlace {
  readonly label: Label;
  /** How many of its lines are there. */
  readonly lines: number;
  readonly left: number;
  readonly top: number;
  readonly width: number;
  readonly height: number;
  readonly part: number;
}

const LINE_PX = 14;
/** From the highest point of a region to its label. */
const TOP_PX = 6;

/** Whether a text is a number, an address or the like. The writer gave these their room (§ 3.4). */
const isFigure = (text: string): boolean => /[0-9]/.test(text) && !text.includes(" ");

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

/** How a label is written: with so many lines, in one of its two places. */
interface Form {
  label: Label;
  readonly lines: number;
  readonly isTop: boolean;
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
    { camera, size, ratio }: { camera: Camera; size: Size; ratio: number },
  ): LabelPlace[] {
    const on = this.#on;
    const [width, height] = [Math.round(size.width * ratio), Math.round(size.height * ratio)];
    if (on.canvas.width !== width || on.canvas.height !== height) Object.assign(on.canvas, { width, height });
    on.setTransform(ratio, 0, 0, ratio, 0, 0);
    on.clearRect(0, 0, size.width, size.height);
    Object.assign(on, {
      textAlign: "center", textBaseline: "alphabetic", lineJoin: "round",
      // The widths that the writer counted: no advance rounded to a pixel, no kerning (§ 3.4).
      textRendering: "geometricPrecision", fontKerning: "none",
    });

    const zoom = zoomIn(camera);
    this.#change(labels, quarterOf(zoom), now, ms);
    const drawn: LabelPlace[] = [];
    for (const { label, lines, isTop, part } of this.#forms.values()) {
      if (part === 0) continue;
      const { kind, count } = label;
      const [x, y] = toScreen(camera, size, label.x, label.y);
      const r = label.r * scaleOf(camera.zoom);
      const isNode = kind === "node";
      const [font, colour] = isNode ? [style.node, style.soft] : [style.name, style.ink];
      const rows = label.lines.slice(0, lines).map(({ text }) => ({ text, font: isFigure(text) ? style.figure : font, colour }));
      if (count !== null) rows.push({ text: count, font: style.figure, colour: style.soft });
      const tall = rows.length * LINE_PX;
      const top = isNode ? y + Math.min(r, NODE_PX) : isTop ? y - r + TOP_PX : y - tall / 2;
      if (top > size.height || top + tall < 0) continue;
      const wide = Math.max(...rows.map(({ font, text }) => widthOf(on, font, text)));
      if (x + wide / 2 < 0 || x - wide / 2 > size.width) continue;
      const plate = label.hatched > 0 ? 1 - fade(zoom, label.hatched) : 0;
      if (plate > 0) {
        on.globalAlpha = plate * part;
        on.fillStyle = style.canvas;
        on.beginPath();
        on.roundRect(x - wide / 2 - 4, top - 1, wide + 8, tall + 2, 3);
        on.fill();
      }
      on.globalAlpha = part;
      on.lineWidth = 3;
      on.strokeStyle = style.canvas;
      for (const [i, { text, font, colour }] of rows.entries()) {
        const at = top + (i + 1) * LINE_PX - 3;
        on.font = font;
        on.strokeText(text, x, at);
        on.fillStyle = colour;
        on.fillText(text, x, at);
      }
      drawn.push({ label, lines, left: x - wide / 2, top, width: wide, height: tall, part });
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
        const isTop = label.top <= quarter;
        const name = `${label.kind} ${label.id} ${lines} ${isTop}`;
        const form = this.#forms.get(name);
        if (form === undefined) this.#forms.set(name, { label, lines, isTop, part: 0, isGoing: false });
        else Object.assign(form, { label, isGoing: false });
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
