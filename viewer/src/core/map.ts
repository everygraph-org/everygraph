// SPDX-License-Identifier: Apache-2.0 OR MIT
// Joins the parts: a source, the tiles of the view, their scene, and the pictures of it. What
// stands on the map or beside it is a tool, which has the handle and nothing else.

import { forgetWidths, Labels, type LabelPlace, type LabelStyle, type Plate, type Under } from "../draw/labels.ts";
import { leastInk, raised } from "../draw/contrast.ts";
import { markerBoxes, mostMarkers } from "../draw/markers.ts";
import { Renderer, type Colours, type Frame, type Rgb } from "../draw/renderer.ts";
import { CLOSER } from "../format/directory.ts";
import type { Tile } from "../format/tile.ts";
import { INK, LIT_INK, type Area, type Drawn, type Far, type Line, type LineLayer, type LineRule, type Lit, type Overview, type Placed } from "../links/line.ts";
import { add, restOf } from "../links/amounts.ts";
import type { Main, Split } from "../links/names.ts";
import type { Amount } from "../links/rule.ts";
import type { Sums } from "../links/sums.ts";
import { Loader } from "../load/loader.ts";
import { Parents, readAhead } from "../load/parents.ts";
import { Tries } from "../load/tries.ts";
import { linesFor, ringsFor, sceneOf, type Discs, type Lines, type Rings, type Scene } from "../scene/scene.ts";
import type { Source } from "../source/source.ts";
import { nameOf, short, writtenAmount, type Called } from "../words.ts";
import {
  fade, fit, flight, isSameThing, kept, NODE_PX, scaleOf, toMap, toScreen, type Camera, type Entity, type Flight, type Limits, type Size,
  type Disc, type ViewState, zoomIn,
} from "../view/view.ts";

/** Where an entity is on the screen: a node as large as it is drawn. */
export interface Place extends Entity {
  readonly x: number;
  readonly y: number;
  readonly r: number;
}

/** At the border, what links of the selection lead to outside the view; or the selection itself when it is outside. */
export interface Marker extends Plate {
  readonly entity: Entity;
  readonly called: Called;
  /** The end that it stands for; null for the selection. */
  readonly end: Far | null;
}

/** What is selected, with all its links. */
export interface Selected extends Lit {
  readonly entity: Entity;
  /** Undefined while it is not known. */
  readonly called: Called | undefined;
  /** The strongest first; undefined while a name is not known. */
  readonly markers: readonly Marker[] | undefined;
  /** Of its links, how much has a line, how much is in the markers, and how much is in the list of its ends alone. */
  readonly drawn: Amount;
  readonly marked: Amount;
  readonly rest: Amount;
}

/** What the last picture has; of a moving view, what it has at rest. */
export interface Shown {
  readonly regions: readonly Place[];
  readonly nodes: readonly Place[];
  readonly labels: readonly LabelPlace[];
  /** What is written over them: the markers, then the amounts of the strongest lines that are lit. */
  readonly plates: readonly Plate[];
  /** Those of the zoom with both ends in the view, but for the dashes. */
  readonly lines: readonly Line[];
  /** The degree of a node under the pointer that has more links than are lit; null for any other thing. */
  readonly degree: bigint | null;
  /** How much of the graph the lines show; null while the view moves or loads, where a part of it failed, and for a map without links. */
  readonly sums: Sums | null;
  /** Null while nothing is selected, or its links are not known. */
  readonly selected: Selected | null;
  /** Whether all that the view needs is there, or failed. */
  readonly isSettled: boolean;
  /** Why a part of it is not there. */
  readonly failure: unknown;
}

/** A camera alone moves the view there; a goal alone flies there. */
export type Change = Partial<ViewState>;

