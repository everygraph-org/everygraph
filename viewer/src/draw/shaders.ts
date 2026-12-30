// SPDX-License-Identifier: Apache-2.0 OR MIT
// The programs of the GPU. Lengths are CSS pixels and places are from the middle of the view,
// `y` down. A program is built twice: to be seen, and with PICK, to say what is where.

import { DASH, MARKS, NO_VALUE } from "../scene/scene.ts";
import { NODE_PX } from "../view/view.ts";

/** How wide the ring of a node without a value is. */
const HOLLOW_PX = "1.25";

const HEAD = `#version 300 es
precision highp float;
precision highp int;
`;

const VIEW = `
uniform vec2 u_high;   // the centre of the view, in two parts that add up to it
uniform vec2 u_low;
uniform float u_scale;
uniform float u_zoom;
uniform vec2 u_half;   // half the size of the view

vec2 toView(vec2 place) { return ((place - u_high) - u_low) * u_scale; }
void put(vec2 p) { gl_Position = vec4(p.x / u_half.x, -p.y / u_half.y, 0, 1); }
// As \`fade\` of view.ts.
float fade(float at) { return clamp(2.0 * (u_zoom - at) + 1.0, 0.0, 1.0); }
`;

/** The share of a pixel that is inside, `d` from the edge. `u_ratio`: pixels of the target in one of CSS. */
const COVER = `
uniform float u_ratio;
float cover(float d) { return clamp(d * u_ratio + 0.5, 0.0, 1.0); }
`;

const COLOUR = `
uniform vec3 u_colours[16];
uniform vec3 u_canvas;
uniform vec2 u_deepen;    // for each deeper region, and the depth from which that counts
// A deeper region is nearer to the canvas.
vec3 colourOf(uvec4 look) {
  return mix(u_colours[look.x], u_canvas, min(0.26, u_deepen.x * max(float(look.z) - u_deepen.y, 0.0)));
}
`;

/** Two targets of one blend: the ground, and the ink above it in its red. A pick has one. */
const TARGETS = `
#ifdef PICK
layout(location = 0) out uvec4 o_what;
#else
layout(location = 0) out vec4 o_ground;
layout(location = 1) out vec4 o_ink;
#endif
`;

export const REGION_VERTEX = `${HEAD}${VIEW}${COLOUR}
layout(location = 0) in vec3 a_place;
layout(location = 1) in vec4 a_zooms;
layout(location = 2) in uvec4 a_look;
uniform int u_first;
uniform float u_tint;
flat out vec3 v_disc;
flat out vec4 v_colour;
flat out vec4 v_form;     // tint, how much of the ink below goes through, hatch, outline
flat out uint v_look;
flat out int v_index;
out vec2 v_at;

void main() {
  vec2 c = toView(a_place.xy);
  float r = a_place.z * u_scale;
  vec2 corner = vec2(gl_VertexID & 1, gl_VertexID >> 1) * 2.0 - 1.0;
  // Of a disc larger than the view, only the part that is in it.
  v_at = clamp(c + corner * (r + 2.0), -u_half - 1.0, u_half + 1.0);
  put(v_at);
  v_disc = vec3(c, r);
  v_look = a_look.y;
  v_index = u_first + gl_InstanceID;

  float open = fade(a_zooms.y);
  float gone = fade(a_zooms.z);
#ifdef PICK
  // A subdivision whose outline is gone shows it under the pointer.
  if ((a_look.y & 1u) != 0u) gone = 0.0;
#endif
  v_colour = vec4(colourOf(a_look), fade(a_zooms.x) * (1.0 - gone));
  // A disc that covers the view has no tint, and is on the way there when little is outside it.
  float rest = clamp(4.0 * (length(abs(c) + u_half) - r) / length(u_half), 0.0, 1.0);
  float width = a_look.w == 0u ? 2.0 : a_look.w == 1u ? 1.5 : a_look.w == 2u ? mix(1.5, 1.0, open) : 1.0;
  float tint = a_look.x == ${NO_VALUE}u ? 0.0 : mix(u_tint, 0.05, open);
  v_form = vec4(tint * rest, mix(1.0, 0.25, rest),
    (a_look.y & 2u) != 0u ? 0.6 * (1.0 - open) * rest : 0.0, mix(1.0, width, clamp(r - 8.0, 0.0, 1.0)));
}`;

