// SPDX-License-Identifier: Apache-2.0 OR MIT
// The view as a figure for paper: an SVG with its title, key, scale and caption, or a picture of it.

import type { MapHandle } from "../core/map.ts";
import { oneOf } from "../view/selection.ts";
import { scaleOf } from "../view/view.ts";
import { BAR, FIGURE, isolated, linkCount, NODES, NOTICE } from "../words.ts";
import { captionOf, JOIN, weakIn } from "./caption.ts";
import { keySection, layerOf } from "./key.ts";
import { button, make, whenKnown, whenRead } from "./parts.ts";

/** The rules of the fonts, with their files in them. */
export type Faces = () => Promise<string>;
type Said = Parameters<MapHandle["figure"]>[0];
type Item = Said["rows"][number][number];

/** Pixels of the picture for one of the page: sharp in print at half its size. */
const PNG_RATIO = 2;
/** The larger circle of the scale is at most so wide, and the other one has a quarter of its nodes or less. */
const LARGE_PX = 22;
/** The areas of circles beside each other are as their nodes; those of a file made another way are not, and get no scale. */
const SAME = 1.01;

/** The largest of 1, 2, 5, 10, 20 ... that is not above a number; 0 below 1. */
export function round(most: number): number {
  if (most < 1) return 0;
  const ten = 10 ** Math.floor(Math.log10(most));
  return ([5, 2].find((step) => step * ten <= most) ?? 1) * ten;
}

/** Two circles with their numbers of nodes, by the pixels of area that one node has here. */
export function circlesOf(areaOfOne: number): { readonly nodes: number; readonly r: number }[] {
  const large = round(LARGE_PX ** 2 / areaOfOne);
  return [large, round(large / 4)].filter((nodes) => nodes > 0).map((nodes) => ({ nodes, r: Math.sqrt(nodes * areaOfOne) }));
}

/** The scale of the groups that one is among: circles in different ones have different scales. */
function scaleItems(map: MapHandle): readonly Item[] | undefined {
  const { way } = map;
  const inner = way && map.thing(way.at(-1)?.name ?? { kind: "region", id: 0 });
  // Of one that is not split, those beside it.
  const id = inner && (inner.inside.count > 0 ? inner.name.id : inner.path.at(-2) ?? 0);
  const around = id === undefined ? undefined : map.thing({ kind: "region", id });
  if (id === undefined || around === undefined) return undefined;
  const called = id === 0 ? null : map.called({ kind: "region", id });
  const beside = Array.from({ length: Math.min(around.inside.count, 3) }, (_, i) => map.thing({ kind: "region", id: around.inside.first + i }));
  const areas = beside.map((one) => one && one.at.r ** 2 / (one.to - one.from));
  if (called === undefined || !areas.every((area) => area !== undefined)) return undefined;
  if (areas.length === 0 || Math.max(...areas) > SAME * Math.min(...areas)) return [];
  const circles = circlesOf(areas[0]! * scaleOf(map.state.camera.zoom) ** 2);
  return circles.length === 0 ? [] : [{ text: FIGURE.scale(called) }, ...circles.map(({ nodes, r }) => ({ text: NODES(nodes), r }))];
}

