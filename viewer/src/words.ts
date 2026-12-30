// SPDX-License-Identifier: Apache-2.0 OR MIT
// Every sentence that the viewer shows, for any graph: no word of one field of use.

import { FORMAT } from "./format/bytes.ts";
import type { Join } from "./view/selection.ts";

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
/** Letters that are read from the right to the left, and characters that turn the text around them. */
const TURNS = /[\x1c-\x1e\x85\u0590-\u08ff\u200e\u200f\u2028-\u202e\u2066-\u2069\ufb1d-\ufdff\ufe70-\ufefc\u{10800}-\u{10fff}\u{1e800}-\u{1efff}]/u;
/** A name of a file beside other words: it changes the order of its own characters alone. */
export const isolated = (name: string): string =>
  (TURNS.test(name) ? `\u2068${name.replace(/[\x1c-\x1e\x85\u2028-\u202e\u2066-\u2069]/g, "")}\u2069` : name);
/** A name of at most 24 characters (docs/spec/egmap.md § 3.4). */
export function short(name: string): string {
  const letters = [...name];
  if (letters.length <= 24) return name;
  if (letters.includes(" ")) return `${letters.slice(0, 23).join("").replace(/ +$/, "")}…`;
  return `${letters.slice(0, 6).join("")}…${letters.slice(-4).join("")}`;
}

declare const ofLinks: unique symbol;
/**
 * How many links: the pairs of nodes that are joined, each once however often it is in the data. It has a
 * type of its own, so that no amount of a measure is said to be links.
 */
export type LinkCount = bigint & { readonly [ofLinks]: true };
export const linkCount = (n: number | bigint): LinkCount => BigInt(n) as LinkCount;
const COUNT = (n: number | bigint, one: string, many: string): string => `${written(n)} ${Number(n) === 1 ? one : many}`;

/** Many small groups that one circle stands for. */
export const SMALL = (n: number): string => COUNT(n, "small group", "small groups");
/** The same where there is less room. */
export const GROUPS = (n: number): string => COUNT(n, "group", "groups");
export const LINKS = (n: LinkCount): string => COUNT(n, "link", "links");
export const NODES = (n: number | bigint): string => COUNT(n, "node", "nodes");
/** Of both kinds together. */
const THINGS = (groups: number, nodes: number): string => (nodes === 0 ? GROUPS(groups) : groups === 0 ? NODES(nodes) : `${written(groups + nodes)} groups and nodes`);
/** What stands for it in a list, at the border and on the way to it. */
export function nameOf({ kind, id, name, groups, nodes }: Called, isShort = false): string {
  if (name !== null) return isolated(isShort ? short(name) : name);
  return kind === "node" ? `node ${id}` : kind === "small" ? SMALL(groups) : kind === "ungrouped" ? "Nodes in no group" : `Group of ${NODES(nodes)}`;
}
/** Whether a name is a number or a hash, which alone reads as a node or as an amount. */
const isIdentifier = (name: string): boolean => /^\d+$|^(0x)?[0-9a-f]{16,}$/i.test(name);
/** What it is called where nothing beside it says that it is a group; a name of at most 24 characters if `isShort`. */
export function titleOf(called: Called, isShort = false): string {
  const { kind, name, isGiven } = called;
  const shown = nameOf(called, isShort);
  return kind === "group" && name !== null && isIdentifier(name) ? `Group ${isGiven ? "" : "of "}${shown}` : shown;
}
/** The same inside a sentence. */
export function said(called: Called): string {
  const { kind, name, isGiven, nodes } = called;
  if (name === null) return kind === "group" ? `a group of ${NODES(nodes)}` : kind === "ungrouped" ? "the nodes in no group" : nameOf(called);
  return kind !== "group" ? nameOf(called) : `the group ${isGiven ? "" : "of "}${nameOf(called)}`;
}

/** The things of one list inside a sentence. */
const listed = (all: readonly string[], and = " and "): string =>
  (all.length < 3 ? all.join(and) : `${all.slice(0, -1).join(", ")}${and}${all.at(-1)}`);

