// SPDX-License-Identifier: Apache-2.0 OR MIT
// What is on the screen through a dive, against the tiles that tools/egmap.py reads.

import { expect } from "@playwright/test";
import { scaleOf, toScreen, type Camera, type Size } from "../../src/view/view.ts";
import { written } from "../../src/words.ts";
import { expected } from "../unit/expected.ts";
import { drawn, moved } from "./map.ts";
import { test } from "./page.ts";

interface Disc { id: number; x: number; y: number; r: number; zmin: number }
interface Region extends Disc { nodes: number; kind: number; depth: number; label: string[]; labelOn: number; parent: number }
interface Node extends Disc { region: number; on: number }
interface Said { regions: Map<number, Region>; nodes: Map<number, Node>; zooms: Set<number>; count: number }

const f32 = (bits: bigint): number => new Float32Array(new Uint32Array([Number(bits)]).buffer)[0]!;

/** The entities of a map, from the dump: a disc has one record, and a label all lines of its deepest tile. */
async function said(name: string): Promise<Said> {
  for await (const line of expected()) {
    if (!("map" in line) || line.map !== `${name}.egmap` || !("dump" in line) || line.dump === undefined) continue;
    type Tile = { z: bigint; regions: bigint[][]; nodes: bigint[][]; lines: bigint[][]; strings: string[] };
    const { info, tiles, arrays } = line.dump as unknown as { info: { nodes: bigint }; tiles: Tile[]; arrays: { [name: string]: bigint[] } };
    const [regions, nodes] = [new Map<number, Region>(), new Map<number, Node>()];
    for (const tile of tiles.toSorted((a, b) => Number(a.z - b.z))) {
      for (const [row, all] of tile.regions.entries()) {
        const [id, , , , count, kind, , depth, zmin] = all.map(Number) as [number, number, number, number, number, number, number, number, number];
        // The label goes from the deeper tiles, once its region is large.
        const lines = tile.lines.filter(([of]) => Number(of) === row).map(([, text, on]) => `${tile.strings[Number(text)]} ${on}`);
        const old = regions.get(id)?.label ?? [];
        const label = lines.length > old.length ? lines : old;
        regions.set(id, {
          id, x: f32(all[1]!), y: f32(all[2]!), r: f32(all[3]!), zmin, nodes: count, kind, depth,
          label, labelOn: Number(label[0]?.split(" ").at(-1) ?? 255),
          parent: Number(arrays["regions.parent"]![id]!),
        });
      }
      for (const all of tile.nodes) {
        nodes.set(Number(all[0]), {
          id: Number(all[0]), region: Number(all[1]), x: f32(all[2]!), y: f32(all[3]!), r: f32(all[4]!), zmin: Number(all[8]), on: Number(all[9]),
        });
      }
    }
    return { regions, nodes, zooms: new Set(tiles.map(({ z }) => Number(z))), count: Number(info.nodes) };
  }
  throw new Error(`no dump of ${name}`);
}

/** What a view at a whole zoom shows, by the rules of § 3 and those of the small graphs. */
function inView({ regions, nodes, count }: Said, camera: Camera, size: Size) {
  const k = scaleOf(camera.zoom);
  const z = Math.max(camera.zoom, 0);
  const place = (disc: Disc, most = Infinity) => {
    const [x, y] = toScreen(camera, size, disc.x, disc.y);
    return { x, y, r: Math.min(disc.r * k, most) };
  };
  const isSeen = ({ x, y, r }: { x: number; y: number; r: number }): boolean =>
    Math.hypot(Math.max(-x, x - size.width, 0), Math.max(-y, y - size.height, 0)) < r;
  const there = [...nodes.values()].filter(({ zmin }) => zmin <= z);
  /** The regions that hold a node which is drawn. */
  const holds = new Set<number>();
  for (const { region } of there) for (let at = region; at > 0; at = regions.get(at)?.parent ?? 0) holds.add(at);
  const open = [...regions.values()].filter(({ zmin }) => zmin <= z);
  const isBare = (region: Region): boolean =>
    (region.nodes === 1 && holds.has(region.id)) || (region.nodes === count && (there.length > 0 || open.length > 1));
  const seenNodes = there.map((node) => ({ ...node, ...place(node, 14) })).filter(isSeen);
  const seenRegions = open.map((region) => ({ ...region, ...place(region), isBare: isBare(region) })).filter(isSeen);
  const outlined = seenRegions.filter(({ isBare, kind, id }) => !isBare && !(kind === 1 && holds.has(id)));
  return {
    nodes: seenNodes,
    regions: outlined,
    /** A subdivision answers to the pointer also without its outline. */
    picked: seenRegions.filter(({ isBare, kind }) => !isBare || kind === 1),
    labels: [
      ...outlined.filter(({ labelOn, r }) => labelOn <= z && r < 330)
        .map(({ id, label, nodes }) => `region ${id}: ${label.filter((line) => Number(line.split(" ").at(-1)) <= z)
          .map((line) => line.replace(/ \d+$/, "")).join("|")} (${written(nodes)})`),
      ...seenNodes.filter(({ on }) => on <= z).map(({ id }) => `node ${id}`),
    ],
  };
}

