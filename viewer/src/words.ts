// SPDX-License-Identifier: Apache-2.0 OR MIT
// Every sentence that the viewer shows, for any graph: no word of one field of use.

import { FORMAT } from "./format/bytes.ts";

/** What a node without a name is called; a region without one has a key. */
export const nameless = ({ kind, id }: { readonly kind: "region" | "node"; readonly id: number }): string => `${kind} ${id}`;

/** A whole number with a comma before each group of three digits. */
export const written = (n: number | bigint): string => String(n).replace(/\B(?=(?:\d{3})+$)/g, ",");
/** An integer or a decimal exactly, with the digits of its scale; a binary64 value rounded, and said to be. */
export function writtenAmount(amount: number | bigint, scale = 0): string {
  const sign = amount < 0 ? "−" : "";
  if (typeof amount === "number") {
    const said = String(Number(Math.abs(amount).toPrecision(6)));
    const [whole, part] = said.split(".") as [string, string?];
    return `≈ ${sign}${said.includes("e") ? said : written(BigInt(whole)) + (part === undefined ? "" : `.${part}`)}`;
  }
  const digits = String(amount < 0n ? -amount : amount).padStart(scale + 1, "0") + "0".repeat(Math.max(-scale, 0));
  const at = digits.length - Math.max(scale, 0);
  return `${sign}${written(BigInt(digits.slice(0, at)))}${scale > 0 ? `.${digits.slice(at)}` : ""}`;
}
/** A name of at most 24 characters (docs/spec/egmap.md § 3.4). */
export function short(name: string): string {
  const letters = [...name];
  if (letters.length <= 24) return name;
  if (letters.includes(" ")) return `${letters.slice(0, 23).join("").replace(/ +$/, "")}…`;
  return `${letters.slice(0, 6).join("")}…${letters.slice(-4).join("")}`;
}

const COUNT = (n: number | bigint, one: string, many: string): string => `${written(n)} ${Number(n) === 1 ? one : many}`;

/** The part that one amount is of two, neither of them negative: whole only where nothing is missing. */
export function percent(part: number | bigint, rest: number | bigint): string {
  if (Number(rest) === 0) return "100 %";
  const share = 100 * (Number(part) / (Number(part) + Number(rest)));
  return share > 99 ? "over 99 %" : share < 1 && Number(part) > 0 ? "under 1 %" : `${Math.round(share)} %`;
}

/** The parts of the caption, in their order. */
export const CAPTION = {
  first: "Distance is not a measurement",
  loading: "loading",
  nodes: (n: number | bigint): string => COUNT(n, "node", "nodes"),
  edges: (n: number | bigint): string => COUNT(n, "edge", "edges"),
  merged: (k: number): string => `groups of fewer than ${COUNT(k, "node", "nodes")} are merged`,
  tooSmall: (n: number): string => `${COUNT(n, "node", "nodes")} too small to draw`,
  pairs: (lines: number, pairs: number): string => `${written(lines)} of ${written(pairs)} connected pair${pairs === 1 ? "" : "s"} drawn`,
  /** In the place of a part, where the whole map is too small for any line. */
  far: "zoom in to see them",
  /** What the lines have of what joins the things in view; the unit is that of the main measure. */
  share: (part: string, unit: string): string => `${part} of the ${unit} between what is shown`,
  leftOut: (amount: string): string => `${amount} left out`,
  inside: (amount: string): string => `${amount} inside closed regions`,
  dashes: (n: number): string => (n === 1 ? "1 leaf on the screen shows a dash toward its node" : `${written(n)} leaves on the screen show a dash toward their node`),
  tooMany: (degree: bigint): string => `this node has degree ${written(degree)}: more links than are shown here`,
  hidden: "links hidden",
  untilSelected: "no links drawn until you select",
  /** What is selected, and how much joins it to the rest: out of it and into it in a graph with directions. */
  leaving: (kind: string, amount: string, isOne: boolean): string => `One ${kind} selected: ${amount} ${isOne ? "leaves" : "leave"} it`,
  both: (kind: string, out: string, into: string): string => `One ${kind} selected: ${out} out of it and ${into} into it`,
  outside: (kind: string): string => `One ${kind} selected, outside the view`,
  here: (amount: string, isOne: boolean, things: number): string => `${amount} ${isOne ? "goes" : "go"} to ${COUNT(things, "thing", "things")} on the screen`,
  hereBoth: (amount: string, isOne: boolean, things: number): string => `${amount} ${isOne ? "joins" : "join"} it to ${COUNT(things, "thing", "things")} on the screen`,
  markers: (n: number, amount: string): string => `${COUNT(n, "marker", "markers")} on the border ${n === 1 ? "holds" : "hold"} ${amount} more`,
  listed: (amount: string): string => `the panel lists the other ${amount}`,
  unlisted: (amount: string): string => `${amount} not listed`,
  failed: "a part of the map could not be loaded",
};