/** One of several things that are selected. */
export interface ClauseSaid {
  readonly called: Called;
  readonly join: Join;
}
/** How many are selected, of what kinds; where a clause takes nodes away it is a part of them. */
export function severalOf(clauses: readonly ClauseSaid[]): string {
  const added = clauses.filter(({ join }) => join === "or").map(({ called }) => called);
  const groups = added.reduce((sum, { kind, groups }) => sum + (kind === "group" ? 1 : kind === "small" ? groups : 0), 0);
  const nodes = added.filter(({ kind }) => kind === "node").length;
  const said = listed([
    ...(groups === 0 ? [] : [GROUPS(groups)]), ...(nodes === 0 ? [] : [NODES(nodes)]), ...(added.some(({ kind }) => kind === "ungrouped") ? ["the nodes in no group"] : []),
  ]);
  return added.length < clauses.length ? `a part of ${said}` : said;
}
/** What its row says before the name of one that adds nothing. */
export const JOINED: Readonly<Record<Join, string>> = { or: "", and: "only those in", "and not": "without" };
/** What the clauses select, in their order. The words of the model ("or") are those of a filter, and no person picks so. */
export function sentenceOf(clauses: readonly ClauseSaid[]): string {
  const runs: { readonly join: Join; readonly all: string[] }[] = [];
  for (const { called, join } of clauses) {
    const one = called.kind === "node" && called.name !== null ? `node ${nameOf(called)}` : said(called);
    if (runs.at(-1)?.join === join) runs.at(-1)!.all.push(one);
    else runs.push({ join, all: [one] });
  }
  return `${capital(runs.map(({ join, all }, i) => (join === "or" ? `${i === 0 ? "" : "and "}${listed(all)}` : join === "and" ? `of these, only those in ${listed(all, " and in ")}` : `without ${listed(all)}`)).join("; "))}.`;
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
  /** What the lines have of what joins the things in view. */
  share: (part: string, unit: string): string => `${part} of the ${unit} between what is shown`,
  leftOut: (amount: string): string => `${amount} left out`,
  inside: (amount: string): string => `${amount} inside closed groups`,
  dashes: (n: number): string => (n === 1 ? "1 leaf on the screen shows a dash toward its node" : `${written(n)} leaves on the screen show a dash toward their node`),
  tooMany: (degree: bigint): string => `this node has degree ${written(degree)}: more links than are shown here`,
  weak: (n: number): string => `${COUNT(n, "group", "groups")} on the screen ${n === 1 ? "has" : "have"} a weak split`,
  hidden: "links hidden",
  untilSelected: "no links drawn until you select",
  /** What is selected, and how much joins it to the rest: out of it and into it in a graph with directions. */
  selected: (called: Pick<Called, "kind" | "groups">): string => `One ${called.kind === "small" ? `circle of ${SMALL(called.groups)}` : called.kind === "ungrouped" ? "circle of nodes in no group" : called.kind} selected`,
  several: (what: string, nodes: number): string => `${capital(what)} selected: ${NODES(nodes)}`,
  /** What the two parts of a label are; a group can have a name that a user gave it. */
  label: (isGiven: boolean): string => `a label: ${isGiven ? "the name of the group, or of its main node" : "the main node of the group"}, then how many nodes it has`,
  leaving: (amount: string, isOne: boolean): string => `: ${amount} ${isOne ? "leaves" : "leave"} it`,
  both: (out: string, into: string): string => `: ${out} out of it and ${into} into it`,
  outside: ", outside the view",
  here: (amount: string, isOne: boolean, groups: number, nodes: number): string => `${amount} ${isOne ? "goes" : "go"} to ${THINGS(groups, nodes)} on the screen`,
  hereBoth: (amount: string, isOne: boolean, groups: number, nodes: number): string => `${amount} ${isOne ? "joins" : "join"} it to ${THINGS(groups, nodes)} on the screen`,
  markers: (n: number, amount: string): string => `${COUNT(n, "marker", "markers")} on the border ${n === 1 ? "holds" : "hold"} ${amount} more`,
  listed: (amount: string): string => `the panel lists the other ${amount}`,
  /** The same in a figure, which has no panel. */
  notDrawn: (amount: string): string => `the other ${amount} not drawn`,
  unlisted: (amount: string): string => `${amount} not listed`,
  failed: "a part of the map could not be loaded",
  /** What the colours are of. */
  level: (level: number): string => `colour: the groups ${level === 1 ? "at the top" : `of level ${level}`}`,
  layer: ({ title, legend }: LayerSaid): string => `colour: ${isolated(title)}, ${legend === undefined ? "the mean of a circle" : "that of most nodes of a circle"}`,
};

