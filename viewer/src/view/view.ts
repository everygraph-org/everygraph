// SPDX-License-Identifier: Apache-2.0 OR MIT
// Where the reader is on the map, and the ways to move. Pure functions: the clock is `core`'s.

import type { Selection } from "./selection.ts";

/** The map is the square from 0 to 1. At zoom z it is 256 · 2^z CSS pixels wide, as its tiles are. */
export interface Camera {
  readonly x: number;
  readonly y: number;
  readonly zoom: number;
}

/** Of the screen, in CSS pixels. */
export interface Size {
  readonly width: number;
  readonly height: number;
}

export interface Disc {
  readonly x: number;
  readonly y: number;
  readonly r: number;
}

/** What the picture follows from, with the data. It is replaced, and never changed in place. */
export interface ViewState {
  readonly camera: Camera;
  /** Where the camera flies to; the camera itself when it is there. Tiles are asked for here alone. */
  readonly goal: Camera;
  /** What is under the pointer, or has the focus of the keyboard. */
  readonly pointer: Pointed | null;
  /** Whether that is the focus of the keyboard. */
  readonly isFocus: boolean;
  /** What was chosen: it stays until another choice. */
  readonly selection: Selection;
  /** Which lines there are: those of the zoom, those of the selection alone, or none. */
  readonly links: LinkChoice;
  readonly colour: ColourChoice;
  /** What is said over the map until the reader takes it away. */
  readonly notice: string | null;
}

export const LINK_CHOICES = ["automatic", "selection", "none"] as const;
export type LinkChoice = (typeof LINK_CHOICES)[number];

/** What has the hues: the groups of a level, 1 for those at the top, or by its name in the file a layer of values. */
export type ColourChoice = number | string;

export interface Entity {
  readonly kind: "region" | "node";
  readonly id: number;
}

/** The line between two entities. */
export interface Between {
  readonly kind: "line";
  readonly ends: readonly [Entity, Entity];
}
export type Pointed = Entity | Between;

export const isSameThing = (a: Pointed | null, b: Pointed | null): boolean => {
  if (a === null || b === null) return a === b;
  if (a.kind === "line" || b.kind === "line") {
    return a.kind === "line" && b.kind === "line" && a.ends.every((end, i) => isSameThing(end, b.ends[i]!));
  }
  return a.kind === b.kind && a.id === b.id;
};

/** CSS pixels for one unit of the map. */
export const scaleOf = (zoom: number): number => 256 * 2 ** zoom;

/** The zoom that says what is there: from further away than zoom 0 all that zoom 0 has. */
export const zoomIn = ({ zoom }: Camera): number => Math.max(zoom, 0);

/** Labels change at each quarter of a zoom (docs/spec/egmap.md § 3.4): the last one up to a zoom. */
export const quarterOf = (zoom: number): number => Math.floor(4 * zoom);

/** The place on the screen of a point of the map. */
export function toScreen({ x, y, zoom }: Camera, { width, height }: Size, mx: number, my: number): [number, number] {
  const k = scaleOf(zoom);
  return [(mx - x) * k + width / 2, (my - y) * k + height / 2];
}

/** The point of the map at a place of the screen. */
export function toMap({ x, y, zoom }: Camera, { width, height }: Size, px: number, py: number): [number, number] {
  const k = scaleOf(zoom);
  return [(px - width / 2) / k + x, (py - height / 2) / k + y];
}

/** The smallest disc in the middle of the screen's free area that these lie in, seen whole. */
export function fit(discs: readonly Disc[], { width, height }: Size, margin: number): Camera {
  const low = (of: "x" | "y"): number => discs.reduce((least, d) => Math.min(least, d[of] - d.r), Infinity);
  const high = (of: "x" | "y"): number => discs.reduce((most, d) => Math.max(most, d[of] + d.r), -Infinity);
  const [x0, x1, y0, y1] = [low("x"), high("x"), low("y"), high("y")];
  const [w, h] = [Math.max(width - 2 * margin, 1), Math.max(height - 2 * margin, 1)];
  return { x: (x0 + x1) / 2, y: (y0 + y1) / 2, zoom: Math.log2(Math.min(w / (x1 - x0), h / (y1 - y0)) / 256) };
}

