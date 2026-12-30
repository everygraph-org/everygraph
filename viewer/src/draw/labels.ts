// SPDX-License-Identifier: Apache-2.0 OR MIT
// The labels, on a 2D canvas above the map: the texts and the places are the file's
// (docs/spec/egmap.md § 3.4), so nothing is moved here, and nothing left out from zoom 0 on but
// under an amount or a marker, of which the file knows nothing.

import type { Label, Look } from "../scene/scene.ts";
import { MARGIN_PX as MARKER_MARGIN_PX, overlap, type Box } from "./markers.ts";
import { isFigure, room } from "./room.ts";
import {
  NODE_PX, quarterOf, scaleOf, toScreen, zoomIn, type Camera, type Disc, type Entity, type Size,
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
  readonly stand: Look["stand"];
  /** What it says: its name, and the count. */
  readonly says: readonly string[];
  /** These as they are written: each by the middle of its base line. */
  readonly lines: readonly { readonly text: string; readonly font: string; readonly isSoft: boolean; readonly x: number; readonly y: number; readonly width: number }[];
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
function widthOf(on: CanvasRenderingContext2D, font: string, text: string, isCount = false): number {
  const key = `${font}\n${text}`;
  const known = widths.get(key);
  if (known !== undefined) return known;
  if (widths.size > 20_000) widths.clear();
  on.font = font;
  const width = Math.min(on.measureText(text).width, room(text, isCount));
  widths.set(key, width);
  return width;
}

/** Forgets the widths that were measured before a font was there. */
export const forgetWidths = (): void => widths.clear();

/**
 * How much the box behind the name of a region covers inside it: one still sees what is below, and
 * no colour of the map there leaves the letters less than 4.5 to 1. The other boxes cover all.
 */
const BOX = 0.8;
/** On the outline of a region, from the name to the count beside it. */
const BESIDE_PX = 8;

/** A label at one of its places. */
interface Shape {
  readonly label: Label;
  readonly look: Look;
  /** How much of it is there. */
  part: number;
  isGoing: boolean;
}

/**
 * At rest a label is there or it is not, by the zoom alone: a box that fits at one quarter of a
 * zoom may lie on another before it, so none is there in part. When its place changes, the one
 * goes while the other comes.
 */
export class Labels {
  readonly #on: CanvasRenderingContext2D;
  readonly #shapes = new Map<string, Shape>();
  /** The labels and the quarter that the shapes are of. */
  #of: { readonly labels: readonly Label[]; readonly quarter: number } | null = null;
  #last = 0;
  /** Whether a shape comes or goes, so that another picture must follow. */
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
    for (const { label, look: { stand, name, count }, part } of this.#shapes.values()) {
      const isNode = label.kind === "node";
      const [x, y] = toScreen(camera, size, label.x, label.y);
      const r = label.r * k;
      if (part === 0 || y + Math.max(r, NODE_PX) + 2 * LINE_PX < 0 || y - r - 2 * LINE_PX > size.height) continue;
      const font = isNode ? style.node : style.name;
      const texts = [
        { text: name, font: isFigure(name) ? style.figure : font, isSoft: isNode, wide: 0 },
        ...(count === null ? [] : [{ text: count, font: style.figure, isSoft: true, wide: 0 }]),
      ];
      for (const [i, text] of texts.entries()) text.wide = widthOf(on, text.font, text.text, i > 0);
      const wides = texts.map(({ wide }) => wide);
      const isRow = stand === "outline";
      const wide = isRow ? wides.reduce((sum, wide) => sum + BESIDE_PX + wide) : Math.max(...wides);
      const tall = isRow ? LINE_PX : texts.length * LINE_PX;
      const top = { middle: y - tall / 2, top: y - r + TOP_PX, outline: y - r - tall / 2, below: y + Math.min(r, NODE_PX) }[stand];
      const place = { left: x - wide / 2, top, width: wide, height: tall };
      if (top > size.height || top + tall < 0 || x + wide / 2 < 0 || x - wide / 2 > size.width) continue;
      if (plates.some((plate) => overlap(place, plate))) continue;
      // From zoom 0 on the places of the file have room, and a small element has its whole map before it.
      if (camera.zoom < 0 && drawn.some((other) => other.label !== label && overlap(place, other))) continue;
      const around = new Path2D();
      around.roundRect(place.left - MARGIN_PX, top - MARGIN_PX, wide + 2 * MARGIN_PX, tall + 2 * MARGIN_PX, 3);
      if (stand !== "below") {
        // The outline opens for what stands on it.
        on.globalAlpha = (isNode || isRow ? 1 : BOX) * part;
        on.fillStyle = style.canvas;
        on.fill(around);
      }
      on.globalAlpha = part;
      on.lineWidth = 3;
      on.strokeStyle = style.canvas;
      let left = place.left;
      const lines = texts.map(({ text, font, isSoft, wide }, i) => {
        const line = { text, font, isSoft, x: isRow ? left + wide / 2 : x, y: top + (isRow ? 1 : i + 1) * LINE_PX - 3, width: wide };
        left += wide + BESIDE_PX;
        return line;
      });
      for (const { text, font, isSoft, x, y, width } of lines) {
        on.font = font;
        on.strokeText(text, x, y, width);
        on.fillStyle = isSoft ? style.soft : style.ink;
        on.fillText(text, x, y, width);
      }
      const isOnBox = isNode && stand === "middle";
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
      drawn.push({ label, stand, says: texts.map(({ text }) => text), lines, isOnBox, ...place, part });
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

  /** Takes the shapes to a time, on their way to those of this quarter. */
  #change(labels: readonly Label[], quarter: number, now: number, ms: number): void {
    const step = ms === 0 ? 1 : this.isMoving ? Math.max(now - this.#last, 0) / ms : 0;
    this.#last = now;
    if (this.#of?.labels !== labels || this.#of.quarter !== quarter) {
      this.#of = { labels, quarter };
      for (const shape of this.#shapes.values()) shape.isGoing = true;
      for (const label of labels) {
        const look = label.off <= quarter ? undefined : label.looks.findLast(({ from }) => from <= quarter);
        if (look === undefined) continue;
        const name = `${label.kind} ${label.id} ${look.stand}`;
        const part = this.#shapes.get(name)?.part ?? 0;
        // In the order of the labels, whatever was there before.
        this.#shapes.delete(name);
        this.#shapes.set(name, { label, look, part, isGoing: false });
      }
    }
    this.isMoving = false;
    for (const [name, shape] of this.#shapes) {
      shape.part = Math.min(Math.max(shape.part + (shape.isGoing ? -step : step), 0), 1);
      if (shape.isGoing && shape.part === 0) this.#shapes.delete(name);
      else if (shape.isGoing || shape.part < 1) this.isMoving = true;
    }
  }
}