/** What a word needs of a layer of values. */
export interface LayerSaid {
  readonly title: string;
  readonly unit?: string;
  readonly scale?: number;
  /** Of a layer of kinds, these; without it the values are numbers. */
  readonly legend?: readonly string[];
}
type Amount = number | bigint;
/** A value of a layer of numbers, with its unit if it stands alone. */
export const valueOf = ({ unit, scale }: LayerSaid, value: Amount, isAlone = false): string =>
  writtenAmount(value, scale) + (isAlone && unit !== undefined && unit !== "" ? ` ${isolated(unit)}` : "");
/** The mean of `count` values: exact where it is one that the layer can have. */
export function meanOf(layer: LayerSaid, sum: Amount, count: number, isAlone = false): string {
  const isExact = typeof sum === "bigint" && sum % BigInt(count) === 0n;
  return valueOf(isExact ? layer : { ...layer, scale: 0 }, isExact ? sum / BigInt(count) : Number(sum) / count / 10 ** (layer.scale ?? 0), isAlone);
}

/** What the key of the colours says, and the choice of them. */
export const COLOUR = {
  choice: "Colour of the map",
  level: (level: number): string => (level === 1 ? "Colour: groups" : `Colour: level ${level}`),
  layer: (title: string): string => `Colour: ${isolated(title)}`,
  title: "Colour",
  ofLevel: (level: number): string => (level === 1
    ? "Each group at the top has a colour, and all that is in it has the same one. Two groups can share a colour, but not two that touch. Grey stands for what is in no group, or in many small ones."
    : `Each group of level ${level} has a colour, and all that is in it has the same one. Two that touch inside one group have two colours. What is above that level is grey.`),
  ofKinds: "A circle has the colour of the kind that most of its nodes have.",
  ofNumbers: "A circle has the colour of the mean of its nodes.",
  approximate: "Its statistics are not exact.",
  /** From a value to the last one before the next step; of a number that is rounded there is none, and the last step has no end. */
  step(layer: LayerSaid, from: Amount, until: Amount | null): string {
    if (until === null) return `from ${valueOf(layer, from)}`;
    if (typeof until === "number") return `${valueOf(layer, from)} to under ${valueOf(layer, until)}`;
    return until - 1n === from ? valueOf(layer, from) : `${valueOf(layer, from)} to ${valueOf(layer, until - 1n)}`;
  },
  /** Of the kinds after the ninth. */
  others: (n: number): string => `${written(n)} other kinds`,
  /** A kind that is the empty text. */
  noName: "(empty)",
  none: "no value",
  value: "Value",
  mean: "Mean",
  least: "Least",
  largest: "Largest",
  most: "Most nodes are in",
  ofCircle: (mean: string): string => `mean ${mean}`,
  mostly: (kind: string, part: string): string => `${part} ${kind}`,
};

type Kind = { readonly kind: string; readonly column?: string };
/** The unit of a measure: a sum has the name of its column, and a link that the data has several times has so many events. */
export const unitOf = ({ kind, column = "" }: Kind): string => (kind === "sum" ? isolated(short(column)) : kind === "events" ? "events" : "links");
/** What an amount is counted by, where that is not the links. */
export const columnOf = (measure: Kind): string | null => (measure.kind === "pairs" ? null : unitOf(measure));
const BY = (column: string | null): string => (column === null ? "" : `, by ${column}`);
export const capital = (text: string): string => text.charAt(0).toUpperCase() + text.slice(1);