export interface MapHandle {
  readonly source: Source;
  readonly state: ViewState;
  readonly shown: Shown;
  readonly size: Size;
  /** The view that has the whole map. */
  readonly home: Camera;
  /** How far one may go out and in. */
  readonly limits: Limits;
  /** The pictures are computed without a graphics card. */
  readonly isSoftware: boolean;
  /** A step is one to go back to; a move goes on with the last one. */
  set(change: Change, how: "step" | "move"): void;
  /** Calls the listener after each picture, and when what is asked for changes, until the function that it gives is called. */
  on(listener: () => void): () => void;
  /** The regions of the whole map and what joins them; undefined until it is known, and then the listeners are called, as for all below. Null for a map without a node. */
  readonly overview: Overview | null | undefined;
  /** The regions that hold the middle of the view, or of the one that it flies to, and fill a part of it, from the outermost one in; none while the whole map is in view. */
  readonly way: readonly Placed[] | undefined;
  /** What a region or a node is called. */
  called(entity: Entity): Called | undefined;
  /** The outermost region that holds a node and not all of them, 0 for none. */
  homeOf(node: number): number | undefined;
  /** The main nodes of a region. */
  mains(region: number): readonly Main[] | undefined;
  /** How strong the split of a region into smaller ones is, 0 for the whole map; null where nobody computed it. */
  split(region: number): Split | null | undefined;
  /** What is seen at a point of the map, in pixels from its top left. */
  at(x: number, y: number): Entity | Line | null;
}

/** A tool fills its place, and gives what ends it. */
export type Tool = (map: MapHandle, place: HTMLElement) => () => void;

export interface MapOptions {
  /** Which lines are drawn; none without it. */
  readonly links?: LineRule | undefined;
  readonly keepBytes: number;
  readonly tools: readonly Tool[];
  /** Ends the wait for the first tile. */
  readonly signal?: AbortSignal | undefined;
}

/** The least time from one goal of a moving view to the next that asks for tiles. */
const ASK_MS = 120;
/** So long after its last move a view is at rest. */
const REST_MS = 150;
/** Pixels around the whole map: a name hangs below its node. */
const MARGIN = 32;

/** Draws a map in an element until it is stopped; null when the browser has no WebGL 2. */
export async function showMap(place: HTMLElement, source: Source, options: MapOptions): Promise<{ map: MapHandle; stop: () => void } | null> {
  const canvases = ["ground", "labels"].map((name) => {
    const canvas = document.createElement("canvas");
    canvas.className = name;
    return canvas;
  }) as [HTMLCanvasElement, HTMLCanvasElement];
  readAhead(source, options.signal);
  const top = await source.tile(0, 0, 0, options.signal);
  if (top === null) throw new Error("the map has no tile of zoom 0");
  const renderer = Renderer.on(canvases[0]);
  if (renderer === null) return null;
  try {
    const map = new DrawnMap(place, canvases, renderer, source, top, options);
    return { map, stop: () => map.stop() };
  } catch (e) {
    renderer.stop();
    throw e;
  }
}

/** A region is on the way to where one is when it is so wide, a part of the shorter side of the view. */
const WAY_PART = 0.4;

const NO_LINES: Drawn = { lines: [], bandsEnd: new Map(), loops: [] };

const isSame = (a: Camera, b: Camera): boolean => a.x === b.x && a.y === b.y && a.zoom === b.zoom;

const discAt = ({ place }: Discs, i: number) => ({ x: place[3 * i]!, y: place[3 * i + 1]!, r: place[3 * i + 2]! });

/** The discs that zoom 0 shows, which the top tile has; of a map without any, its square. */
function homeDiscs(source: Source, top: Tile) {
  const { regions, nodes } = sceneOf([top], source.about, () => undefined, NO_LINES);
  const isThere = ({ zooms }: Discs, i: number): boolean => zooms[4 * i] === 0 && zooms[4 * i + 2]! > 0;
  const discs = [regions, nodes].flatMap((list) =>
    Array.from({ length: list.count }, (_, i) => i).filter((i) => isThere(list, i)).map((i) => discAt(list, i)));
  return discs.length > 0 ? discs : [{ x: 0.5, y: 0.5, r: 0.5 }];
}

