// SPDX-License-Identifier: Apache-2.0 OR MIT
// Every sentence that the viewer shows, for any graph: no word of one field of use.

import { FORMAT } from "./format/bytes.ts";

/** What the reader calls a circle or a node. The format calls each circle a region; the reader finds "group". */
export interface Called {
  /** `small` stands for many small groups, `ungrouped` for the nodes that a grouping gives no group. */
  readonly kind: "node" | "group" | "small" | "ungrouped";
  /** Of a node, its id in the graph. */
  readonly id: number;
  /** The name that a user gave it, or that of its main node; null when it has none. */
  readonly name: string | null;
  /** Whether the name is its own, and not that of its main node. */
  readonly isGiven: boolean;
  /** How many small groups it stands for. */
  readonly groups: number;
  readonly nodes: number;
}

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

type Amount = number | bigint;
const COUNT = (n: number | bigint, one: string, many: string): string => `${written(n)} ${Number(n) === 1 ? one : many}`;

/** Many small groups that one circle stands for. */
export const SMALL = (n: number): string => COUNT(n, "small group", "small groups");
/** What a circle says above the number of its nodes, the first that has room; and one whose name says nothing, in its place. */
export const SMALL_FORMS = (n: number): string[] => [SMALL(n), COUNT(n, "group", "groups")];
export const LINKS = (n: number | bigint): string => COUNT(n, "link", "links");
export const NODES = (n: number | bigint): string => COUNT(n, "node", "nodes");
/** What stands for it in a list, at the border and on the way to it. */
export function nameOf({ kind, id, name, groups, nodes }: Called): string {
  if (name !== null) return name;
  return kind === "node" ? `node ${id}` : kind === "small" ? SMALL(groups) : kind === "ungrouped" ? "Nodes in no group" : `Group of ${NODES(nodes)}`;
}
/** Whether a name is a number or a hash, which alone reads as a node or as an amount. */
const isIdentifier = (name: string): boolean => /^\d+$|^(0x)?[0-9a-f]{16,}$/i.test(name);
/** What it is called where nothing beside it says that it is a group; a name of at most 24 characters if `isShort`. */
export function titleOf(called: Called, isShort = false): string {
  const { kind, name, isGiven } = called;
  const shown = name !== null && isShort ? short(name) : nameOf(called);
  return kind === "group" && name !== null && isIdentifier(name) ? `Group ${isGiven ? "" : "of "}${shown}` : shown;
}
/** The same inside a sentence. */
export function said(called: Called): string {
  const { kind, name, isGiven, nodes } = called;
  if (name === null) return kind === "group" ? `a group of ${NODES(nodes)}` : kind === "ungrouped" ? "the nodes in no group" : nameOf(called);
  return kind !== "group" ? name : isGiven ? `the group ${name}` : `the group of ${name}`;
}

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
  nodes: NODES,
  links: LINKS,
  merged: (k: number): string => `groups of fewer than ${NODES(k)} are merged`,
  tooSmall: (n: number): string => `${NODES(n)} too small to draw`,
  pairs: (lines: number, pairs: number): string => `${written(lines)} of ${written(pairs)} connected pair${pairs === 1 ? "" : "s"} drawn`,
  /** In the place of a part, where the whole map is too small for any line. */
  far: "zoom in to see them",
  /** What the lines have of what joins the things in view; the unit is that of the main measure. */
  share: (part: string, unit: string): string => `${part} of the ${unit} between what is shown`,
  leftOut: (amount: string): string => `${amount} left out`,
  inside: (amount: string): string => `${amount} inside closed groups`,
  dashes: (n: number): string => (n === 1 ? "1 leaf on the screen shows a dash toward its node" : `${written(n)} leaves on the screen show a dash toward their node`),
  tooMany: (degree: bigint): string => `this node has degree ${written(degree)}: more links than are shown here`,
  hidden: "links hidden",
  untilSelected: "no links drawn until you select",
  /** What is selected, and how much joins it to the rest: out of it and into it in a graph with directions. */
  selected: (called: Pick<Called, "kind" | "groups">): string => `One ${called.kind === "small" ? `circle of ${SMALL(called.groups)}` : called.kind === "ungrouped" ? "circle of nodes in no group" : called.kind} selected`,
  leaving: (amount: string, isOne: boolean): string => `: ${amount} ${isOne ? "leaves" : "leave"} it`,
  both: (out: string, into: string): string => `: ${out} out of it and ${into} into it`,
  outside: ", outside the view",
  here: (amount: string, isOne: boolean, things: number): string => `${amount} ${isOne ? "goes" : "go"} to ${COUNT(things, "thing", "things")} on the screen`,
  hereBoth: (amount: string, isOne: boolean, things: number): string => `${amount} ${isOne ? "joins" : "join"} it to ${COUNT(things, "thing", "things")} on the screen`,
  markers: (n: number, amount: string): string => `${COUNT(n, "marker", "markers")} on the border ${n === 1 ? "holds" : "hold"} ${amount} more`,
  listed: (amount: string): string => `the panel lists the other ${amount}`,
  unlisted: (amount: string): string => `${amount} not listed`,
  failed: "a part of the map could not be loaded",
};