/** What stands around the picture; undefined while a part of it is not known, a label still comes or goes, or the view changed since its last picture. */
function saidOf(map: MapHandle): Said | undefined {
  const { shown: { isSettled, isDrawn, labels }, state: { camera, goal, selection, colour }, source: { about } } = map;
  const { nodes, edges, metadata: { name, attribution } } = about;
  const isStill = camera.x === goal.x && camera.y === goal.y && camera.zoom === goal.zoom;
  if (!isSettled || !isDrawn || !isStill || weakIn(map) === undefined || labels.some(({ part }) => part < 1) || (oneOf(selection) !== null && map.called(oneOf(selection)!) === undefined)) return undefined;
  const scale = scaleItems(map);
  const isKeyed = typeof colour === "string";
  if (scale === undefined || (isKeyed && (map.key() === undefined || (selection.length > 0 && map.key("selection") === undefined)))) return undefined;
  const { title, keys = [], shown = "" } = keySection(map);
  return {
    title: isolated(name) || BAR.noName, counts: BAR.counts(nodes, linkCount(edges)),
    rows: [
      ...(isKeyed ? [[
        { text: FIGURE.key(title, layerOf(map)?.unit, selection.length > 0) },
        ...keys.map(({ hue, name, amount, small }) => ({ hue, text: amount === "" ? name : `${name}: ${amount} (${small})` })), { text: shown },
      ]] : []),
      ...(scale.length > 0 ? [scale] : []),
    ],
    caption: [...captionOf(map, true), ...(attribution === "" ? [] : [isolated(attribution)])].join(JOIN),
  };
}

async function pngOf({ svg, width, height }: ReturnType<MapHandle["figure"]>): Promise<Blob> {
  const from = URL.createObjectURL(new Blob([svg], { type: "image/svg+xml" }));
  try {
    const image = new Image();
    image.src = from;
    await image.decode();
    const canvas = Object.assign(document.createElement("canvas"), { width: Math.ceil(PNG_RATIO * width), height: Math.ceil(PNG_RATIO * height) });
    canvas.getContext("2d")!.drawImage(image, 0, 0, canvas.width, canvas.height);
    return await new Promise((resolve, reject) => canvas.toBlob((png) => (png === null ? reject(new Error("the browser made no picture")) : resolve(png))));
  } finally {
    URL.revokeObjectURL(from);
  }
}

async function save(map: MapHandle, kind: "png" | "svg", faces: Faces): Promise<void> {
  const file = FIGURE.file(map.source.about.metadata.name, kind);
  // The view can move while the fonts are read: the picture and what is said of it are made in one go after that.
  const reading = (async () => {
    const rules = kind === "png" ? await faces() : "";
    return whenKnown(map, () => {
      try {
        const said = saidOf(map);
        return said && map.figure(said, rules);
      } catch (error) {
        // Not to the map, which calls this for each picture.
        return { error };
      }
    });
  })();
  await whenRead(map, "move", reading, async (sheet) => {
    try {
      if ("error" in sheet) throw sheet.error;
      const url = URL.createObjectURL(kind === "png" ? await pngOf(sheet) : new Blob([sheet.svg], { type: "image/svg+xml" }));
      Object.assign(document.createElement("a"), { href: url, download: file }).click();
      // The browser reads it after the click.
      setTimeout(() => URL.revokeObjectURL(url), 60_000);
    } catch (e) {
      console.error(e);
      map.set({ notice: NOTICE.noFigure }, "move");
    }
  });
}

/** The button with its two choices; `end` stops it. */
export function saveMenu(map: MapHandle, faces: Faces): { readonly menu: HTMLElement; readonly end: () => void } {
  const menu = make("details", "save");
  const summary = Object.assign(make("summary", "", FIGURE.save), { title: FIGURE.about });
  const close = (): void => {
    if (menu.contains((menu.getRootNode() as ShadowRoot).activeElement)) summary.focus();
    menu.open = false;
  };
  const choices = (["png", "svg"] as const).map((kind) => button("", FIGURE.kinds[kind], () => {
    close();
    void save(map, kind, faces);
  }));
  menu.append(summary, make("div", "", "", ...choices));
  menu.addEventListener("keydown", (event) => {
    if (event.key !== "Escape" || !menu.open) return;
    close();
    event.preventDefault();
  });
  // A press anywhere else closes it.
  const outside = (event: Event): void => {
    if (!event.composedPath().includes(menu)) menu.open = false;
  };
  document.addEventListener("pointerdown", outside);
  return { menu, end: () => document.removeEventListener("pointerdown", outside) };
}