class DrawnMap implements MapHandle {
  readonly source: Source;
  readonly #place: HTMLElement;
  /** The part of it that the map has. */
  readonly #stage: HTMLElement;
  readonly #labels: Labels;
  readonly #renderer: Renderer;
  readonly #links: LineLayer | undefined;
  readonly #loader: Loader;
  readonly #parents: Parents;
  readonly #tries = new Tries(() => this.#askAgain());
  readonly #homeDiscs: ReturnType<typeof homeDiscs>;
  readonly #listeners = new Set<() => void>();
  readonly #ends: (() => void)[] = [];
  readonly #duration: number;
  readonly #labelMs: number;
  #state: ViewState;
  #size: Size;
  #colours: Colours;
  /** With this ink a line is seen on the canvas, and whether the reader asked that every one is. */
  readonly #seenInk: number;
  readonly #hasContrast: boolean;
  #style: LabelStyle;
  #scene: Scene | null = null;
  /** Whether the tools have not asked yet for what they show with this scene. */
  #isSceneNew = false;
  /** What is lit with the pointer on this scene; undefined until it is asked for. */
  #lit: { readonly lit: Lit & { readonly list: Lines | null }; readonly camera: Camera } | null | undefined;
  /** The selection with its markers; undefined until it is asked for. */
  #selected: Selected | null | undefined;
  /** The rings over this scene; null until they are asked for. */
  #rings: Rings | null = null;
  #placed: readonly LabelPlace[] = [];
  #shown: Shown | null = null;
  #flight: { readonly way: Flight; readonly from: number; readonly ms: number } | null = null;
  /** Where the last picture was drawn from. */
  #last: Camera | null = null;
  #frame = 0;
  /** Whether the next picture has more than labels that come and go. */
  #isStale = true;
  #asked = -Infinity;
  /** The timer of the next question, or 0. */
  #asking = 0;
  #resting = 0;

  constructor(
    place: HTMLElement, canvases: [HTMLCanvasElement, HTMLCanvasElement], renderer: Renderer, source: Source,
    top: Tile, { links, keepBytes, tools }: MapOptions,
  ) {
    this.source = source;
    this.#place = place;
    this.#renderer = renderer;
    this.#homeDiscs = homeDiscs(source, top);
    this.#labels = new Labels(canvases[1].getContext("2d")!);
    const stage = document.createElement("div");
    stage.className = "stage";
    stage.append(...canvases);
    place.replaceChildren(stage);
    this.#stage = stage;
    this.#size = this.#measure();
    const { colours, style, duration, labelMs, hasContrast } = lookOf(place);
    [this.#colours, this.#style, this.#duration, this.#labelMs, this.#hasContrast] = [colours, style, duration, labelMs, hasContrast];
    this.#seenInk = leastInk(colours.canvas, colours.ink);
    this.#state = { camera: this.home, goal: this.home, pointer: null, selection: null, links: "automatic" };
    const changed = (): void => {
      this.#scene = null;
      this.#tries.see(this.#isMissing);
      this.#draw();
    };
    this.#loader = new Loader(source, top, keepBytes, () => {
      this.#parents.retry();
      this.#links?.retry();
      changed();
    });
    this.#parents = new Parents(source, changed);
    this.#links = links?.(source, changed);

