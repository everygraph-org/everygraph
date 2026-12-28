// SPDX-License-Identifier: Apache-2.0 OR MIT
// The least ink that a line needs to be seen on its canvas: a contrast of 3 to 1 (WCAG 2.2, 1.4.11).

import type { Rgb } from "./renderer.ts";

const LEAST = 3;

/** The relative luminance of WCAG, of a colour in sRGB. */
const luminance = (colour: readonly number[]): number => {
  const [r, g, b] = colour.map((c) => (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4)) as [number, number, number];
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
};
export function contrast(a: readonly number[], b: readonly number[]): number {
  const [low, high] = [luminance(a), luminance(b)].sort((a, b) => a - b) as [number, number];
  return (high + 0.05) / (low + 0.05);
}

/** The first hundredth of ink that has it. */
export function leastInk(canvas: Rgb, ink: Rgb): number {
  for (let part = 1; part < 100; part++) {
    if (contrast(canvas.map((c, i) => c + (part / 100) * (ink[i]! - c)), canvas) >= LEAST) return part / 100;
  }
  return 1;
}

/** Ink from `least` on in the place of that from `from` on; what has `most` keeps it. */
export const raised = ({ least: from, most }: { readonly least: number; readonly most: number }, least: number) =>
  (ink: number): number => Math.max(least + ((ink - from) * (most - least)) / (most - from), ink);