/** What the bar above the map says. */
export const BAR = {
  noName: "Map without a name",
  counts: (nodes: number, links: LinkCount): string => `${NODES(nodes)} · ${LINKS(links)}`,
  way: "Where you are",
  whole: "Whole map",
  /** In the place of the steps for which there is no room. */
  between: "…",
  zoom: "Zoom",
  nearer: "Zoom in",
  further: "Zoom out",
  all: "Show the whole graph",
  links: "Links on the map",
  choices: { automatic: "Links: automatic", selection: "Links: selection", none: "Links: none" },
};

/** The button that saves the view, and what the figure says around it. */
export const FIGURE = {
  save: "Save",
  about: "Save this view as a figure",
  kinds: { png: "PNG, a picture", svg: "SVG, a drawing" },
  file: (name: string, kind: string): string => `${name.replace(/[^\p{L}\p{M}\p{N}._-]+/gu, "-").replace(/^[-.]+|-+$/g, "").slice(0, 60) || "everygraph"}-map.${kind}`,
  /** Of which nodes the counts of the key are. */
  key: (title: string, unit: string | undefined, isSelection: boolean): string => `${title}${unit === undefined || unit === "" ? "" : ` (${isolated(unit)})`}, nodes of ${isSelection ? "what is selected" : "the whole map"}:`,
  /** Only the circles beside each other can be measured with one scale; null for those at the top. */
  scale: (around: Called | null): string => `Size of the groups ${around === null ? "at the top" : `in ${said(around)}`}:`,
};

/** What the map itself says to who cannot see it, or sees a part of it. */
export const MAP = (hasNames: boolean): string =>
  `Map. The arrows move through its groups and nodes, Enter selects, plus and minus zoom, 0 shows the whole graph${hasNames ? ", slash finds by a name" : ""}`;

