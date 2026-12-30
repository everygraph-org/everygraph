// SPDX-License-Identifier: Apache-2.0 OR MIT
// The state of a view as text: what is after the `#` of a link, and the attributes of the element
// (docs/api-sketch.md § 3.8). A thing is there by its key: `5.2` is the second region in the fifth
// one, and `n17` the node 17.

import type { Join } from "./selection.ts";
import { LINK_CHOICES, type Camera, type ColourChoice, type LinkChoice } from "./view.ts";

export interface Address {
  /** The map that the rest is of: null when the link does not say it. */
  readonly of: string | null;
  /** Null for the whole map, or for what is selected. */
  readonly view: Camera | null;
  readonly clauses: readonly { readonly key: string; readonly join: Join }[];
  readonly links: LinkChoice;
  /** Of a layer its title, or its name in the file where several have that title. */
  readonly colour: ColourChoice;
}

const JOINS: Readonly<Record<string, Join>> = { select: "or", also: "or", and: "and", not: "and not" };
const NAMES: Readonly<Record<Join, string>> = { or: "also", and: "and", "and not": "not" };
/** The names of all that an address can have. */
export const ADDRESS_NAMES = ["of", "view", ...Object.keys(JOINS), "links", "level", "layer"] as const;

/** More things than this are in no link: each is read from the map before one sees any. */
export const MOST_CLAUSES = 256;

/** So many digits that a place is right to a tenth of a pixel. */
const digitsAt = (zoom: number): number => Math.max(Math.ceil((zoom + 8) * Math.log10(2)) + 1, 3);

export function readAddress(text: string): Address {
  const all = [...new URLSearchParams(text)];
  const last = (name: string): string | undefined => all.findLast(([key]) => key === name)?.[1];
  const numbers = (last("view") ?? "").split(",").map((part) => (part.trim() === "" ? NaN : Number(part)));
  const [x, y, zoom] = numbers as [number, number, number];
  return {
    of: last("of") ?? null,
    view: numbers.length === 3 && numbers.every(Number.isFinite) ? { x, y, zoom } : null,
    clauses: all.flatMap(([name, value]) => (Object.hasOwn(JOINS, name) ? value.split(",").filter((key) => key !== "").map((key) => ({ key, join: JOINS[name]! })) : [])),
    links: LINK_CHOICES.find((choice) => choice === last("links")) ?? "automatic",
    colour: last("layer") ?? Number(last("level") ?? 1),
  };
}

/** Without what is as at the start; "" for the whole map with nothing selected. */
export function writeAddress({ of, view, clauses, links, colour }: Address): string {
  const parts: [name: string, value: string][] = [];
  for (const [i, { key, join }] of clauses.entries()) {
    const [name, before] = [i === 0 ? "select" : NAMES[join], parts.at(-1)];
    if (before?.[0] === name) before[1] += `,${key}`;
    else parts.push([name, key]);
  }
  if (view !== null) {
    const digits = digitsAt(view.zoom);
    parts.push(["view", [view.x.toFixed(digits), view.y.toFixed(digits), view.zoom.toFixed(2)].map(Number).join(",")]);
  }
  // What is the same on every map needs no map.
  if (parts.length > 0 && of !== null) parts.push(["of", of]);
  if (links !== "automatic") parts.push(["links", links]);
  if (typeof colour === "string") parts.push(["layer", encodeURIComponent(colour)]);
  else if (colour !== 1) parts.push(["level", String(colour)]);
  return parts.map((part) => part.join("=")).join("&");
}
