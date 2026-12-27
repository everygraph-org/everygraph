// SPDX-License-Identifier: Apache-2.0 OR MIT
// Joins the parts: a source, the tiles of the view, their scene, and the pictures of it. What
// stands on the map or beside it is a tool, which has the handle and nothing else.

import { forgetWidths, Labels, type LabelPlace, type LabelStyle } from "../draw/labels.ts";
import { Renderer, type Colours, type Frame, type Rgb } from "../draw/renderer.ts";
import type { Line, LineRule } from "../links/line.ts";
import { Loader } from "../load/loader.ts";
import { sceneOf, type Discs, type Scene } from "../scene/scene.ts";
import type { Source } from "../source/source.ts";
import {
  fade, fit, flight, kept, NODE_PX, scaleOf, toScreen, type Camera, type Entity, type Flight, type Limits, type Size,
  type ViewState,
} from "../view/view.ts";

/** Where an entity is on the screen: a node as large as it is drawn. */
export interface Place extends Entity {
  readonly x: number;
  readonly y: number;
  readonly r: number;
}

/** What the last picture has. */
export interface Shown {
  readonly regions: readonly Place[];
  readonly nodes: readonly Place[];
  readonly labels: readonly LabelPlace[];
  /** Nodes in the view that are not drawn, to stay fast without a graphics card. */
  readonly leftOut: number;
  /** Whether every tile of the view is there, or failed. */
  readonly isSettled: boolean;
  /** Why a tile of the view is not there. */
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
  readonly links: LineRule;
  readonly keepBytes: number;
  readonly tools: readonly Tool[];
}

/** Without a graphics card a picture has at most so many nodes. */
const SOFTWARE_NODES = 600;
/** The least time from one goal of a moving view to the next that asks for tiles. */
const ASK_MS = 120;
/** So long after its last move a view is at rest. */
const REST_MS = 150;
/** Pixels around the whole map: a name hangs below its node. */
const MARGIN = 32;
/** How much closer than the deepest tiles one may go. */
const CLOSER = 4;

/** Draws a map in an element until it is stopped; null when the browser has no WebGL 2. */
export async function showMap(place: HTMLElement, source: Source, options: MapOptions): Promise<{ map: MapHandle; stop: () => void } | null> {
  const canvases = ["ground", "labels"].map((name) => {
    const canvas = document.createElement("canvas");
    canvas.className = name;
    return canvas;
  }) as [HTMLCanvasElement, HTMLCanvasElement];
  const renderer = Renderer.on(canvases[0]);
  if (renderer === null) return null;
  // The first view has what the top tile has; a map without one is all of its square.
  const { about } = source;
  const top = about.minZoom === 0 ? await source.tile(0, 0, 0) : null;
  const scene = sceneOf(top === null ? [] : [top], about, [], Infinity);
  const map = new DrawnMap(place, canvases, renderer, source, homeDiscs(scene, about.minZoom), options);
  return { map, stop: () => map.stop() };
}

const isSame = (a: Camera, b: Camera): boolean => a.x === b.x && a.y === b.y && a.zoom === b.zoom;

const discAt = ({ place }: Discs, i: number) => ({ x: place[3 * i]!, y: place[3 * i + 1]!, r: place[3 * i + 2]! });

