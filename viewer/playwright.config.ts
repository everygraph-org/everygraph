// SPDX-License-Identifier: Apache-2.0 OR MIT
// The browsers of ADR 0041, § 3: both headless, each on a software renderer that is named.

import { defineConfig } from "@playwright/test";

const FIREFOX = {
  // Else a test sees the fonts of its host, and passes on one and not on another. Chromium does
  // not work without a font of the system.
  FONTCONFIG_FILE: new URL("tests/fonts.conf", import.meta.url).pathname,
  LIBGL_ALWAYS_SOFTWARE: "1",
  __GLX_VENDOR_LIBRARY_NAME: "mesa",
  __EGL_VENDOR_LIBRARY_FILENAMES: "/usr/share/glvnd/egl_vendor.d/50_mesa.json",
};

export default defineConfig({
  testDir: "tests/browser",
  outputDir: "out/browser",
  forbidOnly: true,
  fullyParallel: true,
  workers: 4,
  // For what hangs: a host with other work on it is several times slower.
  timeout: 180_000,
  expect: { timeout: 20_000 },
  reporter: "list",
  use: { trace: "retain-on-failure", screenshot: "only-on-failure" },
  projects: [
    {
      name: "chromium",
      use: {
        browserName: "chromium",
        launchOptions: { args: ["--use-angle=swiftshader", "--enable-unsafe-swiftshader"] },
      },
    },
    {
      name: "firefox",
      // It has WebGL only with a display, which viewer/check.sh starts. As it starts, a helper
      // tells it the renderer; when that takes more than 4 s, it refuses WebGL 2 for good, unless
      // it is told not to ask (widget/gtk/GfxInfo.cpp, dom/canvas/WebGLContext.cpp).
      use: {
        browserName: "firefox",
        launchOptions: { env: { ...process.env, ...FIREFOX } as Record<string, string>, firefoxUserPrefs: { "webgl.force-enabled": true } },
      },
    },
  ],
});
