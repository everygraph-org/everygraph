// SPDX-License-Identifier: Apache-2.0 OR MIT
// The labels, on a 2D canvas above the map: the places are the file's (docs/spec/egmap.md
// § 3.4), so nothing is moved here, and nothing left out from zoom 0 on.

import type { Label } from "../scene/scene.ts";
import { MARGIN_PX as MARKER_MARGIN_PX, overlap, type Box } from "./markers.ts";
import { isFigure, room } from "./room.ts";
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

/** What a line that is lit stands for, at the disc where it ends; without a radius, at a point of the line. */
export interface Said {
  readonly at: Disc;
  readonly isNode: boolean;
  readonly text: string;
}

/** A text on ink, with its box on the screen. */
export interface Plate extends Box {
  readonly text: string;
}
const SAID_PX = { tall: 22, aside: 7 } as const;
/** From this radius on an amount is in its disc, so far below the middle, or as near to that as there is room. */
const LARGE_PX = 19;
const BELOW_PX = 24;

/** How far below the middle of a disc its amount can be, the best place first. */
function middlesOf(r: number): number[] {
  if (r === 0) return [0];
  if (r <= LARGE_PX) return [r + 14, -r - 14];
  const steps = Array.from({ length: Math.ceil((r + BELOW_PX) / 4) }, (_, i) => 4 * i);
  return [BELOW_PX, ...steps.flatMap((by) => [BELOW_PX + by, BELOW_PX - by])].filter((at, i) => i === 0 || Math.abs(at) <= r);
}

const LINE_PX = 14;
/** From the highest point of a region to its label. */
const TOP_PX = 6;
/** Around its text a label has so much for its box, or for the edge of its letters. The writer reserves it (§ 3.4). */
const MARGIN_PX = 2;
/** From the edge of a node to the outer one of the ring around it. */
const RING_PX = 3;

const widths = new Map<string, number>();
/** How wide a line is drawn: as wide as its text, and no wider than its writer counted. */
function widthOf(on: CanvasRenderingContext2D, font: string, text: string): number {
  const key = `${font}\n${text}`;
  const known = widths.get(key);
  if (known !== undefined) return known;
  if (widths.size > 20_000) widths.clear();
  on.font = font;
  const width = Math.min(on.measureText(text).width, room(text));
  widths.set(key, width);
  return width;
}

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
  /** The markers and the amounts of the last picture. */
  plates: readonly Plate[] = [];

  constructor(on: CanvasRenderingContext2D) {
    this.#on = on;
  }

  /** Draws those in the view at a time, and says where they are. A change takes `ms`. */
  draw(
    labels: readonly Label[], style: LabelStyle, now: number, ms: number,
    { camera, size, ratio }: { camera: Camera; size: Size; ratio: number }, under: Under | null,
    said: readonly Said[] = [], markers: readonly Plate[] = [],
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
    const plates = this.plates = [...markers, ...this.#amounts(said, markers, style, camera, size)];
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
      // The names come from the file, which knows of no amount and no marker.
      if (plates.some((plate) => overlap(place, plate))) continue;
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
    for (const { left, top, width, height, text } of plates) {
      on.beginPath();
      on.roundRect(left, top, width, height, height / 2);
      on.fillStyle = style.ink;
      on.fill();
      on.font = style.name;
      on.fillStyle = style.canvas;
      on.fillText(text, left + width / 2, top + 15.3);
    }
    return drawn;
  }

  /** How large the plate of a text is. */
  plateOf(text: string, style: LabelStyle): Pick<Box, "width" | "height"> {
    return { width: widthOf(this.#on, style.name, text) + 2 * SAID_PX.aside, height: SAID_PX.tall };
  }

  /** The amounts of which the ends are in the view, none over another nor over a marker; one without room is not there. */
  #amounts(said: readonly Said[], markers: readonly Plate[], style: LabelStyle, camera: Camera, size: Size): Plate[] {
    const k = scaleOf(camera.zoom);
    const here = said.map(({ at, isNode, text }) => {
      const [x, y] = toScreen(camera, size, at.x, at.y);
      return { x, y, r: isNode ? Math.min(at.r * k, NODE_PX) : at.r * k, isNode, text };
    }).filter(({ x, y, r, isNode }) => {
      // As the line that ends there: a node is its point.
      const away = Math.hypot(Math.max(-x, x - size.width, 0), Math.max(-y, y - size.height, 0));
      return isNode ? away === 0 : away <= r;
    });
    const boxes: Plate[] = [];
    for (const { x, y, r, text } of here) {
      const { width, height } = this.plateOf(text, style);
      // Whole in the view, also where the middle of its disc is not.
      const inside = (at: number, wide: number, all: number): number => Math.max(Math.min(at - wide / 2, all - wide - MARKER_MARGIN_PX), MARKER_MARGIN_PX);
      const place = middlesOf(r).map((middle): Plate => ({ left: inside(x, width, size.width), top: inside(y + middle, height, size.height), width, height, text }))
        .find((box) => ![...markers, ...boxes].some((other) => overlap(box, other)));
      if (place !== undefined) boxes.push(place);
    }
    return boxes;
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