/** The part of a circle that a dashed outline has: 4 px of ink, 3 px without. A small one is
 * whole, since a dash is noise there, and has `small` of its ink. */
const DASHES = `
float dashes(vec2 way, float r, float small) {
  float many = max(round(6.2831853 * r / 7.0), 1.0);
  float period = 6.2831853 * r / many;
  float at = fract((atan(way.y, way.x) / 6.2831853 + 0.5) * many) * period;
  return mix(small, cover(2.0 - abs(at - 2.0)) + cover(at - period), clamp(r - 8.0, 0.0, 1.0));
}
`;

/** How far \`q\` is outside a disc: exact also for one that is a thousand times the view. */
const OUTSIDE = `
float outside(vec2 q, vec3 disc) {
  float far = length(disc.xy);
  return (dot(q, q) - 2.0 * dot(q, disc.xy) + (far - disc.z) * (far + disc.z)) / (length(q - disc.xy) + disc.z);
}
`;

export const REGION_FRAGMENT = `${HEAD}${COVER}${DASHES}${OUTSIDE}${TARGETS}
flat in vec3 v_disc;
flat in vec4 v_colour;
flat in vec4 v_form;
flat in uint v_look;
flat in int v_index;
in vec2 v_at;

void main() {
  float d = outside(v_at, v_disc);
#ifdef PICK
  if (d > 0.0 || v_colour.a < 0.5) discard;
  o_what = uvec4(1, v_index, 0, 0);
#else
  vec2 way = v_at - v_disc.xy;
  float inside = cover(-d);
  float ring = cover(0.5 * v_form.w - abs(d)) * ((v_look & 1u) != 0u ? dashes(way, v_disc.z, 4.0 / 7.0) : 1.0);
  float hatch = 0.0;
  if (v_form.z > 0.0) {
    float at = mod(way.x + way.y, 6.0) * 0.70710678;
    hatch = v_form.z * inside * cover(0.5 - min(at, 4.2426407 - at));
  }
  // All of one disc has one colour, so its parts go over one another in any order.
  float a = 1.0 - (1.0 - v_form.x * inside) * (1.0 - hatch) * (1.0 - ring);
  float through = mix(1.0, v_form.y, inside) * (1.0 - ring);
  o_ground = vec4(v_colour.rgb, 1) * a * v_colour.a;
  o_ink = vec4(0, 0, 0, (1.0 - through) * v_colour.a);
#endif
}`;

/** The points of the strip that a line is, two for each step along it. */
export const LINE_POINTS = 2 * 33;

/** How long a dash is, from the edge of its first end. */
const DASH_PX = 6;

