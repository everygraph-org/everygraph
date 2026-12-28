// SPDX-License-Identifier: Apache-2.0 OR MIT
// Puts the drawings of drawings.js into a page. Load it after them and call egHydrate().
//   <i data-i="search" data-size="16"></i>       an icon of icons.svg
//   <span data-mark="nest" data-size="32"></span> a mark: nest, mono, reversed, seal, seal-small
//   <div class="pair" data-dup>…</div>            what it holds, in the light theme and in the dark one
function egIcon(name, size) {
  if (!EGIcons[name]) throw new Error('unknown icon: ' + name);
  size = size || 16;
  return '<svg class="i" width="' + size + '" height="' + size + '" viewBox="0 0 16 16" aria-hidden="true">' + EGIcons[name] + '</svg>';
}
/* theme: that of the page around the mark; the dot of a Seal has the accent of the other one. */
function egMark(kind, size, theme) {
  if (!EGMarks[kind]) throw new Error('unknown mark: ' + kind);
  return '<svg class="mk" width="' + size + '" height="' + size + '" viewBox="0 0 32 32" role="img" aria-label="Everygraph mark">' +
    EGMarks[kind].replace('INVERSE', theme === 'dark' ? 'light' : 'dark') + '</svg>';
}
function egHydrate(root) {
  root = root || document;
  root.querySelectorAll('[data-dup]').forEach(function (el) {
    var html = el.innerHTML; el.removeAttribute('data-dup');
    /* __T__ in an id differs per theme, so that a pattern of an SVG has one owner. */
    el.innerHTML = '<div data-theme="light">' + html.replace(/__T__/g, 'l') + '</div><div data-theme="dark">' + html.replace(/__T__/g, 'd') + '</div>';
  });
  root.querySelectorAll('[data-mark]').forEach(function (el) {
    var around = el.closest('[data-theme]');
    el.outerHTML = egMark(el.getAttribute('data-mark'), +(el.getAttribute('data-size') || 32), around ? around.getAttribute('data-theme') : 'light');
  });
  root.querySelectorAll('[data-i]').forEach(function (el) {
    var style = el.getAttribute('style'), svg = egIcon(el.getAttribute('data-i'), +(el.getAttribute('data-size') || 16));
    el.outerHTML = style ? svg.replace('<svg ', '<svg style="' + style + '" ') : svg;
  });
}
