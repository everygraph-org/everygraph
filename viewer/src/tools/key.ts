// SPDX-License-Identifier: Apache-2.0 OR MIT
// The key of the colours: what each stands for, and how many nodes of what one looks at have it.

import type { MapHandle } from "../core/map.ts";
import type { Entity } from "../view/view.ts";
import { CAPTION, capital, COLOUR, isolated, meanOf, PANEL, percent, valueOf, written, type LayerSaid } from "../words.ts";
import type { Section } from "./content.ts";

type Key = NonNullable<ReturnType<MapHandle["key"]>>;

/** The layer that colours the map; null for a level. */
export const layerOf = ({ state: { colour }, source: { about: { metadata: { layers } } } }: MapHandle): LayerSaid | null =>
  (typeof colour === "number" ? null : layers.get(colour)!);

const kindName = (kind: string): string => (kind === "" ? COLOUR.noName : isolated(kind));
const nameOf = (layer: LayerSaid, { kind, kinds, from, until }: Key["entries"][number]): string =>
  (from !== null ? COLOUR.step(layer, from, until) : kind === null ? COLOUR.others(kinds) : kindName(kind));

/** What the colours are of, for the caption. */
export function saidOfColour(map: MapHandle): string {
  const layer = layerOf(map);
  return layer === null ? CAPTION.level(map.state.colour as number) : CAPTION.layer(layer);
}

/** Of a thing, what a layer that colours the map says; null for a level, and while it is not known. */
export function valueSaid(map: MapHandle, entity: Entity): string | null {
  const layer = layerOf(map);
  const key = layer && map.key(entity);
  return layer && key ? saidOf(layer, key) : null;
}

/** What nodes have together: their value, their mean, or the kind of most of them. */
function saidOf(layer: LayerSaid, key: Key): string {
  const { summed: { nodes, count, sum }, most } = key;
  if (count === 0) return COLOUR.none;
  if (sum !== null) return nodes === 1 ? valueOf(layer, sum, true) : COLOUR.ofCircle(meanOf(layer, sum, count, true));
  const kind = kindOfMost(layer, key);
  return nodes === 1 || most === null ? kind : COLOUR.mostly(kind, percent(most.nodes!, nodes - most.nodes!));
}

/** The kind that most of the nodes have, by its own name also where it has the colour of many. */
function kindOfMost({ legend }: LayerSaid, { summed: { parts } }: Key): string {
  const most = Math.max(...parts!);
  return kindName(legend![parts!.indexOf(most)]!);
}

/** The key as a part of the panel: of a layer first, since the counts are what one asked for. */
export function keySection(map: MapHandle): Section {
  const { colour, selection } = map.state;
  const layer = layerOf(map);
  if (layer === null) return { title: COLOUR.title, unit: "", shown: COLOUR.ofLevel(colour as number) };
  const [whole, key] = [map.key(), selection.length === 0 ? map.key() : map.key("selection")];
  const title = COLOUR.layer(layer.title);
  if (whole === undefined || whole === null || key === undefined) return { title, unit: "", shown: PANEL.loading };
  const isNumber = layer.legend === undefined;
  const { nodes = 0, count = 0, sum = null, least = null, most = null } = key?.summed ?? {};
  // A node has one value, and the counts of it say nothing.
  const isOne = nodes === 1;
  const hasCounts = key !== null && !isOne && key.entries.every((entry) => entry.nodes !== null);
  const row = (token: string | null, name: string, amount: number | null) =>
    ({ token, name, amount: amount === null ? "" : written(amount), small: amount === null ? "" : percent(amount, nodes - amount) });
  return {
    title, unit: isOne ? "" : PANEL.nodes,
    keys: [
      ...(key ?? whole).entries.map((entry) => row(entry.token, nameOf(layer, entry), hasCounts ? entry.nodes : null)),
      ...(whole.summed.count < whole.summed.nodes ? [row(null, COLOUR.none, key === null || isOne ? null : nodes - count)] : []),
    ],
    stats: isOne ? [{ name: COLOUR.value, amount: saidOf(layer, key!) }] : count === 0 || !isNumber ? [] : [
      { name: COLOUR.mean, amount: meanOf(layer, sum!, count, true) }, { name: COLOUR.least, amount: valueOf(layer, least!, true) }, { name: COLOUR.largest, amount: valueOf(layer, most!, true) },
      // The mean of a few large values and many small ones is that of no node.
      ...(key!.most === null ? [] : [{ name: COLOUR.most, amount: nameOf(layer, key!.most) }]),
    ],
    shown: [
      isNumber ? COLOUR.ofNumbers : COLOUR.ofKinds, ...(key === null ? [PANEL.whyUnknown] : []), ...("approximate" in layer ? [COLOUR.approximate] : []),
    ].map(capital).join(" "),
  };
}
