// SPDX-License-Identifier: Apache-2.0 OR MIT
// The browsers of ADR 0041, § 3: both headless, each on a software renderer that is named.

import { defineConfig } from "@playwright/test";

const MESA = {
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
      // It has WebGL only with a display, which viewer/check.sh starts.
      use: { browserName: "firefox", launchOptions: { env: { ...process.env, ...MESA } as Record<string, string> } },
    },
  ],
});