/** The curve of a line, from the edge of one of its ends to that of the other. */
const CURVE = `
layout(location = 0) in vec3 a_from;
layout(location = 1) in vec3 a_to;
layout(location = 2) in vec3 a_form;    // bow, width, ink
layout(location = 3) in vec2 a_zooms;
layout(location = 4) in uvec4 a_ends;   // whether each is drawn as a node; the mark of each, and with the first one, DASH
uniform float u_dim;                    // the part of its ink that a line keeps, and no less than the next
uniform float u_least;

vec2 p0, p1, p2;
float from, to;
vec2 at(float t) { return mix(mix(p0, p1, t), mix(p1, p2, t), t); }
vec2 along(float t) { return 2.0 * mix(p1 - p0, p2 - p1, t); }
// Where the curve leaves a disc around one of its ends, from a first guess (Newton).
float leaves(vec2 c, float r, float t) {
  for (int i = 0; i < 6; i++) {
    vec2 q = at(t) - c;
    float slope = 2.0 * dot(q, along(t));
    if (abs(slope) < 1e-6) break;
    t = clamp(t - (dot(q, q) - r * r) / slope, 0.0, 1.0);
  }
  return t;
}
float radius(float r, uint isNode) { return isNode == 1u ? min(r * u_scale, ${NODE_PX}.0) : r * u_scale; }
// Whether an end is outside the view: a disc, and of a node its point.
bool isOut(vec2 c, float r, uint isNode) {
  vec2 d = max(abs(c) - u_half, 0.0);
  return isNode == 1u ? d != vec2(0) : length(d) > r;
}

// Finds the curve, and says how much of the line is there.
float curve() {
  p0 = toView(a_from.xy);
  p2 = toView(a_to.xy);
  vec2 way = p2 - p0;
  p1 = 0.5 * (p0 + p2) + 2.0 * a_form.x * vec2(-way.y, way.x);
  float far = max(length(way), 1e-3);
  float r0 = radius(a_from.z, a_ends.x);
  float r1 = radius(a_to.z, a_ends.y);
  from = leaves(p0, r0, min(r0 / far, 0.5));
  to = leaves(p2, r1, 1.0 - min(r1 / far, 0.5));
  if (to <= from || isOut(p0, r0, a_ends.x) || isOut(p2, r1, a_ends.y)) return 0.0;
  if (a_ends.z >= ${DASH}u) to = min(to, from + ${DASH_PX}.0 / max(length(along(from)), 1e-3));
  return fade(a_zooms.x) * (1.0 - fade(a_zooms.y));
}
`;

export const LINE_VERTEX = `${HEAD}${VIEW}${CURVE}
uniform int u_first;
flat out vec3 v_form;                   // half its width, ink, how much of it is there
flat out int v_index;
out float v_side;

void main() {
  float there = curve();
  // Of a line much longer than the view, the steps are where it passes: around the point
  // nearest to the middle, found from the best of nine.
  float near = 0.0;
  for (int i = 1; i <= 8; i++) if (length(at(float(i) / 8.0)) < length(at(near))) near = float(i) / 8.0;
  for (int i = 0; i < 6; i++) {
    vec2 v = along(near);
    float bend = dot(v, v) + 2.0 * dot(at(near), p0 - 2.0 * p1 + p2);
    if (bend <= 0.0) break;
    near = clamp(near - dot(at(near), v) / bend, 0.0, 1.0);
  }
  float reach = 3.0 * (length(u_half) + 10.0) / max(length(along(near)), 1e-3);
  float first = clamp(near - reach, from, max(from, to));
  float last = clamp(near + reach, first, max(from, to));

  float t = mix(first, last, float(gl_VertexID >> 1) / ${LINE_POINTS / 2 - 1}.0);
#ifdef PICK
  float halfWidth = max(0.5 * a_form.y, 4.0);
  float edge = halfWidth;
#else
  float halfWidth = 0.5 * a_form.y;
  float edge = halfWidth + 2.5;
#endif
  v_side = float(gl_VertexID & 1) * 2.0 * edge - edge;
  vec2 v = along(t);
  put(at(t) + v_side * vec2(-v.y, v.x) / max(length(v), 1e-3));
  v_form = vec3(halfWidth, max(a_form.z * u_dim, u_least), there);
  v_index = u_first + gl_InstanceID;
}`;

export const LINE_FRAGMENT = `${HEAD}${COVER}${TARGETS}
flat in vec3 v_form;
flat in int v_index;
in float v_side;

void main() {
#ifdef PICK
  if (v_form.z < 0.5) discard;
  o_what = uvec4(2, v_index, 0, 0);
#else
  // The line in place of what is there, and none beside it.
  o_ground = vec4(0);
  o_ink = vec4(v_form.y * cover(v_form.x - abs(v_side)), 0, 0, cover(v_form.x + 1.5 - abs(v_side))) * v_form.z;
#endif
}`;

/** The marks of a line, a square of two triangles for each end. */
export const MARK_POINTS = 12;

