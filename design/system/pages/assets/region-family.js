/* Region colours: a hue for each region of the top level (SPEC.md, "Region colours"). A working draft of the
   rule for the pages, not product code: #1124 builds it.
   A top-level region takes one of nine anchor hues, the data colours --d1…--d9, reused among regions that do not
   touch; the name carries identity, not the hue. An aggregate, and a region whose members carry no label in a graph
   that has labels, takes the neutral --d10. A deeper region keeps its top region's hue, shifted a little per sibling,
   and moves towards the canvas with depth, with less chroma. Every colour keeps 3 : 1 against the canvas.
   Only regions.parent is needed: no format change. */
(function () {
  'use strict';
  const toLin = c => c <= 0.04045 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4);
  const toS = c => c <= 0.0031308 ? 12.92 * c : 1.055 * Math.pow(c, 1 / 2.4) - 0.055;
  const linOf = hex => [1, 3, 5].map(i => toLin(parseInt(hex.slice(i, i + 2), 16) / 255));
  function oklab(v) {
    const l = Math.cbrt(0.4122214708 * v[0] + 0.5363325363 * v[1] + 0.0514459929 * v[2]), m = Math.cbrt(0.2119034982 * v[0] + 0.6806995451 * v[1] + 0.1073969566 * v[2]), s = Math.cbrt(0.0883024619 * v[0] + 0.2817188376 * v[1] + 0.6299787005 * v[2]);
    return [0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s, 1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s, 0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s];
  }
  function oklchLin(L, C, hDeg) {
    const h = hDeg * Math.PI / 180, a = C * Math.cos(h), b = C * Math.sin(h);
    const l = Math.pow(L + 0.3963377774 * a + 0.2158037573 * b, 3), m = Math.pow(L - 0.1055613458 * a - 0.0638541728 * b, 3), s = Math.pow(L - 0.0894841775 * a - 1.2914855480 * b, 3);
    return [4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s, -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s, -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s];
  }
  function oklchHex(L, C, h) {                       // the largest chroma up to C that is inside sRGB
    let c = C, v = oklchLin(L, c, h);
    while (c > 0.002 && v.some(x => x < -1e-4 || x > 1 + 1e-4)) { c *= 0.94; v = oklchLin(L, c, h); }
    return '#' + v.map(x => Math.round(toS(Math.min(1, Math.max(0, x))) * 255).toString(16).padStart(2, '0')).join('');
  }
  const oklchOf = hex => { const p = oklab(linOf(hex)); return [p[0], Math.hypot(p[1], p[2]), Math.atan2(p[2], p[1]) * 180 / Math.PI]; };
  const lum = hex => { const v = linOf(hex); return 0.2126 * v[0] + 0.7152 * v[1] + 0.0722 * v[2]; };
  const contrast = (a, b) => { const x = lum(a), y = lum(b); return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05); };

  /* ΔE = OKLab distance × 100, with normal vision and under Machado et al. (2009) at full severity, in linear RGB:
     the method and the floors of data.html § 1 (15 for normal vision, 8 under each simulation). */
  const MACHADO = {
    protan: [[0.152286, 1.052583, -0.204868], [0.114503, 0.786281, 0.099216], [-0.003882, -0.048116, 1.051998]],
    deutan: [[0.367322, 0.860646, -0.227968], [0.280085, 0.672501, 0.047413], [-0.011820, 0.042940, 0.968881]],
    tritan: [[1.255528, -0.076749, -0.178779], [-0.078411, 0.930809, 0.147602], [0.004733, 0.691367, 0.303900]]
  };
  const VISION = ['normal', 'protan', 'deutan', 'tritan'];
  const sim = (v, k) => k === 'normal' ? v : MACHADO[k].map(r => Math.min(1, Math.max(0, r[0] * v[0] + r[1] * v[1] + r[2] * v[2])));
  function dE(h1, h2, k) { const p = oklab(sim(linOf(h1), k)), q = oklab(sim(linOf(h2), k)); return 100 * Math.hypot(p[0] - q[0], p[1] - q[1], p[2] - q[2]); }
  /* how far two colours stay apart relative to their floor, for the reader who separates them worst */
  const margin = (h1, h2) => Math.min.apply(null, VISION.map(k => dE(h1, h2, k) / (k === 'normal' ? 15 : 8)));

  /* tops: the top-level regions, each with .n and .neutral; adj[i]: indices of the tops that touch top i;
     pals: { light: [9 anchors], dark: [9 anchors], neutral: { light, dark } }. Sets top.famSlot (0…8, or -1 for a
     neutral region). A neutral region counts as a tenth colour that its neighbours keep away from.
     A proper colouring of the regions that touch, most constrained first, each taking a free anchor that keeps the
     floors against its neighbours (worst theme, worst reader), the least used first; then single moves that raise,
     in this order, the closest
     touching pair, the number of anchors in use (a hue reused only when it must be), the closest pair of different
     anchors anywhere on the map, and the other touching pairs. */
  function assign(tops, adj, pals) {
    const k = pals.light.length, L = pals.light.concat(pals.neutral.light), D = pals.dark.concat(pals.neutral.dark), M = [];
    for (let s = 0; s <= k; s++) { M.push([]); for (let r = 0; r <= k; r++) M[s].push(s === r ? 0 : Math.min(margin(L[s], L[r]), margin(D[s], D[r]))); }
    const live = tops.map((t, i) => i).filter(i => !tops[i].neutral), edges = [];
    adj.forEach((a, i) => a.forEach(j => { if (j > i && !(tops[i].neutral && tops[j].neutral)) edges.push([i, j]); }));
    const score = slot => { const d = edges.map(([i, j]) => M[slot[i]][slot[j]]).sort((x, y) => x - y), u = Array.from(new Set(live.map(i => slot[i]))); let g = 9; for (const a of u) for (const b of u) if (a < b) g = Math.min(g, M[a][b]); return [d.length ? Math.min(1, d[0]) : 1, u.length, g].concat(d); };
    const better = (x, y) => { for (let q = 0; q < x.length; q++) if (Math.abs(x[q] - y[q]) > 1e-9) return x[q] > y[q]; return false; };
    let best = null;
    for (let run = 0; run < 16; run++) {                 // a few deterministic restarts: run 0 takes the largest region first, the others a seeded order
      let seed = 0x9e3779b9 * (run + 1) >>> 0; const rnd = () => { seed = seed * 1664525 + 1013904223 >>> 0; return seed / 4294967296; }, key = tops.map(t => run ? rnd() : t.n);
      const slot = tops.map(t => t.neutral ? k : -1), used = new Array(k).fill(0), nb = i => adj[i].filter(j => slot[j] >= 0).map(j => slot[j]);
      for (let step = 0; step < live.length; step++) {
        let b = -1, bs = -1;
        for (const i of live) if (slot[i] < 0) { const sat = new Set(nb(i)).size; if (b < 0 || sat > bs || (sat === bs && key[i] > key[b])) { b = i; bs = sat; } }
        const taken = nb(b); let pick = -1, pm = -1, pu = 0;
        for (let s = 0; s < k; s++) {
          if (taken.indexOf(s) >= 0) continue; const m = taken.length ? Math.min(1, Math.min.apply(null, taken.map(t => M[s][t]))) : 1;
          if (pick < 0 || m > pm + 1e-9 || (Math.abs(m - pm) <= 1e-9 && used[s] < pu)) { pick = s; pm = m; pu = used[s]; }
        }
        if (pick < 0) pick = used.indexOf(Math.min.apply(null, used));
        slot[b] = pick; used[pick]++;
      }
      let cur = score(slot);
      for (let moved = true, round = 0; moved && round < 20; round++) {
        moved = false;
        for (const i of live) for (let s = 0; s < k; s++) {
          if (s === slot[i]) continue; const old = slot[i]; slot[i] = s; const sc = score(slot);
          if (better(sc, cur)) { cur = sc; moved = true; } else slot[i] = old;
        }
      }
      if (!best || better(cur, best.sc)) best = { sc: cur, slot };
    }
    tops.forEach((t, i) => { t.famSlot = best.slot[i] === k ? -1 : best.slot[i]; });
    return best.slot;
  }

  /* n: a region (depth >= 1); anchor: its top region's anchor in this theme; bg: the canvas colour. */
  function colour(n, anchor, bg) {
    const dark = lum(bg) < 0.2, t = n.top, a = oklchOf(anchor);
    let h = a[2], span = 36;
    const chain = []; for (let m = n; m && m !== t; m = m.parent) chain.push(m);
    for (let q = chain.length - 1; q >= 0; q--) { const m = chain[q], sib = m.parent.kids ? m.parent.kids.length : 1; h += ((m.idx + 0.5) / sib - 0.5) * span; span /= Math.max(2, sib); }
    const d = n.depth - 1;
    let L = a[0] + (dark ? -0.045 : 0.045) * d;
    const C = a[1] * Math.pow(0.86, d);
    let hex = d ? oklchHex(L, C, h) : anchor;
    for (let i = 0; i < 60 && contrast(hex, bg) < 3; i++) { L += dark ? 0.01 : -0.01; hex = oklchHex(L, C, h); }
    return hex;
  }

  /* The weakest pair among regions that touch, per theme and per reader, and the lowest contrast of a top-level
     colour against the canvas: what data.html prints. */
  function measure(tops, adj, pals, bgs) {
    const out = {};
    for (const th of ['light', 'dark']) {
      const col = tops.map(t => t.famSlot < 0 ? pals.neutral[th] : pals[th][t.famSlot]), o = { same: 0, contrast: Math.min.apply(null, col.map(c => contrast(c, bgs[th]))) };
      for (const k of VISION) o[k] = { d: 1e9, pair: null };
      adj.forEach((a, i) => a.forEach(j => {
        if (j <= i) return; if (col[i] === col[j]) { o.same++; return; }
        for (const k of VISION) { const d = dE(col[i], col[j], k); if (d < o[k].d) o[k] = { d, pair: [i, j] }; }
      }));
      out[th] = o;
    }
    return out;
  }

  window.RegionFamily = { assign, colour, measure, contrast, dE, VISION };
})();
