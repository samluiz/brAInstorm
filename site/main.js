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

  // The page is in English or, under pt/, in Portuguese. Remember which one was picked.
  const PT = document.documentElement.lang !== 'en';
  for (const a of $$('[data-lang]')) a.addEventListener('click', () => {
    try { localStorage.setItem('lang', a.dataset.lang); } catch { /* no storage */ }
  });
  const T = PT ? {
    you: 'Você', open: 'ninguém', speaking: 'falando', listening: 'ouvindo', stopped: 'parou', cut: 'você interrompeu',
    hears: n => `Antes, o ${n} ouve`, cue: { claude: 'O Claude diz:', gpt: 'O GPT diz:' },
    turn: 'Sua vez, se quiser. Senão, eles continuam.', answer: 'Agora eles respondem a você.', again: 'Aperte Falar para interromper de novo.',
    whenever: 'Interrompa quando quiser.', play: 'Continuar', pause: 'Pausar', next: 'Próxima fala',
  } : {
    you: 'You', open: 'open', speaking: 'speaking', listening: 'listening', stopped: 'stopped', cut: 'you cut in',
    hears: n => `${n} first hears`, cue: { claude: 'From Claude:', gpt: 'From GPT:' },
    turn: 'Your turn, if you like. Otherwise they carry on.', answer: 'They answer you now.', again: 'Press Talk to cut in again.',
    whenever: 'Cut in whenever you like.', play: 'Play', pause: 'Pause', next: 'Next line',
  };
  const NAMES = { you: T.you, claude: 'Claude', gpt: 'ChatGPT' };
  const ENGLISH = [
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

  const PORTUGUESE = [
    { lines: [
        ['you', 'Uma rápida: cachorro-quente é sanduíche?'],
        ['claude', 'Estruturalmente, eu diria que sim. Pão, recheio, pão. A dobradiça é um detalhe técnico.'],
        ['gpt', 'A dobradiça é a questão toda. Por essa lógica, um taco é um sanduíche com ambições.'],
        ['claude', 'Convivo bem com isso. Já no calzone eu teria que traçar um limite.'],
        ['gpt', 'Ah, agora temos limites? Então me explica o ravióli, que é só um calzone bem pequeno, e aproveita e explica o pastel, a empanada, a coxinha e qualquer burrito dobrado com convicção.'],
        ['claude', 'Se ravióli é sanduíche, então ravióli na sopa é um sanduíche de molho, e eu não estou disposto a reclassificar a sopa toda vez que alguém põe massa nela.'],
      ],
      cuts: [
        [['you', 'Chega. Eu só queria almoçar.'], ['claude', 'Justo. Come o cachorro-quente. A discussão fica para depois.'], ['gpt', 'Apoiado. E registre-se: é a primeira coisa em que concordamos.']],
        [['you', 'Purê muda alguma coisa?'], ['gpt', 'Juridicamente, não. Emocionalmente, muito.'], ['claude', 'Quero deixar registrado que agora estamos julgando purê.']],
      ] },
    { lines: [
        ['you', 'Vou adotar uma gata hoje à noite. Me ajudem com o nome.'],
        ['claude', 'Que delícia. Como ela é? O nome tem que combinar com o bicho.'],
        ['gpt', 'Ou pula isso e pensa grande. Proponho Almirante Biscoito.'],
        ['claude', 'Almirante Biscoito é forte. Mas exige uma gata com perfil de liderança.'],
        ['gpt', 'Toda gata tem perfil de liderança. Nenhuma tem seguidores. O que me leva à segunda candidata, e depois a mais onze, começando por Presidenta Farofa e chegando a uma defesa surpreendentemente comovente de Paçoca.'],
        ['claude', 'Antes das outras doze, que tal conhecer a gata primeiro, ver onde ela gosta de dormir e só então montar uma lista que combine com quem ela é?'],
      ],
      cuts: [
        [['you', 'Ela é minúscula e já subiu na cortina.'], ['gpt', 'Então é Almirante. Ela já tomou o terreno alto.'], ['claude', 'Retiro minhas objeções. E talvez seja bom tirar a cortina.']],
        [['you', 'Vai se chamar Cláudio.'], ['claude', 'Cláudio. Inesperado e, sinceramente, perfeito.'], ['gpt', 'Almirante Cláudio. Da patente eu não abro mão.']],
      ] },
    { lines: [
        ['you', 'Meu teste passa sozinho e falha junto com os outros. Valendo.'],
        ['claude', 'Isso cheira a estado compartilhado. Algum teste anterior deixou algo para trás.'],
        ['gpt', 'Ou é a ordem. Embaralha os testes e vê se a falha muda de lugar.'],
        ['claude', 'Boa. Se mudar, ele depende de um vizinho, e aí dá para ir cortando pela metade.'],
        ['gpt', 'Enquanto isso, confere relógio global, arquivo temporário, porta ocupada, variável de ambiente, cache quente, fuso horário, idioma do sistema, thread perdida, horário de verão e a fase da lua.'],
        ['claude', 'Eu deixaria a lua mais para o fim da lista, embora exista uma longa e honrada história de bugs que só apareciam em certas datas.'],
      ],
      cuts: [
        [['you', 'Era uma global. Fui eu que mexi.'], ['claude', 'Acontece com todo mundo. Restaura no teardown e pronto.'], ['gpt', 'Vou riscar a lua da lista.']],
        [['you', 'Mais devagar. Uma coisa de cada vez.'], ['gpt', 'Uma coisa: embaralha os testes.'], ['claude', 'E quando falhar, conta qual teste rodou logo antes.']],
      ] },
  ];
  const SCRIPTS = PT ? PORTUGUESE : ENGLISH;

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
      n.state.textContent = w === who ? T.speaking : T.listening;
      if (w !== who) n.bars.forEach(b => b.style.transform = '');
    }
    floorEl.textContent = who ? NAMES[who] : T.open;
    drawArrows();
    if (who === 'claude' || who === 'gpt') {
      const other = who === 'claude' ? 'ChatGPT' : 'Claude';
      cueEl.innerHTML = `<small>${T.hears(other)}</small>“${T.cue[who]}”`;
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
      hint.textContent = T.turn;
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
      tag.textContent = T.cut;
      line.p.append(s, ' ', tag);
    }
    const n = nodes[line.who];
    line = null;
    setSpeaker(null);
    n.state.textContent = T.stopped;
  }

  function cutIn() {
    if ((line && line.who === 'you') || pending > 0) return;
    spoken = true;
    const set = SCRIPTS[script].cuts[cutCount[script]++ % SCRIPTS[script].cuts.length];
    queue = set.slice();
    hint.textContent = T.answer;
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
      hint.textContent = T.again;
      return;
    }
    if (line) {
      // As in the app: about 150 ms of your voice before theirs stops.
      pending = 150;
      nodes.you.el.classList.add('speaking');
      nodes.you.state.textContent = T.speaking;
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
    pauseBtn.textContent = p ? T.play : T.pause;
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
    hint.textContent = T.whenever;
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
    pauseBtn.textContent = reduce.matches ? T.next : paused ? T.play : T.pause;
    choose(script, false);
  }
  reduce.addEventListener('change', mode);
  layout();
  mode();
})();