type Named = readonly ("groups" | "nodes")[];
/** A group that has the name of its main node. */
export interface NamedBy {
  readonly nodes: number;
}
/** Where a hit is, and what there is to say of it. */
export interface WhereSaid {
  /** What a node is called in general, null for a group. */
  readonly type: string | null;
  readonly names: NamedBy | null;
  /** The names of the groups around it, the outermost first. */
  readonly around: readonly string[];
  readonly isDrawn: boolean;
  readonly isSelected: boolean;
}
/** What the search says. */
export const FIND = {
  field: (named: Named): string => (named.includes("nodes") ? "Find a group or a node" : "Find a group"),
  hits: "Found",
  node: "node",
  where({ type, names, around, isDrawn, isSelected }: WhereSaid): string {
    const [first, ...inner] = around;
    // Of a long way the ends tell the most.
    const way = first === undefined ? "at the top" : `in ${(inner.length > 2 ? [first, "…", inner.at(-1)!] : around).join(" › ")}`;
    return [
      ...(isSelected ? ["selected"] : []), ...(type === null ? [] : [type]), ...(names === null ? [] : [`names its group of ${NODES(names.nodes)}`]), way,
      ...(isDrawn ? [] : ["not drawn: it fills the circle around it"]),
    ].join(" · ");
  },
  shown: (n: number, all: number): string => (n < all ? `Showing ${written(n)} of ${written(all)}. More letters show fewer.` : `${written(n)} found.`),
  nothing: (text: string, named: Named): string => (named.includes("nodes")
    ? `Nothing here is called “${isolated(text)}”. The names of the groups and of the nodes were searched.`
    : `No group is called “${isolated(text)}”. This map has no list of its nodes: a node is found on the map alone.`),
  unread: "The names could not be loaded. Try again.",
};
/** The tag beside a thing: its name, how many nodes it has, what the colour says of it, and its place among its siblings. */
export function tagOf(called: Called, place: { readonly rank: number; readonly of: number } | null, value: string | null = null): string {
  const { kind, name, nodes } = called;
  return [
    // A number alone would be an amount.
    kind === "node" && name !== null && /^\d+$/.test(name) ? `node ${name}` : titleOf(called), ...(kind === "node" || (kind === "group" && name === null) ? [] : [NODES(nodes)]),
    ...(value === null ? [] : [value]),
    ...(place === null ? [] : [`${written(place.rank)} of ${written(place.of)}`]),
  ].join(" · ");
}
export const NOTICE = {
  nothing: "Nothing here",
  /** The one way out of it; null for the whole map. */
  show: (called: Called | null): string =>
    (called === null ? BAR.all : `Show ${titleOf(called, true)}${called.kind === "group" && called.name === null ? "" : `, ${NODES(called.nodes)}`}`),
  dismiss: "Dismiss",
  otherMap: "This link was made on another map. What it points to may not be here: this is the whole map.",
  noColour: "This link colours the map by something that this map does not have: these are the colours of its groups.",
  tooMany: (most: number): string => `This link names more than ${written(most)} groups and nodes, which is more than a link can hold: this is the whole map.`,
  notHere: "This link points to something that this map does not have: this is the whole map.",
  lost: "The browser took the graphics away from this map. The map comes back when the browser gives them back.",
  unread: "A part of the map could not be loaded. Try again.",
  noFigure: "The figure could not be made. Try again, or in a smaller window.",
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
  links: "links",
  named: "A group has the name of its main node.",
  /** Also how many the one circle has that no row is for. */
  listed: (n: number, all: number, small: number): string =>
    `Showing ${written(n)} of ${written(all)}${small === 0 ? "" : `, and ${COUNT(small, "small one", "small ones")} drawn together`}. Click one to go there.`,
  holding: "Do the groups hold together?",
  inside: (isAll: boolean): string => (isAll ? "Inside the groups" : "Inside the groups drawn one by one"),
  small: "In the circle of small groups",
  ungrouped: "Among the nodes in no group",
  between: (isAll: boolean): string => (isAll ? "Between them" : "Between what is drawn"),
  pairs: (column: string | null): string => `Most ${column === null ? "links " : ""}between two groups`,
  events: "A link that is in the data several times has so many events.",
  both: (a: Called | undefined, b: Called | undefined): string => {
    if (a?.kind === "group" && b?.kind === "group" && a.name === null && b.name === null) return `Groups of ${written(a.nodes)} and ${NODES(b.nodes)}`;
    return [a, b].map((one) => (one === undefined ? "…" : nameOf(one))).join(" and ");
  },
  joined: (n: number, pairs: number): string => `Showing ${written(n)} of ${COUNT(pairs, "joined pair", "joined pairs")}.`,

  /** What is above the name of what is selected. */
  kind: ({ kind, name, isGiven }: Called): string =>
    (kind === "node" ? "Node" : kind === "group" ? (name === null || isGiven || isIdentifier(name) ? "Group" : "Group of") : "Drawn as one circle"),
  main: "Main nodes",
  /** The unit of a degree, in which a loop counts twice. */
  neighbours: (hasLoops: boolean): string => (hasLoops ? "degree" : "neighbours"),
  toOutside: "To the outside",
  within: "Inside it",
  groupsInside: "Groups inside it",
  /** `isNamed` as in the list of the largest groups. */
  insideShown: (n: number, all: number, hasHidden: boolean): string =>
    `Showing ${written(n)} of ${written(all)}.${hasHidden ? " Not drawn: it fills the circle around it, or it is one of the small groups in a circle of them. Select it to see it." : ""}`,
  hidden: "not drawn",
  around: "Show what is around it",
  beside: "Show what is beside it",
  widen: "Select the group around it",
  /** `levels` up from what the reader began with; the sentence of the group follows. */
  widened: (called: Called, levels: number, from: Called): string =>
    `${capital(said(called))}, ${COUNT(levels, "level", "levels")} above ${from.kind === "node" && from.name !== null ? `node ${nameOf(from)}` : said(from)}: `,

  read: "How to read the lines",
  thin: (amount: string): string => `Thin: ${amount}`,
  wide: (amount: string): string => `Wide: ${amount}, on one scale for the whole map`,
  pale: "Pale: a weak line among those of its group",
  strong: "Strong: the strongest there",

  severalKind: "Selected",
  clauses: "Go to one, or take it away",
  remove: (called: Called): string => `Take ${said(called)} away`,
  together: "Together",
  insideUnit: (unit: string): string => `${unit} inside`,
  outsideUnit: (unit: string): string => `${unit} to the outside`,
  outUnit: (unit: string): string => `${unit} out of it`,
  inUnit: (unit: string): string => `${unit} into it`,
  unknown: "not known",
  whyUnknown: "Not known: the file does not have this amount for these nodes, or it is too much to read here.",
  noMatch: "No node is in all of this.",
  /** Beside a thing that changes nothing of what the ones before it select. */
  idle: (join: Join): string => (join === "or" ? "adds nothing" : "takes nothing away"),
  tooMany: (most: number): string => `A link to this page does not have the selection: it can hold ${written(most)} groups and nodes at most.`,
  oneAlone: "What it is joined to is listed for one group or node alone.",
  outside: "Links to the outside",
  own: "Its links",
  all: "All together",
  out: "Out",
  in: "In",
  degree: "Degree",
  strongest: "Joined most to",
  /** Beside a name in a list of things of two kinds. */
  tag: (isNode: boolean): string => (isNode ? "node" : "group"),
  shown: (n: number, all: number, part: string, unit: string): string => `Showing ${written(n)} of ${written(all)} · ${part} of the ${unit}`,
  unlisted: (amount: string, isOne: boolean): string =>
    `${amount} more ${isOne ? "is not listed: it leads to a single node" : "are not listed: they lead to single nodes, or are too many to read here"}`,
};