export const MARK_VERTEX = `${HEAD}${VIEW}${CURVE}
flat out vec3 v_form;     // the size, or 0 for a dot; the ink; how much of it is there
flat out float v_radius;  // of a dot
out vec2 v_at;            // from the end of the line: forward, and to a side

void main() {
  float there = curve();
  bool isLast = gl_VertexID >= 6;
  uint mark = isLast ? a_ends.w : a_ends.z % ${DASH}u;
  bool isHead = mark == ${MARKS.head}u;
  float size = 4.5 + 0.9 * a_form.y;
  v_radius = min(1.1 + 0.42 * a_form.y, 4.0);
  // Between two ends that touch, a head would hide its line.
  if (mark == ${MARKS.none}u || (isHead && length(at(to) - at(from)) < 4.0 * size)) there = 0.0;

  int corner = int[6](0, 1, 2, 2, 1, 3)[gl_VertexID % 6];
  vec2 part = vec2(corner & 1, corner >> 1);
  v_at = isHead
    ? mix(vec2(-1.7 * size - 1.0, -0.75 * size - 1.0), vec2(2.0, 0.75 * size + 1.0), part)
    : (part * 2.0 - 1.0) * (v_radius + 1.0);
  float t = isLast ? to : from;
  vec2 ahead = normalize(along(t) + vec2(1e-6, 0)) * (isLast ? 1.0 : -1.0);
  put(there > 0.0 ? at(t) + ahead * v_at.x + vec2(-ahead.y, ahead.x) * v_at.y : vec2(0));
  v_form = vec3(isHead ? size : 0.0, max(min(a_form.z * (isHead ? 1.3 : 1.15), 1.0) * u_dim, u_least), there);
}`;

export const MARK_FRAGMENT = `${HEAD}${COVER}${TARGETS}
flat in vec3 v_form;
flat in float v_radius;
in vec2 v_at;

void main() {
  float size = v_form.x;
  float inside = v_radius - length(v_at);
  if (size > 0.0) {
    // A triangle with its point 1 px in the disc.
    vec2 slope = vec2(0.75 * size, 1.7 * size + 1.0);
    inside = min(v_at.x + 1.7 * size, (slope.x * (1.0 - v_at.x) - slope.y * abs(v_at.y)) / length(slope));
  }
  o_ground = vec4(0);
  o_ink = vec4(v_form.y, 0, 0, 1) * cover(inside) * v_form.z;
}`;

export const NODE_VERTEX = `${HEAD}${VIEW}${COLOUR}
layout(location = 0) in vec3 a_place;
layout(location = 1) in vec4 a_zooms;
layout(location = 2) in uvec4 a_look;
uniform int u_first;
flat out vec4 v_colour;
flat out vec3 v_canvas;
flat out float v_isHollow;
flat out float v_radius;
flat out int v_index;
out vec2 v_at;

void main() {
  v_radius = min(a_place.z * u_scale, ${NODE_PX}.0);
#ifdef PICK
  float reach = max(v_radius, 8.0);
#else
  float reach = v_radius + 2.0;
#endif
  v_at = (vec2(gl_VertexID & 1, gl_VertexID >> 1) * 2.0 - 1.0) * reach;
  put(toView(a_place.xy) + v_at);
  v_colour = vec4(colourOf(a_look), fade(a_zooms.x));
  v_canvas = u_canvas;
  v_isHollow = a_look.x == ${NO_VALUE}u ? 1.0 : 0.0;
  v_index = u_first + gl_InstanceID;
}`;

