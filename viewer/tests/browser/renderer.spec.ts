// SPDX-License-Identifier: Apache-2.0 OR MIT

import { expect, test } from "@playwright/test";

test("the browser has WebGL 2, on a software renderer that says its name", async ({ page }) => {
  const name = await page.evaluate(() => {
    const gl = document.createElement("canvas").getContext("webgl2");
    if (gl === null) return null;
    // Chromium gives the name only by the extension; Firefox gives it by both.
    const names = gl.getExtension("WEBGL_debug_renderer_info");
    return String(gl.getParameter(names?.UNMASKED_RENDERER_WEBGL ?? gl.RENDERER));
  });
  console.log(`renderer: ${name}`);
  expect(name).toMatch(/SwiftShader|llvmpipe/);
});
