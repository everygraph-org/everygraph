// SPDX-License-Identifier: Apache-2.0 OR MIT
// The markers on the border: where a link of the selection leaves the view, and what it leads to.

export interface Box {
  readonly left: number;
  readonly top: number;
  readonly width: number;
  readonly height: number;
}

type Point = readonly [x: number, y: number];

/** The border has one marker for so many pixels at most, and no more once the ends that are shown have this part of the whole. */
const BORDER_PX = 320;
const ENOUGH = 0.95;
/** From the border, and between two of them. */
export const MARGIN_PX = 8;
const GAP_PX = 4;
/** One that lies on another goes along the border as far as this. */
const ASIDE_PX = 160;
const STEP_PX = 4;

/** How many of the ends outside the view get a marker, the strongest first; `part` is what those in it have. */
export function mostMarkers(parts: readonly number[], part: number, { width, height }: { width: number; height: number }): number {
  const most = Math.floor(2 * (width + height) / BORDER_PX);
  let count = 0;
  for (; count < Math.min(most, parts.length) && part < ENOUGH; count++) part += parts[count]!;
  return count;
}

export const overlap = (a: Box, b: Box): boolean =>
  a.left < b.left + b.width && b.left < a.left + a.width && a.top < b.top + b.height && b.top < a.top + a.height;

/** The box of each marker, where the way from a point to its end leaves the view; null where there is no room. */
export function markerBoxes(
  ends: readonly { readonly at: Point; readonly width: number; readonly height: number }[], from: Point, size: { width: number; height: number },
): (Box | null)[] {
  const placed: Box[] = [];
  return ends.map(({ at, width, height }) => {
    // Where its middle can be.
    const [least, most] = [[width / 2 + MARGIN_PX, height / 2 + MARGIN_PX], [size.width - width / 2 - MARGIN_PX, size.height - height / 2 - MARGIN_PX]] as const;
    if (least[0]! > most[0]! || least[1]! > most[1]!) return null;
    const inside = ([x, y]: Point): Point => [Math.min(Math.max(x, least[0]!), most[0]!), Math.min(Math.max(y, least[1]!), most[1]!)];
    const [start, way] = [inside(from), [0, 0]];
    way[0] = at[0] - start[0];
    way[1] = at[1] - start[1];
    // How much of the way is inside, for each of the two axes.
    const parts = [0, 1].map((i) => (way[i] === 0 ? Infinity : ((way[i]! > 0 ? most[i]! : least[i]!) - start[i]!) / way[i]!));
    const part = Math.min(parts[0]!, parts[1]!, 1);
    const middle = [start[0] + part * way[0]!, start[1] + part * way[1]!] as const;
    // Along the side that it is on.
    const along = parts[0]! <= parts[1]! ? 1 : 0;
    for (let aside = 0; aside <= ASIDE_PX; aside += STEP_PX) {
      for (const by of aside === 0 ? [0] : [aside, -aside]) {
        const [x, y] = inside(along === 0 ? [middle[0] + by, middle[1]] : [middle[0], middle[1] + by]);
        const box = { left: x - width / 2, top: y - height / 2, width, height };
        const wide = { left: box.left - GAP_PX, top: box.top - GAP_PX, width: width + 2 * GAP_PX, height: height + 2 * GAP_PX };
        if (placed.some((other) => overlap(wide, other))) continue;
        placed.push(box);
        return box;
      }
    }
    return null;
  });
}
