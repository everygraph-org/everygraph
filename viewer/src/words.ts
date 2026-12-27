// SPDX-License-Identifier: Apache-2.0 OR MIT
// Every sentence that the viewer shows, for any graph: no word of one field of use.

import { FORMAT } from "./format/bytes.ts";

/** A whole number with a comma before each group of three digits. */
export const written = (n: number | bigint): string => String(n).replace(/\B(?=(?:\d{3})+$)/g, ",");
const COUNT = (n: number | bigint, one: string, many: string): string => `${written(n)} ${Number(n) === 1 ? one : many}`;

/** The parts of the caption, in their order. */
export const CAPTION = {
  first: "Distance is not a measurement",
  loading: "loading",
  nodes: (n: number | bigint): string => COUNT(n, "node", "nodes"),
  edges: (n: number | bigint): string => COUNT(n, "edge", "edges"),
  merged: (k: number): string => `groups of fewer than ${COUNT(k, "node", "nodes")} are merged`,
  tooSmall: (n: number): string => `${COUNT(n, "node", "nodes")} too small to draw`,
  leftOut: (n: number): string => `${COUNT(n, "node", "nodes")} here not drawn`,
  failed: "a part of the map could not be loaded",
};

export const NO_NODES = "This graph has no nodes.";
export const SOFTWARE =
  "Drawing without graphics acceleration: a large map shows fewer links and nodes to stay responsive.";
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