/** What a whole graph is, as far as a sentence needs it. */
export interface WholeSaid {
  readonly nodes: number;
  /** All groups, those that one circle stands for among them. */
  readonly groups: number;
  readonly small: number;
  /** Whether one group has every node. */
  readonly isOne: boolean;
  /** Null when the file says nothing of them. */
  readonly links: LinkCount | null;
  /** The part of them that is inside the groups that are drawn one by one, and what that is counted by if not by the links. */
  readonly inside: string;
  readonly column: string | null;
}

/** The first sentence of the panel. It says the number, and not what it means. */
export function ofWhole({ nodes, groups, small, isOne, links, inside, column }: WholeSaid): string {
  if (nodes === 0) return NO_NODES;
  if (links === null) return "A summary: it has the groups, and no single node or link.";
  if (groups === 0) return "This graph has nodes, and none of them is in a group.";
  if (isOne) return `All its nodes are in one group.${links === 0n ? " It has no links." : ""}`;
  if (links === 0n) return "It has no links, so nothing joins the groups.";
  if (groups === small) return "All its groups are small, and one circle stands for them.";
  return `${capital(inside)} of the links stay inside ${small === 0 ? "a group" : "the groups that are drawn one by one"}${BY(column)}.`;
}

/** How strong the split of a group is, `null` where nobody computed it; `bits` describe its links with the split, and without it. */
export function ofSplit(split: { readonly isWeak: boolean; readonly bits: readonly [number, number] } | null, isWhole: boolean): string {
  if (split === null) return isWhole ? "The strength of the groups and of their splits was not computed." : "";
  const [bits, whole] = split.bits.map((n) => written(BigInt(Math.round(n)))) as [string, string];
  if (split.bits.every((n) => n === 0)) return "";
  return `${isWhole ? "The split into these groups" : "Its split into smaller groups"} is ${split.isWeak ? "weak" : "not weak"}: ${bits} bits describe the links with it, and ${whole} without it.`;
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
    ...(home == null ? [] : [home.nodes === 1 ? "In a group of its own." : isMain ? `The main node of its group, which has ${NODES(home.nodes)}.` : home.kind === "small" ? (home.groups === 1 ? "In a small group." : `In one of ${SMALL(home.groups)}.`) : home.kind === "ungrouped" ? "In no group." : `In ${said(home)}.`]),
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
