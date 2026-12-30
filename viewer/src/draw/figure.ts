// SPDX-License-Identifier: Apache-2.0 OR MIT
// The picture of a scene as the elements of an SVG, for paper: the same discs, lines, rings and
// labels as on the screen, by the arithmetic of shaders.ts. Each is an element that can be edited.

import { DASH, DASHED, HATCHED, MARKS, NO_VALUE, type Discs, type Lines, type Rings, type Scene } from "../scene/scene.ts";
import { fade, NODE_PX, scaleOf, toScreen, zoomIn, type Size } from "../view/view.ts";
import type { LabelPlace, LabelStyle, Plate } from "./labels.ts";
import type { Frame, Rgb } from "./renderer.ts";

/** No line is paler than this part of the ink: a thin one may not print (design/system/SPEC.md). At rest the palest on a screen has a tenth less, and one that is lit the same. */
const LEAST_INK = 0.35;
const MORE_INK = 0.1;

/** As text of XML, which cannot have every character: not U+FFFE, U+FFFF or most of those that control. */
export const escaped = (text: string): string =>
  text.replace(/[^\t\n\r\x20-\ud7ff\ue000-\ufffd\u{10000}-\u{10ffff}]/gu, "\ufffd").replace(/[&<>"]/g, (char) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[char]!);
/** Hundredths of a pixel, and no 0.30000000000000004. */
export const px = (value: number): string => String(Math.round(value * 100) / 100);
export const cssOf = (colour: Rgb): string => `#${colour.map((part) => Math.round(255 * part).toString(16).padStart(2, "0")).join("")}`;
const within = (value: number, least = 0, most = 1): number => Math.min(Math.max(value, least), most);
const mix = (a: number, b: number, part: number): number => a + (b - a) * part;
type Point = readonly [x: number, y: number];
const between = (a: Point, b: Point, part: number): Point => [mix(a[0], b[0], part), mix(a[1], b[1], part)];

/** An element with its attributes; one that is 1 of itself says no opacity. */
export function element(name: string, attributes: { readonly [name: string]: string | number | undefined }, inside = ""): string {
  const said = Object.entries(attributes).flatMap(([key, value]) =>
    (value === undefined || (key.endsWith("opacity") && Number(value) >= 0.995) ? [] : [` ${key}="${typeof value === "number" ? px(value) : value}"`]));
  return `<${name}${said.join("")}${inside === "" ? "/>" : `>${inside}</${name}>`}`;
}
/** A line of text by the middle of its base line. It has this width also where its font is another one. */
export function textAt(text: string, x: number, y: number, width: number, font: string, look: { readonly [name: string]: string | number }): string {
  const [, weight, size, family] = /^(?:(\d+) )?([\d.]+)px (.*)$/.exec(font)!;
  return element("text", {
    x, y, "text-anchor": "middle", textLength: width, lengthAdjust: "spacingAndGlyphs", "font-family": escaped(family!), "font-size": size, "font-weight": weight, ...look,
    // Of several spaces an SVG shows one.
  }, escaped(text).replaceAll("  ", " \u00a0"));
}

/** The elements of a scene at rest in a frame, whose colours are those of the paper. */
export function figureOf(scene: Scene, frame: Frame, labels: readonly LabelPlace[], plates: readonly Plate[], style: LabelStyle): string {
  const { size, rings, lit } = frame;
  const all = { x: 0, y: 0, ...size };
  const patterns = new Set<string>();
  const discs = regionsOf(scene.regions, frame, patterns);
  const parts: string[] = [];
  let ink = "";
  for (const [i, { discs: [from, to], lines }] of scene.layers.entries()) {
    const over = discs.slice(from, to).map(({ cut }) => cut).join("");
    if (ink !== "" && over !== "") {
      // What lies under a disc is seen through it in part.
      parts.push(element("mask", { id: `under${i}`, maskUnits: "userSpaceOnUse", ...all }, element("rect", { ...all, fill: "#fff" }) + over));
      ink = element("g", { mask: `url(#under${i})` }, ink);
    }
    ink += linesOf(scene.lines, lines, frame, (ink) => (lit === null ? ink + MORE_INK : 0));
  }
  const defs = [...patterns].map((colour) => element("pattern", { id: `hatch${colour.slice(1)}`, width: 6, height: 6, patternUnits: "userSpaceOnUse" },
    element("path", { d: "M-1 1L1 -1M0 6L6 0M5 7L7 5", stroke: colour, "stroke-width": 1 }))).join("");
  return [
    defs + parts.join("") === "" ? "" : element("defs", {}, defs + parts.join("")),
    group("regions", discs.map(({ seen }) => seen).join("")), group("lines", ink), group("selected-lines", lit === null ? "" : linesOf(lit, [0, lit.list.length], frame, (ink) => ink)),
    group("loops", ringsOf(rings, frame, true)), group("nodes", nodesOf(scene.nodes, frame)), group("rings", ringsOf(rings, frame, false)),
    group("labels", labels.map((label) => labelOf(label, style)).join("")), group("amounts", plates.map((plate) => plateOf(plate, style)).join("")),
  ].join("");
}
const group = (name: string, inside: string): string => (inside === "" ? "" : element("g", { class: name }, inside));

/** Whether a disc has a part in the view. */
const isIn = ([x, y]: Point, r: number, { width, height }: Size): boolean => Math.hypot(Math.max(-x, x - width, 0), Math.max(-y, y - height, 0)) <= r;

/** The colour of an entity by its look: a deeper one is nearer to the paper. */
function colourOf(look: Uint8Array, i: number, { colours: { regions, canvas, deepen }, level }: Frame): string {
  const part = level === null ? 0 : Math.min(0.26, deepen * Math.max(look[4 * i + 2]! - level, 0));
  return cssOf(regions[look[4 * i]!]!.map((value, at) => mix(value, canvas[at]!, part)) as unknown as Rgb);
}

/** For each disc, what is seen of it, and what it takes away of the ink below it. */
function regionsOf(discs: Discs, frame: Frame, patterns: Set<string>): { readonly seen: string; readonly cut: string }[] {
  const { camera, size, tint } = frame;
  const { place, zooms, look } = discs;
  const [k, zoom] = [scaleOf(camera.zoom), zoomIn(camera)];
  const half: Point = [size.width / 2, size.height / 2];
  return Array.from({ length: discs.count }, (_, i) => {
    const there = fade(zoom, zooms[4 * i]!) * (1 - fade(zoom, zooms[4 * i + 2]!));
    const at = toScreen(camera, size, place[3 * i]!, place[3 * i + 1]!);
    const r = place[3 * i + 2]! * k;
    if (there < 0.02 || !isIn(at, r + 2, size)) return { seen: "", cut: "" };
    const [form, outline] = [look[4 * i + 1]!, look[4 * i + 3]!];
    const open = fade(zoom, zooms[4 * i + 1]!);
    const rest = within((4 * (Math.hypot(Math.abs(at[0] - half[0]) + half[0], Math.abs(at[1] - half[1]) + half[1]) - r)) / Math.hypot(...half));
    const width = mix(1, [2, 1.5, mix(1.5, 1, open), 1][outline]!, within(r - 8));
    const colour = colourOf(look, i, frame);
    const circle = { cx: at[0], cy: at[1], r };
    const filled = look[4 * i] === NO_VALUE ? 0 : mix(tint, 0.05, open) * rest;
    const hatch = (form & HATCHED) !== 0 ? 0.6 * (1 - open) * rest : 0;
    if (hatch > 0) patterns.add(colour);
    // A small dashed circle is whole and paler.
    const isDashed = (form & DASHED) !== 0;
    const ring = { ...circle, fill: "none", "stroke-width": width, ...(isDashed && r > 8.5 ? { "stroke-dasharray": dashesOf(r) } : {}) };
    return {
      seen: element("g", { opacity: there }, [
        ...(filled > 0 ? [element("circle", { ...circle, fill: colour, "fill-opacity": filled })] : []),
        ...(hatch > 0 ? [element("circle", { ...circle, fill: `url(#hatch${colour.slice(1)})`, "fill-opacity": hatch })] : []),
        element("circle", { ...ring, stroke: colour, "stroke-opacity": isDashed && r <= 8.5 ? 4 / 7 : 1 }),
      ].join("")),
      cut: element("circle", { ...ring, fill: "#000", "fill-opacity": 0.75 * rest * there, stroke: "#000", "stroke-opacity": there }),
    };
  });
}

/** 4 px of ink and 3 px without, a whole number of times around. */
function dashesOf(r: number): string {
  const around = 2 * Math.PI * r;
  return `4 ${px(around / Math.max(Math.round(around / 7), 1) - 4)}`;
}

function nodesOf(discs: Discs, frame: Frame): string {
  const { camera, size, colours: { canvas } } = frame;
  const { place, zooms, look } = discs;
  const paper = cssOf(canvas);
  return Array.from({ length: discs.count }, (_, i) => {
    const opacity = fade(zoomIn(camera), zooms[4 * i]!);
    const [cx, cy] = toScreen(camera, size, place[3 * i]!, place[3 * i + 1]!);
    const r = Math.min(place[3 * i + 2]! * scaleOf(camera.zoom), NODE_PX);
    if (opacity < 0.02 || !isIn([cx, cy], r + 1, size)) return "";
    const colour = colourOf(look, i, frame);
    const border = 1.25 * within(r - 2.7);
    if (look[4 * i] === NO_VALUE) return element("circle", { cx, cy, r: Math.max(r - border / 2 - 0.625, 0.4), fill: paper, stroke: colour, "stroke-width": 1.25, opacity });
    return element("circle", { cx, cy, r, fill: colour, ...(border > 0 ? { stroke: paper, "stroke-width": border } : {}), opacity });
  }).join("");
}

/** A part of the lines of a list, each from edge to edge, with its marks. */
function linesOf({ list, form, look }: Lines, [from, to]: readonly [number, number], { camera, size }: Frame, inkOf: (ink: number) => number): string {
  const [k, zoom] = [scaleOf(camera.zoom), zoomIn(camera)];
  const [ink, marks]: [string[], string[]] = [[], []];
  for (let i = from; i < to; i++) {
    const { ends, bow, width, first, last } = list[i]!;
    const opacity = fade(zoom, first) * (1 - fade(zoom, last));
    if (opacity < 0.02) continue;
    const [a, b] = ends.map((end): EndAt => ({ at: toScreen(camera, size, end.x, end.y), r: end.isNode ? Math.min(end.r * k, NODE_PX) : end.r * k, isNode: end.isNode })) as unknown as [EndAt, EndAt];
    if (![a, b].every(({ at, r, isNode }) => isIn(at, isNode ? 0 : r, size))) continue;
    const isDash = look[4 * i + 2]! >= DASH;
    const curve = curveOf(a, b, bow, isDash);
    if (curve === null) continue;
    const said = within(inkOf(form[3 * i + 2]!), LEAST_INK);
    const { at, along } = curve;
    const [start, middle, end] = [at(0), curve.middle, at(1)];
    ink.push(element("path", { d: `M${start.map(px).join(" ")}Q${[...middle, ...end].map(px).join(" ")}`, "stroke-width": width, "stroke-opacity": said * opacity }));
    for (const [t, mark] of [[0, look[4 * i + 2]! % DASH], [1, look[4 * i + 3]!]] as const) {
      const [[x, y], way] = [at(t), along(t)];
      const s = 4.5 + 0.9 * width;
      if (mark === MARKS.dot) marks.push(element("circle", { cx: x, cy: y, r: Math.min(1.1 + 0.42 * width, 4), "fill-opacity": Math.min(1.15 * said, 1) * opacity }));
      if (mark !== MARKS.head || Math.hypot(end[0] - start[0], end[1] - start[1]) < 4 * s) continue;
      const long = Math.hypot(...way) * (t === 0 ? -1 : 1);
      const ahead: Point = [way[0] / long, way[1] / long];
      const corner = (forward: number, aside: number): string => [x + ahead[0] * forward - ahead[1] * aside, y + ahead[1] * forward + ahead[0] * aside].map(px).join(" ");
      marks.push(element("path", { d: `M${corner(1, 0)}L${corner(-1.7 * s, 0.75 * s)}L${corner(-1.7 * s, -0.75 * s)}Z`, "fill-opacity": Math.min(1.3 * said, 1) * opacity }));
    }
  }
  return (ink.length === 0 ? "" : element("g", { fill: "none", stroke: "#000" }, ink.join(""))) + marks.join("");
}

interface EndAt { readonly at: Point; readonly r: number; readonly isNode: boolean }
const DASH_PX = 6;

/** The curve of a line between the edges of its ends, as another curve of the same kind; null where they touch. */
function curveOf(a: EndAt, b: EndAt, bow: number, isDash: boolean): { readonly middle: Point; readonly at: (t: number) => Point; readonly along: (t: number) => Point } | null {
  const [p0, p2] = [a.at, b.at];
  const way: Point = [p2[0] - p0[0], p2[1] - p0[1]];
  const p1: Point = [(p0[0] + p2[0]) / 2 - 2 * bow * way[1], (p0[1] + p2[1]) / 2 + 2 * bow * way[0]];
  const at = (t: number): Point => between(between(p0, p1, t), between(p1, p2, t), t);
  const along = (t: number): Point => [2 * mix(p1[0] - p0[0], p2[0] - p1[0], t), 2 * mix(p1[1] - p0[1], p2[1] - p1[1], t)];
  /** Where it leaves a disc around an end (Newton). */
  const leaves = ([cx, cy]: Point, r: number, t: number): number => {
    for (let i = 0; i < 6; i++) {
      const [[x, y], [dx, dy]] = [at(t), along(t)];
      const slope = 2 * ((x - cx) * dx + (y - cy) * dy);
      if (Math.abs(slope) < 1e-6) break;
      t = within(t - ((x - cx) ** 2 + (y - cy) ** 2 - r * r) / slope);
    }
    return t;
  };
  const far = Math.max(Math.hypot(...way), 1e-3);
  const from = leaves(p0, a.r, Math.min(a.r / far, 0.5));
  let to = leaves(p2, b.r, 1 - Math.min(b.r / far, 0.5));
  if (to <= from) return null;
  if (isDash) to = Math.min(to, from + DASH_PX / Math.max(Math.hypot(...along(from)), 1e-3));
  return { middle: between(between(p0, p1, from), between(p1, p2, from), to), at: (t) => at(mix(from, to, t)), along: (t) => along(mix(from, to, t)) };
}

/** The rings, or with `areLoops` the loops, over which their nodes lie. */
function ringsOf({ count, place, form }: Rings, { camera, size }: Frame, areLoops: boolean): string {
  return Array.from({ length: count }, (_, i) => {
    const [isNode, isDashed, first, aside] = form.subarray(4 * i, 4 * i + 4) as unknown as [number, number, number, number];
    const opacity = fade(zoomIn(camera), first);
    if (aside < 0 !== areLoops || opacity < 0.02) return "";
    const [x, y] = toScreen(camera, size, place[3 * i]!, place[3 * i + 1]!);
    const own = place[3 * i + 2]! * scaleOf(camera.zoom);
    const node = Math.min(own, NODE_PX);
    const [cx, cy, r] = areLoops ? [x + 0.9 * node, y - 0.9 * node, 0.85 * node] : [x, y, (isNode > 0 ? node + (aside > 0 ? 0 : 2) : own) + aside];
    if (!isIn([cx, cy], r + 2, size)) return "";
    return element("circle", {
      cx, cy, r, fill: "none", stroke: "#000", "stroke-width": aside > 0 ? 2 : 1, "stroke-opacity": (aside > 0 ? 1 : 0.55) * opacity,
      ...(isDashed > 0 && r > 8 ? { "stroke-dasharray": dashesOf(r) } : {}),
    });
  }).join("");
}

function labelOf({ label, stand, left, top, width, height, part, lines }: LabelPlace, { canvas, ink, soft }: LabelStyle): string {
  const box = stand === "below" ? "" : element("rect", {
    x: left - 2, y: top - 2, width: width + 4, height: height + 4, rx: 3, fill: canvas, "fill-opacity": label.kind === "node" || stand === "outline" ? 1 : 0.8,
  });
  const texts = (fillOf: (isSoft: boolean) => string): string => lines.map(({ text, font, isSoft, x, y, width }) => textAt(text, x, y, width, font, { fill: fillOf(isSoft) })).join("");
  // Not `paint-order`, which not every program that edits a drawing knows.
  const around = element("g", { "aria-hidden": "true", stroke: canvas, "stroke-width": 3, "stroke-linejoin": "round" }, texts(() => canvas));
  return element("g", { opacity: part }, box + around + texts((isSoft) => (isSoft ? soft : ink)));
}

const plateOf = ({ left, top, width, height, text }: Plate, { name, ink, canvas }: LabelStyle): string =>
  element("rect", { x: left, y: top, width, height, rx: height / 2, fill: ink }) + textAt(text, left + width / 2, top + 15.3, width - 14, name, { fill: canvas });
