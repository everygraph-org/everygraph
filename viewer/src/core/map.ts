// SPDX-License-Identifier: Apache-2.0 OR MIT
// Joins the parts: a source, the tiles of the view, their scene, and the pictures of it. What
// stands on the map or beside it is a tool, which has the handle and nothing else.

import { forgetWidths, Labels, type LabelPlace, type LabelStyle, type Under } from "../draw/labels.ts";
import { Renderer, type Colours, type Frame, type Rgb } from "../draw/renderer.ts";
import { CLOSER } from "../format/directory.ts";
import type { Tile } from "../format/tile.ts";
import type { Drawn, Line, LineLayer, LineRule, Lit } from "../links/line.ts";
import type { Sums } from "../links/sums.ts";
import { Loader } from "../load/loader.ts";
import { Parents, readAhead } from "../load/parents.ts";
import { Tries } from "../load/tries.ts";
import { linesFor, ringsFor, sceneOf, type Discs, type Lines, type Rings, type Scene } from "../scene/scene.ts";
import type { Source } from "../source/source.ts";
import {
  fade, fit, flight, isSameThing, kept, NODE_PX, scaleOf, toMap, toScreen, type Camera, type Entity, type Flight, type Limits, type Size,
  type ViewState, zoomIn,
} from "../view/view.ts";

/** Where an entity is on the screen: a node as large as it is drawn. */
export interface Place extends Entity {
  readonly x: number;
  readonly y: number;
  readonly r: number;
}

/** What the last picture has; of a moving view, what it has at rest. */
export interface Shown {
  readonly regions: readonly Place[];
  readonly nodes: readonly Place[];
  readonly labels: readonly LabelPlace[];
  /** The degree of a node under the pointer that has more links than are lit; null for any other thing. */
  readonly degree: bigint | null;
  /** How much of the graph the lines show; null while the view moves or loads, where a part of it failed, and for a map without links. */
  readonly sums: Sums | null;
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

const NO_LINES: Drawn = { lines: [], bandsEnd: new Map() };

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
  #style: LabelStyle;
  #scene: Scene | null = null;
  /** What is lit with the pointer on this scene; undefined until it is asked for. */
  #lit: (Lit & { readonly list: Lines | null }) | null | undefined;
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
    const { colours, style, duration, labelMs } = lookOf(place);
    [this.#colours, this.#style, this.#duration, this.#labelMs] = [colours, style, duration, labelMs];
    this.#state = { camera: this.home, goal: this.home, pointer: null };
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
    this.#ask();
    this.#draw();
    for (const tool of tools) {
      const own = document.createElement("div");
      place.append(own);
      this.#ends.push(tool(this, own));
    }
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

  set({ camera, goal, pointer }: Change, _how: "step" | "move"): void {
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
    this.#placed = this.#labels.draw(scene.labels, this.#style, now, this.#labelMs, this.#theFrame(false), this.#under(scene), this.#theLit()?.amounts ?? []);
    if (this.#labels.isMoving) this.#next();
    this.#tell();
  }

  #tell(): void {
    this.#shown = null;
    for (const listener of [...this.#listeners]) listener();
  }

  #theScene(): Scene {
    if (this.#scene === null) {
      const { held } = this.#loader;
      this.#scene = sceneOf(held.tiles, this.source.about, this.#parents.of, this.#links?.of(held) ?? NO_LINES);
      this.#parents.read();
      this.#forgetPointed();
    }
    return this.#scene;
  }

  /** What is drawn for the pointer is to be made again. */
  #forgetPointed(): void {
    this.#lit = undefined;
    this.#rings = null;
  }

  /** What is lit with the pointer, from the scene that is there. */
  #theLit(): (Lit & { readonly list: Lines | null }) | null {
    if (this.#lit === undefined) {
      const { pointer } = this.#state;
      const lit = this.#links?.lit(pointer?.kind === "line" ? pointer.ends : pointer) ?? null;
      // The others keep their ink where none can be lit.
      this.#lit = lit && { ...lit, list: lit.degree === null ? linesFor(lit.lines) : null };
    }
    return this.#lit;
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
    const lit = this.#theLit()?.list ?? null;
    return {
      camera: this.#state.camera, size: this.#size, ratio: window.devicePixelRatio,
      colours: this.#colours, isCoarse, lit,
      rings: this.#rings ??= ringsFor(this.#theScene(), this.#state.pointer, lit?.list ?? []),
    };
  }

  #see(): Shown {
    const { regions, nodes } = this.#theScene();
    const { camera } = this.#state;
    const [k, zoom] = [scaleOf(camera.zoom), zoomIn(camera)];
    const { width, height } = this.#size;
    const seen = (discs: Discs, kind: Entity["kind"]): Place[] => {
      const places: Place[] = [];
      for (let i = 0; i < discs.count; i++) {
        const [zmin, , gone] = discs.zooms.subarray(4 * i);
        if (fade(zoom, zmin!) < 0.5 || fade(zoom, gone!) > 0.5) continue;
        const { x: mx, y: my, r: mr } = discAt(discs, i);
        const [x, y] = toScreen(camera, this.#size, mx, my);
        const r = kind === "node" ? Math.min(mr * k, NODE_PX) : mr * k;
        const [dx, dy] = [Math.max(-x, x - width, 0), Math.max(-y, y - height, 0)];
        if (dx * dx + dy * dy < r * r) places.push({ kind, id: discs.id[i]!, x, y, r });
      }
      return places;
    };
    const box = [...toMap(camera, this.#size, 0, 0), ...toMap(camera, this.#size, width, height)] as const;
    // What it needs is asked for here, before the layer says whether more comes.
    const sums = this.#links?.sums(box, zoom) ?? null;
    const parts = [this.#loader.held, this.#parents, ...(this.#links === undefined ? [] : [this.#links])];
    const isSettled = this.#asking === 0 && parts.every(({ isSettled }) => isSettled);
    const failure = parts.find(({ failure }) => failure !== undefined)?.failure;
    return {
      regions: seen(regions, "region"), nodes: seen(nodes, "node"), labels: this.#placed,
      degree: this.#theLit()?.degree ?? null, isSettled, failure,
      sums: isSettled && failure === undefined && this.#flight === null ? sums : null,
    };
  }
}

/** The colours, the fonts and the times of a flight and of a label, from the tokens that the element has. */
function lookOf(place: HTMLElement): { colours: Colours; style: LabelStyle; duration: number; labelMs: number } {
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
      canvas: rgb("--map-bg"), ink: rgb("--map-ink"), regions: ["--d1", "--d2", "--d3", "--d4", "--d5", "--d10"].map(rgb),
      deepen: isDark ? 0.07 : 0,
    },
    style: {
      canvas: token("--map-bg"), ink: token("--map-ink"), soft: token("--ink-2"),
      name: `${token("--weight-semibold")} ${px} ${token("--font-sans")}`, node: `${px} ${token("--font-sans")}`,
      figure: `${px} ${token("--font-mono")}`,
    },
    duration: ms("--dur-slow"), labelMs: ms("--dur-base"),
  };
}
