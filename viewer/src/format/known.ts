// SPDX-License-Identifier: Apache-2.0 OR MIT
// The arrays that this format has, one row each (§ 5.3, § 5.5 to § 5.7). An array of another
// name is left alone.

import { chunksOf, type ArrayEntry, type Element, type SectionTable, type SkippedArray } from "./arrays.ts";
import { need } from "./bytes.ts";
import { AMOUNTS, LAYER_VALUES, type Metadata } from "./metadata.ts";

interface Rule {
  readonly element: Element;
  /** How many values, or null for any number. */
  readonly count: number | null;
  /** "no" when this map cannot have it. */
  readonly there: "required" | "optional" | "no";
}

/** The rule of each known array. `count` gives the length of one that the file has. */
function rules(
  table: SectionTable, metadata: Metadata, count: (name: string) => number | undefined,
): Map<string, Rule> {
  const { nodes, regions } = table;
  const { directed, view } = metadata.source;
  const isFull = table.summary === 0;
  const out = new Map<string, Rule>();
  const row = (name: string, element: Element, count: number | null, there: Rule["there"]): void => {
    out.set(name, { element, count, there });
  };
  const requiredIf = (holds: boolean): Rule["there"] => (holds ? "required" : "no");
  const optionalIf = (holds: boolean): Rule["there"] => (holds ? "optional" : "no");

  const isMapped = isFull && nodes > 0;
  row("regions.parent", "u32", regions, "required");
  row("regions.kind", "u8", regions, "required");
  row("regions.nodes", "u64", regions, "required");
  row("regions.merged", "u32", regions, "required");
  row("regions.partner", "u32", regions, "required");
  row("regions.disc", "f32", 3 * regions, "required");
  row("regions.main", "u32", 3 * regions, requiredIf(isMapped));
  row("regions.first", "u64", regions, requiredIf(isMapped));
  row("regions.split.weak", "u8", regions, "optional");
  const hasSplits = count("regions.split.weak") !== undefined;
  row("regions.split.with", "f64", regions, requiredIf(hasSplits));
  row("regions.split.without", "f64", regions, requiredIf(hasSplits));
  row("order.map", "u32", nodes, requiredIf(isMapped));
  row("order.inverse", "u32", nodes, requiredIf(isMapped));
  row("nodes.graph", "u32", nodes, requiredIf(isFull && view !== null));
  row("positions", "f32", 2 * nodes, requiredIf(isMapped));

  // Lists: the offsets come with the values.
  row("regions.name.bytes", "u8", null, "optional");
  row("regions.name.offsets", "u64", regions + 1, requiredIf(count("regions.name.bytes") !== undefined));
  const links = count("adjacency.targets");
  row("adjacency.targets", "u32", null, requiredIf(isMapped));
  row("adjacency.offsets", "u64", nodes + 1, requiredIf(isMapped));
  row("adjacency.dir", "u8", links ?? null, requiredIf(isMapped && directed));
  // A map without a loop has no such array, not an empty one.
  row("adjacency.loops", "u32", Math.max(count("adjacency.loops") ?? 0, 1), optionalIf(isMapped));
  const [pairs, outer] = [count("matrix.pairs"), count("outer.regions")];
  for (const list of ["matrix.pairs", "outer.regions"]) row(list, "u32", null, isFull ? requiredIf(isMapped) : "optional");
  row("matrix.offsets", "u64", regions + 1, requiredIf(pairs !== undefined));
  row("outer.offsets", "u64", regions + 1, requiredIf(outer !== undefined));

  for (const measure of metadata.measures) {
    const [of, element] = [`measures.${measure.name}`, AMOUNTS[measure.type]];
    // The main measure alone, and not `pairs`, of which `adjacency.dir` says as much.
    const isLinked = isMapped && measure.kind !== "pairs" && metadata.mainIsKnown && measure === metadata.measures[0];
    row(`${of}.internal`, element, regions, "required");
    for (const [isHere, crossing, ways] of [
      [!directed, [".external"], [""]], [directed, [".out", ".in"], [".out", ".in"]],
    ] as const) {
      for (const way of crossing) row(`${of}${way}`, element, regions, requiredIf(isHere));
      for (const way of ways) {
        row(`${of}.matrix${way}`, element, pairs ?? null, requiredIf(isHere && pairs !== undefined));
        row(`${of}.outer${way}`, element, outer ?? null, requiredIf(isHere && outer !== undefined));
        row(`${of}.links${way}`, element, links ?? null, requiredIf(isHere && isLinked));
      }
    }
  }
  for (const [name, { type, legend }] of metadata.layers) {
    const [of, element, isNumber] = [`layers.${name}`, LAYER_VALUES[type], legend === undefined];
    const sum = type.startsWith("float") ? "f64" : type.startsWith("decimal") ? "i256" : "i128";
    const bins = legend?.length ?? count(`${of}.bins`);
    row(`${of}.node`, element, nodes, requiredIf(isFull));
    row(`${of}.valid`, "u8", Math.ceil(nodes / 8), optionalIf(isFull));
    row(`${of}.region.count`, "u64", regions, "required");
    row(`${of}.region.sum`, sum, regions, requiredIf(isNumber));
    row(`${of}.region.min`, element, regions, requiredIf(isNumber));
    row(`${of}.region.max`, element, regions, requiredIf(isNumber));
    row(`${of}.region.m2`, "f64", regions, requiredIf(isNumber));
    row(`${of}.bins`, element, null, optionalIf(isNumber));
    row(`${of}.hist`, "u64", regions * (bins ?? 0), requiredIf(bins !== undefined));
  }
  return out;
}