export const NODE_FRAGMENT = `${HEAD}${COVER}
flat in vec4 v_colour;
flat in vec3 v_canvas;
flat in float v_isHollow;
flat in float v_radius;
flat in int v_index;
in vec2 v_at;
#ifdef PICK
layout(location = 0) out uvec4 o_what;
#else
layout(location = 0) out vec4 o_colour;
#endif

void main() {
  float d = length(v_at);
#ifdef PICK
  if (d > max(v_radius, 8.0) || v_colour.a < 0.5) discard;
  o_what = uvec4(3, v_index, 0, 0);
  // Of two that are near, the nearer one.
  gl_FragDepth = clamp((d - v_radius) / 32.0 + 0.5, 0.0, 1.0);
#else
  // A border in the colour of the canvas, on a node large enough to have one.
  float border = 1.25 * clamp(v_radius - 2.7, 0.0, 1.0);
  float inner = cover(v_radius - 0.5 * border - d) * (1.0 - v_isHollow * cover(v_radius - 0.5 * border - ${HOLLOW_PX} - d));
  o_colour = vec4(mix(v_canvas, v_colour.rgb, inner), 1) * cover(v_radius + 0.5 * border - d) * v_colour.a;
#endif
}`;

/** A loop: how far its middle is from that of its node, in each direction, and its radius, parts of the node's. */
const LOOP = { away: 0.9, r: 0.85 } as const;

/** A ring over the discs. */
export const RING_VERTEX = `${HEAD}${VIEW}
layout(location = 0) in vec3 a_disc;
layout(location = 1) in vec4 a_form;    // whether it is drawn as a node, whether it is dashed, the first zoom, how far outside for the selection, −1 for a loop
flat out vec3 v_disc;
flat out vec3 v_node;                   // of a loop the node, which lies over it
flat out vec3 v_form;                   // whether it is dashed, how much of it is there, half its width
out vec2 v_at;
void main() {
  float r = a_disc.z * u_scale;
  v_form = vec3(a_form.y, fade(a_form.z), a_form.w > 0.0 ? 1.0 : 0.5);
  v_disc = vec3(toView(a_disc.xy), a_form.x > 0.0 ? min(r, ${NODE_PX}.0) + (a_form.w > 0.0 ? 0.0 : 2.0) : r) + vec3(0, 0, a_form.w);
  v_node = vec3(0);
  if (a_form.w < 0.0) {
    v_node = vec3(toView(a_disc.xy), min(r, ${NODE_PX}.0));
    v_disc = vec3(v_node.xy + ${LOOP.away} * v_node.z * vec2(1, -1), ${LOOP.r} * v_node.z);
  }
  vec2 corner = vec2(gl_VertexID & 1, gl_VertexID >> 1) * 2.0 - 1.0;
  v_at = clamp(v_disc.xy + corner * (v_disc.z + 2.0), -u_half - 1.0, u_half + 1.0);
  put(v_at);
}`;

export const RING_FRAGMENT = `${HEAD}${COVER}${DASHES}${OUTSIDE}
uniform vec3 u_ink;
flat in vec3 v_disc;
flat in vec3 v_node;
flat in vec3 v_form;
in vec2 v_at;
layout(location = 0) out vec4 o_colour;
void main() {
  if (distance(v_at, v_node.xy) < v_node.z) discard;
  float ring = cover(v_form.z - abs(outside(v_at, v_disc))) * (v_form.x > 0.0 ? dashes(v_at - v_disc.xy, v_disc.z, 1.0) : 1.0);
  o_colour = vec4(u_ink, 1) * (v_form.z > 0.5 ? 1.0 : 0.55) * ring * v_form.y;
}`;

/** The two buffers on the screen: the colour of the ink over the ground, by the ink. */
export const SCREEN_VERTEX = `${HEAD}
out vec2 v_at;
void main() {
  v_at = vec2(gl_VertexID & 1, gl_VertexID >> 1);
  gl_Position = vec4(v_at * 2.0 - 1.0, 0, 1);
}`;

export const SCREEN_FRAGMENT = `${HEAD}
uniform sampler2D u_ground;
uniform sampler2D u_inkThere;
uniform vec3 u_ink;
in vec2 v_at;
layout(location = 0) out vec4 o_colour;
void main() {
  o_colour = vec4(mix(texture(u_ground, v_at).rgb, u_ink, texture(u_inkThere, v_at).r), 1);
}`;
