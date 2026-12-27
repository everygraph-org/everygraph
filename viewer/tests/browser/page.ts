// SPDX-License-Identifier: Apache-2.0 OR MIT
// What a browser test starts with: a server, and a page that has the built module.

import { test as base, type Page } from "@playwright/test";
import type * as Viewer from "../../src/page/viewer.ts";
import { serve, type Server } from "../server.ts";

export const test = base.extend<{ server: Server; viewer: Page }>({
  server: async ({}, use) => {
    const server = await serve();
    await use(server);
    await server.close();
  },
  /** An empty page whose `window.viewer` is the built module. */
  viewer: async ({ page, server }, use) => {
    await page.goto(server.url);
    await page.evaluate(async () => {
      window.viewer = (await import("/viewer.js" as string)) as typeof Viewer;
    });
    await use(page);
  },
});

declare global {
  interface Window {
    viewer: typeof Viewer;
  }
}