/** The levels of the search of the nodes, from that of the names up; none in a map without one (§ 5.7). */
export function searchLevels(arrays: ReadonlyMap<string, ArrayEntry>): ArrayEntry[] {
  const levels: ArrayEntry[] = [];
  for (let level; (level = arrays.get(`search.${levels.length}`)) !== undefined;) levels.push(level);
  return levels;
}

/** Refuses levels that are no index: each has fewer pages than the one below it, and the last has one. */
function checkSearch(nodes: number, arrays: ReadonlyMap<string, ArrayEntry>, unread: ReadonlySet<string>): void {
  const named = [...arrays.keys(), ...unread].filter((name) => /^search\.(?:0|[1-9][0-9]*)$/.test(name));
  if (named.length === 0) return;
  need(nodes > 0, "a map without nodes has search.*");
  need(named.every((name) => name.length < 10 && Number(name.slice(7)) < 16), "search.* has more than 16 levels");
  const levels = searchLevels(arrays);
  need(levels.length === named.length, "a level of search.* is missing");
  let below = nodes + 1;
  for (const [k, level] of levels.entries()) {
    const pages = chunksOf(level);
    need(level.element === "u8" && level.chunk >= 4096, `array ${level.name} has no pages`);
    need(pages < below && (pages === 1) === (k === levels.length - 1), "search.* is no level of an index");
    below = pages;
  }
}

/** What a summary map never has, also under a name that the reader does not know (§ 7). */
const OF_NODES =
  /^(?:(?:adjacency|search|order)(?:\..*)?|positions|nodes\.graph|regions\.(?:first|main)|measures\.[^.]*\.links(?:\..*)?|layers\.[^.]*\.(?:node|valid))$/;

/** Refuses a map whose arrays are not those that § 5.3 to § 5.7 give it. */
export function checkArrays(
  table: SectionTable, metadata: Metadata, arrays: ReadonlyMap<string, ArrayEntry>,
  skipped: readonly SkippedArray[],
): void {
  const unread = new Set(skipped.map(({ name }) => name));
  if (table.summary > 0) {
    for (const name of [...arrays.keys(), ...unread]) {
      need(!OF_NODES.test(name), `a summary map holds the array ${name}`);
    }
  }
  for (const [name, { element, count, there }] of rules(table, metadata, (name) => arrays.get(name)?.count)) {
    const what = `array ${name}`;
    const array = arrays.get(name);
    need(!unread.has(name), `${what}: an unknown element type`);
    need(array !== undefined || there !== "required", `${what} is missing`);
    if (array === undefined) continue;
    need(there !== "no", `${what} is not of this map`);
    need(array.element === element && (count === null || array.count === count),
      `${what} has the wrong type or length`);
  }
  checkSearch(table.nodes, arrays, unread);
  for (const name of metadata.layers.keys()) {
    const bins = arrays.get(`layers.${name}.bins`)?.count ?? 1;
    need(1 <= bins && bins <= 256, `layer ${name}: not 1 to 256 bins`);
  }
}

/**
 * The measures and layers that have arrays and no description, each in a few words (§ 2.2).
 * `described` are the names of those that the metadata has.
 */
export function undescribed(names: readonly string[], described: ReadonlySet<string>): string[] {
  const found = names.flatMap((name) => {
    const [family, of] = name.split(".");
    const said = `${family === "layers" ? "layer" : "measure"} ${of}`;
    return (family === "layers" || family === "measures") && !described.has(said) ? said : [];
  });
  return [...new Set(found)].sort().map((name) => `${name}: arrays without a description`);
}
