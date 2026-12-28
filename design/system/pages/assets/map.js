// SPDX-License-Identifier: Apache-2.0 OR MIT
// A stand-in for a map of Everygraph, for the pages that show one: an invented graph of 212,418,907
// addresses in 31,960 communities, always the same, drawn by design/system/SPEC.md, "The map".
//   egMap(svg, { w, h, zoom, focus, dx, dy, select, links, labels, detail, print, stroke, keys, fs, aspect })
// It takes its colours from the tokens in scope: --map-bg, --map-ink, --d1 … --d10.
function egMap(svg, o) {
  o = Object.assign({ w: 960, h: 600, seed: 7, zoom: 1, focus: null, select: null, links: true, labels: 'full',
    detail: 2, print: false, fs: 12, pad: 14, keys: false, frame: true, inset: 3 }, o || {});
  var uid = 'egm' + (egMap.n = (egMap.n || 0) + 1);
  var L = egMap.layout(o.seed, o.aspect || o.w / o.h);   /* the same aspect gives the same places in views of other shapes */
  var s = Math.min((o.w - 2 * o.pad) / (L.x1 - L.x0), (o.h - 2 * o.pad) / (L.y1 - L.y0)) * o.zoom;
  var fx = (L.x0 + L.x1) / 2, fy = (L.y0 + L.y1) / 2;
  if (o.focus != null) { var fr = L.regions[o.focus]; fx = fr.x + (o.dx || 0) * fr.r; fy = fr.y + (o.dy || 0) * fr.r; }
  function X(x) { return +((x - fx) * s + o.w / 2).toFixed(1); }
  function Y(y) { return +((y - fy) * s + o.h / 2).toFixed(1); }
  function R(r) { return +(r * s).toFixed(1); }
  var fmt = egMap.fmt, sel = o.select, out = [], lab = [];
  /* outlines by rank: 2, 1.5 and 1 px; in print, parts of o.stroke */
  var sw = o.print ? (o.stroke || 1) : 2, sw2 = o.print ? sw * 0.67 : 1.5, sw3 = o.print ? sw * 0.5 : 1;
  out.push('<style>' +
    '.' + uid + ' .r{fill:var(--c);fill-opacity:0.05;stroke:var(--c);stroke-width:' + sw + 'px}' +
    '.' + uid + ' .s{fill:var(--c);fill-opacity:0.05;stroke:var(--c);stroke-width:' + sw2.toFixed(2) + 'px}' +
    '.' + uid + ' .t{fill:var(--c);fill-opacity:0.12;stroke:var(--c);stroke-width:' + sw3.toFixed(2) + 'px}' +
    '.' + uid + ' .leaf{fill-opacity:0.12}' +
    '.' + uid + ' .dash{stroke-dasharray:' + (o.print ? '3 2' : '4 3') + '}' +
    '.' + uid + ' .agg{fill:url(#' + uid + 'h);fill-opacity:1;stroke-width:' + sw3.toFixed(2) + 'px}' +
    '.' + uid + ' .ring{fill:none;stroke:var(--map-ink);stroke-width:' + sw + 'px}' +
    '.' + uid + ' .halo{fill:none;stroke:var(--map-bg);stroke-linecap:round}' +
    '.' + uid + ' .band{fill:none;stroke:var(--map-ink);stroke-linecap:round}' +
    '.' + uid + ' text{font-family:var(--font-sans);fill:var(--map-ink);text-anchor:middle;paint-order:stroke;stroke:var(--map-bg);stroke-width:' + (o.fs * 0.3).toFixed(1) + 'px;stroke-linejoin:round}' +
    '.' + uid + ' .nm{font-weight:600;font-size:' + o.fs + 'px}' +
    '.' + uid + ' .ct{font-family:var(--font-mono);font-size:' + (o.fs - 1) + 'px;font-variant-numeric:tabular-nums}' +
    '</style>');
  var hs = o.print ? 4 : 6;
  out.push('<defs><pattern id="' + uid + 'h" patternUnits="userSpaceOnUse" width="' + hs + '" height="' + hs + '" patternTransform="rotate(45)">' +
    '<line x1="0" y1="0" x2="0" y2="' + hs + '" stroke="var(--d10)" stroke-width="' + (o.print ? 0.8 : 1) + '" stroke-opacity="' + (o.print ? 0.9 : 0.6) + '"/></pattern>' +
    '<clipPath id="' + uid + 'c"><rect width="' + o.w + '" height="' + o.h + '"/></clipPath></defs>');
  if (o.frame) out.push('<rect width="' + o.w + '" height="' + o.h + '" fill="var(--map-bg)"/>');
  out.push('<g clip-path="url(#' + uid + 'c)">');
  var vis = [], over = [];
  L.regions.forEach(function (g, i) {
    var x = X(g.x), y = Y(g.y), r = R(g.r);
    if (x + r < -4 || x - r > o.w + 4 || y + r < -4 || y - r > o.h + 4) return;
    vis.push(i);
    var open = o.detail > 0 && g.subs.length;
    out.push('<circle class="r' + (g.kind === 'aggregate' ? ' agg' : open ? '' : ' leaf') + '" style="--c:var(--d' + g.c + ')" cx="' + x + '" cy="' + y + '" r="' + r + '"/>');
    if (open) {
      over.push('<g style="--c:var(--d' + g.c + ')">');
      g.subs.forEach(function (b) {
        var br = R(b.r), deep = o.detail > 1 && b.subs.length; if (br < 1.6) return;
        over.push('<circle class="s' + (deep ? '' : ' leaf') + (g.subkind === 'subdivision' && br > 9 ? ' dash' : '') + '"' + (br < 9 ? ' style="stroke-width:' + sw3 + 'px"' : '') + ' cx="' + X(b.x) + '" cy="' + Y(b.y) + '" r="' + br + '"/>');
        if (deep) b.subs.forEach(function (t) { var tr = R(t.r); if (tr >= 1.2) over.push('<circle class="t" cx="' + X(t.x) + '" cy="' + Y(t.y) + '" r="' + tr + '"/>'); });
      });
      over.push('</g>');
    }
    if (o.labels !== 'none') lab.push(label(g, x, y, r));
  });
  /* a band lies above the outlines that it joins and under what is inside them */
  var bands = [], linkInfo = [];
  if (o.links && sel == null) bands = L.bands.map(function (b) { return { a: b.a, b: b.b, w: b.w, ink: egMap.ink(b.w, L.wmin, L.wmax, o.print) }; });
  if (o.links && sel != null) {
    bands = L.bands.filter(function (b) { return b.a !== sel && b.b !== sel; }).map(function (b) { return { a: b.a, b: b.b, w: b.w, ink: 0.3 * egMap.ink(b.w, L.wmin, L.wmax, o.print) }; });
    L.links(sel).slice().reverse().forEach(function (k) { bands.push({ a: sel, b: k.to, w: k.w, ink: egMap.ink(k.w, L.wmin, L.wmax, o.print) }); });
    L.links(sel).forEach(function (k) { linkInfo.push({ to: k.to, w: k.w, name: egMap.nameOf(L.regions[k.to]), n: L.regions[k.to].n }); });
  }
  bands.sort(function (a, b) { return a.ink - b.ink; }).forEach(function (b) {
    var p = L.regions[b.a], q = L.regions[b.b], dx = q.x - p.x, dy = q.y - p.y, d = Math.hypot(dx, dy), ux = dx / d, uy = dy / d, bow = 0.08 * d;
    var x1 = X(p.x + ux * p.r), y1 = Y(p.y + uy * p.r), x2 = X(q.x - ux * q.r), y2 = Y(q.y - uy * q.r), mx = X((p.x + ux * p.r + q.x - ux * q.r) / 2 - uy * bow), my = Y((p.y + uy * p.r + q.y - uy * q.r) / 2 + ux * bow);
    var wd = egMap.width(b.w, L.wmin, L.wmax), at = 'd="M' + x1 + ' ' + y1 + 'Q' + mx + ' ' + my + ' ' + x2 + ' ' + y2 + '"';
    out.push('<path class="halo" ' + at + ' stroke-width="' + (wd + 3).toFixed(1) + '"/><path class="band" ' + at + ' stroke-width="' + wd.toFixed(1) + '" stroke-opacity="' + b.ink.toFixed(2) + '"/>');
    if (wd >= 2.5) out.push('<g fill="var(--map-ink)" fill-opacity="' + b.ink.toFixed(2) + '"><circle cx="' + x1 + '" cy="' + y1 + '" r="' + (wd * 0.9).toFixed(1) + '"/><circle cx="' + x2 + '" cy="' + y2 + '" r="' + (wd * 0.9).toFixed(1) + '"/></g>');
  });
  out.push(over.join(''));
  if (sel != null) { var a = L.regions[sel]; [sw + 2, sw * 2 + 4].forEach(function (g) { out.push('<circle class="ring" cx="' + X(a.x) + '" cy="' + Y(a.y) + '" r="' + (R(a.r) + g) + '"/>'); }); }
  /* a name, or the main members one a line, or the key; then the count */
  function label(g, x, y, r) {
    var fits = function (text, mono) { return text.length * (mono ? (o.fs - 1) * 0.6 : o.fs * 0.55) <= 2 * r - o.fs * 0.5; };
    var lines = [], mark = o.keys && g.key ? g.key : '', most = Math.floor((2 * r - o.fs * 2) / (o.fs * 1.3)) - 1;
    var names = g.kind === 'aggregate' ? [fmt(g.groups) + ' communities'] : g.main ? g.main : g.name ? [g.name] : [];
    if (mark && names.length && !g.main) names = [mark + ' · ' + names[0]];
    if (r >= o.fs * 2.2) names.slice(0, Math.max(most, 1)).forEach(function (n) { if (fits(n)) lines.push(['nm', egMap.mono(n)]); });
    if (!lines.length && mark && r >= o.fs * 1.1) lines.push(['nm', mark]);
    if (!lines.length && !names.length && r >= o.fs * 2.2) lines.push(['nm', '#' + (g.id + 1)]);
    if (o.labels === 'full' && fits(fmt(g.n), true) && r >= o.fs * (lines.length ? 2.2 : 1.1)) lines.push(['ct', fmt(g.n)]);
    var lh = o.fs * 1.3, y0 = y - (lines.length - 1) * lh / 2 + o.fs * 0.35, tw = 0;
    lines.forEach(function (ln) { tw = Math.max(tw, ln[1].replace(/<[^>]+>/g, '').length * (ln[0] === 'ct' ? (o.fs - 1) * 0.6 : o.fs * 0.56)); });
    /* the frame never cuts a label */
    if (x - tw / 2 < o.inset || x + tw / 2 > o.w - o.inset || y0 - o.fs < 1 || y0 + (lines.length - 1) * lh > o.h - 3) return '';
    return lines.map(function (ln, k) { return '<text class="' + ln[0] + '" x="' + x + '" y="' + (y0 + k * lh).toFixed(1) + '">' + ln[1] + '</text>'; }).join('');
  }
  out.push(lab.join(''), '</g>');
  svg.setAttribute('viewBox', '0 0 ' + o.w + ' ' + o.h);
  svg.setAttribute('class', ((svg.getAttribute('class') || '') + ' ' + uid).trim());
  if (!svg.getAttribute('role')) { svg.setAttribute('role', 'img'); svg.setAttribute('aria-label', 'Map of transfers.eg: nested circles, one for each community of addresses'); }
  svg.innerHTML = out.join('');
  return { scale: s, regions: L.regions, visible: vis, links: linkInfo, total: L.total, fmt: fmt, r: function (count) { return Math.sqrt(count) * s; } };
}
egMap.fmt = function (n) { return String(n).replace(/\B(?=(\d{3})+(?!\d))/g, ','); };
/* Width is the amount on one scale for the whole map, ink the strength inside the region (docs/spec/egmap.md § 3.8). */
egMap.width = function (w, least, most) { return 1.5 + Math.min(4.5, 0.8 * Math.log10(most / least)) * Math.pow((w - least) / (most - least), 0.25); };
egMap.ink = function (w, least, most, print) { var t = (Math.sqrt(w) - Math.sqrt(least)) / (Math.sqrt(most) - Math.sqrt(least)); return print ? 0.35 + 0.65 * t : 0.25 + 0.65 * t; };
/* what a table or a sentence calls a region */
egMap.nameOf = function (g) { return g.name || (g.main ? g.main.join(', ') : '#' + (g.id + 1)); };
/* identifiers inside a name are in the monospace face */
egMap.mono = function (s) { return s.replace(/0x[0-9a-f]+…[0-9a-f]+/g, function (m) { return '<tspan style="font-family:var(--font-mono);font-weight:500;font-size:0.94em">' + m + '</tspan>'; }); };
egMap.cache = {};
egMap.layout = function (seed, aspect) {
  var key = seed + ':' + aspect.toFixed(2); if (egMap.cache[key]) return egMap.cache[key];
  var t = seed >>> 0;
  function rnd() { t += 0x6D2B79F5; var v = t; v = Math.imul(v ^ (v >>> 15), v | 1); v ^= v + Math.imul(v ^ (v >>> 7), v | 61); return ((v ^ (v >>> 14)) >>> 0) / 4294967296; }
  function between(a, b) { return a + (b - a) * rnd(); }
  /* the 16 largest communities, with the letter that a small figure gives them: a name from a column,
     or the main members, or neither */
  var big = [[18204551, 'Exchange deposits', 'A'], [11930204, 'Stablecoin transfers', 'B'], [9410877, 'Token swaps', 'C'], [8112460, ['0x21a3…5549', '0x7be8…d4a1', '0x9c02…77ef'], 'D'],
    [7305118, 'Bridges', 'E'], [6120933, null, 'F'], [5477206, 'Mining payouts', 'G'], [4902311, ['0x7a25…488d', '0x53d2…1c0b'], 'H'], [4390072, null, 'I'],
    [3871540, 'Collectibles', 'J'], [3204665, null, 'K'], [2766019, null, 'L'], [2381407, null], [2040112, null], [1733950, null], [1502288, null]];
  var mid = [1427908, 1407502, 1369904, 1317013, 1275823, 1224900, 1180258, 1154496, 1133798, 1119399, 1100967, 1046293, 1009974, 990660, 960371, 946045, 908274, 880897,
    859366, 838239, 823805, 812136, 801692, 767224, 749330, 729762, 703015, 693154, 668286, 655511, 639152, 620620, 601249, 583378, 568817, 545852, 527545, 514774, 504832,
    490597, 485452, 475342, 456862, 446210, 440289, 416368, 407027, 407164, 390500, 374361, 362391, 352168, 335790, 321989, 316953, 301067, 300057, 289590];
  /* the other 31,886 communities, drawn as nine hatched groups */
  var agg = [[12325248, 5104], [10784591, 4464], [10014263, 4145], [9243935, 3826], [8473607, 3507], [7703279, 3188], [6932951, 2870], [6162623, 2551], [5392299, 2231]];
  var regions = [];
  big.forEach(function (b, i) { regions.push({ id: i, n: b[0], name: Array.isArray(b[1]) ? null : b[1], main: Array.isArray(b[1]) ? b[1] : null, key: b[2] || null, kind: 'community', subkind: i === 0 || i === 5 ? 'subdivision' : 'community' }); });
  mid.forEach(function (n, i) { regions.push({ id: 16 + i, n: n, name: null, key: null, kind: 'community', subkind: 'community' }); });
  agg.forEach(function (a, i) { regions.push({ id: 74 + i, n: a[0], groups: a[1], name: null, key: null, kind: 'aggregate', subkind: null }); });
  var total = 0; regions.forEach(function (g) { g.r = Math.sqrt(g.n); total += g.n; });
  /* pack: largest first, each at the free position closest to the centre (elliptical, to fill the frame) */
  function tier(g) { return g.id < 16 ? 0 : g.kind === 'aggregate' ? 1 : 2; }
  var order = regions.slice().sort(function (a, b) { return tier(a) - tier(b) || b.r - a.r; }), placed = [], gap = 190;
  order.forEach(function (g, i) {
    if (!i) { g.x = 0; g.y = 0; placed.push(g); return; }
    var a0 = rnd() * 6.283;
    for (var d = 0; ; d += 110) {
      var steps = Math.max(8, Math.round(d / 160)), found = false;
      for (var k = 0; k < steps && !found; k++) {
        var a = a0 + k * 6.283 / steps, x = Math.cos(a) * d * aspect * 0.92, y = Math.sin(a) * d, ok = true;
        for (var j = 0; j < placed.length; j++) { var q = placed[j], dx = q.x - x, dy = q.y - y, m = q.r + g.r + gap; if (dx * dx + dy * dy < m * m) { ok = false; break; } }
        if (ok) { g.x = x; g.y = y; found = true; }
      }
      if (found) break;
    }
    placed.push(g);
  });
  /* a hue per top-level region: d1…d9, reused only away from its neighbours; d10 (neutral) for the hatched groups; sub-regions keep the hue */
  var use = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
  order.forEach(function (g) {
    if (g.kind === 'aggregate') { g.c = 10; return; }
    var near = {}; order.forEach(function (q) { if (q.c && q !== g) { var dx = q.x - g.x, dy = q.y - g.y, m = q.r + g.r + 900; if (dx * dx + dy * dy < m * m) near[q.c] = (near[q.c] || 0) + 1; } });
    var best = 1, bs = 1e9; for (var c = 1; c <= 9; c++) { var sc = (near[c] || 0) * 100 + use[c] + rnd() * 0.5; if (sc < bs) { bs = sc; best = c; } }
    g.c = best; use[best]++;
  });
  /* nested bubbles: sub-regions and, inside the larger ones, a third level */
  function fill(parent, maxN, f0, minR, pad) {
    var subs = [], r = parent.r * between(f0 * 0.8, f0), ox = parent.x + between(-0.2, 0.2) * parent.r, oy = parent.y + between(-0.2, 0.2) * parent.r;
    for (var n = 0; n < maxN && r > minR; n++) {
      var a0 = rnd() * 6.283, done = false;
      for (var d = 0; d < parent.r * 1.3 && !done; d += Math.max(minR * 0.5, r * 0.3)) {
        var steps = Math.max(6, Math.round(d / (r * 0.5)));
        for (var k = 0; k < steps && !done; k++) {
          var a = a0 + k * 6.283 / steps, x = ox + Math.cos(a) * d, y = oy + Math.sin(a) * d, ddx = x - parent.x, ddy = y - parent.y;
          if (Math.sqrt(ddx * ddx + ddy * ddy) + r > parent.r - pad) continue;
          var ok = true; for (var j = 0; j < subs.length; j++) { var q = subs[j], dx = q.x - x, dy = q.y - y, m = q.r + r + pad * 0.6; if (dx * dx + dy * dy < m * m) { ok = false; break; } }
          if (ok) { subs.push({ x: x, y: y, r: r, subs: [] }); done = true; }
        }
      }
      r *= between(0.78, 0.97);
    }
    return subs;
  }
  regions.forEach(function (g) {
    g.subs = [];
    if (g.kind === 'aggregate') return;
    g.subs = fill(g, g.r > 2000 ? 46 : g.r > 1100 ? 26 : 12, g.r > 2000 ? 0.44 : 0.5, g.r > 2000 ? 130 : 90, 110);
    g.subs.forEach(function (b) { if (b.r > 520) b.subs = fill(b, 9, 0.46, 70, 60); });
  });
  var x0 = 1e9, x1 = -1e9, y0 = 1e9, y1 = -1e9;
  regions.forEach(function (g) { x0 = Math.min(x0, g.x - g.r); x1 = Math.max(x1, g.x + g.r); y0 = Math.min(y0, g.y - g.r); y1 = Math.max(y1, g.y + g.r); });
  /* the transfers between a region and those that it exchanges most with */
  var wmax = 31204118, wmin = 12410;
  function links(i) {
    var a = regions[i], ws = [31204118, 18877402, 12410936, 8930211, 5102774, 3318050, 1904662], pick = [0, 1, 4, 3, 6, 9, 2, 7, 10, 5];
    return pick.filter(function (id) { return id !== i; }).slice(0, 7).map(function (id, k) { return { to: id, w: ws[k] }; });
  }
  /* the bands at rest: each region with one near it that is larger, and a few strong ones, as the forest first and then the heaviest give */
  var bands = [], joined = {};
  function band(a, b, w) { var k = Math.min(a, b) + ':' + Math.max(a, b); if (a !== b && !joined[k]) { joined[k] = 1; bands.push({ a: a, b: b, w: w }); } }
  order.forEach(function (g, i) {
    if (!i) return;
    var to = null, best = 1e18; order.slice(0, i).forEach(function (q) { var d = Math.hypot(q.x - g.x, q.y - g.y) - q.r - g.r; if (q.kind !== 'aggregate' && d < best) { best = d; to = q; } });
    band(g.id, to.id, Math.round(Math.pow(g.n / 18204551, 1.6) * 9e6 * between(0.3, 1)) + wmin);
  });
  [[0, 1, 31204118], [0, 4, 8930211], [1, 6, 5102774], [2, 7, 3318050]].forEach(function (b) { band(b[0], b[1], b[2]); });
  return (egMap.cache[key] = { regions: regions, x0: x0, x1: x1, y0: y0, y1: y1, total: total, links: links, bands: bands, wmin: wmin, wmax: wmax });
};
