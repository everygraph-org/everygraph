// SPDX-License-Identifier: Apache-2.0 OR MIT
// Draws the lists of a scene with WebGL 2, and says what is at a point. Nothing is only here:
// a renderer can be thrown away and made again from the scene.

import type { Discs, Lines, Rings, Scene } from "../scene/scene.ts";
import { scaleOf, zoomIn, type Camera, type Size } from "../view/view.ts";
import {
  LINE_FRAGMENT, LINE_POINTS, LINE_VERTEX, MARK_FRAGMENT, MARK_POINTS, MARK_VERTEX, NODE_FRAGMENT, NODE_VERTEX, REGION_FRAGMENT, REGION_VERTEX, RING_FRAGMENT,
  RING_VERTEX, SCREEN_FRAGMENT, SCREEN_VERTEX,
} from "./shaders.ts";

/** From 0 to 1. */
export type Rgb = readonly [red: number, green: number, blue: number];

export interface Colours {
  readonly canvas: Rgb;
  readonly ink: Rgb;
  /** The nine hues of the regions and the grey, the five steps of a number, and what has no value. */
  readonly regions: readonly Rgb[];
  /** How much nearer to the canvas each deeper region is. */
  readonly deepen: number;
}

export interface Frame {
  readonly camera: Camera;
  readonly size: Size;
  /** Pixels of the screen in one of CSS. */
  readonly ratio: number;
  readonly colours: Colours;
  readonly rings: Rings;
  /** The lines that are lit with it, above every disc; null for none. */
  readonly lit: Lines | null;
  /** The depth from which each deeper region is nearer to the canvas; null where none is. */
  readonly level: number | null;
  /** The part of its colour that a closed disc has inside. */
  readonly tint: number;
  /** No line has less ink. */
  readonly leastInk: number;
  /** The discs of regions and the lines at half the size, and the first nodes alone. */
  readonly isCoarse: boolean;
}

/** What is at a point: a place in the scene's list of its kind. */
export type Picked = { readonly kind: "region" | "line" | "node"; readonly at: number } | null;
const KINDS = [null, "region", "line", "node"] as const;

/** Renderers that compute the pictures without a graphics card. */
const SOFTWARE = /swiftshader|llvmpipe|softpipe|microsoft basic render/i;
/** What the other lines keep of their ink while some are lit. */
const DIM = 0.3;
/** How many nodes a coarse picture has at most. */
const COARSE_NODES = 2400;

interface Program {
  readonly program: WebGLProgram;
  readonly at: (name: string) => WebGLUniformLocation | null;
}

interface Channel {
  readonly buffer: WebGLBuffer;
  readonly parts: number;
  readonly isWhole: boolean;
}

export class Renderer {
  /** The renderer computes the pictures on the processor. */
  readonly isSoftware: boolean;
  readonly #gl: WebGL2RenderingContext;
  readonly #seen;
  readonly #pick;
  readonly #mark: Program;
  readonly #ring: Program;
  readonly #screen: Program;
  readonly #vertices: WebGLVertexArrayObject;
  readonly #channels = new Map<string, Channel>();
  #scene: Scene | undefined;
  #lit: Lines | undefined;
  #rings: Rings | undefined;
  readonly #buffers: { readonly target: WebGLFramebuffer; readonly ground: WebGLTexture; readonly ink: WebGLTexture };
  #bufferSize = "";
  readonly #pickTarget: WebGLFramebuffer;

  /** Null when the browser has no WebGL 2 here. */
  static on(canvas: HTMLCanvasElement): Renderer | null {
    const gl = canvas.getContext("webgl2", { alpha: false, antialias: false, depth: false });
    return gl && new Renderer(gl);
  }