/** Whether discs are whole in the view of a camera. */
export const isWhole = (camera: Camera, size: Size, discs: readonly Disc[]): boolean => discs.every(({ x, y, r }) => {
  const [px, py] = toScreen(camera, size, x, y);
  const wide = r * scaleOf(camera.zoom);
  return px >= wide && py >= wide && px + wide <= size.width && py + wide <= size.height;
});

/** How far a camera may go. */
export interface Limits {
  readonly least: number;
  readonly most: number;
}

/** The camera kept inside the limits, with its centre on the map. */
export function kept(camera: Camera, { least, most }: Limits): Camera {
  const inside = (v: number): number => Math.min(Math.max(v, 0), 1);
  return { x: inside(camera.x), y: inside(camera.y), zoom: Math.min(Math.max(camera.zoom, least), most) };
}

export function panned(camera: Camera, dx: number, dy: number): Camera {
  const k = scaleOf(camera.zoom);
  return { ...camera, x: camera.x - dx / k, y: camera.y - dy / k };
}

/** Another zoom, as far as it may go, with the point under (`px`, `py`) where it is. */
export function zoomed(
  camera: Camera, size: Size, px: number, py: number, to: number, { least, most }: Limits,
): Camera {
  const zoom = Math.min(Math.max(to, least), most);
  const [mx, my] = toMap(camera, size, px, py);
  const k = scaleOf(zoom);
  return { x: mx - (px - size.width / 2) / k, y: my - (py - size.height / 2) / k, zoom };
}

export interface Flight {
  /** In steps that look equal; it says how long the flight is. */
  readonly length: number;
  /** The camera at `t` from 0 to 1. */
  at(t: number): Camera;
}

/**
 * The way that goes out, across and in again so that the picture moves at one speed
 * (van Wijk and Nuij, 2003), with ρ = 1.3.
 */
export function flight(from: Camera, to: Camera, { width }: Size): Flight {
  const rho = 1.3;
  // Widths of the view in units of the map.
  const [w0, w1] = [width / scaleOf(from.zoom), width / scaleOf(to.zoom)];
  const [dx, dy] = [to.x - from.x, to.y - from.y];
  const u1 = Math.hypot(dx, dy);
  const back = (w: number): number => Math.log2(width / w / 256);
  if (u1 < 1e-5 * Math.min(w0, w1)) {
    const length = Math.log(w1 / w0) / rho;
    return {
      length: Math.abs(length),
      at: (t) => (t >= 1 ? to : { x: from.x + t * dx, y: from.y + t * dy, zoom: back(w0 * Math.exp(rho * length * t)) }),
    };
  }
  const b = (w: number, sign: number): number =>
    (w1 * w1 - w0 * w0 + sign * rho ** 4 * u1 * u1) / (2 * w * rho * rho * u1);
  // ln(√(b² + 1) − b), without its loss of digits for a large b.
  const [r0, r1] = [-Math.asinh(b(w0, 1)), -Math.asinh(b(w1, -1))];
  const length = (r1 - r0) / rho;
  return {
    length,
    at(t) {
      if (t >= 1) return to;
      const s = rho * length * t + r0;
      const part = (w0 * (Math.cosh(r0) * Math.tanh(s) - Math.sinh(r0))) / (rho * rho * u1);
      return { x: from.x + part * dx, y: from.y + part * dy, zoom: back((w0 * Math.cosh(r0)) / Math.cosh(s)) };
    },
  };
}

/** A node is drawn at most this large, at the centre of its place, in pixels. */
export const NODE_PX = 14;

/**
 * How much of what comes at zoom `at` is there: nothing up to half a zoom before it, all from
 * it on. The GPU computes the same (`draw/shaders.ts`).
 */
export const fade = (zoom: number, at: number): number => Math.min(Math.max(2 * (zoom - at) + 1, 0), 1);