/** The unit of a measure: a sum has the name of its column. */
export const unitOf = ({ kind, column = "" }: { readonly kind: string; readonly column?: string }): string => (kind === "sum" ? short(column) : "links");

/** Of an amount of the main measure: a sum is that of a column, and anything else is links. */
const BY = (column: string | null): string => (column === null ? "" : `, by ${short(column)}`);
export const capital = (text: string): string => text.charAt(0).toUpperCase() + text.slice(1);

/** What the bar above the map says. */
export const BAR = {
  noName: "Map without a name",
  counts: (nodes: number, links: bigint): string => `${NODES(nodes)} · ${LINKS(links)}`,
  way: "Where you are",
  whole: "Whole map",
  /** In the place of the steps for which there is no room. */
  between: "…",
  links: "Links on the map",
  choices: { automatic: "Links: automatic", selection: "Links: selection", none: "Links: none" },
};

/** What the panel says. */
export const PANEL = {
  title: "Panel",
  about: "About what you look at",
  loading: "Loading…",
  clear: "Clear the selection",
  more: (n: number): string => `Show ${n} more`,

  overview: "At a glance",
  groups: (n: number): string => (n === 0 ? "No groups" : COUNT(n, "group", "groups")),
  largest: "Largest groups",
  nodes: "nodes",
  /** Also how many the one circle has that no row is for. */
  listed: (n: number, all: number, small: number): string =>
    `Showing ${written(n)} of ${written(all)}${small === 0 ? "" : `, and ${COUNT(small, "small one", "small ones")} drawn together`}. Click one to go there.`,
  holding: "Do the groups hold together?",
  inside: (isAll: boolean): string => (isAll ? "Inside the groups" : "Inside the groups drawn one by one"),
  small: "In the circle of small groups",
  ungrouped: "Among the nodes in no group",
  between: (isAll: boolean): string => (isAll ? "Between them" : "Between what is drawn"),
  coupled: "Closest pairs for their size",
  both: (a: Called | undefined, b: Called | undefined): string => {
    if (a?.kind === "group" && b?.kind === "group" && a.name === null && b.name === null) return `Groups of ${written(a.nodes)} and ${NODES(b.nodes)}`;
    return [a, b].map((one) => (one === undefined ? "…" : nameOf(one))).join(" and ");
  },
  ranked: (n: number, pairs: number): string =>
    `Showing ${written(n)} of ${COUNT(pairs, "joined pair", "joined pairs")}, the closest first: how much joins the two beside all that joins each of them, among the half of the pairs with the most.`,

  /** What is above the name of what is selected. */
  kind: ({ kind, name, isGiven }: Called): string =>
    (kind === "node" ? "Node" : kind === "group" ? (name === null || isGiven || isIdentifier(name) ? "Group" : "Group of") : "Drawn as one circle"),
  main: "Main nodes",
  /** The unit of a degree, in which a loop counts twice. */
  neighbours: (hasLoops: boolean): string => (hasLoops ? "degree" : "neighbours"),
  outside: "Links to the outside",
  own: "Its links",
  all: "All together",
  out: "Out",
  in: "In",
  degree: "Degree",
  strongest: "Joined most to",
  /** Beside a name in a list of things of two kinds. */
  tag: (isNode: boolean): string => (isNode ? "node" : "group"),
  /** The unit is that of the main measure, or where a part of that says nothing, the links. */
  shown: (n: number, all: number, part: string, unit: string): string => `Showing ${written(n)} of ${written(all)} · ${part} of the ${unit}`,
  unlisted: (amount: string): string => `${amount} more are not listed: they lead to single nodes, or are too many to read here`,
};