/** The unit of a measure: a sum has the name of its column. */
export const unitOf = ({ kind, column = "" }: { readonly kind: string; readonly column?: string }): string => (kind === "sum" ? short(column) : "edges");

/** What the panel of the connections says. */
export const PANEL = {
  title: "Connections",
  choice: "Links on the map",
  choices: { automatic: "Automatic", selection: "Of the selection", none: "None" },
  loading: "Loading…",
  overview: "Overview · nothing selected",
  top: (regions: number, nodes: number): string =>
    [...(regions > 0 ? [COUNT(regions, "region", "regions")] : []), ...(nodes > 0 ? [COUNT(nodes, "node", "nodes")] : [])].join(" and "),
  holding: "Inside or between",
  inside: "Inside the regions",
  between: "Between them",
  linked: "Links",
  coupled: "Most tightly coupled",
  both: (a: string, b: string): string => `${a} and ${b}`,
  expected: (times: number): string => `${times < 0.01 ? "under 0.01" : times.toPrecision(2)}× expected`,
  ranked: (n: number, pairs: number): string =>
    `By the amount over the one expected at random, among the heavier half of the pairs. Showing ${written(n)} of ${COUNT(pairs, "pair", "pairs")}.`,
  region: (nodes: number | undefined): string => (nodes === undefined ? "Region" : `Region · ${COUNT(nodes, "node", "nodes")}`),
  node: "Node",
  outside: "To and from the others",
  all: "All together",
  out: "Out",
  in: "In",
  degree: "Degree",
  strongest: "Strongest connections",
  nothing: "Nothing is joined to it",
  /** The unit is that of the main measure, or where a part of that says nothing, the links. */
  shown: (n: number, all: number, part: string, unit: string): string => `Showing ${written(n)} of ${written(all)} · ${part} of the ${unit}`,
  unlisted: (amount: string): string => `${amount} more are not listed: they lead to single nodes, or are too many to read here`,
  more: (n: number): string => `Show ${n} more`,
  clear: "Clear the selection",
};

export const NO_NODES = "This graph has no nodes.";
export const SOFTWARE = "Drawing without graphics acceleration: the picture is coarser while it moves.";
export const NO_WEBGL =
  "This map needs WebGL 2, and this browser cannot create it here. Graphics acceleration may be turned off, or the " +
  "browser runs without a display. Turn acceleration on in the browser settings, or open the map in another browser.";
export const CHOOSE = "Choose the map file";

/** What stands in the place of a map: what happened, and what to do. */
export interface Notice {
  readonly title: string;
  readonly text: string;
}

export const FOLDER: Notice = {
  title: "This page was opened from a folder",
  text: "A browser does not let it read the map beside it. Choose the map file.",
};
export const NO_MAP: Notice = { title: "No map is open", text: "This page draws a map file of Everygraph." };
export const OPENING: Notice = { title: "", text: "Loading the map…" };
export const NOT_A_MAP = (name: string): Notice => ({
  title: "This file is not a map", text: `${name} is not a map file of Everygraph. The name of such a file ends in .egmap.`,
});
export const CUT_SHORT = (name: string): Notice => ({
  title: "This file is not a complete map",
  text: `${name} ends before the map does: the copy or the upload was probably cut short. Copy it again.`,
});
export const DAMAGED = (name: string, why: string): Notice => ({
  title: "This map is damaged",
  text: `${name} is a map file, and a part of it cannot be right (${why}). Copy it again, or build the map again.`,
});
export const OTHER_FORMAT = (found: string): Notice => ({
  title: "This map needs another viewer",
  text: `Another version of Everygraph wrote it: the map has format ${found}, and this page reads ${FORMAT}. Open it ` +
    "with the viewer.html that came with it, or build the map again.",
});
export const NO_RANGES: Notice = {
  title: "The server sent the whole file",
  text: "This map is read in small pieces, and this server does not allow that (range requests).",
};
export const UNREACHABLE = (why: string): Notice => ({
  title: "The map could not be loaded", text: `The server did not give it: ${why}.`,
});
export const SILENT = (seconds: number): Notice => ({
  title: "The map could not be loaded",
  text: `The server did not send it within ${seconds} seconds. Load the page again, or try later.`,
});
export const NO_LINK = (link: string): Notice => ({
  title: "This link does not lead to a map", text: `A browser cannot open “${link}”. Check the link.`,
});
export const FAILED = (why: string): Notice => ({
  title: "Something in this page failed", text: `What failed: ${why}. The file may be fine. Load the page again.`,
});
