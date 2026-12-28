// SPDX-License-Identifier: Apache-2.0 OR MIT
// Writes card.html as everygraph-social.png (1280 x 640) with headless Chromium.
// Run from a directory whose node_modules has playwright:
//   node design/system/social/render.mjs
import path from 'node:path';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';

const { chromium } = createRequire(path.join(process.cwd(), 'noop.js'))('playwright');
const here = path.dirname(fileURLToPath(import.meta.url));

// A page on the disk may read a font beside it only with this flag.
const browser = await chromium.launch({ headless: true, args: ['--allow-file-access-from-files'] });
const page = await browser.newPage({ viewport: { width: 1280, height: 640 }, deviceScaleFactor: 1 });
await page.goto(new URL('card.html', import.meta.url).href);
await page.evaluate(() => document.fonts.ready);
await page.screenshot({ path: path.join(here, 'everygraph-social.png') });
await browser.close();
