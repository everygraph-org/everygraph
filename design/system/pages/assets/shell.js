// SPDX-License-Identifier: Apache-2.0 OR MIT
// The frame of a page of the design system: the links to the others and the choice of the theme.
//   <script src="assets/shell.js" data-page="foundations"></script>   after drawings.js and kit.js, at the end of <body>
// In the address: #theme=light|dark; #chrome=0 leaves the frame out, for a picture of the page.
(function () {
  var pages = [
    ['index', 'Overview'], ['foundations', 'Foundations'], ['components', 'Components'], ['data', 'Data & map'],
    ['terminal', 'Terminal'], ['notebook', 'Notebook'], ['export', 'Figures & export'], ['web', 'Web & docs']
  ];
  var here = document.currentScript.dataset.page, opts = Object.fromEntries(new URLSearchParams(location.hash.slice(1)));
  var theme = opts.theme === 'dark' ? 'dark' : 'light';
  document.documentElement.setAttribute('data-theme', theme);
  window.EGStyle = { opts: opts, theme: theme };
  if (opts.chrome === '0') return;
  var top = document.createElement('div'); top.className = 'shell-top';
  top.innerHTML = '<a class="brand" href="index.html">' + egMark('nest', 22, theme) + '<span>every<b>graph</b></span></a><nav aria-label="The pages">' +
    pages.map(function (p) { return '<a href="' + p[0] + '.html"' + (p[0] === here ? ' aria-current="page"' : '') + '>' + p[1] + '</a>'; }).join('') +
    '</nav><button class="btn sm" id="eg-theme">' + (theme === 'dark' ? 'Light' : 'Dark') + ' theme</button>';
  document.body.insertBefore(top, document.body.firstChild);
  document.getElementById('eg-theme').onclick = function () {
    opts.theme = theme === 'dark' ? 'light' : 'dark';
    location.hash = new URLSearchParams(opts).toString(); location.reload();
  };
  var chip = document.createElement('div'); chip.className = 'mockup-chip'; chip.textContent = 'Specimens with invented data'; document.body.appendChild(chip);
})();
