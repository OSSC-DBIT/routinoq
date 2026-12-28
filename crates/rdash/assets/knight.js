// Tux in the black armour, for Berserk mode: twice his size, a wolf's helm, a torn cape, an iron arm with a cannon in
// it, and a slab of a sword that is longer than he is tall. Only the drawing is here; what he does is in scene.js.
// He is built anew for every frame from joints (feet, hips, shoulders, hands), so he can really swing that thing.
// Everything is drawn facing right; (0, 0) is the ground between his feet.
"use strict";
const Knight = (() => {
  const C = {
    k: "#07070c", d: "#191c28", m: "#333a4d", l: "#5f6b86", h: "#a3b0c8", w: "#eef2f8", r: "#ff2b2b", q: "#a3141b", o: "#c8641c", O: "#ff9d2e", n: "#4a2f22", N: "#7a5236",
    c: "#0c0a10", C: "#1d1620", x: "#33202a", s: "#838ea6", S: "#b4bfd2", t: "#4b546a", b: "#6d1016",
  };
  const FW = 170, FH = 110, OX = 85, OY = 88;
  const sheet = () => { const c = document.createElement("canvas"); c.width = FW; c.height = FH; return c; };
  const fig = sheet(), ink = sheet(), F = fig.getContext("2d"), I = ink.getContext("2d");

  /** A filled shape on whole pixels, without soft edges. */
  function poly(g, pts, colour) {
    g.fillStyle = colour;
    let top = Infinity, end = -Infinity;
    for (const [, y] of pts) { top = Math.min(top, y); end = Math.max(end, y); }
    for (let y = Math.floor(top); y <= Math.ceil(end); y++) {
      const at = [], m = y + .5;
      for (let i = 0; i < pts.length; i++) {
        const [ax, ay] = pts[i], [bx, by] = pts[(i + 1) % pts.length];
        if (ay <= m !== by <= m) at.push(ax + (m - ay) / (by - ay) * (bx - ax));
      }
      at.sort((a, b) => a - b);
      for (let i = 0; i + 1 < at.length; i += 2) { const a = Math.round(at[i]), b = Math.round(at[i + 1]); if (b > a) g.fillRect(a, y, b - a, 1); }
    }
  }
  const kept = new Map();
  /** A piece of him as rows of colour letters; `other` paints it in other colours. */
  function rows(g, art, x, y, other) {
    const key = other ?? "";
    if (!kept.has(art)) kept.set(art, new Map());
    let c = kept.get(art).get(key);
    if (!c) {
      c = document.createElement("canvas"); c.width = Math.max(...art.map(r => r.length)); c.height = art.length;
      const q = c.getContext("2d");
      art.forEach((r, j) => [...r].forEach((ch, i) => { const k = other ? C[ch] && (ch === "w" ? "#c4aaa2" : other) : C[ch]; if (k) { q.fillStyle = k; q.fillRect(i, j, 1, 1); } }));
      kept.get(art).set(key, c);
    }
    g.drawImage(c, Math.round(x), Math.round(y));
  }
  /** A piece of an arm or a leg: a plate with light on its upper edge. */
  function limb(g, [ax, ay], [bx, by], w, c = ["d", "m", "l"]) {
    const n = Math.hypot(bx - ax, by - ay) || 1, px = -(by - ay) / n, py = (bx - ax) / n, up = py > 0 || (py === 0 && px > 0) ? -1 : 1;
    const strip = (a, b, colour) => poly(g, [[ax + px * a, ay + py * a], [bx + px * a, by + py * a], [bx + px * b, by + py * b], [ax + px * b, ay + py * b]], colour);
    strip(-w / 2, w / 2, C[c[0]]);
    strip(up * (w / 2 - w * .7), up * w / 2, C[c[1]]);
    strip(up * (w / 2 - 1), up * w / 2, C[c[2]]);
  }
  /** The joint between two points for two bones of these lengths; `side` says to which side it bends. */
  function bend([ax, ay], [bx, by], p, q, side) {
    const d = Math.min(Math.hypot(bx - ax, by - ay), p + q - .01) || .01, a = (p * p - q * q + d * d) / (2 * d), h = Math.sqrt(Math.max(0, p * p - a * a));
    const ux = (bx - ax) / d, uy = (by - ay) / d;
    return [ax + ux * a - uy * h * side, ay + uy * a + ux * h * side];
  }

  const HELM = [
    "h.....................",
    "lh.....h..............",
    ".lm....lh.............",
    ".dlm...dlm............",
    "..dlmm.ddlm...........",
    "...ddmmddmmlll........",
    "....dddmmdmmlhhl......",
    "...ddddmmmmmmllhhm....",
    "...dddmmkkkmmmmllhhm..",
    "..ddddmkkkkkkkdmmmllhm",
    "..ddddmdkkkkkkkkddmmlh",
    "..dddddmmddkkkkkkddmmm",
    "...dddddmmmmdddmmmmmmk",
    "...kddddddmkwkkwkwkwk.",
  ];
  // the lower jaw; behind the teeth is still a penguin
  const JAW = ["....koOkkkwkwkwk..", "...dddmoOOmmmmm...", "....kddddmmmmd...."];
  const CHEST = [
    "....mmmllllmmm......",
    "..mmmllhhhllllmmm...",
    ".dmmllhhhlllllmmmd..",
    ".dmmllhhllllllmmmdd.",
    ".ddmmlllllllmmmmddd.",
    ".kdddmmmmmmmmmddddk.",
    "..kddkkkkkkkkkkddk..",
    "..dmmmlllllmmmmddk..",
    "..kddkkkkkkkkkkddk..",
    "...dmmmllllmmmddk...",
    "...kkkkkkkkkkkkkk...",
    "...nNNNnnhhhnnNNn...",
    "..dmmmdkmmmmkdmmmd..",
    "..dmmddkdmmdkddmmd..",
    "...ddd..dddd..ddd...",
  ];
  CHEST.forEach((row, j) => { CHEST[j] = [row]; });
  const PAULDRON = ["h...........", "lh...h......", ".lm..lh..h..", ".dlm.dlm.lm.", "..dllhhhllm.", ".dllhhhhlmmm", "dmllhhllllmm", "dmmllllllmmd", "kddmmmmmmddk", ".kkkddddkkk."];
  const BOOT = [".dmll.....", "ddmmlll...", "ddmmmmllm.", "ddmmmmmlmh", "kkdkkmkkmk"];
  const FIST = [".mml.", "dmllm", "dmmlm", "kdmmk", ".kkk."];

  /** The sword: from the hand at (x, y) along the angle `a`. `flip` turns its edge to the other side. */
  const BLADE = 45, REACH = 6 + BLADE;
  function sword(g, x, y, a, flip = 1, blood = 0) {
    const c = Math.cos(a), s = Math.sin(a), at = (r, k) => [x + c * r - s * k * flip, y + s * r + c * k * flip], box = (r0, r1, k0, k1, colour) => poly(g, [at(r0, k0), at(r1, k0), at(r1, k1), at(r0, k1)], colour);
    box(-7, 6, -1, 1, C.N); for (let i = -5; i < 6; i += 3) box(i, i + 1, -1, 1, C.n);
    box(-9, -7, -1.6, 1.6, C.l);
    poly(g, [at(6, -5), at(6 + BLADE - 8, -5), at(6 + BLADE, 3), at(6 + BLADE - 2, 5), at(6, 5)], C.s);
    poly(g, [at(6, -5), at(6 + BLADE - 8, -5), at(6 + BLADE - 6, -2.6), at(6, -2.6)], C.t);
    poly(g, [at(6, 3), at(6 + BLADE - 1, 3), at(6 + BLADE - 2, 5), at(6, 5)], C.w);
    box(10, 34, -.8, .6, C.S); box(10, 34, -1.6, -.8, C.t);
    if (blood) { box(26, 6 + BLADE - 5, .5, 2.6, C.b); box(33, 6 + BLADE - 3, -2, 1, C.q); box(20, 27, 1.7, 2.6, C.b); }
    for (const r of [18, 27, 41]) box(r, r + 1.6, 3.8, 5.1, C.t); // the notches of many fights
    box(5, 8, -6, 6, C.m); box(5, 6, -6, 6, C.h);
  }

  /** The cape: strips of cloth from the shoulders, each with its own torn end. */
  function cape(g, x, y, wind, t, down) {
    const K = 11, S = 10, P = [];
    for (let k = 0; k <= K; k++) {
      const long = [23, 26, 22, 28, 23, 31, 24, 32, 25, 33, 26, 29][k] + wind * 9, out = k / K, strip = [];
      let px = x + 5 - k, py = y + (k > 7 ? 1 : 0);
      for (let i = 0; i <= S; i++) {
        strip.push([px, Math.min(py, down)]);
        const f = i / S, a = Math.PI / 2 + out * (.36 + wind * 1.05) + Math.sin(t * .35 - i * .75 + k * .5) * (.1 + wind * .22) * f;
        px += Math.cos(a) * long / S; py += Math.sin(a) * long / S;
      }
      P.push(strip);
    }
    for (let k = 0; k < K; k++) for (let i = 0; i < S; i++) {
      const last = i >= S - 1;
      poly(g, last ? [P[k][i], P[k + 1][i], P[k + (k % 2)][i + 1]] : [P[k][i], P[k + 1][i], P[k + 1][i + 1], P[k][i + 1]], k % 3 === 1 ? C.C : k === K - 1 ? C.x : C.c);
    }
  }

  /**
   * One picture of him. `p`: dir (1 or -1), t (time in frames), drop (how low he crouches), lean (upper body forward),
   * feet ([[x, y], [x, y]], the near one first), hand and blade (the sword hand and the angle of the blade, null: no sword),
   * two (both hands on it), lift (his breath), arm (the iron arm's hand), cannon (it is folded open), jaw (0 to 3), eye (0 to 1), wind (0 to 1),
   * floor (how far below his feet the ground is), blood, ink (only his shape, in this colour), size.
   * Returns where his eye is in the world.
   */
  function draw(g, x, y, p = {}) {
    const { dir = 1, t = 0, drop = 0, lean = 0, feet = [[-6, 0], [7, 0]], hand = [9, -16], blade = -2.3, two = false, arm = [12, -11], floor = 0, cannon = false, jaw = 0, eye = 1, wind = .15, nod = 0, flip = 1, blood = 0, size = 1, rot = 0, lift = 0 } = p;
    F.clearRect(0, 0, FW, FH);
    F.save(); F.translate(OX, OY);
    const hip = [0, -12 + drop], sh = [lean, -25 + drop + lift], near = [sh[0] - 6, sh[1] + 3], far = [sh[0] + 7, sh[1] + 3], down = floor + 1;
    cape(F, sh[0] - 3, sh[1] - 1, wind, t, down);
    const leg = ([fx, fy], h, c) => {
      const foot = [fx, fy - 4], knee = bend(h, foot, 6, 6, -1);
      limb(F, h, knee, 8, c); limb(F, knee, foot, 7, c);
      F.fillStyle = C[c[2]]; F.fillRect(Math.round(knee[0]), Math.round(knee[1]) - 2, 3, 2); F.fillRect(Math.round(knee[0]) + 3, Math.round(knee[1]) - 3, 1, 1);
      rows(F, BOOT, fx - 4, fy - 5);
    };
    const reach = (from, to, side, c) => {
      const el = bend(from, to, 9, 8, side), n = Math.hypot(to[0] - from[0], to[1] - from[1]), k = Math.min(1, 17 / (n || 1)), end = [from[0] + (to[0] - from[0]) * k, from[1] + (to[1] - from[1]) * k];
      limb(F, from, el, 6, c); limb(F, el, end, 7, c);
      F.fillStyle = C[c[2]]; const o = side > 0 ? 1 : -1; F.fillRect(Math.round(el[0]) - 1, Math.round(el[1]) + 3 * o, 2, 2);
      return end;
    };
    leg(feet[1], [hip[0] + 4, hip[1]], ["k", "d", "m"]);
    const grip = [hand[0] + lean, hand[1] + drop + lift], iron = two ? [grip[0] + Math.cos(blade) * -4, grip[1] + Math.sin(blade) * -4] : [arm[0] + lean, arm[1] + drop + lift];
    const fist = reach(far, iron, 1, ["k", "m", "l"]);
    if (cannon) {
      const a = Math.atan2(iron[1] - far[1], iron[0] - far[0]), c = Math.cos(a), s = Math.sin(a), at = (r, k) => [fist[0] + c * r - s * k, fist[1] + s * r + c * k];
      poly(F, [at(-3, -3), at(7, -3), at(7, 3), at(-3, 3)], C.d); poly(F, [at(-3, -3), at(7, -3), at(7, -1.5), at(-3, -1.5)], C.h); poly(F, [at(6, -4), at(8, -4), at(8, 4), at(6, 4)], C.l); poly(F, [at(8, -2), at(9, -2), at(9, 2), at(8, 2)], C.k);
      poly(F, [at(-1, 3), at(1, 3), at(-1, 8), at(-3, 8)], C.m); // his hand, folded down
    } else rows(F, FIST, fist[0] - 2, fist[1] - 2);
    leg(feet[0], [hip[0] - 4, hip[1]], ["d", "m", "l"]);
    CHEST.forEach((row, j) => rows(F, row, -10 + lean * (1 - j / CHEST.length), sh[1] - 1 + j - (j > 9 ? lift : 0)));
    // the brand
    const glow = p.brand ?? .6 + .4 * Math.sin(t * .4), bx = Math.round(lean * .7) + 1, by = Math.round(sh[1]);
    F.fillStyle = glow > .5 ? C.r : C.q; for (const [i, j] of [[0, 0], [2, 0], [1, 1], [1, 2], [0, 3], [1, 3], [2, 3], [1, 4]]) F.fillRect(bx + i, by + j, 1, 1);
    // the head
    const hx = Math.round(sh[0] - 7), hy = Math.round(sh[1] - 14 + nod);
    if (jaw) { F.fillStyle = C.b; F.fillRect(hx + 9, hy + 13, 10, 1 + jaw); }
    rows(F, JAW, hx + 3 - (jaw > 1 ? 1 : 0), hy + 13 + Math.round(jaw));
    rows(F, HELM, hx, hy);
    if (eye > 0) {
      F.fillStyle = eye > .4 ? C.r : C.q;
      for (const [i, j, n] of [[8, 9, 3], [9, 10, 5], [12, 11, 3]]) F.fillRect(hx + i, hy + j, n, 1);
      if (eye > .8) { F.fillStyle = "#ffd9c4"; F.fillRect(hx + 12, hy + 10, 2, 1); }
    }
    if (blade != null) sword(F, ...grip, blade, flip, blood);
    reach(near, grip, p.elbow ?? 1, ["d", "m", "l"]);
    rows(F, FIST, grip[0] - 2, grip[1] - 2);
    rows(F, PAULDRON, near[0] - 7, near[1] - 7);
    F.clearRect(-OX, floor + 1, FW, FH); // what is in the ground is not seen
    F.restore();
    // his shape in one colour, for the dark line around him
    I.globalCompositeOperation = "source-over"; I.clearRect(0, 0, FW, FH); I.drawImage(fig, 0, 0);
    I.globalCompositeOperation = "source-in"; I.fillStyle = p.ink ?? C.k; I.fillRect(0, 0, FW, FH);
    g.save();
    g.translate(Math.round(x), Math.round(y)); g.scale(dir * size, size);
    if (rot) { g.translate(0, -8); g.rotate(rot); g.translate(0, 8); }
    for (const [i, j] of [[-1, 0], [1, 0], [0, -1], [0, 1]]) g.drawImage(ink, i - OX, j - OY);
    g.drawImage(p.ink ? ink : fig, -OX, -OY);
    g.restore();
    return [x + dir * size * (hx + 12), y + size * (hy + 10)];
  }

  /** The beast in him: only the head, a shadow `z` times as big, with its jaws `open` pixels wide. (x, y) is its throat. */
  function beast(g, x, y, z, open, dir) {
    F.clearRect(0, 0, FW, FH);
    F.fillStyle = "#2a0509"; F.fillRect(9, 13, 11, open + 1);
    rows(F, JAW, 3, 13 + open, "#050205"); rows(F, HELM, 0, 0, "#050205");
    F.fillStyle = C.r; for (const [i, j, n] of [[8, 9, 3], [9, 10, 5], [12, 11, 3], [5, 7, 2], [6, 8, 1]]) F.fillRect(i, j, n, 1);
    F.fillStyle = "#ffd9c4"; F.fillRect(12, 10, 2, 1);
    I.globalCompositeOperation = "source-over"; I.clearRect(0, 0, FW, FH); I.drawImage(fig, 0, 0);
    I.globalCompositeOperation = "source-in"; I.fillStyle = "#b3261f"; I.fillRect(0, 0, FW, FH);
    const at = (c, i, j) => { g.save(); g.translate(Math.round(x) + i, Math.round(y) + j); g.scale(dir * z, z); g.drawImage(c, 0, 0, 24, 24, -8, -14, 24, 24); g.restore(); };
    at(ink, -1, 0); at(ink, 1, 0); at(ink, 0, -1); at(fig, 0, 0);
  }

  /** The feet of a heavy walk; `f` goes from 0 to 1 for two steps. */
  const steps = (f, wide = 7, high = 3) => [0, .5].map(o => { const a = (f + o) * 2 * Math.PI; return [Math.cos(a) * wide, -Math.max(0, Math.sin(a)) * high]; });

  return { draw, beast, sword, poly, steps, REACH, C };
})();