/** The discs that the least zoom shows. */
function homeDiscs({ regions, nodes }: Scene, minZoom: number) {
  const isThere = ({ zooms }: Discs, i: number): boolean => zooms[4 * i]! <= minZoom && zooms[4 * i + 2]! > minZoom;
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
  readonly #links: LineRule;
  readonly #loader: Loader;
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
    discs: ReturnType<typeof homeDiscs>, { links, keepBytes, tools }: MapOptions,
  ) {
    this.source = source;
    this.#place = place;
    this.#renderer = renderer;
    this.#links = links;
    this.#homeDiscs = discs;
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
    this.#loader = new Loader(source, keepBytes, () => {
      this.#scene = null;
      this.#draw();
    });

    const sizes = new ResizeObserver(() => this.#resize());
    sizes.observe(stage);
    const fonts = (): void => {
      forgetWidths();
      this.#draw();
    };
    document.fonts.addEventListener("loadingdone", fonts);
    this.#ends.push(() => sizes.disconnect(), () => document.fonts.removeEventListener("loadingdone", fonts));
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
    const { zoom, ...at } = fit(this.#homeDiscs, this.#size, Math.min(MARGIN, width / 8, height / 8));
    // A map that starts deep is not seen whole: from far its tiles are too many.
    return { ...at, zoom: Math.max(zoom, this.source.about.minZoom - 1) };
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
    if (pointer !== undefined && (pointer?.id !== before.pointer?.id || pointer?.kind !== before.pointer?.kind)) {
      this.#state = { ...this.#state, pointer };
    }
    if (this.#state !== before) this.#draw();
  }

  on(listener: () => void): () => void {
    this.#listeners.add(listener);
    return () => void this.#listeners.delete(listener);
  }

  at(x: number, y: number): Entity | Line | null {
    const label = this.#placed.findLast(({ left, top, width, height }) =>
      left <= x && x <= left + width && top <= y && y <= top + height)?.label;
    if (label !== undefined) return { kind: label.kind, id: label.id };
    const scene = this.#theScene();
    const found = this.#renderer.pick(scene, this.#theFrame(false), x, y);
    if (found === null) return null;
    if (found.kind === "line") return scene.lines.list[found.at]!;
    return { kind: found.kind, id: (found.kind === "node" ? scene.nodes : scene.regions).id[found.at]! };
  }

  stop(): void {
    this.#loader.stop();
    for (const end of this.#ends.reverse()) end();
    cancelAnimationFrame(this.#frame);
    clearTimeout(this.#asking);
    clearTimeout(this.#resting);
    this.#listeners.clear();
    this.#place.replaceChildren();
  }

  get limits(): Limits {
    const { zoom } = this.home;
    return { least: zoom, most: Math.max(this.source.about.maxZoom, zoom) + CLOSER };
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
    this.#loader.want(this.#state.goal, this.#size);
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
    this.#placed = this.#labels.draw(scene.labels, this.#style, now, this.#labelMs, this.#theFrame(false));
    if (this.#labels.isMoving) this.#next();
    this.#tell();
  }

  #tell(): void {
    this.#shown = null;
    for (const listener of [...this.#listeners]) listener();
  }

  #theScene(): Scene {
    if (this.#scene === null) {
      const { tiles } = this.#loader.held;
      this.#scene = sceneOf(tiles, this.source.about, this.#links(tiles), this.isSoftware ? SOFTWARE_NODES : Infinity);
    }
    return this.#scene;
  }

  #theFrame(isCoarse: boolean): Frame {
    return {
      camera: this.#state.camera, size: this.#size, ratio: window.devicePixelRatio, minZoom: this.source.about.minZoom,
      colours: this.#colours, pointer: this.#state.pointer, isCoarse,
    };
  }

  #see(): Shown {
    const { regions, nodes } = this.#theScene();
    const { camera } = this.#state;
    const [k, zoom] = [scaleOf(camera.zoom), Math.max(camera.zoom, this.source.about.minZoom)];
    const { width, height } = this.#size;
    const seen = (discs: Discs, kind: Entity["kind"], from: number, to: number): Place[] => {
      const places: Place[] = [];
      for (let i = from; i < to; i++) {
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
    const { isSettled, failure } = this.#loader.held;
    return {
      regions: seen(regions, "region", 0, regions.count), nodes: seen(nodes, "node", 0, nodes.count), labels: this.#placed,
      leftOut: seen(nodes, "node", nodes.count, nodes.id.length).length,
      isSettled: isSettled && this.#asking === 0, failure,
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
      name: `${token("--weight-semibold")} ${px} ${token("--font-sans")}`, figure: `${px} ${token("--font-mono")}`,
    },
    duration: ms("--dur-slow"), labelMs: ms("--dur-base"),
  };
}