    const sizes = new ResizeObserver(() => this.#resize());
    sizes.observe(stage);
    const fonts = (): void => {
      forgetWidths();
      this.#draw();
    };
    document.fonts.addEventListener("loadingdone", fonts);
    const online = (): void => this.#tries.restart(this.#isMissing);
    const seen = (): void => {
      if (document.visibilityState === "visible") online();
    };
    document.addEventListener("visibilitychange", seen);
    window.addEventListener("online", online);
    this.#ends.push(
      () => sizes.disconnect(), () => document.fonts.removeEventListener("loadingdone", fonts),
      () => document.removeEventListener("visibilitychange", seen), () => window.removeEventListener("online", online),
    );
    for (const tool of tools) {
      const own = document.createElement("div");
      place.append(own);
      this.#ends.push(tool(this, own));
    }
    // The tools took their room.
    this.#size = this.#measure();
    this.#state = { ...this.#state, camera: this.home, goal: this.home };
    this.#ask();
    this.#draw();
  }

  get state(): ViewState {
    return this.#state;
  }
  get size(): Size {
    return this.#size;
  }
  get home(): Camera {
    const { width, height } = this.#size;
    const all = fit(this.#homeDiscs, this.#size, Math.min(MARGIN, width / 8, height / 8));
    return { ...all, zoom: Math.min(all.zoom, this.#closest) };
  }
  get #closest(): number {
    return this.source.about.maxZoom + CLOSER;
  }
  get isSoftware(): boolean {
    return this.#renderer.isSoftware;
  }
  get shown(): Shown {
    return this.#shown ??= this.#see();
  }

  set({ camera, goal, pointer, selection, links }: Change, _how: "step" | "move"): void {
    const { limits } = this;
    const before = this.#state;
    if (camera !== undefined) {
      const now = kept(camera, limits);
      if (this.#flight !== null || !isSame(now, before.camera)) {
        this.#flight = null;
        this.#state = { ...this.#state, camera: now, goal: now };
        this.#ask();
      }
    } else if (goal !== undefined && !isSame(kept(goal, limits), before.goal)) {
      const to = kept(goal, limits);
      const way = flight(this.#state.camera, to, this.#size);
      // A far place takes longer, and none takes long.
      const ms = this.#duration * Math.min(Math.max(way.length, 1), 4);
      this.#flight = ms > 0 ? { way, from: performance.now(), ms } : null;
      this.#state = { ...this.#state, goal: to, camera: ms > 0 ? this.#state.camera : to };
      this.#asked = -Infinity;
      this.#ask();
    }
    if (pointer !== undefined && !isSameThing(pointer, before.pointer)) {
      this.#state = { ...this.#state, pointer };
      this.#forgetPointed();
    }
    if (selection !== undefined && !isSameThing(selection, before.selection)) {
      this.#state = { ...this.#state, selection };
      this.#forgetPointed();
      if (this.#state.links !== "automatic") this.#scene = null;
    }
    if (links !== undefined && links !== before.links) {
      this.#state = { ...this.#state, links };
      this.#scene = null;
    }
    if (this.#state !== before) this.#draw();
  }

  on(listener: () => void): () => void {
    this.#listeners.add(listener);
    return () => void this.#listeners.delete(listener);
  }

  at(x: number, y: number): Entity | Line | null {
    const over = this.#placed.findLast(({ left, top, width, height }) =>
      left <= x && x <= left + width && top <= y && y <= top + height);
    const said = over && { kind: over.label.kind, id: over.label.id };
    if (said !== undefined && !over!.isOnBox) return said;
    const scene = this.#theScene();
    const found = this.#renderer.pick(scene, this.#theFrame(false), x, y);
    // A box lies over nodes, which the pointer still reaches.
    if (said !== undefined && found?.kind !== "node") return said;
    if (found === null) return null;
    if (found.kind === "line") return scene.lines.list[found.at]!;
    return { kind: found.kind, id: (found.kind === "node" ? scene.nodes : scene.regions).id[found.at]! };
  }

  get overview(): Overview | null | undefined {
    return this.#links === undefined ? null : this.#links.overview;
  }

  get way(): readonly Placed[] | undefined {
    const { goal } = this.#state;
    const [k, { width, height }] = [scaleOf(goal.zoom), this.#size];
    // Who sees the whole map is in none of its groups, however large the one in the middle is.
    const [across, down] = [width / 2 / k, height / 2 / k];
    if (this.#homeDiscs.every(({ x, y, r }) => Math.abs(x - goal.x) + r <= across && Math.abs(y - goal.y) + r <= down)) return [];
    return this.#links === undefined ? [] : this.#links.way(goal, WAY_PART * Math.min(across, down));
  }

  homeOf(node: number): number | undefined {
    return this.#links?.homeOf(node);
  }

  mains(region: number): readonly Main[] | undefined {
    return this.#links?.mains(region);
  }

  split(region: number): Split | null | undefined {
    return this.#links?.split(region);
  }

  called(entity: Entity): Called | undefined {
    return this.#links?.called(entity);
  }

  stop(): void {
    this.#tries.stop();
    this.#loader.stop();
    this.#parents.stop();
    this.#links?.stop();
    for (const end of this.#ends.reverse()) end();
    cancelAnimationFrame(this.#frame);
    clearTimeout(this.#asking);
    clearTimeout(this.#resting);
    this.#listeners.clear();
    this.#renderer.stop();
    this.#place.replaceChildren();
  }

  get limits(): Limits {
    return { least: this.home.zoom, most: this.#closest };
  }

  #measure(): Size {
    return { width: Math.max(this.#stage.clientWidth, 1), height: Math.max(this.#stage.clientHeight, 1) };
  }

  #resize(): void {
    const [{ camera, goal }, home, size] = [this.#state, this.home, this.#measure()];
    if (size.width === this.#size.width && size.height === this.#size.height) return;
    this.#size = size;
    // The whole map stays whole.
    this.set({ camera: isSame(goal, home) ? this.home : this.#flight === null ? camera : goal }, "move");
    // Also where the camera is the same, the picture and its tiles are of another size.
    this.#ask();
    this.#draw();
  }

  /** Asks for the tiles of the goal, now or as soon as it may. */
  #ask(): void {
    clearTimeout(this.#asking);
    this.#asking = 0;
    const wait = this.#asked + ASK_MS - performance.now();
    if (wait > 0) {
      this.#asking = window.setTimeout(() => {
        this.#ask();
        // Every tile may be there, and then no picture follows.
        this.#tell();
      }, wait);
      return;
    }
    this.#asked = performance.now();
    if (this.#loader.want(this.#state.goal, this.#size)) this.#parents.renew();
    this.#tries.restart(this.#isMissing);
  }

  get #isMissing(): boolean {
    return this.#loader.held.isMissing || this.#parents.isMissing || (this.#links?.isMissing ?? false);
  }

  /** Asks once more for what failed. */
  #askAgain(): void {
    this.#parents.retry();
    this.#links?.retry();
    this.#loader.want(this.#state.goal, this.#size);
    this.#scene = null;
    this.#draw();
  }

  /** Draws the next picture, one for all that changes before it. */
  #draw(): void {
    this.#isStale = true;
    this.#next();
  }

  #next(): void {
    if (this.#frame === 0) this.#frame = requestAnimationFrame((now) => this.#paint(now));
  }

  #paint(now: number): void {
    this.#frame = 0;
    const isStale = this.#isStale;
    this.#isStale = false;
    if (this.#flight !== null) {
      const { way, from, ms } = this.#flight;
      const t = Math.min(Math.max((now - from) / ms, 0), 1);
      // It starts and ends at rest.
      this.#state = { ...this.#state, camera: way.at(t * t * (3 - 2 * t)) };
      if (t === 1) this.#flight = null;
      else this.#draw();
    }
    const scene = this.#theScene();
    if (isStale) {
      const { camera } = this.#state;
      const isCoarse = this.isSoftware && this.#last !== null && this.#last !== camera;
      this.#last = camera;
      clearTimeout(this.#resting);
      if (isCoarse) this.#resting = window.setTimeout(() => this.#draw(), REST_MS);
      this.#renderer.draw(scene, this.#theFrame(isCoarse));
    }
    this.#placed = this.#labels.draw(scene.labels, this.#style, now, this.#labelMs, this.#theFrame(false), this.#under(scene), this.#theLit()?.amounts ?? [], this.#theSelected()?.markers);
    if (this.#labels.isMoving) this.#next();
    this.#tell();
  }

  #tell(): void {
    this.#shown = null;
    for (const listener of [...this.#listeners]) listener();
    // Not when the scene is made: a pointer can ask for that too, and the tools have asked for nothing then.
    if (this.#isSceneNew) this.#links?.sweep();
    this.#isSceneNew = false;
    // What they asked for may be on its way now.
    this.#shown = null;
  }

  #theScene(): Scene {
    if (this.#scene === null) {
      const { held } = this.#loader;
      const { links, selection } = this.#state;
      // Those of the selection come from them, also while they are not drawn.
      const drawn = links === "automatic" || selection !== null ? this.#links?.of(held) : undefined;
      this.#scene = sceneOf(held.tiles, this.source.about, this.#parents.of, (links === "automatic" ? drawn : undefined) ?? NO_LINES,
        this.#hasContrast ? raised(INK, this.#seenInk) : undefined);
      this.#parents.read();
      this.#isSceneNew = true;
      this.#forgetPointed();
    }
    return this.#scene;
  }

  /** What is drawn for the pointer is to be made again. */
  #forgetPointed(): void {
    this.#lit = undefined;
    this.#rings = null;
    this.#selected = undefined;
  }

  /** The part of the map that a camera has. */
  #box(): Area {
    const [{ camera }, { width, height }] = [this.#state, this.#size];
    return [...toMap(camera, this.#size, 0, 0), ...toMap(camera, this.#size, width, height)];
  }

  /** What is lit with the selection, or else with the pointer, from the scene that is there. */
  #theLit(): (Lit & { readonly list: Lines | null }) | null {
    const { pointer, selection, links, camera } = this.#state;
    // Which ends are in the view depends on the view.
    if (this.#lit && this.#lit.camera !== camera) this.#forgetPointed();
    if (this.#lit === undefined) {
      const what = selection ?? (links === "automatic" ? pointer : null);
      const lit = (what && this.#links?.lit(what.kind === "line" ? what.ends : what, this.#box(), zoomIn(camera))) ?? null;
      const isHidden = links === "none";
      // The others keep their ink where none can be lit.
      const list = lit === null || isHidden || lit.degree !== null || !lit.isHere ? null : linesFor(lit.lines, raised(LIT_INK, this.#seenInk), true);
      this.#lit = lit && { lit: { ...lit, ...(isHidden ? { lines: [], amounts: [] } : {}), list }, camera };
    }
    return this.#lit?.lit ?? null;
  }

  /** The selection, with its markers. */
  #theSelected(): Selected | null {
    const lit = this.#theLit();
    if (this.#selected !== undefined) return this.#selected;
    const { selection: entity, camera, links } = this.#state;
    if (entity === null || lit === null || lit.me === null) return this.#selected = null;
    const { me, isHere, ends, measure } = lit;
    const away = isHere && links !== "none" ? ends.filter(({ where }) => where === "away") : [];
    const inView = ends.reduce((sum, { where, part }) => sum + (where === "here" ? part : 0), 0);
    const said: { readonly entity: Entity; readonly at: Disc; readonly end: Far | null }[] = !isHere ? [{ entity, at: me, end: null }]
      : away.slice(0, mostMarkers(away.map(({ part }) => part), inView, this.#size)).map((end) => ({ entity: end.name, at: end.at, end }));
    const names = said.map(({ entity }) => this.called(entity));
    const middle = isHere ? me : camera;
    const plates = said.map(({ entity, at, end }, i) => {
      const called = names[i];
      const name = called === undefined ? "" : short(nameOf(called));
      const text = end === null ? name : `${name}  ${writtenAmount(end.amount, measure.scale)}`;
      return { entity, called, end, text, at: toScreen(camera, this.#size, at.x, at.y), ...this.#labels.plateOf(text, this.#style) };
    });
    const boxes = markerBoxes(plates, toScreen(camera, this.#size, middle.x, middle.y), this.#size);
    const markers = plates.flatMap(({ entity, called, end, text }, i): Marker[] => (boxes[i] && called ? [{ entity, called, end, text, ...boxes[i] }] : []));
    const whole = lit.total?.amount ?? 0n;
    const sumOf = (all: readonly Far[]): Amount => all.reduce<Amount>((sum, { amount }) => add(sum, amount), typeof whole === "bigint" ? 0n : 0);
    const [drawn, marked] = [sumOf(ends.filter(({ where }) => where === "here")), sumOf(markers.flatMap(({ end }) => end ?? []))];
    return this.#selected = {
      ...lit, entity, called: this.called(entity), markers: names.includes(undefined) ? undefined : markers,
      drawn, marked, rest: restOf(whole, [drawn, marked, lit.unlisted.amount]),
    };
  }

  /** The disc of what is under the pointer. */
  #under({ regions, nodes }: Scene): Under | null {
    const { pointer } = this.#state;
    if (pointer === null || pointer.kind === "line") return null;
    const discs = pointer.kind === "node" ? nodes : regions;
    const at = discs.id.indexOf(pointer.id);
    return at < 0 ? null : { ...pointer, ...discAt(discs, at) };
  }

  #theFrame(isCoarse: boolean): Frame {
    const all = this.#theLit();
    const lit = all?.list ?? null;
    return {
      camera: this.#state.camera, size: this.#size, ratio: window.devicePixelRatio,
      colours: this.#colours, isCoarse, lit, leastInk: this.#hasContrast ? this.#seenInk : 0,
      rings: this.#rings ??= ringsFor(this.#theScene(), this.#state.pointer, lit?.list ?? [], this.#state.selection && (all?.me ?? null)),
    };
  }

  #see(): Shown {
    const { regions, nodes, lines } = this.#theScene();
    const { camera } = this.#state;
    const [k, zoom] = [scaleOf(camera.zoom), zoomIn(camera)];
    const { width, height } = this.#size;
    /** Whether a disc is in the view, in pixels. */
    const isIn = (x: number, y: number, r: number): boolean => {
      const [dx, dy] = [Math.max(-x, x - width, 0), Math.max(-y, y - height, 0)];
      return dx * dx + dy * dy <= r * r;
    };
    // Of a node a line needs the point.
    const isEndIn = ({ x, y, r, isNode }: Line["ends"][number]): boolean => isIn(...toScreen(camera, this.#size, x, y), isNode ? 0 : r * k);
    const seen = (discs: Discs, kind: Entity["kind"]): Place[] => {
      const places: Place[] = [];
      for (let i = 0; i < discs.count; i++) {
        const [zmin, , gone] = discs.zooms.subarray(4 * i);
        if (fade(zoom, zmin!) < 0.5 || fade(zoom, gone!) > 0.5) continue;
        const { x: mx, y: my, r: mr } = discAt(discs, i);
        const [x, y] = toScreen(camera, this.#size, mx, my);
        const r = kind === "node" ? Math.min(mr * k, NODE_PX) : mr * k;
        if (isIn(x, y, r)) places.push({ kind, id: discs.id[i]!, x, y, r });
      }
      return places;
    };
    // What it needs is asked for here, before the layer says whether more comes.
    const sums = (this.#state.links === "automatic" && this.#links?.sums(this.#box(), zoom)) || null;
    const selected = this.#theSelected();
    const parts = [this.#loader.held, this.#parents, ...(this.#links === undefined ? [] : [this.#links])];
    const isSettled = this.#asking === 0 && parts.every(({ isSettled }) => isSettled);
    const failure = parts.find(({ failure }) => failure !== undefined)?.failure;
    return {
      regions: seen(regions, "region"), nodes: seen(nodes, "node"), labels: this.#placed, plates: this.#labels.plates,
      lines: lines.list.filter(({ first, last, isDash, ends }) => first <= zoom && zoom < last && !isDash && ends.every(isEndIn)),
      degree: this.#theLit()?.degree ?? null, selected, isSettled, failure,
      sums: isSettled && failure === undefined && this.#flight === null ? sums : null,
    };
  }
}

/** The colours, the fonts and the times of a flight and of a label, from the tokens that the element has. */
function lookOf(place: HTMLElement): { colours: Colours; style: LabelStyle; duration: number; labelMs: number; hasContrast: boolean } {
  const style = getComputedStyle(place);
  const token = (name: string): string => style.getPropertyValue(name).trim();
  const probe = document.createElement("canvas").getContext("2d")!;
  const rgb = (name: string): Rgb => {
    // The canvas gives every opaque colour as #rrggbb.
    probe.fillStyle = token(name);
    const said = parseInt(String(probe.fillStyle).slice(1), 16);
    return [said >> 16, (said >> 8) & 255, said & 255].map((v) => v / 255) as unknown as Rgb;
  };
  const isDark = style.colorScheme === "dark";
  const isStill = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  const px = token("--text-xs");
  const ms = (name: string): number => {
    // The build may write 320ms as .32s.
    const said = token(name);
    return isStill ? 0 : parseFloat(said) * (said.endsWith("ms") ? 1 : 1000);
  };
  return {
    colours: {
      canvas: rgb("--map-bg"), ink: rgb("--map-ink"), regions: Array.from({ length: 10 }, (_, i) => rgb(`--d${i + 1}`)),
      deepen: isDark ? 0.07 : 0,
    },
    style: {
      canvas: token("--map-bg"), ink: token("--map-ink"), soft: token("--ink-2"),
      name: `${token("--weight-semibold")} ${px} ${token("--font-sans")}`, node: `${px} ${token("--font-sans")}`,
      figure: `${px} ${token("--font-mono")}`,
    },
    duration: ms("--dur-slow"), labelMs: ms("--dur-base"),
    hasContrast: window.matchMedia("(prefers-contrast: more)").matches,
  };
}
