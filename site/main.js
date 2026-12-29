'use strict';
// A scripted, silent miniature of the canvas. One voice at a time; Talk cuts in.
(() => {
  const $ = (s, el = document) => el.querySelector(s);
  const $$ = (s, el = document) => [...el.querySelectorAll(s)];

  // The screenshot is optional: without it the drawn frame stays.
  const shot = $('.frame img');
  const drop = () => shot.remove();
  shot.addEventListener('error', drop);
  if (shot.complete && !shot.naturalWidth && shot.loading !== 'lazy') drop();

  const NAMES = { you: 'You', claude: 'Claude', gpt: 'ChatGPT' };
  const SCRIPTS = [
    { lines: [
        ['you', 'Quick one. Is a hot dog a sandwich?'],
        ['claude', "Structurally, I'd say yes. Bread, filling, bread. The hinge is a technicality."],
        ['gpt', 'The hinge is the whole point. By that logic a taco is a sandwich with ambitions.'],
        ['claude', "I'm comfortable with that. A calzone, though, is where I would have to draw the line."],
        ['gpt', "Oh, we're drawing lines now? Then explain ravioli, which is just a very small calzone, and while you're at it the dumpling, the empanada and any burrito folded with real conviction."],
        ['claude', 'If ravioli is a sandwich, then ravioli in broth is a sandwich bath, and I am not prepared to reclassify soup every time somebody adds pasta to it.'],
      ],
      cuts: [
        [['you', 'Stop. I only wanted lunch.'], ['claude', 'Fair. Eat the hot dog. Argue about it later.'], ['gpt', 'Seconded. For the record, that is the first thing we have agreed on.']],
        [['you', 'Does mustard change anything?'], ['gpt', 'Legally, no. Emotionally, a great deal.'], ['claude', "I'd like it noted that we are now ruling on condiments."]],
      ] },
    { lines: [
        ['you', "I'm adopting a cat tonight. Help me name her."],
        ['claude', 'Lovely. What is she like? A name ought to suit the animal.'],
        ['gpt', 'Or skip all that and go big. I propose Admiral Biscuit.'],
        ['claude', 'Admiral Biscuit is strong. It does commit you to a cat with leadership qualities.'],
        ['gpt', 'Every cat has leadership qualities. None of them has followers. Which brings me to my second candidate, and then eleven more, beginning with Chairwoman Crumb and working toward a surprisingly moving case for Zamboni.'],
        ['claude', 'Before the other twelve, may I suggest we meet her first, see where she likes to sleep, and only then draw up a shortlist that reflects who she actually is?'],
      ],
      cuts: [
        [['you', "She's tiny and she's already up the curtains."], ['gpt', "Then it's Admiral. She has taken the high ground."], ['claude', 'I withdraw my objections. Also, perhaps move the curtains.']],
        [['you', "I'm calling her Steve."], ['claude', 'Steve. Unexpected, and honestly perfect.'], ['gpt', "Admiral Steve. I'm not giving up the rank."]],
      ] },
    { lines: [
        ['you', 'My test passes alone and fails with the others. Go.'],
        ['claude', 'That smells like shared state. Something is left behind by an earlier test.'],
        ['gpt', 'Or ordering. Run them shuffled and see whether the failure moves.'],
        ['claude', 'Good call. If it moves, it depends on a neighbour, and then we can bisect.'],
        ['gpt', 'Meanwhile check for a global clock, a temp file, a busy port, an environment variable, a warm cache, the time zone, the locale, a stray thread, daylight saving and the phase of the moon.'],
        ['claude', "I'd put the moon fairly low on that list, although there is a long and honourable history of bugs that only appeared on particular dates."],
      ],
      cuts: [
        [['you', 'It was a global. I set it myself.'], ['claude', 'It happens to the best of us. Reset it in teardown and you are done.'], ['gpt', "I'll cross the moon off."]],
        [['you', 'Slower. One thing at a time.'], ['gpt', 'One thing: shuffle the tests.'], ['claude', 'And when it fails, tell us which test ran just before.']],
      ] },
  ];

  const reduce = matchMedia('(prefers-reduced-motion: reduce)');
  const demo = $('#demo'), stage = $('#stage'), svg = $('#arrows'), caps = $('#captions');
  const talk = $('#talk'), pauseBtn = $('#pause'), floorEl = $('#floor'), cueEl = $('#cue'), hint = $('#hint'), announce = $('#announce');
  const nodes = {};
  for (const el of $$('.node', stage)) {
    const bars = $('.bars', el);
    for (let i = 0; i < 17; i++) bars.append(document.createElement('i'));
    nodes[el.dataset.who] = { el, bars: [...bars.children], state: $('.state', el) };
  }

  /* ---- arrows: who hears whom ---- */
  const NS = 'http://www.w3.org/2000/svg';
  const KIND = { claude: 'c', gpt: 'm', you: 'v' };
  const make = (tag, attrs) => { const e = document.createElementNS(NS, tag); for (const k in attrs) e.setAttribute(k, attrs[k]); return e; };
  const defs = make('defs', {});
  for (const k of ['c', 'm', 'v']) {
    const m = make('marker', { id: 'a-' + k, viewBox: '0 0 10 10', refX: 7, refY: 5, markerWidth: 14, markerHeight: 14, markerUnits: 'userSpaceOnUse', orient: 'auto' });
    m.append(make('path', { d: 'M0 0L10 5L0 10z', class: 'head ' + k }));
    defs.append(m);
  }
  svg.append(defs);
  const idle = [0, 1, 2].map(() => svg.appendChild(make('path', {})));
  const live = [0, 1].map(() => svg.appendChild(make('path', {})));
  let geo = null, speaker = null;

  function layout() {
    const s = stage.getBoundingClientRect();
    const box = w => { const r = nodes[w].el.getBoundingClientRect(); return { l: r.left - s.left, r: r.right - s.left, t: r.top - s.top, b: r.bottom - s.top, x: (r.left + r.right) / 2 - s.left, y: (r.top + r.bottom) / 2 - s.top }; };
    const c = box('claude'), g = box('gpt'), y = box('you');
    const gap = 7;
    // each pair is [start, control, end]
    // on a phone the two AIs are too close for an arrow between them: arc over the top instead
    const top = g.l - c.r > 90
      ? [[c.r + gap, c.y - 6], [(c.r + g.l) / 2, c.y - 32], [g.l - gap, g.y - 6]]
      : [[c.x + 24, c.t - gap], [(c.x + g.x) / 2, c.t - 46], [g.x - 24, g.t - gap]];
    const lx = Math.min(c.x - 12, y.l - 26), rx = Math.max(g.x + 12, y.r + 26);
    const left = [[lx, c.b + gap], [lx, y.y], [y.l - gap, y.y]];
    const right = [[rx, g.b + gap], [rx, y.y], [y.r + gap, y.y]];
    const rev = p => [p[2], p[1], p[0]];
    const d = p => `M${p[0]}Q${p[1]} ${p[2]}`;
    geo = { claude: [d(top), d(left)], gpt: [d(rev(top)), d(rev(right))], you: [d(rev(left)), d(rev(right))] };
    [top, left, right].forEach((p, i) => idle[i].setAttribute('d', d(p)));
    drawArrows();
  }
  function drawArrows() {
    live.forEach((p, i) => {
      if (speaker && geo) {
        p.setAttribute('d', geo[speaker][i]);
        p.setAttribute('class', 'on ' + KIND[speaker]);
        p.setAttribute('marker-end', `url(#a-${KIND[speaker]})`);
        p.style.display = '';
      } else p.style.display = 'none';
    });
  }

  /* ---- state ---- */
  let script = 0, queue = [], line = null, wait = 500, pending = 0, spoken = false;
  let paused = false, visible = true, raf = 0, last = 0, clock = 0;
  const cutCount = [0, 0, 0];

  function setSpeaker(who) {
    speaker = who;
    for (const w in nodes) {
      const n = nodes[w];
      n.el.classList.toggle('speaking', w === who);
      n.state.textContent = w === who ? 'speaking' : 'listening';
      if (w !== who) n.bars.forEach(b => b.style.transform = '');
    }
    floorEl.textContent = who ? NAMES[who] : 'open';
    drawArrows();
    if (who === 'claude' || who === 'gpt') {
      const other = who === 'claude' ? 'ChatGPT' : 'Claude';
      cueEl.innerHTML = `<small>${other} first hears</small>“From ${who === 'gpt' ? 'GPT' : NAMES[who]}:”`;
      cueEl.style.setProperty('--voice', `var(--${who === 'claude' ? 'coral' : 'mint'})`);
      cueEl.classList.add('show');
    } else cueEl.classList.remove('show');
  }

  function addCaption(who, text = '') {
    const li = document.createElement('li');
    li.className = who;
    li.innerHTML = `<b>${NAMES[who]}</b><p></p>`;
    li.lastElementChild.textContent = text;
    caps.append(li);
    while (caps.children.length > 5) caps.firstElementChild.remove();
    return li.lastElementChild;
  }

  function start(who, text) {
    line = { who, words: text.split(' '), i: 0, t: 0, p: addCaption(who) };
    setSpeaker(who);
    word();
  }
  function word() {
    const w = line.words[line.i++];
    line.p.append((line.i > 1 ? ' ' : '') + w);
    line.t = 110 + w.length * 28 + (/[.?!:]$/.test(w) ? 330 : /,$/.test(w) ? 150 : 0);
  }
  function finish() {
    if (spoken) announce.textContent = `${NAMES[line.who]}: ${line.words.join(' ')}`;
    line = null;
    setSpeaker(null);
    wait = 650;
    if (!queue.length) {
      hint.textContent = 'Your turn, if you like. Otherwise they carry on.';
      wait = 3600;
    }
  }
  function next() {
    if (!queue.length) { choose((script + 1) % SCRIPTS.length, false); return; }
    const [who, text] = queue.shift();
    start(who, text);
  }

  // Stop whoever is talking: what they had left is gone.
  function cutOff() {
    const rest = line.words.slice(line.i).join(' ');
    if (rest) {
      const s = document.createElement('s');
      s.setAttribute('aria-hidden', 'true');
      s.textContent = ' ' + rest;
      const tag = document.createElement('span');
      tag.className = 'cut-tag';
      tag.textContent = 'you cut in';
      line.p.append(s, ' ', tag);
    }
    const n = nodes[line.who];
    line = null;
    setSpeaker(null);
    n.state.textContent = 'stopped';
  }

  function cutIn() {
    if ((line && line.who === 'you') || pending > 0) return;
    spoken = true;
    const set = SCRIPTS[script].cuts[cutCount[script]++ % SCRIPTS[script].cuts.length];
    queue = set.slice();
    hint.textContent = 'They answer you now.';
    if (reduce.matches) {
      // no motion: show the cut and the whole exchange at once
      if (speaker && speaker !== 'you' && caps.lastElementChild) {
        const p = caps.lastElementChild.lastElementChild;
        const words = p.textContent.split(' ');
        const half = Math.ceil(words.length / 2);
        line = { who: speaker, words, i: half, p };
        p.textContent = words.slice(0, half).join(' ');
        cutOff();
      }
      announce.textContent = queue.map(([who, text]) => { addCaption(who, text); return `${NAMES[who]}: ${text}`; }).join(' ');
      queue = [];
      still(set[set.length - 1][0]);
      hint.textContent = 'Press Talk to cut in again.';
      return;
    }
    if (line) {
      // As in the app: about 150 ms of your voice before theirs stops.
      pending = 150;
      nodes.you.el.classList.add('speaking');
      nodes.you.state.textContent = 'speaking';
    } else wait = 0;
    if (paused) setPaused(false); else run();
  }

  function levels() {
    const on = [speaker, pending > 0 ? 'you' : null];
    for (const w of on) {
      if (!w) continue;
      nodes[w].bars.forEach((b, i) => {
        const env = .45 + .55 * Math.sin(Math.PI * (i + .5) / 17);
        const wob = Math.abs(Math.sin(clock / 95 + i * 1.7) * .6 + Math.sin(clock / 53 + i * .63) * .4);
        b.style.transform = `scaleY(${(.14 + .86 * env * wob).toFixed(2)})`;
      });
    }
  }

  function tick(now) {
    raf = 0;
    if (paused || !visible || reduce.matches) return;
    const dt = last ? Math.min(100, now - last) : 16;
    last = now; clock += dt;
    if (pending > 0) {
      pending -= dt;
      if (pending <= 0) { pending = 0; if (line) cutOff(); wait = 120; }
    } else if (line) {
      line.t -= dt;
      if (line.t <= 0) { if (line.i < line.words.length) word(); else finish(); }
    } else {
      wait -= dt;
      if (wait <= 0) next();
    }
    levels();
    raf = requestAnimationFrame(tick);
  }
  function run() { if (!raf && !paused && visible && !reduce.matches) { last = 0; raf = requestAnimationFrame(tick); } }
  function halt() { cancelAnimationFrame(raf); raf = 0; }

  function setPaused(p) {
    paused = p;
    demo.classList.toggle('paused', p);
    pauseBtn.textContent = p ? 'Play' : 'Pause';
    if (p) halt(); else run();
  }

  /* ---- reduced motion: a still frame, advanced by hand ---- */
  function still(who) {
    setSpeaker(who);
    nodes[who].bars.forEach((b, i) => b.style.transform = `scaleY(${(.2 + .7 * Math.abs(Math.sin(i * 1.7))).toFixed(2)})`);
  }

  function choose(i, byUser) {
    script = i;
    queue = SCRIPTS[i].lines.slice();
    line = null; pending = 0; wait = byUser ? 200 : 500;
    caps.textContent = '';
    setSpeaker(null);
    hint.textContent = 'Cut in whenever you like.';
    $$('[data-script]').forEach(b => b.setAttribute('aria-pressed', String(+b.dataset.script === i)));
    if (reduce.matches) {
      for (let k = 0; k < 3; k++) addCaption(...queue.shift());
      still('gpt');
    } else if (byUser && paused) setPaused(false);
    else run();
  }

  talk.addEventListener('click', cutIn);
  pauseBtn.addEventListener('click', () => {
    if (!reduce.matches) return setPaused(!paused);
    if (!queue.length) return choose((script + 1) % SCRIPTS.length, true);
    const [who, text] = queue.shift();
    addCaption(who, text);
    announce.textContent = `${NAMES[who]}: ${text}`;
    still(who);
  });
  $$('[data-script]').forEach(b => b.addEventListener('click', () => choose(+b.dataset.script, true)));
  // T also talks, only while focus is inside the miniature.
  demo.addEventListener('keydown', e => {
    if (e.key.toLowerCase() === 't' && !e.repeat && !e.ctrlKey && !e.metaKey && !e.altKey) { e.preventDefault(); cutIn(); }
  });

  const see = v => { visible = v && !document.hidden; if (visible) run(); else halt(); };
  let onScreen = true;
  new IntersectionObserver(([e]) => { onScreen = e.isIntersecting; see(onScreen); }, { threshold: .15 }).observe(demo);
  document.addEventListener('visibilitychange', () => see(onScreen));
  new ResizeObserver(layout).observe(stage);
  document.fonts.ready.then(layout);

  function mode() {
    halt();
    pauseBtn.textContent = reduce.matches ? 'Next line' : paused ? 'Play' : 'Pause';
    choose(script, false);
  }
  reduce.addEventListener('change', mode);
  layout();
  mode();
})();