/** What a whole graph is, as far as a sentence needs it. */
export interface WholeSaid {
  readonly nodes: number;
  /** All groups, those that one circle stands for among them. */
  readonly groups: number;
  readonly small: number;
  /** Whether one group has every node. */
  readonly isOne: boolean;
  /** How much of the links is inside the groups that are drawn one by one, and how much is not; null when the file says nothing of them. */
  readonly links: { readonly inside: Amount; readonly rest: Amount } | null;
  /** The column of a measure that is a sum. */
  readonly column: string | null;
}

/** The first sentence of the panel. It says the number, and not what it means. */
export function ofWhole({ nodes, groups, small, isOne, links, column }: WholeSaid): string {
  if (nodes === 0) return NO_NODES;
  if (links === null) return "A summary: it has the groups, and no single node or link.";
  const [inside, rest] = [Number(links.inside), Number(links.rest)];
  if (groups === 0) return "This graph has nodes, and none of them is in a group.";
  if (isOne) return `All its nodes are in one group.${inside === 0 ? " It has no links." : ""}`;
  if (inside + rest === 0) return "It has no links, so nothing joins the groups.";
  if (groups === small) return "All its groups are small, and one circle stands for them.";
  return `${capital(percent(links.inside, links.rest))} of the links stay inside ${small === 0 ? "a group" : "the groups that are drawn one by one"}${BY(column)}.`;
}

/** What a group or a node is joined to most. */
export interface MostSaid {
  readonly called: Called;
  readonly part: string;
  /** So many others are joined to it as much. */
  readonly others: number;
  readonly column: string | null;
}
const MOST = ({ called, part, others, column }: MostSaid, links: string): string =>
  `Most joined to ${said(called)}${others === 0 ? "" : ` and, as much, to ${COUNT(others, "other", "others")}`}: ${part} of ${links}${others === 0 ? "" : " each"}${BY(column)}.`;

/** `most` is null when nothing is joined to it, and undefined where that is not known. */
export function ofGroup({ kind, name, nodes }: Called, all: number, most: MostSaid | null | undefined): string {
  return [
    // A group without a name is called by the number of its nodes.
    `${kind === "group" && name === null ? "" : `${NODES(nodes)}, `}${percent(nodes, all - nodes)} of the graph${kind === "small" ? ", in groups too small to be drawn one by one" : ""}.`,
    ...(most === undefined ? [] : [most === null ? "Nothing outside is joined to it." : MOST(most, "its links to the outside")]),
  ].join(" ");
}

/** `home` is what the node is in, undefined while that is not known, and `isMain` whether that has its name from it. */
export function ofNode(home: Called | null | undefined, isMain: boolean, most: MostSaid | null | undefined): string {
  return [
    ...(home == null ? [] : [isMain ? `The main node of its group, which has ${NODES(home.nodes)}.` : home.kind === "small" ? `In one of ${SMALL(home.groups)}.` : home.kind === "ungrouped" ? "In no group." : `In ${said(home)}.`]),
    ...(most === undefined ? [] : [most === null ? "No other node is joined to it." : MOST(most, "its links")]),
  ].join(" ");
}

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
