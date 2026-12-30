// SPDX-License-Identifier: Apache-2.0 OR MIT
// Joins the parts: a source, the tiles of the view, their scene, and the pictures of it. What
// stands on the map or beside it is a tool, which has the handle and nothing else.

import { forgetWidths, Labels, type LabelPlace, type LabelStyle, type Plate, type Under } from "../draw/labels.ts";
import { leastInk, raised } from "../draw/contrast.ts";
import { figureOf } from "../draw/figure.ts";
import { markerBoxes, mostMarkers } from "../draw/markers.ts";
import { Renderer, type Colours, type Frame, type Rgb } from "../draw/renderer.ts";
import { sheetOf, type Sheet, type SheetSaid } from "../draw/sheet.ts";
import { CLOSER } from "../format/directory.ts";
import type { Tile } from "../format/tile.ts";
import { INK, LIT_INK, type Area, type Drawn, type Far, type Line, type LineLayer, type LineRule, type Lit, type Overview, type Placed } from "../links/line.ts";
import { add, restOf } from "../links/amounts.ts";
import type { Key } from "../links/colour.ts";
import type { Main, Split } from "../links/names.ts";
import type { Amount } from "../links/rule.ts";
import { findAll, type AllHits, type Finder } from "../links/search.ts";
import { isInBox, type Sums } from "../links/sums.ts";
import type { Thing, Way } from "../links/things.ts";
import type { Together } from "../links/together.ts";
import { NO_VALUE, tokenOf } from "../links/values.ts";
import { Loader } from "../load/loader.ts";
import { Parents, readAhead } from "../load/parents.ts";
import { Tries } from "../load/tries.ts";
import { linesFor, ringsFor, sceneOf, type Discs, type Lines, type Ringed, type Rings, type Scene } from "../scene/scene.ts";
import type { Source } from "../source/source.ts";
import { nameOf, writtenAmount, type Called } from "../words.ts";
import { clean, isSameSelection, oneOf, resolved } from "../view/selection.ts";
import {
  fade, fit, flight, isSameThing, kept, NODE_PX, scaleOf, toMap, toScreen, type Camera, type Entity, type Flight, type Limits, type Size,
  type Disc, type Pointed, type ViewState, zoomIn, type ColourChoice,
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

/** The one thing that is selected, with all its links. */
export interface Selected extends Lit {
  readonly entity: Entity;
  /** Undefined while it is not known. */
  readonly called: Called | undefined;
  /** Those of its links, the strongest first, or its own; undefined while a name is not known. */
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
  /** Null while not one thing is selected, or its links are not known. */
  readonly selected: Selected | null;
  /** On the border: those of the one thing that is selected, or of several each that is outside the view. */
  readonly markers: readonly Marker[];
  /** Whether all that the view needs is there, or failed. */
  readonly isSettled: boolean;
  /** Whether the last picture was of this state: until then the labels are those of the one before. */
  readonly isDrawn: boolean;
  /** Why a part of it is not there. */
  readonly failure: unknown;
}

/** A camera alone moves the view there; a goal alone flies there. A pointer is the focus of the keyboard only if it says so. */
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
  /** The browser took the graphics away, until it gives them back. */
  readonly isLost: boolean;
  /** A step is one to go back to; a move goes on with the last one. */
  set(change: Change, how: "step" | "move"): void;
  /**
   * Begins a change that waits for what is read: the function that it gives says whether that may still
   * be made. After a later step it may not, nor after a later one of these that is a step.
   */
  begin(how: "step" | "move"): () => boolean;
  /** Calls the listener at each step with the state before it, until the function that it gives is called. */
  onStep(listener: (before: ViewState) => void): () => void;
  /** Calls the listener after each picture, and when what is asked for changes, until the function that it gives is called. */
  on(listener: () => void): () => void;
  /** The regions of the whole map and what joins them; undefined until it is known, and then the listeners are called, as for all below. Null for a map without a node. */
  readonly overview: Overview | null | undefined;
  /** The regions that hold the middle of the view, or of the one that it flies to, and fill a part of it, from the outermost one in; none while the whole map is in view. */
  readonly way: readonly Placed[] | undefined;
  /** The innermost region of at least this radius that holds the middle of the view; null for the whole map. */
  around(least: number): Placed | null | undefined;
  /** What a region or a node is called. */
  called(entity: Entity): Called | undefined;
  /** Where it is in the tree of the map, also what is not drawn; the region 0 is the whole map. */
  thing(entity: Entity): Thing | undefined;
  /** Its disc, as the tiles have it or else as the tree has it, which knows no radius of a node. */
  disc(entity: Entity): Disc | undefined;
  /** What is there from a thing or the whole map in the tree; null for nothing. */
  next(entity: Entity, way: Way): Promise<Thing | null>;
  /** The discs of all that is in the region around it, itself among them, or of that region; none stands for the whole map. */
  beside(entity: Entity): Promise<readonly Disc[]>;
  /** The thing that an address calls so; null when the map has none. */
  find(key: string): Promise<Thing | null>;
  /** The nodes of the selection, each once, and how much is in them and leaves them. */
  readonly together: Together | undefined;
  /** The outermost region that holds a node and not all of them, 0 for none. */
  homeOf(node: number): number | undefined;
  /** The main nodes of a region. */
  mains(region: number): readonly Main[] | undefined;
  /** How strong the split of a region into smaller ones is, 0 for the whole map; null where nobody computed it. */
  split(region: number): Split | null | undefined;
  /** While a layer colours the map, what its colours stand for and how many nodes have each: those of one thing, of the selection, or of the whole map. Null where the file does not say it, and for a level. */
  key(of?: Entity | "selection"): Key | null | undefined;
  /** What the names are of that `search` knows; none for a map without a name. */
  readonly named: readonly Finder["of"][];
  /** The things with a name that has this text in it, the nearest first, how many there are, and whether all names could be read. */
  search(text: string, most: number, stop: AbortSignal): Promise<AllHits>;
  /** The picture as an SVG in the colours of paper, whatever the theme is, with what is said around it. `faces` are the rules of its fonts, for who draws it outside this page. */
  figure(said: SheetSaid, faces?: string): Sheet;
  /** What is seen at a point of the map, in pixels from its top left; undefined while the browser has the graphics, which alone know it. */
  at(x: number, y: number): Entity | Line | null | undefined;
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

/** How much of its colour a closed disc has inside: of a value it is what one looks at, not the outline. */
const LEVEL_TINT = 0.12;
const LAYER_TINT = 0.4;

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
  /** Null while the browser has taken its graphics away. */
  #renderer: Renderer | null;
  readonly isSoftware: boolean;
  readonly #links: LineLayer | undefined;
  readonly #loader: Loader;
  readonly #parents: Parents;
  readonly #tries = new Tries(() => this.#askAgain());
  readonly #homeDiscs: ReturnType<typeof homeDiscs>;
  readonly #listeners = new Set<() => void>();
  readonly #steps = new Set<(before: ViewState) => void>();
  /** How many steps were made or begun: what was begun before the last one comes too late. */
  #begun = 0;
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
  /** The last scene, and what its colours are of. */
  #before: { readonly scene: Scene; readonly colour: ColourChoice } | null = null;
  /** Whether the tools have not asked yet for what they show with this scene. */
  #isSceneNew = false;
  /** Whether the pointer or the selection went from something of which not all is read. */
  #isLeft = false;
  /** What is lit with the pointer on this scene; undefined until it is asked for. */
  #lit: { readonly lit: Lit & { readonly list: Lines | null }; readonly camera: Camera } | null | undefined;
  /** The selection with its markers; undefined until it is asked for. */
  #selected: Selected | null | undefined;
  /** The markers of several things in the view of this camera; undefined until they are asked for. */
  #markers: { readonly list: readonly Marker[]; readonly camera: Camera } | undefined;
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
    this.isSoftware = renderer.isSoftware;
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
    const { home } = this;
    this.#state = { camera: home, goal: home, pointer: null, isFocus: false, selection: [], links: "automatic", colour: 1, notice: null };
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
    const [ground] = canvases;
    const lost = (event: Event): void => {
      // Without this the browser never gives them back.
      event.preventDefault();
      this.#renderer = null;
      this.#draw();
    };
    // All that is on the screen follows from the state and the tiles, which are here.
    const restored = (): void => {
      this.#renderer = Renderer.on(ground);
      this.#draw();
    };
    ground.addEventListener("webglcontextlost", lost);
    ground.addEventListener("webglcontextrestored", restored);
    this.#ends.push(
      () => ground.removeEventListener("webglcontextlost", lost), () => ground.removeEventListener("webglcontextrestored", restored),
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
    this.set({ camera: this.home }, "move");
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
  get isLost(): boolean {
    return this.#renderer === null;
  }
  get shown(): Shown {
    return this.#shown ??= this.#see();
  }

  set({ camera, goal, pointer, isFocus = false, selection, links, colour, notice }: Change, how: "step" | "move"): void {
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
    if (pointer !== undefined && (!isSameThing(pointer, before.pointer) || isFocus !== before.isFocus)) {
      this.#state = { ...this.#state, pointer, isFocus };
      this.#forgetPointed();
    }
    if (selection !== undefined && !isSameSelection(clean(selection), before.selection)) {
      this.#state = { ...this.#state, selection: clean(selection) };
      this.#forgetPointed();
      if (this.#state.links !== "automatic") this.#scene = null;
    }
    // An answer that is late, never comes or is an error means nothing when one left what it was asked for:
    // after the next picture only what the tools ask for then is kept.
    if ((this.#state.pointer !== before.pointer || this.#state.selection !== before.selection) && this.#links !== undefined && (!this.#links.isSettled || this.#links.failure !== undefined)) {
      this.#links.begin();
      this.#isLeft = true;
    }
    if (links !== undefined && links !== before.links) {
      this.#state = { ...this.#state, links };
      this.#scene = null;
    }
    if (colour !== undefined && colour !== before.colour) {
      this.#state = { ...this.#state, colour };
      this.#scene = null;
    }
    if (notice !== undefined && notice !== before.notice) this.#state = { ...this.#state, notice };
    // What changes nothing is no step: what is still read for a link may come after it.
    if (this.#state === before) return;
    if (how === "step") {
      this.#begun++;
      for (const listener of [...this.#steps]) listener(before);
    }
    this.#draw();
  }

  begin(how: "step" | "move"): () => boolean {
    if (how === "step") this.#begun++;
    const begun = this.#begun;
    return () => begun === this.#begun;
  }

  onStep(listener: (before: ViewState) => void): () => void {
    this.#steps.add(listener);
    return () => void this.#steps.delete(listener);
  }

  on(listener: () => void): () => void {
    this.#listeners.add(listener);
    return () => void this.#listeners.delete(listener);
  }

  at(x: number, y: number): Entity | Line | null | undefined {
    const over = this.#placed.findLast(({ left, top, width, height }) =>
      left <= x && x <= left + width && top <= y && y <= top + height);
    const said = over && { kind: over.label.kind, id: over.label.id };
    if (said !== undefined && !over!.isOnBox) return said;
    if (this.#renderer === null) return said;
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
    return this.#links === undefined ? [] : this.#links.way(goal, WAY_PART * Math.min(across, down), this.#paths);
  }

  /** The regions that are around what is selected, or it. */
  get #paths(): readonly number[] {
    return this.#state.selection.flatMap(({ value }) => this.thing(value)?.path ?? []);
  }

  around(least: number): Placed | null | undefined {
    const way = this.#links === undefined ? [] : this.#links.way(this.#state.goal, least, []);
    return way && (way.at(-1) ?? null);
  }

  thing(entity: Entity): Thing | undefined {
    return this.#links?.thing(entity);
  }

  disc(entity: Entity): Disc | undefined {
    return this.#under(entity) ?? this.thing(entity)?.at;
  }

  next(entity: Entity, way: Way): Promise<Thing | null> {
    return this.#links?.next(entity, way) ?? Promise.resolve(null);
  }

  beside(entity: Entity): Promise<readonly Disc[]> {
    return this.#links?.beside(entity) ?? Promise.resolve([]);
  }

  find(key: string): Promise<Thing | null> {
    return this.#links?.find(key) ?? Promise.resolve(null);
  }

  get together(): Together | undefined {
    const chosen = this.#chosen;
    return chosen && this.#links?.together(...chosen);
  }

  /** The things that are selected, and their nodes together. */
  get #chosen(): Parameters<LineLayer["together"]> | undefined {
    const { selection } = this.#state;
    const things = selection.flatMap(({ value }) => this.thing(value) ?? []);
    if (things.length < selection.length) return undefined;
    return [things, resolved(selection.map(({ join }) => join), things.map(({ from, to }) => [from, to]))];
  }

  key(of?: Entity | "selection"): Key | null | undefined {
    const { colour } = this.#state;
    if (typeof colour === "number") return null;
    if (of === undefined) return this.#links?.key(colour, [], null);
    if (of === "selection") {
      const chosen = this.#chosen;
      return chosen && this.#links?.key(colour, ...chosen);
    }
    const thing = this.thing(of);
    return thing && this.#links?.key(colour, [thing], [[thing.from, thing.to]]);
  }

  get named(): readonly Finder["of"][] {
    return this.#links?.finders.map((finder) => finder.of) ?? [];
  }

  search(text: string, most: number, stop: AbortSignal): Promise<AllHits> {
    return findAll(this.#links?.finders ?? [], text, most, stop);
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

  figure(said: SheetSaid, faces = ""): Sheet {
    const paper = document.createElement("div");
    paper.dataset["theme"] = "light";
    this.#place.append(paper);
    const { colours, style } = lookOf(paper, "--print-paper", "--print-ink");
    const tokens = getComputedStyle(paper);
    const hollow = tokenOf(NO_VALUE);
    const on = document.createElement("canvas").getContext("2d")!;
    const picture = figureOf(this.#theScene(), { ...this.#theFrame(false), colours }, this.#placed, this.#labels.plates, style);
    const sheet = sheetOf(picture, this.#size, said, style, (token) => tokens.getPropertyValue(token ?? hollow).trim(), (text, font) => {
      on.font = font;
      return on.measureText(text).width;
    }, faces);
    paper.remove();
    return sheet;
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
    this.#renderer?.stop();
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
    this.#forgetPointed();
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
    this.#shown = null;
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
      this.#renderer?.draw(scene, this.#theFrame(isCoarse));
    }
    this.#placed = this.#labels.draw(scene.labels, this.#style, now, this.#labelMs, this.#theFrame(false), this.#under(this.#state.pointer), this.#theLit()?.amounts ?? [], this.#theMarkers());
    if (this.#labels.isMoving) this.#next();
    this.#tell();
  }

  #tell(): void {
    this.#shown = null;
    for (const listener of [...this.#listeners]) listener();
    // Not when the scene is made: a pointer can ask for that too, and the tools have asked for nothing then.
    // Who was told that this loads, or that it failed, is told again.
    if ((this.#isSceneNew || this.#isLeft) && this.#links?.sweep(this.#isSceneNew)) this.#next();
    this.#isSceneNew = this.#isLeft = false;
    // What they asked for may be on its way now.
    this.#shown = null;
  }

  #theScene(): Scene {
    if (this.#scene === null) {
      const { held } = this.#loader;
      const { links, selection, colour } = this.#state;
      // Those of the selection come from them, also while they are not drawn.
      const drawn = links === "automatic" || selection.length > 0 ? this.#links?.of(held) : undefined;
      this.#scene = sceneOf(held.tiles, this.source.about, this.#parents.of, (links === "automatic" ? drawn : undefined) ?? NO_LINES,
        this.#hasContrast ? raised(INK, this.#seenInk) : undefined,
        colour === 1 ? undefined : (tile) => this.#links?.painted(tile, colour), this.#before?.colour === colour ? this.#before.scene : null);
      this.#before = { scene: this.#scene, colour };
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
    this.#markers = undefined;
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
      const what = oneOf(selection) ?? (links === "automatic" ? pointer : null);
      // Also for nothing: what was asked for the thing before is left then.
      const lit = this.#links?.lit(what?.kind === "line" ? what.ends : what, this.#box(), zoomIn(camera)) ?? null;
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
    const { selection, camera, links } = this.#state;
    const entity = oneOf(selection);
    if (entity === null || lit === null || lit.me === null) return this.#selected = null;
    const { me, isHere, ends, measure } = lit;
    const away = isHere && links !== "none" ? ends.filter(({ where }) => where === "away") : [];
    const inView = ends.reduce((sum, { where, part }) => sum + (where === "here" ? part : 0), 0);
    const said: { readonly entity: Entity; readonly at: Disc; readonly end: Far | null }[] = !isHere ? [{ entity, at: me, end: null }]
      : away.slice(0, mostMarkers(away.map(({ part }) => part), inView, this.#size)).map((end) => ({ entity: end.name, at: end.at, end }));
    const names = said.map(({ entity }) => this.called(entity));
    const markers = this.#markersOf(said, isHere ? me : camera, measure.scale);
    const whole = lit.total?.amount ?? 0n;
    const sumOf = (all: readonly Far[]): Amount => all.reduce<Amount>((sum, { amount }) => add(sum, amount), typeof whole === "bigint" ? 0n : 0);
    const [drawn, marked] = [sumOf(ends.filter(({ where }) => where === "here")), sumOf(markers.flatMap(({ end }) => end ?? []))];
    return this.#selected = {
      ...lit, entity, called: this.called(entity), markers: names.includes(undefined) ? undefined : markers,
      drawn, marked, rest: restOf(whole, [drawn, marked, lit.unlisted.amount]),
    };
  }

  /** At the border, where the ways from a point of the map to some ends leave the view. */
  #markersOf(ends: readonly { readonly entity: Entity; readonly at: Disc; readonly end: Far | null }[], middle: Pick<Disc, "x" | "y">, scale?: number): Marker[] {
    const { camera } = this.#state;
    const plates = ends.map(({ entity, at, end }) => {
      const called = this.called(entity);
      const name = called === undefined ? "" : nameOf(called, true);
      const text = end === null ? name : `${name}  ${writtenAmount(end.amount, scale)}`;
      return { entity, called, end, text, at: toScreen(camera, this.#size, at.x, at.y), ...this.#labels.plateOf(text, this.#style) };
    });
    const boxes = markerBoxes(plates, toScreen(camera, this.#size, middle.x, middle.y), this.#size);
    return plates.flatMap(({ entity, called, end, text }, i): Marker[] => (boxes[i] && called ? [{ entity, called, end, text, ...boxes[i] }] : []));
  }

  /** Those of the one thing that is selected, or of several each that is outside the view. */
  #theMarkers(): readonly Marker[] {
    const { selection, camera } = this.#state;
    if (selection.length < 2) return this.#theSelected()?.markers ?? [];
    if (this.#markers?.camera !== camera) {
      const isIn = isInBox(this.#box());
      const away = selection.flatMap(({ value }) => {
        const thing = this.thing(value);
        return thing === undefined || isIn(thing.isNode ? { ...thing.at, r: null } : thing.at) ? [] : [{ entity: value, at: thing.at, end: null }];
      });
      this.#markers = { list: this.#markersOf(away, camera), camera };
    }
    return this.#markers.list;
  }

  #ringed(entity: Entity, isNode: boolean, isDashed: boolean): Ringed[] {
    const at = this.disc(entity);
    return at === undefined ? [] : [{ ...entity, x: at.x, y: at.y, r: at.r, isNode, isDashed }];
  }

  /** The disc of what the tiles have. */
  #under(entity: Pointed | null): Under | null {
    if (entity === null || entity.kind === "line") return null;
    const { regions, nodes } = this.#theScene();
    const discs = entity.kind === "node" ? nodes : regions;
    const at = discs.id.indexOf(entity.id);
    return at < 0 ? null : { ...entity, ...discAt(discs, at) };
  }

  #theFrame(isCoarse: boolean): Frame {
    const all = this.#theLit();
    const lit = all?.list ?? null;
    const { pointer, selection, colour } = this.#state;
    return {
      camera: this.#state.camera, size: this.#size, ratio: window.devicePixelRatio,
      colours: this.#colours, isCoarse, lit, leastInk: this.#hasContrast ? this.#seenInk : 0,
      // A layer has a colour for each value, and no lighter one for what is deeper.
      ...(typeof colour === "number" ? { level: colour, tint: LEVEL_TINT } : { level: null, tint: LAYER_TINT }),
      rings: this.#rings ??= ringsFor(
        this.#theScene(), (pointer !== null && pointer.kind !== "line" && this.#ringed(pointer, pointer.kind === "node", false)[0]) || null, lit?.list ?? [],
        selection.flatMap(({ value, join }) => this.#ringed(value, this.thing(value)?.isNode ?? value.kind === "node", join === "and not")),
      ),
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
      degree: this.#theLit()?.degree ?? null, selected, markers: this.#theMarkers(), isSettled, isDrawn: !this.#isStale, failure,
      sums: isSettled && failure === undefined && this.#flight === null ? sums : null,
    };
  }
}

/** The colours, the fonts and the times of a flight and of a label, from the tokens that the element has. */
function lookOf(place: HTMLElement, ground = "--map-bg", ink = "--map-ink"): { colours: Colours; style: LabelStyle; duration: number; labelMs: number; hasContrast: boolean } {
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
      canvas: rgb(ground), ink: rgb(ink), regions: Array.from({ length: NO_VALUE + 1 }, (_, colour) => rgb(tokenOf(colour))),
      deepen: isDark ? 0.07 : 0,
    },
    style: {
      canvas: token(ground), ink: token(ink), soft: token("--ink-2"),
      name: `${token("--weight-semibold")} ${px} ${token("--font-sans")}`, node: `${px} ${token("--font-sans")}`,
      figure: `${px} ${token("--font-mono")}`,
    },
    duration: ms("--dur-slow"), labelMs: ms("--dur-base"),
    hasContrast: window.matchMedia("(prefers-contrast: more)").matches,
  };
}