for (const name of ["full", "directed-pairs", "directed", "grid", "folded", "grouped", "later", "placed", "touching", "deep",
  "summary", "no-edge"]) {
  test(`${name}: at each zoom of a dive the screen has the regions, the nodes and the labels of the tiles`, async ({ viewer, server }) => {
    const map = await said(name);
    await drawn(viewer, server, name);
    const { size, least } = await viewer.evaluate(() => ({ size: window.map.size, least: window.map.home.zoom }));
    const targets = [...map.nodes.values(), ...map.regions.values()].filter((_, i, all) => i % Math.ceil(all.length / 4) === 0);
    let [entities, picks] = [0, 0];
    for (let zoom = Math.ceil(least); zoom <= Math.max(...map.zooms, Math.ceil(least)) + 1; zoom++) {
      for (const { x, y } of targets) {
        const camera = await moved(viewer, { x, y, zoom });
        const want = inView(map, camera, size);
        const at = `${name} at ${camera.x} ${camera.y}, zoom ${zoom}`;
        // A grid of points, and the middle of each node.
        const points = [
          ...Array.from({ length: 48 }, (_, i): [number, number] => [(i % 8 + 0.5) * size.width / 8, (Math.floor(i / 8) + 0.5) * size.height / 6]),
          ...want.nodes.map(({ x, y }): [number, number] => [x, y]),
        ].filter(([x, y]) => x > 0 && y > 0 && x < size.width && y < size.height).map(([x, y]): [number, number] => [Math.floor(x), Math.floor(y)]);
        const is = await viewer.evaluate((points) => {
          const { regions, nodes, labels } = window.map.shown;
          const place = ({ id, x, y, r }: { id: number; x: number; y: number; r: number }): number[] => [id, x, y, r].map((v) => Math.round(10 * v) / 10);
          return {
            regions: regions.map(place), nodes: nodes.map(place),
            boxes: labels.map(({ label: { kind, id }, left, top, width, height }) => ({ kind, id, left, top, width, height })),
            labels: labels.map(({ label: { kind, id, lines, count } }) =>
              (kind === "node" ? `node ${id}` : `region ${id}: ${lines.map(({ text }) => text).join("|")} (${count})`)),
            picked: points.map((point) => window.map.at(...point)),
          };
        }, points);
        const places = (list: { id: number; x: number; y: number; r: number }[]): number[][] =>
          list.map(({ id, x, y, r }) => [id, x, y, r].map((v) => Math.round(10 * v) / 10)).sort((a, b) => a[0]! - b[0]!);
        const byId = (list: number[][]): number[][] => list.sort((a, b) => a[0]! - b[0]!);
        // The regions of placed.egmap are not nested: whether the nodes of one are drawn somewhere, no
        // tile beside them says. So the outlines that depend on it may be there.
        const isSure = (id: number): boolean => name !== "placed" || (map.regions.get(id)!.kind !== 1 && map.regions.get(id)!.nodes > 1);
        expect(byId(is.regions).filter(([id]) => isSure(id!)), `${at}: regions`).toEqual(places(want.regions).filter(([id]) => isSure(id!)));
        expect(byId(is.nodes), `${at}: nodes`).toEqual(places(want.nodes));
        // A label may hang outside the view of its entity, and one of an entity outside may hang into it.
        const seen = new Set([...want.regions.map(({ id }) => `region ${id}`), ...want.nodes.map(({ id }) => `node ${id}`)]);
        const ids = (labels: string[]): string[] => labels.filter((label) => seen.has(label.split(":")[0]!)).sort();
        const boxed = new Set(is.boxes.map(({ kind, id }) => `${kind} ${id}`));
        expect(ids(is.labels), `${at}: labels`).toEqual(ids(want.labels).filter((label) => boxed.has(label.split(":")[0]!)));

        for (const [i, [px, py]] of points.entries()) {
          const [x, y] = [px! + 0.5, py! + 0.5];
          if (is.boxes.some(({ left, top, width, height }) => x > left - 1 && x < left + width + 1 && y > top - 1 && y < top + height + 1)) continue;
          const found = is.picked[i] as { kind: string; id: number } | null;
          const near = want.nodes.map((node) => ({ ...node, d: Math.hypot(node.x - x, node.y - y) }))
            .filter(({ d, r }) => d < Math.max(r, 8) + 0.5).sort((a, b) => (a.d - a.r) - (b.d - b.r));
          const around = want.picked.map((region) => ({ ...region, d: region.r - Math.hypot(region.x - x, region.y - y) }));
          // Within a pixel of an edge either answer is right.
          if (around.some(({ d, id }) => Math.abs(d) < 1.5 || (d > 0 && !isSure(id))) || near.some(({ d, r }) => Math.abs(d - Math.max(r, 8)) < 1)
            || (near[1] !== undefined && Math.abs(near[0]!.d - near[0]!.r - near[1].d + near[1].r) < 1)) continue;
          const inside = around.filter(({ d }) => d > 0).sort((a, b) => b.depth - a.depth || b.id - a.id)[0];
          const wanted = near[0] !== undefined ? { kind: "node", id: near[0].id } : inside ? { kind: "region", id: inside.id } : null;
          expect(found, `${at}: at ${px} ${py}`).toEqual(wanted);
          picks++;
        }
        entities += want.regions.length + want.nodes.length;
      }
    }
    expect(entities).toBeGreaterThan(0);
    expect(picks).toBeGreaterThan(50);
  });
}