  private constructor(gl: WebGL2RenderingContext) {
    this.#gl = gl;
    // Chromium gives the name only by the extension; Firefox gives it by both.
    const names = gl.getExtension("WEBGL_debug_renderer_info");
    this.isSoftware = SOFTWARE.test(String(gl.getParameter(names?.UNMASKED_RENDERER_WEBGL ?? gl.RENDERER)));
    const both = (vertex: string, fragment: string): [Program, Program] =>
      [this.#program(vertex, fragment), this.#program(...[vertex, fragment].map((text) =>
        text.replace("\n", "\n#define PICK\n")) as [string, string])];
    const [region, line, node] = [
      both(REGION_VERTEX, REGION_FRAGMENT), both(LINE_VERTEX, LINE_FRAGMENT), both(NODE_VERTEX, NODE_FRAGMENT),
    ];
    this.#seen = { region: region[0], line: line[0], node: node[0] };
    this.#pick = { region: region[1], line: line[1], node: node[1] };
    this.#mark = this.#program(MARK_VERTEX, MARK_FRAGMENT);
    this.#ring = this.#program(RING_VERTEX, RING_FRAGMENT);
    this.#screen = this.#program(SCREEN_VERTEX, SCREEN_FRAGMENT);
    this.#vertices = gl.createVertexArray();
    this.#buffers = { target: gl.createFramebuffer(), ground: gl.createTexture(), ink: gl.createTexture() };
    this.#pickTarget = gl.createFramebuffer();
    gl.bindFramebuffer(gl.FRAMEBUFFER, this.#pickTarget);
    for (const [at, format] of [[gl.COLOR_ATTACHMENT0, gl.RGBA32UI], [gl.DEPTH_ATTACHMENT, gl.DEPTH_COMPONENT16]] as const) {
      const one = gl.createRenderbuffer();
      gl.bindRenderbuffer(gl.RENDERBUFFER, one);
      gl.renderbufferStorage(gl.RENDERBUFFER, format, 1, 1);
      gl.framebufferRenderbuffer(gl.FRAMEBUFFER, at, gl.RENDERBUFFER, one);
    }
  }

  draw(scene: Scene, frame: Frame): void {
    const gl = this.#gl;
    const { size, colours, isCoarse, rings, lit } = frame;
    // The buffers of a view larger than a texture have less than its pixels, and the page stretches them.
    const most = gl.getParameter(gl.MAX_TEXTURE_SIZE) as number;
    const ratio = Math.min(frame.ratio, most / Math.max(size.width, size.height));
    this.#load(scene);
    const [width, height] = [Math.round(size.width * ratio), Math.round(size.height * ratio)];
    if (gl.canvas.width !== width || gl.canvas.height !== height) Object.assign(gl.canvas, { width, height });
    const part = isCoarse ? 0.5 : 1;
    const [w, h] = [Math.max(Math.ceil(width * part), 1), Math.max(Math.ceil(height * part), 1)];
    this.#size(w, h);

    gl.bindVertexArray(this.#vertices);
    gl.bindFramebuffer(gl.FRAMEBUFFER, this.#buffers.target);
    gl.viewport(0, 0, w, h);
    gl.clearBufferfv(gl.COLOR, 0, [...colours.canvas, 1]);
    gl.clearBufferfv(gl.COLOR, 1, [0, 0, 0, 0]);
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
    this.#layers(scene, this.#seen, frame, ratio * part);
    this.#lines("lines", this.#mark, frame, ratio * part, 0, scene.lines.list.length, MARK_POINTS);
    if (lit !== null) {
      this.#loadLit(lit);
      this.#lines("lit", this.#seen.line, frame, ratio * part, 0, lit.list.length);
      this.#lines("lit", this.#mark, frame, ratio * part, 0, lit.list.length, MARK_POINTS);
    }

    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.viewport(0, 0, width, height);
    gl.disable(gl.BLEND);
    gl.useProgram(this.#screen.program);
    for (const [unit, name] of ["ground", "ink"].entries()) {
      gl.activeTexture(gl.TEXTURE0 + unit);
      gl.bindTexture(gl.TEXTURE_2D, this.#buffers[name as "ground" | "ink"]);
    }
    gl.uniform1i(this.#screen.at("u_ground"), 0);
    gl.uniform1i(this.#screen.at("u_inkThere"), 1);
    gl.uniform3fv(this.#screen.at("u_ink"), colours.ink);
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
    gl.enable(gl.BLEND);
    const { count } = scene.nodes;
    this.#discs("nodes", this.#seen.node, frame, ratio, 0, isCoarse ? Math.min(count, COARSE_NODES) : count);
    this.#ringsOf(rings, frame, ratio);
  }

  /** Gives the context back: a browser has a small number of them, and ends the oldest for one more. */
  stop(): void {
    this.#gl.getExtension("WEBGL_lose_context")?.loseContext();
  }

  /** What is seen on top at a point of the view. */
  pick(scene: Scene, frame: Frame, x: number, y: number): Picked {
    const gl = this.#gl;
    const { width, height } = frame.size;
    this.#load(scene);
    gl.bindVertexArray(this.#vertices);
    gl.bindFramebuffer(gl.FRAMEBUFFER, this.#pickTarget);
    // The whole view, of which the target has the one pixel.
    gl.viewport(-Math.floor(x), Math.floor(y) + 1 - Math.ceil(height), Math.ceil(width), Math.ceil(height));
    const whole = { ...frame, size: { width: Math.ceil(width), height: Math.ceil(height) } };
    gl.clearBufferuiv(gl.COLOR, 0, [0, 0, 0, 0]);
    gl.clearBufferfv(gl.DEPTH, 0, [1]);
    gl.disable(gl.BLEND);
    this.#layers(scene, this.#pick, whole, 1);
    gl.enable(gl.DEPTH_TEST);
    this.#discs("nodes", this.#pick.node, whole, 1, 0, scene.nodes.count);
    gl.disable(gl.DEPTH_TEST);
    const said = new Uint32Array(4);
    gl.readPixels(0, 0, 1, 1, gl.RGBA_INTEGER, gl.UNSIGNED_INT, said);
    const kind = KINDS[said[0]!];
    return kind ? { kind, at: said[1]! } : null;
  }

  #layers(scene: Scene, programs: { region: Program; line: Program }, frame: Frame, ratio: number): void {
    for (const { discs, lines } of scene.layers) {
      this.#discs("regions", programs.region, frame, ratio, ...discs);
      this.#lines("lines", programs.line, frame, ratio, ...lines);
    }
  }

  #discs(name: "regions" | "nodes", program: Program, frame: Frame, ratio: number, from: number, to: number): void {
    if (from === to) return;
    const gl = this.#gl;
    this.#use(program, frame, ratio);
    gl.uniform1i(program.at("u_first"), from);
    this.#channel(0, `${name} place`, from);
    this.#channel(1, `${name} zooms`, from);
    this.#channel(2, `${name} look`, from);
    gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, to - from);
  }

  /** Draws the lines themselves, or with `MARK_POINTS` what is at their ends. */
  #lines(
    name: "lines" | "lit", program: Program, frame: Frame, ratio: number, from: number, to: number, points = LINE_POINTS,
  ): void {
    if (from === to) return;
    const gl = this.#gl;
    this.#use(program, frame, ratio);
    gl.uniform1i(program.at("u_first"), from);
    gl.uniform1f(program.at("u_dim"), name === "lines" && frame.lit !== null ? DIM : 1);
    gl.uniform1f(program.at("u_least"), frame.leastInk);
    this.#channel(0, `${name} ends`, 2 * from, { stride: 2 });
    this.#channel(1, `${name} ends`, 2 * from + 1, { stride: 2 });
    this.#channel(2, `${name} form`, from);
    this.#channel(3, `${name} zooms`, from);
    this.#channel(4, `${name} look`, from);
    gl.drawArraysInstanced(points === MARK_POINTS ? gl.TRIANGLES : gl.TRIANGLE_STRIP, 0, points, to - from);
    for (const at of [3, 4]) gl.disableVertexAttribArray(at);
  }

  #ringsOf(rings: Rings, frame: Frame, ratio: number): void {
    if (rings.count === 0) return;
    const gl = this.#gl;
    if (rings !== this.#rings) {
      this.#rings = rings;
      this.#send("rings place", rings.place, 3);
      this.#send("rings form", rings.form, 4);
    }
    this.#use(this.#ring, frame, ratio);
    gl.uniform3fv(this.#ring.at("u_ink"), frame.colours.ink);
    this.#channel(0, "rings place", 0);
    this.#channel(1, "rings form", 0);
    gl.disableVertexAttribArray(2);
    gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, rings.count);
  }

  /** Makes a program the current one, with the view and the colours, of which it takes what it has. */
  #use({ program, at }: Program, { camera, size, colours, level, tint }: Frame, ratio: number): void {
    const gl = this.#gl;
    const [x, y] = [Math.fround(camera.x), Math.fround(camera.y)];
    gl.useProgram(program);
    gl.uniform2f(at("u_high"), x, y);
    gl.uniform2f(at("u_low"), camera.x - x, camera.y - y);
    gl.uniform1f(at("u_scale"), scaleOf(camera.zoom));
    gl.uniform1f(at("u_zoom"), zoomIn(camera));
    gl.uniform2f(at("u_half"), size.width / 2, size.height / 2);
    gl.uniform1f(at("u_ratio"), ratio);
    gl.uniform3fv(at("u_colours"), colours.regions.flat());
    gl.uniform3fv(at("u_canvas"), colours.canvas);
    gl.uniform2f(at("u_deepen"), level === null ? 0 : colours.deepen, level ?? 0);
    gl.uniform1f(at("u_tint"), tint);
  }

  /** Points an attribute at a channel, from its value `from` on, one for each instance. */
  #channel(at: number, name: string, from: number, { stride = 1 } = {}): void {
    const gl = this.#gl;
    const { buffer, parts, isWhole } = this.#channels.get(name)!;
    const bytes = parts * (isWhole ? 1 : 4);
    gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
    gl.enableVertexAttribArray(at);
    gl.vertexAttribDivisor(at, 1);
    if (isWhole) gl.vertexAttribIPointer(at, parts, gl.UNSIGNED_BYTE, stride * bytes, from * bytes);
    else gl.vertexAttribPointer(at, parts, gl.FLOAT, false, stride * bytes, from * bytes);
  }

  /** The lists of a scene, sent when it is another one. */
  #load(scene: Scene): void {
    if (scene === this.#scene) return;
    this.#scene = scene;
    const discs = (name: string, { place, zooms, look }: Discs): void => {
      this.#send(`${name} place`, place, 3);
      this.#send(`${name} zooms`, zooms, 4);
      this.#send(`${name} look`, look, 4);
    };
    discs("regions", scene.regions);
    discs("nodes", scene.nodes);
    this.#sendLines("lines", scene.lines);
  }

  #loadLit(lit: Lines): void {
    if (lit === this.#lit) return;
    this.#lit = lit;
    this.#sendLines("lit", lit);
  }

  #sendLines(name: "lines" | "lit", { ends, form, zooms, look }: Lines): void {
    this.#send(`${name} ends`, ends, 3);
    this.#send(`${name} form`, form, 3);
    this.#send(`${name} zooms`, zooms, 2);
    this.#send(`${name} look`, look, 4);
  }

  #send(name: string, values: Float32Array<ArrayBuffer> | Uint8Array<ArrayBuffer>, parts: number): void {
    const gl = this.#gl;
    const buffer = this.#channels.get(name)?.buffer ?? gl.createBuffer();
    this.#channels.set(name, { buffer, parts, isWhole: values instanceof Uint8Array });
    gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
    gl.bufferData(gl.ARRAY_BUFFER, values, gl.STATIC_DRAW);
  }

  #size(width: number, height: number): void {
    if (this.#bufferSize === `${width} ${height}`) return;
    this.#bufferSize = `${width} ${height}`;
    const gl = this.#gl;
    gl.bindFramebuffer(gl.FRAMEBUFFER, this.#buffers.target);
    const attachments = [gl.COLOR_ATTACHMENT0, gl.COLOR_ATTACHMENT1];
    for (const [i, [texture, inside, format]] of ([
      [this.#buffers.ground, gl.RGBA8, gl.RGBA], [this.#buffers.ink, gl.R8, gl.RED],
    ] as const).entries()) {
      gl.bindTexture(gl.TEXTURE_2D, texture);
      gl.texImage2D(gl.TEXTURE_2D, 0, inside, width, height, 0, format, gl.UNSIGNED_BYTE, null);
      for (const [what, value] of [
        [gl.TEXTURE_MIN_FILTER, gl.LINEAR], [gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE], [gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE],
      ] as const) gl.texParameteri(gl.TEXTURE_2D, what, value);
      gl.framebufferTexture2D(gl.FRAMEBUFFER, attachments[i]!, gl.TEXTURE_2D, texture, 0);
    }
    gl.drawBuffers(attachments);
  }

  #program(vertex: string, fragment: string): Program {
    const gl = this.#gl;
    const program = gl.createProgram();
    for (const [kind, text] of [[gl.VERTEX_SHADER, vertex], [gl.FRAGMENT_SHADER, fragment]] as const) {
      const shader = gl.createShader(kind)!;
      gl.shaderSource(shader, text);
      gl.compileShader(shader);
      gl.attachShader(program, shader);
      gl.deleteShader(shader);
    }
    gl.linkProgram(program);
    // A context that was lost builds nothing; it is said to be lost by its event.
    if (!gl.getProgramParameter(program, gl.LINK_STATUS) && !gl.isContextLost()) {
      const said = [gl.getProgramInfoLog(program), ...(gl.getAttachedShaders(program) ?? []).map((s) => gl.getShaderInfoLog(s))];
      throw new Error(`a program of the renderer was not built: ${said.join(" ")}`);
    }
    const places = new Map<string, WebGLUniformLocation | null>();
    return {
      program,
      at(name) {
        if (!places.has(name)) places.set(name, gl.getUniformLocation(program, name));
        return places.get(name)!;
      },
    };
  }
}
