// The pixel world on top of the dashboard: Tux between the server, the router and the connected devices.
// Everything in it follows the real numbers: packets on the cable (speed), devices (who is on the Wi-Fi), ad bugs
// (blocked lookups), the broken cable (no internet), sweat (too hot). In between Tux just plays around, much like
// on the router's LED matrix. The page says every state in words too; this is only the fun part.
"use strict";
const Scene = (() => {
  const H = 64, GROUND = 53, FPS = 12;
  const C = {
    K: "#11141c", D: "#465066", W: "#f4f6fa", G: "#aeb7c6", O: "#ff9d2e", Y: "#f0c040", R: "#ee5a5f", P: "#ffa3b5",
    B: "#4db5f5", b: "#2a63c9", U: "#ee72b6", T: "#177f86", t: "#0d5257", N: "#a8652f", n: "#6b3d1c", S: "#8d97aa", s: "#475064",
    L: "#5fd38d", M: "#b57bf2", E: "#ffe9b8", q: "#8a1f25", e: "#43090f", z: "#5b2f2d", Z: "#87524a",
  };
  const BG = "#0b0d13", TOWN = "#131721", LINE = "#2b3243", LABEL = "#929bae";

  // ---------------------------------------------------------------- pixels

  function canvas(w, h) {
    const c = document.createElement("canvas");
    c.width = w; c.height = h;
    return c;
  }
  /** Rows of colour letters to a small canvas; with `outline` a line of that colour runs around the figure. */
  function sprite(rows, outline) {
    const w = Math.max(...rows.map(r => r.length)), c = canvas(w + 2, rows.length + 2), g = c.getContext("2d");
    const on = (x, y) => C[rows[y]?.[x]];
    if (outline) {
      g.fillStyle = outline;
      for (let y = -1; y <= rows.length; y++) for (let x = -1; x <= w; x++) {
        if (!on(x, y) && (on(x - 1, y) || on(x + 1, y) || on(x, y - 1) || on(x, y + 1))) g.fillRect(x + 1, y + 1, 1, 1);
      }
    }
    rows.forEach((r, y) => [...r].forEach((p, x) => { if (C[p]) { g.fillStyle = C[p]; g.fillRect(x + 1, y + 1, 1, 1); } }));
    return c;
  }

  // a 3 by 5 alphabet for the signs in the world
  const ABC = {
    A: "010101111101101", B: "110101110101110", C: "011100100100011", D: "110101101101110", E: "111100110100111", F: "111100110100100",
    G: "011100101101011", H: "101101111101101", I: "111010010010111", K: "101101110101101", L: "100100100100111", M: "101111111101101",
    N: "110101101101101", O: "010101101101010", P: "110101110100100", R: "110101110101101", S: "011100010001110", T: "111010010010010",
    U: "101101101101111", V: "101101101101010", W: "101101111111101", X: "101101010101101", Y: "101101010010010", Z: "111001010100111",
    0: "111101101101111", 1: "010110010010111", 2: "110001010100111", 3: "110001010001110", 4: "101101111001001", 5: "111100110001110",
    6: "011100111101111", 7: "111001010010010", 8: "111101111101111", 9: "111101111001110", "+": "000010111010000", "!": "010010010000010",
    "?": "110001010000010", "-": "000000111000000",
  };
  const wide = s => s.length * 4 - 1;
  function sign(g, s, x, y, colour) {
    g.fillStyle = colour;
    [...s].forEach((ch, i) => [...(ABC[ch] ?? "")].forEach((b, n) => { if (b === "1") g.fillRect(Math.round(x) + i * 4 + n % 3, Math.round(y) + Math.floor(n / 3), 1, 1); }));
  }

  // ---------------------------------------------------------------- Tux: a body, eyes, feet and two flippers

  const FRONT = [
    ".....KKKKKK.....", "....KKKKKKKK....", "...KKKKKKKKKK...", "...KKKKKKKKKK...", "...KKKKKKKKKK...", "...KKKKKKKKKK...",
    "...KKYYYYYYKK...", "...KKOOOOOOKK...", "....KWOOOOWK....", "...KKWWWWWWKK...", "..KKWWWWWWWWKK..", "..KWWWWWWWWWWK..",
    "..KWWWWWWWWWWK..", "..KWWWWWWWWWWK..", "..KKWWWWWWWWKK..", "...KKWWWWWWKK...",
  ];
  const BACK = FRONT.map((r, i) => i < 6 ? r : r.replace(/[WYO]/g, "K"));
  const SIDE = [
    "......KKKKK.....", "....KKKKKKKK....", "....KKKKKKKKK...", "....KKKKKKKKK...", "....KKKKKKKKK...", "....KKKKKKKKK...",
    "....KKKKKKYYYY..", "....KKKKKKOOOOO.", ".....KKKKWWOO...", "....KKKKWWWWK...", "...KKKKWWWWWWK..", "...KKKKWWWWWWK..",
    "..KKKKKWWWWWWK..", "..KKKKKWWWWWWK..", ".KKKKKKWWWWWKK..", ".KK.KKKKWWWKK...",
  ];
  // three rows of three, put on the face at rows 3 to 5
  const EYES = {
    open: ["WWW", "WKW", "WWW"], shut: ["KKK", "KKK", "WWW"], happy: ["KWK", "WKW", "KKK"], dizzy: ["WKW", "KWK", "WKW"],
    left: ["WWW", "KWW", "WWW"], right: ["WWW", "WWK", "WWW"], up: ["WKW", "WWW", "WWW"], none: ["KKK", "KKK", "KKK"],
  };
  const FEET = {
    stand: ["..OOOOK..KOOOO..", ".OOOOOO..OOOOOO."], a: ["....OOO...OOO...", "...OOOO...OOOO.."], b: ["......OOOO......", "......OOOOO....."],
    left: ["..OOOOK..K......", ".OOOOOO...OOOOO."], right: ["......K..KOOOO..", ".OOOOO...OOOOOO."], tuck: ["...OOOO..OOOO...", "................"],
  };
  // flipper pixels for the left side of the front view (the right one is mirrored)
  const FLIP = {
    down: [[1, 10], [1, 11], [0, 11], [0, 12], [1, 12], [0, 13], [1, 13], [0, 14]],
    up: [[1, 10], [0, 10], [1, 9], [0, 9], [-1, 9], [0, 8], [-1, 8], [-1, 7], [-2, 7], [-2, 6]],
    out: [[1, 10], [0, 10], [-1, 10], [-2, 10], [1, 11], [0, 11], [-1, 11], [-2, 9]],
    none: [],
    hold: [[1, 10], [1, 11], [2, 12], [3, 12], [4, 13], [5, 13], [1, 12]],
  };
  const SWING = { back: [[6, 10], [5, 11], [4, 12], [4, 13]], mid: [[6, 10], [6, 11], [6, 12], [6, 13]], fore: [[7, 10], [8, 10], [8, 11], [9, 11], [9, 12], [10, 12], [10, 13]] };
  // Tux's other forms: other colours, hair (from four rows above the head), eyes and edge
  const SNOWY = ["...W...WW..W....", "..WW..WWW.WW.W..", "..WWWWWWWWWWWW..", ".WWWWGWWWWGWWWW.", ".WWWGWWWWWGWWWW.", "..WWGWWGWWWGWW..", "..WG.WWG.WG.GW.."];
  const FORM = {
    white: {
      paint: { K: "W", D: "G", W: "E" }, edge: C.K, hair: [".......WW.......", ".....W.WWW.W....", "....WW.WWWWW....", "....WWWWWWWW...."],
      eyes: { open: [".R.", "RKR", ".R."], shut: ["...", "...", "KKK"], happy: [".K.", "K.K", "..."] },
    },
    gold: { hair: ["...Y....YY......", "...YY..YYY..Y...", "..YYY.YYYY.YY...", "..YYYYYYYYYYY..Y", ".YYYOYYYYOYYYYY.", "..YYYYOYYYYYYY..", "...YOYYOYYOYY..."] },
    blind: { hair: [...SNOWY, "...ssssssssss...", "...sSSSSSSSSs...", "...ssssssssss..."] },
    gojo: { hair: SNOWY, eyes: { open: ["BBB", "BWB", "BBB"] } },
    instinct: { hair: ["...W....WW......", "...WW..WWW..W...", "..WWW.WWWW.WW...", "..WWWWWWWWWWW..W", ".WWWSWWWWSWWWWW.", "..WWWWSWWWWWWW..", "...WSWWSWWSWW..."], eyes: { open: ["SSS", "SWS", "SSS"] } },
    // before the armour closes: a black shock of hair with one white lock, and no smile
    guts: { edge: "#b9777a", hair: ["....K....K......", "...KK.K.KK.K....", "...KKKKKKKKK.K..", "..KKKKKKKKKKKK..", "...KKKWWKKKKKK..", "...KKKKWWKKKK..."], eyes: { open: ["KKK", "WWK", "KRW"], shut: ["KKK", "KKK", "WWK"] } },
    monarch: { edge: "#7f6bff", eyes: { open: ["B..", "WBB", "..."] } },
    soldier: { paint: { W: "K", D: "K", Y: "K", O: "K" }, edge: "#5b46c9", eyes: { open: ["B..", "BBB", "..."] } },
  };
  const cache = new Map();
  /** One picture of Tux. The body starts at (5, 4) in it, the feet stand on row 21. */
  function tux(p) {
    const { view = "front", eyes = "open", feet = "stand", l = "down", r = "down", cap = false, form = "" } = p;
    const key = [view, eyes, feet, l, r, cap, form].join(), paint = FORM[form]?.paint ?? {}, look = FORM[form]?.eyes?.[eyes] ?? EYES[eyes];
    if (cache.has(key)) return cache.get(key);
    const g = Array.from({ length: 22 }, () => Array(26).fill("."));
    const dot = (x, y, ch) => { if (ch !== "." && g[y + 4]) g[y + 4][x + 5] = ch; }, put = (x, y, ch) => dot(x, y, paint[ch] ?? ch);
    const rows = [...(view === "side" ? SIDE : view === "back" ? BACK : FRONT), ...FEET[feet]];
    rows.forEach((row, y) => [...row].forEach((ch, x) => { if (ch !== ".") put(x, y, ch); }));
    if (view === "side") {
      look.forEach((e, y) => [...e].forEach((ch, x) => dot(9 + x, 3 + y, ch)));
      for (const [x, y] of SWING[l] ?? SWING.mid) put(x, y, l === "fore" ? "K" : "D");
    } else {
      if (view === "front") look.forEach((e, y) => [...e].forEach((ch, x) => { dot(4 + x, 3 + y, ch); dot(9 + x, 3 + y, eyes === "left" || eyes === "right" ? ch : e[2 - x]); }));
      for (const [x, y] of FLIP[l]) put(x, y, "K");
      for (const [x, y] of FLIP[r]) put(15 - x, y, "K");
    }
    if (cap) ["....BBBB", "..BBBBBBBB", ".BBBBBBBBBB", ".WWWWWWWWWW"].forEach((row, y) => [...row].forEach((ch, x) => { if (ch !== ".") put(2 + x, y - 2, ch); }));
    if (cap) { put(13, 0, "B"); put(14, 1, "B"); put(14, 2, "W"); put(15, 2, "W"); put(14, 3, "W"); put(15, 3, "W"); }
    FORM[form]?.hair?.forEach((row, y) => [...row].forEach((ch, x) => dot(x, y - 4, ch)));
    const c = sprite(g.map(x => x.join("")), FORM[form]?.edge ?? C.W);
    cache.set(key, c);
    return c;
  }

  // ---------------------------------------------------------------- things

  const THING = {
    server: ["ssssssssssssssss", "sSSSSSSSSSSSSSSs", ...Array.from({ length: 5 }, () => ["sKKKKKKKKKKKKKKs", "sKssKssKKKKKKKKs", "sKssKssKKKKKKKKs", "sKKKKKKKKKKKKKKs", "sSSSSSSSSSSSSSSs"]).flat(), "ssssssssssssssss", ".ss..........ss."],
    board: ["......................s...", "......................s...", "......................s...", "......................s...", "TTTTTTTTTTTTTTTTTTTTTTsTTT", "TtTTTTTTTTTTTTTTTTTTTsssTT",
      "TTKKKKKKKKKKKKKKKTTTTTTTTT", "TTKKKKKKKKKKKKKKKTTKKKKKTT", "TTKKKKKKKKKKKKKKKTTKSSSKTT", "SSKKKKKKKKKKKKKKKTTKSSSKTT", "SSKKKKKKKKKKKKKKKTTKKKKKTT", "SSKKKKKKKKKKKKKKKTTTTTTTTT",
      "SSKKKKKKKKKKKKKKKTTYTYTYTT", "TTKKKKKKKKKKKKKKKTTTTTTTTT", "TTKKKKKKKKKKKKKKKTTYTYTYTT", "TTKKKKKKKKKKKKKKKTTTTTTTTT", "TtTTTTTTTTTTTTTTTTTTTTTTtT", "TTTTTTTTTTTTTTTTTTTTTTTTTT", "..SS..................SS.."],
    // the router's own LED matrix shows the same little Tux as the real one
    led: ["...OOO...", "..O.O.O..", "..OWWWO..", ".OO...OO.", "OO.....OO", "OO.....OO", ".OO...OO.", ".WWW.WWW."],
    phone: [".ssssss.", "sKKKKKKs", "sKKKKKKs", "sKKKKKKs", "sKKKKKKs", "sKKKKKKs", "sKKKKKKs", "sKKKKKKs", "sKKKKKKs", ".ssssss."],
    bug1: ["R.......R", ".R.....R.", "..RRRRR..", ".RWKRWKR.", "RRRRRRRRR", ".RRKKKRR.", "R.R.R.R.R"],
    bug2: [".R.....R.", ".R.....R.", "..RRRRR..", ".RWKRWKR.", "RRRRRRRRR", ".RRKKKRR.", ".R.R.R.R."],
    boss: ["......Y..Y..Y......", "......YYYYYYY......", ".R....YYRYRYY....R.", ".RR..RRRRRRRRR..RR.", "..RRRRRRRRRRRRRRR..", "...RRWWWRRRWWWRR...", "R..RRWKKRRRKKWRR..R", "RRRRRWKKRRRKKWRRRRR",
      "...RRRRRRRRRRRRR...", "RRRRRKWKWKWKWKRRRRR", "R..RRKKKKKKKKKRR..R", "...RRKWKWKWKWKRR...", "..RRRRRRRRRRRRRRR..", ".RR..RR.....RR..RR.", "RR...RR.....RR...RR"],
    berg: ["...........WW...........", "..........WWWW..........", ".........WWWWWG.........", "........WWWWWWGG........", ".......WWWWWWWGG...W....", "......WWWWWWWWGGG.WWG...", ".....WWWWWWWWWGGGWWWGG..", "....WWWWWWWWWWGGGWWWGG..",
      "...WWWWWWWWWWGGGGWWWGGG.", "..WWWWWWWWWWWGGGGWWWGGG.", ".WWWWWWWWWWWWGGGGGWWGGGG", "BBWWWWBBWWWWBBGGGBBBGGBB", ".BBBBBBBBBBBBBBBBBBBBBB.", ".bBBBBBBBBBBBBBBBBBBBBb.", "..bbBBBBBBBBBBBBBBBBbb..", "....bbbBBBBBBBBBBbbb....", "......bbbbBBBBbbbb......", "..........bbbb.........."],
    heart: [".RR.RR.", "RPRRRRR", "RRRRRRR", ".RRRRR.", "..RRR..", "...R..."],
    note: ["..YYY", "..Y.Y", "..Y..", "YYY..", "YY..."],
    fish: ["..BBBB..b", ".BBBBBBbb", "BKBBBBBbb", ".BBBBBBbb", "..BBBB..b"],
    bone: [".WW.W.W.W", "WKWWWWWW.", ".WW.W.W.W"],
    boot: [".NNNN.", ".NnnN.", ".NNNN.", "NNNNN.", "NNNNN.", "nnnnn."],
    guitar: ["....................ss", "..................sNNN", ".................NNNNs", "...............nnNN...", ".............nnnn.....", "...........nnnn.......", "........RRnnn.........", "......RRRRKSRR........",
      "...RRRRRRKSWRR........", ".RRRRRRRKSWWRR........", "RRRRRRRSSWWRRR........", "RRRRR...RRRRRR........", "........RRRRR.........", "........RRRRR.........", ".......RRRRR..........", ".......RRRR...........", ".......RRR............"],
    amp: ["sssssssssssss", "sKKYKYKYKKRKs", "sssssssssssss", "sDKDKDKDKDKDs", "sKDKDKDKDKDKs", "sDKDKKKKKDKDs", "sKDKKsssKKDKs", "sDKDKKKKKDKDs", "sKDKDKDKDKDKs", "sDKDKDKDKDKDs", "sssssssssssss", ".ss.......ss."],
    bolt: ["...YY", "..YY.", ".YYYY", "..YY.", ".YY..", ".Y..."],
    // the snow guns, pointing left
    gun: ["...........s......", "ssSsSsSSSSSSSSS...", "ssSsSsSSSSSSSSSNN.", ".....BWB..SS.NNNNN", "....BWWWB..S...NNN", "....BWWWB.........", ".....BBB.........."],
    launcher: ["SS....................SS", "SSTTTTTTTTTTTTTTTTTTTTSS", "SSTTYYTTTTTTTTTTTTTYYTSS", "SSTttttttttttttttttttTSS", "SS.....ss.....ss......SS", ".......ss.....ss........"],
    pellet: ["WW", "WG"], snow: ["W"], ice: ["BB"], dark: ["MM", "M."],
    giant: ["...WWWW...", ".WWWWWWWW.", ".WWWWWWWG.", "WWWWWWWWWG", "WWWWWWWWGG", "WWWWWWWWGG", "WWWWWWWGGG", ".WWWWGGGG.", ".WWGGGGGG.", "...GGGG..."],
    laptop: ["ssssssssssss", "sKKKKKKKKKKs", "sKLLLKLLKKKs", "sKLLKLLLLKKs", "sKLLLLKKKKKs", "sKKKKKKKKKKs", "SSSSSSSSSSSS"],
    ball: [".WW.", "WWWG", "WWGG", ".GG."],
    star: ["..Y..", ".YYY.", "YYYYY", ".YYY.", "..Y.."],
    plug: ["...SSSSS", "WWWSSSSS", "...SSSSS", "...SSSSS", "WWWSSSSS", "...SSSSS"],
    socket: ["SSSSS", "SSKKK", "SSSSS", "SSSSS", "SSKKK", "SSSSS"],
    cube: ["BBBBBBBBBBBBBBBBBB", "BWWBBBBBBBBBBBBBBb", "BWBBBBBBBBBBBBBBBb", "BBBBBBBBBBBBBBBBBb", "BbbbbbbbbbbbbbbbBb", "bbbbbbbbbbbbbbbbbb"],
    fan1: [".SSSSSSS.", "S.WW....S", "S.WWW...S", "S..WW.WWS", "S...R...S", "SWW.WW..S", "S...WWW.S", "S....WW.S", ".SSSSSSS.", "....s....", "..sssss.."],
    fan2: [".SSSSSSS.", "S....WW.S", "S...WWW.S", "SWW.WW..S", "S...R...S", "S..WW.WWS", "S.WWW...S", "S.WW....S", ".SSSSSSS.", "....s....", "..sssss.."],
  };
  const pic = {};
  for (const [k, rows] of Object.entries(THING)) pic[k] = sprite(rows, ["heart", "note", "fish", "guitar", "laptop", "ball", "bug1", "bug2", "fan1", "fan2", "amp", "bolt", "gun", "launcher", "giant", "boss", "berg"].includes(k) ? C.K : null);
  const DEMON = [THING.bug1, THING.bug2].map(rows => sprite(rows.map(x => x.replace(/R/g, "q").replace(/W/g, "Y")), C.K));
  // Tux's spaceship, without its glass dome: the hull as rows of [width, colour]
  const SHIP = sprite([[19, "s"], [29, "G"], [37, "S"], [41, "S"], [43, "s"], [41, "S"], [33, "S"], [23, "s"], [13, "s"]].map(([n, c]) => c.repeat(n).padStart(21 + (n + 1) / 2, ".")), C.K);
  // the ads get another colour with every level
  // The size of a wave is relative: it is compared with the last 60 waves on this network. Until enough real ones are known
  // these stand in. The cuts give every attack the same share: one on level 1, two each on level 2, 3 and 4.
  const CUTS = [1 / 7, 3 / 7, 5 / 7], FIRST = [1, 1, 2, 2, 3, 4, 6, 9, 14, 30];
  const BUGS = ["R", "O", "M", "L"].map(c => [THING.bug1, THING.bug2].map(rows => sprite(rows.map(x => x.replace(/R/g, c)), C.K)));

  // wooden ones, for training
  const DUMMY = sprite(["..NNNNN..", ".NWWWWWN.", ".NWRRRWN.", ".NWRYRWN.", ".NWRRRWN.", ".NWWWWWN.", "..NNNNN..", "....n....", "..nnnnn.."], C.K);
  const DUMMY_BOSS = sprite(THING.boss.map(x => x.replace(/R/g, "N").replace(/Y/g, "O")), C.K);
  // Berserk mode: what is left of them, and the big one
  const halves = (rows, from, to, more = x => x) => sprite(rows.slice(from, to).map(x => more(x)), C.K), foul = x => x.replace(/R/g, "q").replace(/W/g, "Y"), WOOD = ["..NNNNN..", ".NWWWWWN.", ".NWRRRWN.", ".NWRYRWN.", ".NWRRRWN.", ".NWWWWWN.", "..NNNNN..", "....n....", "..nnnnn.."];
  Object.assign(pic, { top: halves(THING.bug1, 0, 4, foul), low: halves(THING.bug1, 4, 7, foul), topw: halves(WOOD, 0, 4), loww: halves(WOOD, 4, 9), gore: sprite(["qR", "q."]), chip: sprite(["Nn"]), smoke: sprite([".zz.", "zZzz", ".zz."]), ember: sprite(["O"]), spark: sprite(["E"]), plate: sprite(["sD", "DK", "K."], C.K) });
  const APOSTLE = (() => {
    const half = ["..S...................", ".SS...................", ".Ss...................", "SSs..........K........", "SSs.........KqK......K", "SSss.......KqqK.....Kq", ".SSss....KKqqqKKKKKKqq", ".SSSssKKKqqqqqqqqqqqqq", "..SSSssqqqqqqqqqqqqqqq", "...KSSsqqKKKqqqqqqqqqq", "....KKqqKeeeKKKqqqqqqq", "....KqqqKYYeeeeKKKqqqq", "....KqqqqKWYYYeeeeKqqq", "....KqqqqqKeYYYYYeKqqq", "....KRqqqqqKKeeeeKqqqK", "..KKKRRqqqqqqKKKKqqqKe", ".KqqKRRRqKKKKKKKKKKKKK", "KqqqqKRRKKWWKKWWKKWWKK", "KqRqqKRRKeKWWeKWWeKWWe", "KqRRqKRRKeeKWeeKWeeKWe", "KqRRqKRKeeeeeeeeeeeeee", "KqRRqKRKeeeeeeeeeeeeee", "KqqRqKRKeeeeeeeeeeeeee", "KqqRqKRKeeWeeeWeeeWeee", "KqqRqKRRKeWKeeWKeeWKee", "KqqRqKRRKKWWKKWWKKWWKK", "KqqqqKKRRKWWKKWWKKWWKK", "KqqqqKKRRqKKKKKKKKKKKK", "KqqqKqKqRRRRqqqqqqqqqq", ".KqqKqKqqqRRRRRRRRRRRR", "KWKWKWKKqqqqqqqqqqqqqq", "KWKWKWK.KqqqqKKKKKqqqK", ".W.W.W..KWKWKW..KWKWKW"];
    return sprite(half.map(x => x + [...x].reverse().join("")), C.K);
  })();
  const SHADE = sprite(THING.bug1.map(x => x.replace(/[^.]/g, "K")));
  const SHADOW = sprite(THING.bug1.map(x => x.replace(/W/g, "B").replace(/R/g, "K")), "#7f6bff");

  const pick = a => a[Math.floor(Math.random() * a.length)];
  const between = (a, b) => a + Math.random() * (b - a);

  // ---------------------------------------------------------------- the world

  return function scene(box, sayBox) {
    const view = box.getContext("2d");
    let W = 400, scale = 4, back = canvas(1, 1), backKey = "", frame = 0, paused = false, lost = false, timer = 0;
    let v = null, blocked = null, seen = null, words = 0, best = 0;
    const T = { x: 90, y: 0, dir: 1, pose: {}, prop: null, fall: false, form: "", sx: 1, sy: 1, hide: true };
    let suit = false, gloom = 0, stark = 0; // he wears the armour; how much of the black sun is there; frames of black on white
    const trail = []; // where his eye was
    const todo = [], bits = [], down = [], up = [], bugs = [], balls = [];
    let act = null, shot = false, doing = "", rank = 0;
    // effects of a fight: its numbers, a drawing behind Tux, darkness, a flash of light, a shaking picture
    // and for the big ones: another sky, a drawing in front of everything, a cut through the world, flat bugs
    let fight = null, fx = null, dark = 0, bright = 0, shake = 0, sky = null, over = null, rift = null, flat = false;
    // the sizes of the last real waves, kept in the browser; a coin for equal ones; when the last fight was and the next boss is due
    let real = [], luck = Math.random(), fought = 0, bouts = 0;
    try { const kept = JSON.parse(localStorage.getItem("waves")); if (Array.isArray(kept)) real = kept.filter(n => Number.isInteger(n) && n > 0).slice(-60); } catch { /* none yet */ }
    // what has a clock of its own, in frames: the boss, Gojo's other space, the armour
    const MIN = 60 * FPS, due = { boss: between(4, 6) * MIN, domain: between(4, 8) * MIN, storm: 0 };
    const flow = []; // the ads of the last 60 seconds, one number a second
    let usual = 0; // ads a minute, the average of about the last half hour
    /** A real flood: 300 blocked ads within a minute, and three times what is usual here. */
    const flooded = () => { const n = flow.reduce((a, b) => a + b, 0); return frame >= due.storm && n >= Math.max(300, 3 * usual); };
    let coming = true; // the page was just opened: Tux is still on the way, and nothing but a click, "pause" or a lost router stops that
    const drop = () => { if (!coming) act = null; };
    const last = new Map(), coin = new Map(); // the number of the fight in which each attack was last seen; another coin
    const calm = () => {
      fight = fx = sky = over = rift = null; dark = bright = shake = 0; flat = T.hide = T.doom = false; T.form = ""; T.knight = null; stark = 0; T.sx = T.sy = 1; T.prop = null; T.fall = false; T.y = 0;
      for (const b of bugs) if (b.hit || b.dummy) b.dead = true;
    };
    const waiting = () => bugs.filter(b => !b.hit && !b.dummy);
    const ads = list => list.reduce((n, b) => n + b.n, 0);
    /** How a wave of n ads compares with what is usual here: 0 is the smallest, 1 the biggest. */
    const bigness = n => { const usual = [...FIRST.slice(real.length), ...real]; return (usual.filter(w => w < n).length + luck * usual.filter(w => w === n).length) / usual.length; };
    const levelOf = move => MOVES.findIndex(m => m.includes(move)) + 1;
    /**
     * The next attack. The boss has a clock of its own. The seven others are dealt like cards: each has its turn before
     * one comes again, never with fewer than four others in between. The size of the wave picks among those that can come.
     */
    const plan = size => {
      if (frame >= due.boss && (size >= .5 || frame >= due.boss + 2 * MIN)) return ultimate;
      const toss = (a, b) => (coin.get(a) ?? 0) - (coin.get(b) ?? 0), want = 1 + CUTS.filter(c => size >= c).length, off = m => Math.abs(levelOf(m) - want);
      const free = bag.filter(m => bouts - (last.get(m) ?? -9) >= 4);
      return (free.length ? free : bag).toSorted((a, b) => off(a) - off(b) || toss(a, b))[0];
    };
    /** Tux's own level: from all ads the router has blocked since it started. */
    const xp = () => { const n = v?.dns?.blocking ? v.dns.blocked : null; if (n == null) return null; const l = Math.floor(Math.sqrt(n / 20)); return [l + 1, (n - 20 * l * l) / (20 * (2 * l + 1))]; };
    const deck = [];

    // places
    const SERVER = 5;
    const router = () => Math.round(W * 0.6);
    const stage = () => [SERVER + 76, router() - 16];
    const phoneX = i => router() + 38 + i * 13;
    const room = () => Math.max(1, Math.floor((W - router() - 42) / 13));
    const gap = () => Math.round((stage()[0] + stage()[1]) / 2);
    const middle = () => Math.round(Math.max(stage()[0], Math.min(W / 2, stage()[1])));

    /** Berserk mode on the router: Tux wears the black armour for as long as it is on. */
    const armed = () => !lost && !!v?.dns?.berserk_until;
    const big = () => suit || T.form === "berserk";

    const mbit = () => (v?.down ?? 0) / 1e6;
    const reached = x => x?.net.state === "online" || x?.net.state === "slow"; // a jammed line is not a cut one
    const online = () => reached(v);
    const broken = () => v && (v.net.state === "offline" || v.net.state === "no_uplink");

    function say(text, seconds = 4) {
      sayBox.textContent = text;
      sayBox.hidden = false;
      words = Math.round(seconds * FPS);
      place();
    }
    function place() {
      if (sayBox.hidden) return;
      const w = sayBox.offsetWidth, x = Math.min(Math.max(8, T.x * scale - w / 2), W * scale - w - 8);
      sayBox.style.left = Math.round(x) + "px";
      sayBox.style.bottom = Math.round(Math.min((H - GROUND + (big() ? 43 : 23 + (T.form ? 4 : 0)) + T.y) * scale + 6, H * scale - sayBox.offsetHeight - 8)) + "px";
      sayBox.style.setProperty("--tip", Math.round(Math.min(Math.max(14, T.x * scale - x), w - 14)) + "px");
    }

    /** A bit that flies: a picture or a short sign, with a speed and a life in frames. */
    const fly = (what, x, y, dx, dy, life, colour) => { if (bits.length < 110) bits.push({ what, x, y, dx, dy, life, colour }); };

    // ---------------------------------------------------------------- what Tux does: one `yield` is one frame

    function* pose(frames, p, prop = null) {
      T.pose = p; T.prop = prop;
      for (let i = 0; i < frames; i++) yield;
    }
    function* go(x, speed = 1.4, backwards = false) {
      const [a, b] = stage(), to = Math.min(Math.max(x, a), b);
      T.prop = null;
      T.dir = to >= T.x ? 1 : -1;
      const step = T.dir * speed;
      if (backwards) T.dir = -T.dir;
      for (let i = 0; Math.abs(to - T.x) > speed; i++) {
        T.x += step;
        T.pose = { view: "side", feet: i % 4 < 2 ? "a" : "b", l: i % 4 < 2 ? "back" : "fore" };
        T.y = !backwards && i % 4 === 1 ? 1 : 0;
        yield;
      }
      T.y = 0;
      yield* pose(2, {});
    }
    function* jump(high = 9, p = { l: "up", r: "up", feet: "tuck", eyes: "happy" }) {
      yield* pose(1, { feet: "stand", eyes: "happy" });
      const n = 9;
      for (let i = 1; i <= n; i++) { T.pose = p; T.y = Math.round(high * 4 * (i / n) * (1 - i / n)); yield; }
      T.y = 0;
      T.pose = {};
    }
    const somewhere = () => between(...stage());

    const ship = canvas(48, 48);
    /**
     * The spaceship with its feet, if they are out, on (x, y). `tilt` leans it, `size` is for the way back into space,
     * `up` is how far the passenger has climbed out of the open dome; without `up` the dome is shut.
     */
    function saucer(g, x, y, { legs = 0, tilt = 0, size = 1, up = null, empty = false, eyes = "open" }) {
      const s = ship.getContext("2d"), hull = 34;
      s.clearRect(0, 0, 48, 48);
      s.fillStyle = C.S;
      for (let i = 0; i < legs; i++) { s.fillRect(12 - i, hull + 8 + i, 2, 1); s.fillRect(34 + i, hull + 8 + i, 2, 1); }
      if (legs > 3) { s.fillRect(7, hull + 12, 6, 1); s.fillRect(35, hull + 12, 6, 1); }
      const glass = [4, 6, 8, 9, 10, 10, 11, 11, 11, 11, 11, 11];
      if (up == null) { s.fillStyle = "#16324a"; glass.forEach((w, i) => s.fillRect(24 - w, hull - 11 + i, 2 * w, 1)); }
      if (!empty) { const h = Math.min(24, 10 + (up ?? 0)); s.drawImage(tux({ eyes, l: up ? "up" : "down", r: up ? "up" : "down" }), 0, 4, 28, h, 10, hull + 1 - h, 28, h); }
      if (up == null) {
        s.fillStyle = C.B;
        s.fillRect(20, hull - 12, 8, 1);
        glass.forEach((w, i) => { const wide = i ? w - glass[i - 1] || 1 : 1; s.fillRect(24 - w, hull - 11 + i, wide, 1); s.fillRect(24 + w - wide, hull - 11 + i, wide, 1); });
        s.fillStyle = C.W; s.fillRect(16, hull - 7, 1, 4); s.fillRect(17, hull - 8, 1, 1);
      }
      s.drawImage(SHIP, 1, hull - 1);
      for (let i = 0; i < 7; i++) { s.fillStyle = [C.Y, C.O, C.n][(i + Math.floor(frame / 2)) % 3]; s.fillRect(5 + i * 6, hull + 3, 2, 2); }
      // leaning: every column a little higher or lower, so the pixels stay square
      const n = Math.max(1, Math.round(48 * size)), top = Math.round(y - 46 * size);
      for (let i = 0; i < n; i++) g.drawImage(ship, Math.floor(i / size), 0, 1, 48, Math.round(x - n / 2) + i, top + Math.round((i - n / 2) * tilt), 1, n);
    }

    const GAGS = {
      /** The page was opened: Tux comes from space, from the left, and lands in the middle. */
      * arrive() {
        const S = { x: -26, y: 0, legs: 0, tilt: 0 }, paint = g => saucer(g, S.x, S.y, S);
        T.hide = true; over = paint;
        const air = GROUND - 11; // the height of the flight
        for (let i = 0, n = 26; i <= n; i++) {
          const k = i / n, soft = 1 - (1 - k) ** 2;
          T.x = middle(); // where he will stand: the ads and the words go there
          S.x = Math.round(-26 + (T.x + 26) * soft); S.y = air + Math.round(7 * Math.sin(k * Math.PI * 2));
          S.tilt = k < .8 ? .16 * Math.cos(k * Math.PI * 2) : -.12 * (1 - k) * 5;
          S.eyes = i % 13 === 12 ? "shut" : "right";
          if (i % 2) fly("snow", S.x - 20, S.y - 9 + between(-3, 3), -.6, between(-.3, .1), 9);
          yield;
        }
        S.tilt = 0;
        for (let i = 0; i < 6; i++) { S.x = T.x = middle(); S.y = air + (i % 4 < 2 ? 0 : 1); S.legs = Math.min(4, i); S.eyes = "open"; yield; }
        const glow = g => { const h = GROUND - S.y; for (let i = 0; i < h; i++) { g.fillStyle = `rgba(255,233,184,${.3 * (1 - i / 14)})`; g.fillRect(S.x - 7 - Math.floor(i / 2), S.y - 2 + i, 14 + 2 * Math.floor(i / 2), 1); } };
        over = g => { glow(g); paint(g); };
        while (S.y < GROUND + 1) { S.x = T.x = middle(); S.y = Math.min(GROUND + 1, S.y + (GROUND - S.y > 5 ? 2 : 1)); yield; }
        over = paint; shake = 3;
        for (let i = 0; i < 12; i++) fly("snow", S.x + (i % 2 ? 16 : -16), GROUND - 2, (i % 2 ? 1 : -1) * between(.5, 2), between(-.9, -.2), 11);
        for (let i = 0; i < 4; i++) { S.y = GROUND + 1 + (i === 1 ? 1 : 0); S.eyes = i < 2 ? "shut" : "happy"; yield; }
        // the dome opens and he climbs out, then he jumps down in front of the ship
        for (const h of [2, 5, 9, 13]) { S.up = h; yield; }
        S.empty = true; S.up = 0; over = null; fx = paint; T.hide = false;
        for (const y of [21, 24, 25, 24, 21, 16, 9]) { T.y = y; T.pose = { l: "up", r: "up", feet: "tuck", eyes: "happy" }; yield; }
        T.y = 0;
        for (const x of [-9, 9]) fly("snow", T.x + x, GROUND - 1, x / 9, -.5, 8);
        yield* pose(3, { l: "out", r: "out", eyes: "shut" });
        const greet = () => {
          const trouble = broken() || v?.net.state === "unknown";
          say(trouble ? "Houston, we have a problem." : pick(["The penguin has landed.", "One small hop for a penguin.", "Take me to your router.", "I come in peace. And for fish.", "Best parking spot in the galaxy.",
            ...(online() ? ["Houston, we have internet."] : [])]), 4);
        };
        // the empty ship flies home on its own: up, then away past the moon, smaller and smaller
        S.up = null;
        for (let i = 0; i < 8; i++) { S.y = GROUND + 1 - Math.round(i * i / 5); S.legs = Math.max(0, 5 - i); T.pose = { r: i % 4 < 2 ? "up" : "out", eyes: "up" }; yield; }
        const x0 = S.x, y0 = S.y, x1 = Math.round(W * .88) - 12;
        for (let i = 1, n = 16; i <= n; i++) {
          const k = (i / n) ** 2;
          S.x = Math.round(x0 + (x1 - x0) * k); S.y = Math.round(y0 + (12 - y0) * k ** .6); S.size = 1 - .9 * k ** .7; S.tilt = -.14;
          T.pose = { r: i % 4 < 2 ? "up" : "out", eyes: i < 12 ? "right" : "happy" };
          if (i === 9) greet(); // not before: the words would cover the ship
          yield;
        }
        fx = null; coming = false;
        fly("star", x1 + 2, 12, 0, -.3, 6);
        yield* pose(20, { eyes: "happy" });
      },
      * walk() { yield* go(somewhere()); yield* pose(18, {}); yield* pose(2, { eyes: "shut" }); yield* pose(18, { eyes: pick(["left", "right", "up"]) }); },
      * wave() {
        say(quip());
        for (let i = 0; i < 9; i++) yield* pose(3, { r: i % 2 ? "out" : "up", eyes: i > 5 ? "happy" : "open" });
      },
      * dance() {
        for (let i = 0; i < 22; i++) {
          if (i % 4 === 0) fly("note", T.x + pick([-14, 12]), GROUND - 18, between(-.3, .3), -.7, 20);
          T.y = i % 2;
          yield* pose(3, { l: i % 2 ? "up" : "out", r: i % 2 ? "out" : "up", feet: i % 2 ? "left" : "right", eyes: "happy" });
        }
        T.y = 0;
      },
      * sleep() {
        yield* pose(10, { eyes: "shut" });
        for (let i = 0; i < 120; i++) {
          if (i % 14 === 0) fly("Z", T.x + 7, GROUND - 19, .35, -.45, 26, C.W);
          T.pose = { eyes: "shut", cap: true, feet: "stand" };
          yield;
        }
        yield* pose(8, { eyes: "open" });
      },
      * rock() {
        if (Math.random() < .5) say(pick(["This one goes to eleven.", "Unplugged? Never.", "Is the volume OK? No? Good."]), 3);
        const guitar = (g, x, y) => {
          g.fillStyle = C.s; g.fillRect(x - 20, y - 1, 14, 1); // the cable to the amp
          g.drawImage(pic.amp, x - 33, y - 13 - (frame % 4 < 2 ? 0 : 1));
          g.drawImage(pic.guitar, x - 10, y - 18 + (frame % 4 < 2 ? 0 : 1));
        };
        for (let i = 0; i < 26; i++) {
          if (i % 3 === 0) fly(pick(["note", "bolt"]), T.x + pick([-26, -20, 12]), GROUND - 17, between(-.5, .5), -.8, 18);
          yield* pose(3, { l: "hold", r: i % 2 ? "hold" : "out", eyes: i % 6 < 3 ? "happy" : "shut", feet: i % 4 < 2 ? "stand" : "left" }, guitar);
        }
        yield* jump(12);
        fly("star", T.x + 10, GROUND - 18, .5, -.6, 14);
      },
      * code() {
        say(pick(["git push", "cargo build --release", "It works on my iceberg.", "sudo fish", "Reading the source...", "There is no cloud, only our server.", "One more commit.", "I use Linux, by the way."]));
        const laptop = (g, x, y) => g.drawImage(pic.laptop, x - 7, y - 9);
        for (let i = 0; i < 28; i++) yield* pose(3, { l: "hold", r: "hold", eyes: i % 9 === 8 ? "shut" : "open", feet: "stand" }, laptop);
        yield* pose(12, { eyes: "happy", l: "up", r: "up" });
      },
      * fish() {
        yield* go(stage()[0] + 20 + Math.random() * 40);
        T.dir = 1;
        let bite = 0;
        const rod = (g, x, y) => {
          g.fillStyle = C.n;
          for (let i = 0; i < 12; i++) g.fillRect(x + 6 + i, y - 8 - Math.round(i * .9), 1, 1);
          g.fillStyle = C.W; g.fillRect(x + 18, y - 18, 1, 17 + bite);
          g.fillStyle = C.b; g.fillRect(x + 13, y - 1, 11, 2);
          g.fillStyle = C.R; g.fillRect(x + 17, y - 2 + bite, 3, 2);
        };
        for (let i = 0; i < 70; i++) { bite = i > 58 ? i % 2 : 0; T.pose = { view: "side", l: "fore", feet: "a", eyes: i % 20 === 19 ? "shut" : "open" }; T.prop = rod; yield; }
        const what = pick(["fish", "fish", "boot", "star"]);
        fly(what, T.x + 15, GROUND - 4, -.7, -1.5, 14);
        say({ fish: "Lunch!", boot: "Someone lost a boot.", star: "A star! On GitHub?" }[what], 3);
        yield* jump(7);
        yield* pose(14, { eyes: "happy" });
      },
      * juggle() {
        let k = 0;
        const throwing = (g, x, y) => { for (let i = 0; i < 3; i++) { const a = (k / 14 + i / 3) % 1; g.drawImage(pic.ball, Math.round(x - 14 + a * 25), Math.round(y - 14 - 60 * a * (1 - a))); } };
        for (; k < 84; k++) { T.pose = { l: k % 6 < 3 ? "out" : "up", r: k % 6 < 3 ? "up" : "out", eyes: "up" }; T.prop = throwing; yield; }
      },
      * moonwalk() { yield* go(T.x + (T.x > W * .33 ? -1 : 1) * between(50, 90), 1.1, true); yield* pose(10, { eyes: "happy", r: "up" }); },
      * hop() { for (let i = 0; i < 5; i++) { const d = T.x > W * .33 ? -1.4 : 1.4; for (let k = 1; k <= 8; k++) { T.x += d; T.y = Math.round(k * (8 - k) / 2.2); T.pose = { feet: "tuck", l: "out", r: "out", eyes: "happy" }; yield; } T.y = 0; yield; } },
      * spin() { for (let i = 0; i < 4; i++) { yield* pose(2, { view: "front" }); T.dir = 1; yield* pose(2, { view: "side" }); yield* pose(2, { view: "back", eyes: "none" }); T.dir = -1; yield* pose(2, { view: "side" }); } yield* pose(18, { eyes: "dizzy" }); T.pose = {}; },
      * trip() {
        yield* go(somewhere(), 2.4);
        T.fall = true;
        for (let i = 0; i < 26; i++) { if (i % 8 === 0) fly("star", T.x + between(-10, 10), GROUND - 12, 0, -.4, 12); T.pose = { eyes: "dizzy" }; yield; }
        T.fall = false;
        say(pick(["I meant to do that.", "Nobody saw that.", "Segmentation fault."]), 3);
        yield* pose(20, { eyes: "open" });
      },
      * surf() {
        yield* go(stage()[0], 2.6);
        say(`Surfing at ${Math.round(mbit())} Mbit/s!`, 4);
        const cube = (g, x, y) => g.drawImage(pic.cube, x - 10, y - 1);
        T.dir = 1;
        while (T.x < stage()[1] - 4) { T.x += 2.6; T.y = 7 + Math.round(Math.sin(frame / 3)); T.pose = { l: frame % 8 < 4 ? "out" : "up", r: "out", eyes: "happy" }; T.prop = cube; yield; }
        T.prop = null; T.y = 0;
        yield* jump(10);
      },
      * cool() {
        say(pick(["I am a penguin. This is too hot.", "Who moved the iceberg?", v?.temp.c ? `${v.temp.c.toFixed(0)} degrees? Open a window!` : "Open a window!"]));
        const fan = (g, x, y) => { g.drawImage(frame % 4 < 2 ? pic.fan1 : pic.fan2, x + 14, y - 12); if (frame % 4 < 2) { g.fillStyle = C.W; g.fillRect(x + 9, y - 6, 3, 1); g.fillRect(x + 10, y - 3, 3, 1); } };
        for (let i = 0; i < 40; i++) yield* pose(2, { l: i % 2 ? "out" : "down", r: i % 2 ? "out" : "down", eyes: "shut" }, fan);
      },
    };
    /** Things that happen on the router: Tux drops everything else. */
    /** No ads for a while: wooden dummies. Nothing of it is counted. */
    GAGS.train = function* (k) {
      yield* go(140, 3);
      T.dir = -1;
      const move = MOVES.flat()[k] ?? plan(Math.random()), lv = levelOf(move);
      const pack = [0, 1, 2].map(i => ({ x: T.x - 42 - i * 12, i, n: 0, hit: false, dummy: true, lv }));
      bugs.push(...pack);
      for (const b of pack) burst("star", b.x, 2, 1.2, 1.4, 8);
      say(pick(["No ads around? Training time.", "Practice makes penguin.", "Nobody to fight. Dummies it is."]), 2.6);
      T.pose = { eyes: "left" };
      for (let i = 0; i < 30; i++) {
        if (waiting().length) { for (const b of pack) b.dead = true; say("Real ones! Finally.", 2); return; }
        yield;
      }
      yield* attack(pack, move, true);
    };

    const EVENTS = {
      * hello(n) {
        yield* go(stage()[1], 2.6);
        say(n.length > 1 ? `Hi, ${n.length} new devices!` : `Hi, device ${n[0]}!`);
        fly("heart", T.x + 9, GROUND - 20, .5, -.5, 26);
        for (let i = 0; i < 8; i++) yield* pose(3, { r: i % 2 ? "out" : "up", eyes: "happy" });
      },
      * bye(n) { say(n.length > 1 ? `Bye, ${n.length} devices!` : `Bye, device ${n[0]}!`, 3); for (let i = 0; i < 6; i++) yield* pose(3, { l: i % 2 ? "out" : "up" }); },
      * score(rate) { say(`New record: ${rate}!`, 5); yield* jump(14); yield* GAGS.dance(); },
      /** A wave of ads came down the line. The more there are, the higher its level and the stronger the attack. */
      * zap() {
        const pack = waiting(), n = ads(pack), dressed = suit;
        real.push(n); if (real.length > 60) real.shift();
        try { localStorage.setItem("waves", JSON.stringify(real)); } catch { /* then it is forgotten with the page */ }
        if (dressed) return yield* hunt(pack);
        const move = flooded() ? berserk : plan(bigness(n));
        T.dir = -1;
        yield* attack(pack, move, false);
        yield* pose(8, { eyes: "happy" });
      },
      * levelup(n) { say(`Level up! Tux is now level ${n}.`, 4); for (let i = 0; i < 10; i++) fly("star", T.x + between(-12, 12), GROUND - between(2, 18), 0, -.8, 16); yield* jump(12); yield* pose(12, { eyes: "happy", l: "up", r: "up" }); },
      /** The internet's state is not known: no games until it is. */
      * puzzled() {
        say("Is the internet there? Nobody tells me.", 5);
        for (let i = 0; v?.net.state === "unknown"; i++) {
          if (i % 3 === 0) fly("?", T.x + (i % 2 ? 8 : -10), GROUND - 21, 0, -.4, 22, C.Y);
          yield* pose(10, { eyes: ["left", "up", "right", "up"][i % 4], r: i % 4 === 1 ? "up" : "down" });
        }
      },
      * back() { say("The internet is back!", 5); yield* jump(14); yield* jump(14); },
    };
    // ---------------------------------------------------------------- the attacks

    // by level
    const MOVES = [[gun], [thunder, launcher], [purple, slash], [arise, gear5], [ultimate], [berserk]];
    const flip = () => { luck = Math.random(); for (const m of MOVES.flat()) coin.set(m, Math.random()); };
    flip();
    const SEVEN = MOVES.slice(0, 4).flat();
    let bag = SEVEN;
    // what was dealt stays dealt when the page is loaded again, and the clocks go on
    const keep = () => {
      const last7 = [...last].sort((a, b) => a[1] - b[1]).map(([m]) => m.name), at = Object.entries(due).map(([k, f]) => [k, Date.now() + (f - frame) / FPS * 1000]);
      try { localStorage.setItem("cards", JSON.stringify({ bag: bag.map(m => m.name), last: last7, due: Object.fromEntries(at) })); } catch { /* then it is forgotten with the page */ }
    };
    try {
      const kept = JSON.parse(localStorage.getItem("cards")), find = names => SEVEN.filter(m => names.includes(m.name));
      if (kept) {
        for (const n of kept.last) for (const m of find([n])) last.set(m, ++bouts);
        if (find(kept.bag).length) bag = find(kept.bag);
        for (const k of Object.keys(due)) { const left = (kept.due[k] - Date.now()) / 1000 * FPS; if (left > 0 && left < 25 * MIN) due[k] = left; }
      }
    } catch { /* a new deck */ }
    function* attack(pack, move, training) {
      fight = { lv: levelOf(move), hp: 1, pack, training };
      if (move === ultimate) due.boss = frame + between(9, 11) * MIN;
      else if (move === berserk) due.storm = frame + 20 * MIN;
      else {
        last.set(move, ++bouts);
        bag = bag.filter(m => m !== move);
        if (!bag.length) bag = SEVEN;
      }
      keep();
      flip();
      yield* move(pack);
      fight = null;
      if ([gear5, ultimate, berserk].includes(move)) yield* feast(move);
      fought = frame;
    }

    const lead = pack => pack.reduce((x, b) => Math.max(x, b.x), 0);
    /** Damage: a share of the wave's life, and the number that flies up. */
    function hurt(share, points) {
      if (!fight) return;
      fight.hp = Math.max(0, fight.hp - share);
      if (points) fly("-" + points, lead(fight.pack) - 1, GROUND - (fight.own ? fight.own + 8 : fight.lv === 5 ? 29 : 21) - (fight.training ? 6 : 0), .2, -1, 10, C.W); // above the bar, not on it
    }
    /** The end of a wave: the yellow number is real, it is how many ads were blocked. */
    function finish(pack) {
      for (const b of pack) { b.hit = b.dead = true; fly("star", b.x, GROUND - 6, 0, -.3, 6); }
      if (!fight?.training) fly("+" + ads(pack), lead(pack) - 10, GROUND - 15, 0, -.45, 26, C.Y);
      if (fight?.pack.every(b => b.dead)) fight.hp = 0;
    }
    const burst = (what, x, n, wide, high, life) => { for (let i = 0; i < n; i++) fly(what, x + between(-5, 5), GROUND - between(2, 9), between(-wide, wide), -between(.2, high), life); };
    const AIM = { view: "side", l: "fore", feet: "a" };
    /** A jagged line of lightning, new in every frame. */
    function zig(g, x0, y0, x1, y1, jag, thick = 1) {
      const n = Math.max(2, Math.round(Math.hypot(x1 - x0, y1 - y0) / 8)), at = [[x0, y0]];
      for (let i = 1; i <= n; i++) at.push([x0 + (x1 - x0) * i / n + (i < n ? between(-jag, jag) : 0), y0 + (y1 - y0) * i / n + (i < n ? between(-jag, jag) : 0)]);
      for (const [c, w] of [[C.Y, thick + 2], [C.W, thick]]) {
        g.fillStyle = c;
        for (let i = 1; i < at.length; i++) {
          const [ax, ay] = at[i - 1], [bx, by] = at[i], k = Math.ceil(Math.max(Math.abs(bx - ax), Math.abs(by - ay), 1));
          for (let q = 0; q <= k; q++) g.fillRect(Math.round(ax + (bx - ax) * q / k - w / 2), Math.round(ay + (by - ay) * q / k - w / 2), w, w);
        }
      }
    }
    const disc = (g, x, y, r, c) => { g.fillStyle = c; for (let i = -r; i <= r; i++) { const w = Math.round(Math.sqrt(r * r + r * .8 - i * i)); g.fillRect(Math.round(x - w), Math.round(y + i), 2 * w + 1, 1); } };

    const line = (g, x0, y0, x1, y1, c) => { g.fillStyle = c; const k = Math.max(1, Math.abs(x1 - x0), Math.abs(y1 - y0)); for (let i = 0; i <= k; i++) g.fillRect(Math.round(x0 + (x1 - x0) * i / k), Math.round(y0 + (y1 - y0) * i / k), 1, 1); };
    const sheathed = (g, x, y) => { line(g, x - 3, y - 6, x + 13, y - 2, C.s); line(g, x - 3, y - 5, x + 13, y - 1, C.N); line(g, x - 9, y - 8, x - 4, y - 7, C.Y); line(g, x - 4, y - 9, x - 4, y - 5, C.W); };
    /** Flames around Tux. */
    const aura = (g, c1, c2, high = 1) => { for (let i = 0; i < 16; i++) { const a = i - 8, h = Math.round((15 + ((i * 7 + frame * 3) % 9) + (8 - Math.abs(a))) * high); g.fillStyle = i % 3 ? c1 : c2; g.fillRect(Math.round(T.x + a * 1.5), GROUND + 2 - T.y - h, 1 + i % 2, h); } };
    /** A box with round corners and a dark edge. */
    const block = (g, x, y, w, h, c) => { for (const [q, k] of [[C.K, 0], [c, 1]]) { g.fillStyle = q; g.fillRect(x + k + 2, y + k, w - 2 * k - 4, h - 2 * k); g.fillRect(x + k, y + k + 2, w - 2 * k, h - 2 * k - 4); g.fillRect(x + k + 1, y + k + 1, w - 2 * k - 2, h - 2 * k - 2); } };
    function* far() { if (T.x < 130) { yield* go(130, 3); T.dir = -1; } }
    /** The bugs hit back: Tux lies on the floor with almost no life left. */
    function* knocked(pack) {
      const from = lead(pack) + 8;
      T.pose = AIM; T.prop = null;
      for (let i = 1; i <= 8; i++) { fx = g => { disc(g, from + (T.x - from) * i / 8, GROUND - 9, 3, C.R); disc(g, from + (T.x - from) * i / 8, GROUND - 9, 1, C.Y); }; yield; }
      sayBox.hidden = true;
      T.fall = true; T.pose = { eyes: "dizzy" }; shake = 8; bright = .3;
      burst("star", T.x, 6, 1.6, 1.8, 12);
      if (fight?.training) say("It hit back?!", 1.2);
      for (let i = 0; i < 16; i++) {
        const left = Math.max(1, 22 - i * 3);
        fx = g => { const x = Math.round(T.x) - 12, y = GROUND - 23; g.fillStyle = C.s; g.fillRect(x, y, 24, 3); g.fillStyle = C.K; g.fillRect(x + 1, y + 1, 22, 1); g.fillStyle = left > 11 ? C.L : C.R; g.fillRect(x + 1, y + 1, left, 1); };
        dark = Math.min(.7, i * .05); yield;
      }
    }

    /** Level 1: the snowball submachine gun. */
    function* gun(pack) {
      let kick = 0;
      const held = (g, x, y) => {
        g.drawImage(pic.gun, x - 20 + kick, y - 10);
        if (kick) { g.fillStyle = C.Y; g.fillRect(x - 23, y - 8, 3, 3); g.fillRect(x - 25, y - 7, 2, 1); g.fillRect(x - 22, y - 10, 1, 7); g.fillStyle = C.W; g.fillRect(x - 22, y - 7, 2, 1); }
      };
      if (Math.random() < .35) say(pick(["No ads today!", "Not on my Wi-Fi.", "Brrrrrrrt!"]), 3);
      yield* pose(4, AIM, held);
      for (const b of pack) {
        for (let i = 0; i < 4; i++) {
          if (i === 3) b.hit = true;
          balls.push({ x0: T.x - 21, n: 0, t: Math.max(2, Math.round((T.x - 21 - b.x) / 8)), b, land: () => { hurt(.25 / pack.length, i % 2 ? 10 + Math.floor(Math.random() * 9) : 0); burst("snow", b.x, 2, 1.2, 1.4, 7); if (i === 3) finish([b]); } });
          fly("ice", T.x - 8, GROUND - 5, between(-.3, .3), -.4, 7);
          kick = 1; yield; kick = 0; yield;
        }
        yield; yield;
      }
      yield* pose(5, AIM, held);
    }
    /** Level 2: the launcher, one giant snowball. */
    function* launcher(pack) {
      let kick = 0, loaded = true, down = false;
      const held = (g, x, y) => { g.drawImage(pic.launcher, x - 19 + kick, y - 12); if (loaded) g.drawImage(pic.giant, x - 25, y - 14); };
      if (Math.random() < .5) say("Say hello to my little snowball!", 3);
      yield* pose(10, AIM, held);
      for (const b of pack) b.hit = true;
      loaded = false;
      balls.push({ x0: T.x - 21, n: 0, t: Math.max(3, Math.round((T.x - 21 - pack[0].x) / 3)), b: pack[0], big: true, land: () => { down = true; shake = 5; hurt(1, 150 + Math.floor(Math.random() * 60)); burst("snow", pack[0].x, 16, 2, 1.8, 16); finish(pack); } });
      for (let i = 0; i < 3; i++) fly("star", T.x + 8, GROUND - 7, between(.6, 1.6), between(-.5, .1), 7); // out of the back
      for (kick = 4; kick > 0; kick--) yield;
      while (!down) yield;
      yield* pose(12, AIM, held);
    }
    /** Level 2, in turns with the launcher: asleep, a breath, one flash, and everything falls. Tux remembers nothing. */
    function* thunder(pack) {
      yield* far();
      const drawn = (g, x, y) => { line(g, x - 7, y - 7, x - 25, y - 12, C.W); line(g, x - 7, y - 6, x - 24, y - 11, C.G); line(g, x - 3, y - 6, x - 7, y - 7, C.Y); };
      const asleep = { view: "side", l: "fore", feet: "a", eyes: "shut" };
      say("Zzz... thunder breathing... first form...", 2.6);
      for (let i = 0; i < 30; i++) {
        dark = Math.min(.72, i * .04); T.pose = asleep; T.prop = sheathed;
        fx = i < 10 ? null : g => { for (let k = 0; k < 2; k++) { const x = T.x + between(-13, 13); zig(g, x, GROUND - between(12, 24), x + between(-7, 7), GROUND, 2, 0); } };
        yield;
      }
      for (const b of pack) b.hit = true;
      const from = T.x, to = Math.max(SERVER + 28, lead(pack) - 48), y = GROUND - 7;
      sayBox.hidden = true;
      bright = .55; T.hide = true; fx = g => zig(g, from, y, to, y, 7, 3);
      yield; yield;
      T.x = to; T.hide = false; T.prop = drawn; T.pose = AIM;
      for (let i = 0; i < 7; i++) { fx = g => zig(g, from, y, to, y, 5 - i * .6, i < 3 ? 1 : 0); yield; }
      fx = null;
      yield* pose(9, asleep, sheathed); // the click of the sword, then
      hurt(1, 850 + Math.floor(Math.random() * 100)); shake = 7; bright = .3;
      for (const b of pack) burst("bolt", b.x, 4, 1.8, 2, 14);
      const cut = pack.map(b => b.x);
      finish(pack);
      for (let i = 0; i < 6; i++) { fx = g => { for (const x of cut) zig(g, x + 7, GROUND - 24, x - 6, GROUND, 2, i < 3 ? 1 : 0); }; dark = .72 - i * .12; yield; }
      fx = null; dark = 0;
      yield* pose(10, { eyes: "shut" });
      say(pick(["Huh? Who did that?", "I was asleep. What happened?"]), 3);
      yield* pose(8, { eyes: "left" }); yield* pose(8, { eyes: "right" });
      T.dir = 1;
    }
    /** Level 3: a cut through the world, and everything on it. */
    function* slash(pack) {
      yield* far();
      const up = (g, x, y) => { for (const [k, c] of [[-1, C.W], [0, C.K], [1, C.K], [2, C.M]]) line(g, x - 10 + k, y - 9, x - 26 + k, y - 25, c); line(g, x - 13, y - 7, x - 6, y - 12, C.Y); };
      const low = (g, x, y) => { line(g, x - 8, y - 8, x - 27, y - 2, C.W); line(g, x - 8, y - 7, x - 27, y - 1, C.K); line(g, x - 8, y - 6, x - 27, y, C.M); line(g, x - 9, y - 9, x - 7, y - 4, C.Y); };
      say("Dark magic: dimension slash!", 2.6);
      T.pose = AIM; T.prop = up;
      for (let i = 0; i < 26; i++) { dark = Math.min(.6, i * .04); fx = g => aura(g, "#2c1c4c", "#6d45a8", Math.min(1, .3 + i / 20)); if (i % 2) fly("dark", T.x + between(-14, 14), GROUND, 0, -1.6, 12); yield; }
      for (const b of pack) b.hit = true;
      sayBox.hidden = true; fx = null; T.prop = low;
      const x0 = lead(pack) - 10;
      for (const d of [0, 0, 0, 1, 3, 5, 6, 6, 6, 6, 6, 6, 6, 5, 3, 1]) {
        if (d === 1 && !rift.d) { shake = 9; hurt(.6, 4000 + Math.floor(Math.random() * 900)); }
        rift = { x: x0, y: GROUND - 5, m: (GROUND - 13) / (x0 - W), d };
        if (d > 3) for (let i = 0; i < 3; i++) { const x = between(10, W); fly("dark", x, rift.y + (x - x0) * rift.m, between(-.4, .4), between(-1, .6), 9); }
        yield;
      }
      rift = null; bright = .3; shake = 5;
      hurt(1, 6000 + Math.floor(Math.random() * 900)); burst("dark", x0, 14, 2, 2, 14); finish(pack);
      for (let i = 0; i < 8; i++) { dark = Math.max(0, .6 - i * .1); yield; }
      yield* pose(8, { view: "side", l: "fore", feet: "a", eyes: "shut" }, sheathed);
      say(pick(["Surpassed my limits. Again.", "Clean cut.", "Wrong dimension, ads."]), 3);
      yield* pose(12, {});
    }
    /** Level 3, in turns with the slash: nothing gets through to Tux, then another space, then blue and red make purple. */
    function* purple(pack) {
      yield* far();
      T.form = "blind"; T.pose = { l: "down", r: "hold", eyes: "none" }; bright = .2;
      const from = lead(pack) + 8, stop = T.x - 19;
      for (let i = 0; i < 40; i++) {
        dark = Math.min(.45, i * .03);
        fx = g => {
          for (let k = 0; k < 3; k++) {
            const t = (i - k * 5) / 7, y = GROUND - 7 - k * 6 + Math.max(0, i - 32) * 2;
            if (t <= 0 || y > GROUND - 2) continue;
            const x = from + (stop - from) * (1 - (1 - Math.min(1, t)) ** 2) + (t > 1 && i < 32 ? frame % 2 : 0);
            if (t > 1 && i < 32) { g.fillStyle = C.B; for (let q = -3; q <= 3; q++) for (const w of [4, 7]) if ((q + frame + w) % 3) g.fillRect(Math.round(x + w - q * q * .3), Math.round(y + q * w / 4), 1, 1); }
            disc(g, x, y, 2, C.R); disc(g, x, y, 1, C.Y);
          }
        };
        if (i === 15) say("Nah. I'd win.", 2);
        yield;
      }
      // the blindfold comes off
      for (const b of pack) b.hit = true;
      T.form = "gojo"; T.pose = { l: "down", r: "up", eyes: "open" }; bright = .55; dark = 0; fx = null;
      // the other space is rare: it has a clock of its own, most of the time there is only purple
      const open = frame >= due.domain;
      if (open) { due.domain = frame + between(14, 18) * MIN; keep(); }
      say(open ? "Domain expansion." : "Red and blue make...", 2.2);
      if (open) sky = g => {
        const x = Math.round(T.x), y = GROUND - 14;
        g.fillStyle = "#04040c"; g.fillRect(0, 0, W, GROUND);
        for (let i = 0; i < 90; i++) {
          const a = i * 2.4, q = 20 + (i * 37 + frame * 6) % 190, k = 1 + q / 40;
          line(g, x + Math.cos(a) * q * 1.3, y + Math.sin(a) * q * .6, x + Math.cos(a) * (q + k) * 1.3, y + Math.sin(a) * (q + k) * .6, [C.W, C.B, C.M, "#3a4a8c"][i % 4]);
        }
        disc(g, x, y, 21, C.B); disc(g, x, y, 20, C.W); disc(g, x, y, 18, "#04040c");
        g.fillStyle = BG; g.fillRect(0, GROUND, W, H); g.fillStyle = LINE; g.fillRect(0, GROUND, W, 1);
      };
      for (let i = 0; i < (open ? 28 : 8); i++) { if (open && i % 8 === 4) fly("?", pack[(i >> 3) % pack.length].x - 1, GROUND - 22, 0, -.4, 10, C.B); if (!open) dark = i * .08; yield; }
      if (open) hurt(.3, 3000 + Math.floor(Math.random() * 900));
      let r = 0, apart = 1, x = null;
      const start = T.x - 20, y = GROUND - 11;
      T.pose = { l: "out", r: "out", eyes: "open" };
      over = g => {
        if (x == null) for (const [k, c] of [[-1, C.B], [1, C.R]]) { const at = start + (T.x + k * 22 - start) * apart, h = y - 6 * apart; disc(g, at, h, Math.round(r) + 1, c); disc(g, at, h, Math.max(0, Math.round(r) - 1), C.W); }
        else {
          // whatever it passes is gone for a moment
          g.fillStyle = "#04040c"; g.fillRect(Math.round(x), y - 10, Math.max(0, Math.round(start - x)), 22);
          g.fillStyle = C.M; for (let i = 0; i < start - x; i += 3) { g.fillRect(Math.round(x) + i, y - 10 + (i * 5 + frame) % 2, 2, 1); g.fillRect(Math.round(x) + i, y + 11 - (i * 7 + frame) % 2, 2, 1); }
          disc(g, x, y, Math.round(r) + 2, "#5a2ea6"); disc(g, x, y, Math.round(r), C.M); disc(g, x, y, Math.round(r / 2), C.W);
          for (let i = 0; i < 4; i++) { const a = between(0, 6.28); line(g, x + Math.cos(a) * r, y + Math.sin(a) * r, x + Math.cos(a + .5) * (r + 5), y + Math.sin(a + .5) * (r + 5), i % 2 ? C.W : C.M); }
        }
      };
      for (let i = 0; i < 14; i++) { r = i / 3; yield; }
      for (let i = 0; i < 9; i++) { apart = 1 - (i / 8) ** 2; yield; }
      x = start; r = 6; bright = .45; shake = 26; T.pose = AIM;
      say("Hollow purple.", 2.2);
      for (let i = 0; i < 8; i++) { r = 6 + i / 2; yield; }
      for (let i = 0; x > SERVER + 30; i++) {
        x -= 4 + i / 3;
        for (const b of pack) if (!b.dead && b.x > x - 4) { b.dead = true; burst("dark", b.x, 6, 2, 2, 12); hurt(.3, 0); }
        yield;
      }
      for (const b of pack) b.x = Math.max(b.x, SERVER + 40);
      hurt(1, 7000 + Math.floor(Math.random() * 900)); finish(pack);
      bright = .5; over = null; sky = null; dark = 0; T.form = "blind"; T.pose = { eyes: "none" };
      yield* pose(10, { eyes: "none" });
      say(pick(["On this network, I alone am the firewall.", "Nothing gets through. Nothing.", "Was that all of them?"]), 3.4);
      yield* pose(20, { l: "down", r: "hold", eyes: "none" });
    }
    /** Level 4, in turns with Gear 5: an army of shadows, and the beaten ads have to join it. */
    function* arise(pack) {
      if (T.x < 130 || T.x > 150) { yield* go(140, 3); T.dir = -1; }
      const army = [-17, 16, 30, 44].map((k, i) => ({ x: T.x + k, up: 0, i, run: false, gone: false }));
      const smoke = (g, x, h) => { for (let k = 0; k < 7; k++) { const q = (k * 5 + frame * 2) % 9; g.fillStyle = k % 2 ? "#5b46c9" : "#2a2060"; g.fillRect(Math.round(x - 9 + k * 3), GROUND - h - q, 1, 4 + q); } };
      const troop = g => {
        aura(g, "#1f1850", "#5b46c9", .9);
        for (const a of army) if (a.up > 0 && !a.gone) {
          const h = Math.round(24 * Math.min(1, a.up)), p = tux({ view: "side", form: "soldier", l: "fore", feet: a.run && frame % 4 < 2 ? "b" : "a" }), x = Math.round(a.x);
          g.fillStyle = "#5b46c9"; g.fillRect(x - 11, GROUND, 22, 1);
          smoke(g, x, Math.max(0, h - 14));
          g.save(); g.translate(x, GROUND + 1); g.scale(-1, 1); g.drawImage(p, 0, 0, p.width, h, -14, 1 - h, p.width, h); g.restore();
        }
      };
      T.form = "monarch"; T.pose = { eyes: "shut" }; fx = troop;
      for (let i = 0; i < 16; i++) { dark = Math.min(.62, i * .05); yield; }
      T.pose = { l: "down", r: "out", eyes: "open" }; bright = .25;
      say("Arise.", 2.4);
      for (let i = 0; i < 34; i++) { for (const a of army) a.up = (i - a.i * 4) / 14; if (i % 2) fly("dark", pick(army).x + between(-8, 8), GROUND, 0, -1.4, 10); yield; }
      for (const b of pack) b.hit = true;
      T.pose = { view: "side", l: "fore", feet: "a", eyes: "open" };
      for (let i = 0; army.some(a => !a.gone); i++) {
        for (const a of army) if (!a.gone && i >= a.i * 6) {
          a.run = true; a.x -= 7;
          if (a.x < lead(pack) - 4) { a.gone = true; hurt(.17, 10000 + Math.floor(Math.random() * 2900)); shake = 4; burst("dark", a.x, 8, 2, 2, 12); }
        }
        yield;
      }
      // Tux goes last, too fast to see
      const home = T.x, mid = lead(pack) - 11;
      T.hide = true; fx = null; bright = .2; shake = 14;
      for (let i = 0; i < 14; i++) {
        const cuts = Array.from({ length: 3 }, () => [mid + between(-26, 0), GROUND - between(0, 22), mid + between(0, 26), GROUND - between(0, 22)]);
        over = g => { for (const [ax, ay, bx, by] of cuts) { line(g, ax, ay + 1, bx, by + 1, "#7f6bff"); line(g, ax, ay, bx, by, C.W); } };
        if (i % 5 === 4) hurt(.09, 14000 + Math.floor(Math.random() * 2900));
        yield;
      }
      over = null; T.hide = false; T.x = home; T.pose = { view: "side", l: "back", feet: "a", eyes: "open" }; fx = troop;
      yield; yield; yield;
      hurt(1, 45000 + Math.floor(Math.random() * 2900)); shake = 6; bright = .3;
      const fallen = pack.map((b, i) => b.x + 3 - i * 4), n = ads(pack);
      finish(pack);
      for (let i = 0; i < 12; i++) yield;
      // the ads change sides
      T.pose = { l: "down", r: "out", eyes: "open" };
      say(pick(["You work for me now.", "Welcome to the good side."]), 3.4);
      const text = fight?.training ? "TRAINING DONE" : n + (n === 1 ? " AD BLOCKED" : " ADS BLOCKED"), w = Math.max(wide(text), wide("SYSTEM")) + 9;
      for (let i = 0; i < 44; i++) {
        const h = Math.round(9 * Math.min(1, i / 10, (43 - i) / 6)), hop = i > 14 && i < 36 && i % 6 < 3 ? 1 : 0;
        fx = g => { troop(g); if (h > 0) for (const x of fallen) { g.fillStyle = "#5b46c9"; g.fillRect(Math.round(x) - 6, GROUND, 13, 1); g.drawImage(SHADOW, 0, 0, SHADOW.width, h, Math.round(x) - 5, GROUND + 1 - h - hop, SHADOW.width, h); } };
        over = i < 8 ? null : g => {
          const x = Math.min(W - w - 4, home + 42), y = 7;
          g.fillStyle = C.B; g.fillRect(x, y, w, 19); g.fillStyle = "#0b1730"; g.fillRect(x + 1, y + 1, w - 2, 17);
          sign(g, "SYSTEM", x + 5, y + 3, C.B); sign(g, text, x + 5, y + 11, C.W);
        };
        dark = Math.max(0, .62 - i * .015); yield;
      }
      over = fx = null; dark = 0; T.form = "";
      yield* pose(8, {});
    }
    /** Level 4: knocked out, then the drums, then Gear 5: Tux all in white, and the world is a cartoon. */
    function* gear5(pack) {
      yield* far();
      yield* knocked(pack);
      let ring = 0;
      fx = g => { if (ring) { g.fillStyle = C.E; for (let k = 0; k < 40; k++) g.fillRect(Math.round(T.x + Math.cos(k / 6.37) * ring), Math.round(GROUND - 7 + Math.sin(k / 6.37) * ring * .6), 1, 1); } };
      for (let i = 0; i < 40; i++) {
        const word = { 0: "DOOM", 7: "DUT", 10: "DA", 13: "DA" }[i % 20];
        if (word) { fly(word, T.x - 8 + (i % 20) * 1.5, GROUND - 20, 0, -.6, 11, C.E); ring = 6; T.y = 1; } else { ring = ring && ring < 26 ? ring + 4 : 0; T.y = 0; }
        yield;
      }
      // awake
      const puff = (g, x, y, q) => { disc(g, x, y, q + 1, C.M); disc(g, x, y, q, C.W); };
      const scarf = g => { for (let i = 0; i <= 8; i++) { const a = Math.PI * (1.12 - i * .155); puff(g, T.x + Math.cos(a) * 15 * T.sx, GROUND - T.y - 11 * T.sy - Math.sin(a) * 15 + Math.sin(frame / 3 + i), i % 2 ? 1 : 2); } };
      const dawn = g => {
        const x = Math.round(T.x), y = GROUND - 12;
        g.fillStyle = "#6b4413"; g.fillRect(0, 0, W, GROUND);
        g.fillStyle = "#8f5c18";
        for (let i = 0; i < 12; i++) { const a = i * Math.PI / 6 + frame / 50; g.beginPath(); g.moveTo(x, y); g.lineTo(x + Math.cos(a) * W, y + Math.sin(a) * W); g.lineTo(x + Math.cos(a + .26) * W, y + Math.sin(a + .26) * W); g.fill(); }
        disc(g, x, y, 25, C.O); disc(g, x, y, 23, C.Y);
        g.fillStyle = BG; g.fillRect(0, GROUND, W, H); g.fillStyle = LINE; g.fillRect(0, GROUND, W, 1);
      };
      T.fall = false; T.form = "white"; T.y = 0; dark = 0; bright = .6; sky = dawn; fx = scarf;
      burst("star", T.x, 12, 2.4, 2.4, 16);
      say("Ahahaha! Gear 5!", 3);
      for (let i = 0; i < 32; i++) {
        const q = Math.sin(i / 32 * Math.PI * 8);
        T.y = Math.round(Math.max(0, q) * 7); T.sy = 1 + q * .22; T.sx = 1 - q * .2; T.pose = { l: q > 0 ? "up" : "out", r: q > 0 ? "up" : "out", eyes: "happy", feet: q > 0 ? "tuck" : "stand" };
        yield;
      }
      for (const b of pack) b.hit = true;
      // shots bounce off a body of rubber
      T.y = 0; T.sx = T.sy = 1; T.pose = { l: "out", r: "out", eyes: "happy" };
      const from = lead(pack) + 8;
      for (let k = 0; k < 2; k++) {
        for (let i = 1; i <= 12; i++) {
          const at = i <= 6 ? from + (T.x - 8 - from) * i / 6 : from + (T.x - 8 - from) * (12 - i) / 6;
          fx = g => { scarf(g); disc(g, at, GROUND - 9, 3, C.R); disc(g, at, GROUND - 9, 1, C.Y); };
          [T.sx, T.sy] = { 6: [.55, 1.3], 7: [1.5, .75], 8: [.8, 1.15], 9: [1.15, .9] }[i] ?? [1, 1];
          if (i === 6) say("Boing!", 1);
          yield;
        }
        hurt(.15, 8000 + Math.floor(Math.random() * 900)); shake = 4; burst("star", lead(pack), 4, 1.6, 1.6, 9);
      }
      // a bolt out of the sky, by hand
      T.pose = { l: "up", r: "out", eyes: "open", feet: "tuck" };
      for (let i = 0; i < 12; i++) { T.y = Math.min(14, i * 3); fx = i < 3 ? scarf : g => { scarf(g); zig(g, T.x - 12 + between(-9, 9), 0, T.x - 11, GROUND - T.y - 15, 4, 1); }; yield; }
      hurt(.3, 15000 + Math.floor(Math.random() * 900)); shake = 7; burst("bolt", lead(pack), 6, 2, 2, 12);
      T.pose = { l: "out", r: "up", eyes: "happy", feet: "tuck" };
      for (let i = 0; i < 6; i++) { fx = g => { scarf(g); zig(g, T.x - 12, GROUND - T.y - 13, lead(pack) - 6, GROUND - 4, 4, i < 4 ? 1 : 0); }; yield; }
      for (; T.y > 0; T.y = Math.max(0, T.y - 4)) { fx = scarf; yield; }
      // the arm goes up and out of the picture, and comes down again, bigger
      say("Gum-Gum... GIANT FLIPPER!", 2.4);
      const cx = Math.round(lead(pack)) - 11;
      let reach = 0, low = null;
      T.pose = { l: "none", r: "out", eyes: "happy" };
      over = g => {
        const x = Math.round(T.x) - 13, y = GROUND - 9, top = Math.round(y - reach);
        if (reach) { block(g, x, top, 7, y - top + 3, C.W); block(g, x - 2, top - 4, 11, 9, C.W); }
        if (low == null) return;
        const b = Math.round(low);
        if (b > 24) { block(g, cx - 9, -4, 18, b - 18, C.W); g.fillStyle = C.G; g.fillRect(cx + 4, 0, 3, Math.max(0, b - 24)); }
        block(g, cx - 23, b - 27, 46, 28, C.W);
        g.fillStyle = C.G; g.fillRect(cx - 20, b - 3, 40, 2); g.fillRect(cx + 19, b - 23, 2, 20);
        g.fillStyle = C.K; for (const k of [-12, -1, 10]) g.fillRect(cx + k, b - 13, 1, 12);
      };
      for (let i = 0; i < 12; i++) { reach = Math.min(60, i * 7); T.sy = 1 - Math.min(.2, i * .03); yield; }
      for (let i = 1; i <= 6; i++) { low = GROUND * (i / 6) ** 2; yield; }
      flat = true; bright = .45; shake = 16; T.sy = 1.2; hurt(1, 48000 + Math.floor(Math.random() * 1900));
      burst("snow", cx - 20, 10, 2.6, 2, 14); burst("star", cx + 20, 10, 2.6, 2, 14);
      for (let i = 0; i < 9; i++) { T.sy = 1; yield; }
      for (let i = 1; i <= 7; i++) { low = GROUND - i * 9; reach = Math.max(0, 60 - i * 9); yield; }
      over = null; T.pose = { l: "up", r: "up", eyes: "happy" };
      for (let i = 0; i < 7; i++) yield;
      finish(pack);
      for (let i = 0; i < 10; i++) yield;
      bright = .4; sky = fx = null; T.form = ""; flat = false;
      yield* pose(12, { eyes: "shut" });
    }
    /** After the biggest fights Tux is starving: he wants meat and gets fish, a mountain of it. */
    function* feast(move) {
      const n = Math.max(1, Math.min(4, Math.floor((router() - stage()[0] - 24) / 10))), heap = [];
      for (let row = 0; row < n; row++) for (let i = 0; i < n - row; i++) heap.push({ x: 16 + i * 10 + row * 5, y: row * 5, at: heap.length * 2 });
      const home = Math.max(stage()[0], Math.min(T.x, router() - 26 - n * 10));
      T.prop = null;
      yield* pose(8, { eyes: "shut" });
      say(move === gear5 ? "MEAT! Where is my meat?!" : move === ultimate ? "Saving the internet makes me SO hungry." : "Need... food...", 2.8);
      yield* pose(10, { l: "up", r: "up", eyes: "open" });
      yield* go(home + 34, 3.4); fly("?", T.x + 9, GROUND - 21, .2, -.5, 14, C.Y); yield* pose(8, { eyes: "right" });
      yield* go(home, 3.4); fly("?", T.x - 12, GROUND - 21, -.2, -.5, 14, C.Y); yield* pose(6, { eyes: "left" });
      // it rains fish
      const x0 = T.x, food = g => { for (const f of heap) if (f.now != null) g.drawImage(pic.fish, Math.round(x0 + f.x), Math.round(f.now)); };
      fx = food; T.dir = 1;
      for (let i = 0; heap.some(f => f.now !== GROUND - 6 - f.y); i++) {
        for (const f of heap) if (i >= f.at) f.now = Math.min(GROUND - 6 - f.y, -8 + (i - f.at) ** 2 * 1.3);
        if (i === 5) say(move === gear5 ? "FISH! Even better!" : "FISH!", 2.4);
        T.pose = i < 5 ? { eyes: "up" } : { eyes: "happy", l: "up", r: "up", feet: i % 4 < 2 ? "left" : "right" };
        yield;
      }
      for (let k = 1; heap.length; k++) {
        const f = heap.pop(), from = [x0 + f.x, f.now], bite = { now: f.now };
        for (let i = 1; i <= 2; i++) { fx = g => { food(g); g.drawImage(pic.fish, Math.round(from[0] + (x0 + 2 - from[0]) * i / 2), Math.round(bite.now + (GROUND - 17 - bite.now) * i / 2)); }; T.pose = { l: "down", r: "up", eyes: "open" }; yield; }
        fx = food;
        fly("bone", T.x - 6, GROUND - 16, -between(.7, 1.7), -between(.9, 1.5), 16);
        if (k % 3 === 1) fly("NOM", T.x + pick([-20, 8]), GROUND - 22, between(-.2, .2), -.6, 10, C.E);
        T.sx = 1 + Math.min(.4, k * .04);
        for (let i = 0; i < 2; i++) { T.pose = { l: "hold", r: "hold", eyes: i ? "happy" : "shut" }; yield; }
      }
      fx = null;
      say(pick(["Burp. Thanks for the meal!", "So full. Nobody make me run.", "Best. Fish. Ever."]), 3);
      yield* pose(24, { l: "hold", r: "hold", eyes: "happy" });
      while (T.sx > 1) { T.sx = Math.max(1, T.sx - .05); yield; }
    }
    // ---------------------------------------------------------------- Berserk mode: the one in the black armour

    const REST = { hand: [4, -18], blade: -2.6, two: false, arm: [10, -9], cannon: false, feet: [[-7, 0], [7, 0]], lean: 0, drop: 0, lift: 0, nod: 0, wind: .2, jaw: 0, eye: 1, blood: 0 };
    const K = Object.fromEntries(Object.entries({
      rest: {},
      guard: { hand: [18, -28], blade: Math.PI / 2, two: true, wind: .4 },
      ready: { hand: [-9, -13], blade: -3.4, arm: [16, -14], feet: [[-11, 0], [9, 0]], lean: 4, drop: 3, wind: .5 },
      high: { hand: [-6, -30], blade: -2.85, two: true, feet: [[-11, 0], [9, 0]], lean: -2, drop: 2, wind: .5 },
      cut: { hand: [13, -15], blade: .16, two: true, feet: [[-14, 0], [12, 0]], lean: 6, drop: 4, wind: 1, jaw: 2, blood: 1 },
      aim: { hand: [-11, -11], blade: -3.5, arm: [23, -23], feet: [[-12, 0], [9, 0]], lean: 1, drop: 2, wind: .4 },
      leap: { hand: [2, -37], blade: -2.3, two: true, feet: [[-8, -7], [7, -5]], lean: 3, wind: 1, jaw: 3 },
      dive: { hand: [12, -20], blade: 1.1, two: true, feet: [[-9, -4], [8, -2]], lean: 5, wind: .2, jaw: 3 },
      down: { hand: [16, -18], blade: .42, two: true, feet: [[-13, 0], [9, 0]], lean: 6, drop: 7, wind: .8, jaw: 1, blood: 1 },
      block: { hand: [16, -12], blade: -1.45, two: true, feet: [[-13, 0], [9, 0]], lean: 3, drop: 4, wind: .7 },
      roar: { hand: [-14, -13], blade: -3.7, arm: [18, -26], feet: [[-12, 0], [11, 0]], drop: 1, jaw: 3, nod: -1, wind: 1 },
      kneel: { hand: [17, -24], blade: Math.PI / 2, two: true, feet: [[-10, 0], [9, 0]], lean: 2, drop: 8, nod: 2, wind: .1, eye: .3 },
      raise: { hand: [8, -33], blade: -1.35, arm: [9, -8], jaw: 1, wind: .6 },
      grip: { hand: [-9, -12], blade: -3.45, arm: [17, -6], feet: [[-9, 0], [11, 0]], lean: 5, drop: 8, wind: .4 },
    }).map(([k, p]) => [k, { ...REST, ...p }]));
    const blend = (a, b, k) => a == null || b == null ? b : typeof a === "number" ? a + (b - a) * k : Array.isArray(a) ? a.map((x, i) => blend(x, b[i], k)) : typeof a === "object" ? Object.fromEntries(Object.keys(b).map(q => [q, blend(a[q] ?? b[q], b[q], k)])) : b;
    /** From what he is doing now to another pose, in `n` frames. */
    function* turn(n, to, each) { const from = T.knight ?? K.rest; for (let i = 1; i <= n; i++) { T.knight = blend(from, to, 1 - (1 - i / n) ** 2); each?.(i); yield; } }
    /** He stands there and breathes. */
    function* hold(n, each) { const p = T.knight ?? K.rest; for (let i = 0; i < n; i++) { T.knight = { ...p, lift: frame % 18 < 9 ? 0 : 1 }; each?.(i); yield; } T.knight = p; }
    /** The point `r` along the blade, in the world. */
    const along = (r = Knight.REACH, p = T.knight) => [T.x + T.dir * (p.hand[0] + p.lean + Math.cos(p.blade) * r), GROUND + 1 - T.y + p.hand[1] + p.drop + Math.sin(p.blade) * r];
    /** The heavy walk. */
    function* stride(x, speed = 1.2, p = K.rest, each) {
      const [a, b] = stage(), to = Math.min(Math.max(x, a), b);
      T.dir = to >= T.x ? 1 : -1;
      for (let way = 0, last = 0; Math.abs(to - T.x) > speed; way += speed) {
        T.x += T.dir * speed;
        const f = -way / 30, foot = Math.floor(-f * 2);
        if (foot !== last) { last = foot; if (speed < 2) shake = 1; for (const q of [-1, 1]) fly("smoke", T.x + q * 6, GROUND - 1, q * .3, -.15, 6); }
        T.knight = { ...p, feet: Knight.steps(f, 8, 4), lean: p.lean + 2, lift: way % 15 < 7 ? 0 : 1, wind: Math.min(1, .3 + speed * .2) };
        each?.();
        yield;
      }
      yield* turn(3, p);
    }
    /** What the blade leaves in the air, between two angles; thin at its beginning. */
    function sweep(g, a0, a1, p = T.knight) {
      const cx = p.hand[0] + p.lean, cy = p.hand[1] + p.drop, n = Math.max(12, Math.round(Math.abs(a1 - a0) * 38));
      for (let i = 0; i <= n; i++) {
        const a = a0 + (a1 - a0) * i / n, w = Math.ceil(13 * (i / n) ** 1.6);
        for (let k = 0; k < w; k += 1.5) { const x = cx + Math.cos(a) * (Knight.REACH + 1 - k), y = cy + Math.sin(a) * (Knight.REACH + 1 - k) - T.y; if (y > 0) continue; g.fillStyle = k < 2 ? C.W : k < 5 ? "#ff8d86" : k < 9 ? C.R : C.q; g.fillRect(Math.round(T.x + T.dir * x), Math.round(GROUND + y), 2, 2); }
      }
    }
    /** One blow: back with the sword, a breath, and through. `hit` is called when it lands. */
    function* swing(from, to, { wait = 5, n = 3, after = 6, hit } = {}) {
      yield* turn(wait, from);
      const a0 = from.blade;
      for (let i = 1; i <= n; i++) { const p = T.knight = blend(from, to, i / n); over = g => sweep(g, a0, p.blade, p); if (i === n) hit?.(); yield; }
      for (let i = 1; i <= after; i++) { over = i < 5 ? g => sweep(g, a0 + (to.blade - a0) * i / 5, to.blade, to) : null; yield; }
      over = null;
    }
    /** Sparks where steel meets something. */
    const sparks = (x, y, n) => { for (let i = 0; i < n; i++) fly(pick(["ember", "ember", "spark"]), x, y, between(-2.4, 2.4), -between(.3, 2.6), 10); };
    /** The end of a wave under the sword: two halves of everything. The yellow number is real, it is how many ads were blocked. */
    function fell(pack, cut = true) {
      for (const b of pack) {
        if (b.dead) continue;
        b.hit = b.dead = true;
        if (cut) { fly(b.dummy ? "topw" : "top", b.x, GROUND - 6, between(-1.8, -.6), -between(1.2, 2.2), 16); fly(b.dummy ? "loww" : "low", b.x, GROUND - 2, between(.1, .8), -.7, 16); }
        burst(b.dummy ? "chip" : "gore", b.x, cut ? 6 : 10, cut ? 2 : 3.4, 2.6, 14);
      }
      if (!fight?.training) fly("+" + ads(pack), lead(pack) - 10, GROUND - 17, 0, -.45, 26, C.Y);
      if (fight?.pack.every(b => b.dead)) fight.hp = 0;
    }
    /** He waits for them, and they come. */
    function* closer(pack, p = K.ready) {
      T.dir = -1;
      if (T.x < stage()[0] + 46) { yield* stride(stage()[0] + 58, 2.4, K.rest); T.dir = -1; }
      yield* turn(4, p);
      for (let i = 0; i < 40 && lead(pack) < T.x - 56; i++) yield;
    }
    const muzzle = () => { const p = T.knight; return [T.x + T.dir * (Math.min(24, p.arm[0]) + p.lean + 8), GROUND + 1 - T.y + p.arm[1] + p.drop]; };

    /** The bow on his iron arm: bolt after bolt. */
    function* bolts(pack) {
      yield* closer(pack, K.aim);
      for (const b of [...pack].sort((p, q) => q.x - p.x)) {
        for (let i = 0; i < 3; i++) {
          const [mx, my] = muzzle(), ty = GROUND - 5 + i;
          T.knight = { ...K.aim, arm: [20, -23], lean: 0 };
          fx = g => { line(g, mx, my, b.x, ty, C.R); line(g, mx + T.dir * 7, my + 1, b.x + 5, ty, C.W); disc(g, mx, my, 2, C.Y); };
          hurt(.33 / pack.length, i % 2 ? 0 : 90 + Math.floor(Math.random() * 60)); burst(b.dummy ? "chip" : "gore", b.x, 2, 1.6, 1.6, 8);
          yield; fx = null; T.knight = K.aim; yield;
        }
        shake = 3; fell([b], false);
        yield;
      }
      yield* hold(6);
    }
    /** One step, one cut, and nothing is left standing. */
    function* cleave(pack) {
      yield* closer(pack);
      yield* hold(5);
      const from = T.x, to = Math.max(stage()[0] - 8, lead(pack) + 34);
      yield* turn(2, { ...K.ready, drop: 6, lean: 7 });
      for (let i = 1; i <= 3; i++) { T.x = from + (to - from) * i / 3; fly("smoke", T.x + 12, GROUND - 2, 1, -.2, 8); yield; }
      yield* swing({ ...K.ready, drop: 5 }, K.cut, { wait: 1, n: 3, after: 5, hit: () => { stark = 2; shake = 14; hurt(1, 1200 + Math.floor(Math.random() * 700)); } });
      for (const b of pack) b.hit = true;
      yield* hold(4);
      fell(pack); shake = 5;
      yield* hold(12);
      yield* turn(3, { ...K.cut, blade: .9, hand: [12, -18] }, () => { const [x, y] = along(38); burst("gore", x, 2, 1.5, .8, 8); if (y > GROUND) sparks(x, GROUND - 1, 2); }); // off with the dirt
      yield* turn(5, K.rest);
    }
    /** The hand of his iron arm folds down, and there is a cannon behind it. */
    function* blast(pack) {
      yield* closer(pack, { ...K.aim, cannon: true });
      if (Math.random() < .5) say(pick(["Open wide.", "This hand is loaded.", "Stand still."]), 2);
      for (let i = 0; i < 12; i++) {
        const [x, y] = muzzle();
        fx = g => { for (let k = 0; k < 5; k++) { const a = k * 1.26 + frame, r = 13 - i; g.fillStyle = k % 2 ? C.O : C.R; g.fillRect(Math.round(x + Math.cos(a) * r), Math.round(y + Math.sin(a) * r), 1, 1); } disc(g, x, y, Math.floor(i / 5), i % 2 ? C.W : C.O); };
        dark = Math.min(.35, i * .04);
        if (i === 9) shake = 4;
        yield;
      }
      const [x, y] = muzzle(), end = lead(pack), far = Math.min(...pack.map(b => b.x)) - 8;
      dark = 0; bright = .5; stark = 2; shake = 22;
      for (const b of pack) b.hit = true;
      for (let i = 0; i < 11; i++) {
        T.x = Math.min(stage()[1], T.x + Math.max(0, 5 - i)); T.knight = { ...K.aim, cannon: true, arm: [20, -25 + Math.min(4, i)], lean: -3 + i * .3, wind: 1 };
        fly("smoke", T.x + 8, GROUND - 2, between(.4, 1.6), -.2, 9);
        fx = i > 6 ? null : g => {
          for (const [c, q] of [[C.q, 0], [C.R, 2], [C.O, 4], [C.E, 6]]) for (let k = 0; k <= 14; k++) { const u = k / 14, r = Math.round((2 + u * 12) * (1 - i / 8)) - q; if (r > 0) disc(g, x + (far - x) * u, y + (GROUND - 7 - y) * u, r, c); }
          if (i < 2) for (let k = -2; k <= 2; k++) line(g, x, y, x + 9, y + k * 6, C.Y);
        };
        if (i === 2) { hurt(1, 3000 + Math.floor(Math.random() * 900)); fell(pack, false); for (let k = 0; k < 14; k++) fly(k % 2 ? "ember" : "smoke", end + between(-24, 8), GROUND - between(2, 14), between(-1.4, .8), -between(.3, 1.6), 20); }
        yield;
      }
      for (let i = 0; i < 12; i++) { const q = muzzle(); if (i % 2) fly("smoke", ...q, -.2, -.5, 12); yield; }
      yield* turn(4, { ...K.aim, arm: [14, -26] }); // the hand snaps back
      fly("CLACK", T.x - 34, GROUND - 38, -.1, -.3, 9, C.G);
      yield* turn(5, K.rest);
    }
    /** Round and round, right through them. */
    function* whirl(pack) {
      yield* closer(pack);
      const home = T.x, to = Math.max(stage()[0] - 20, Math.min(...pack.map(b => b.x)) + 4), n = 22;
      for (const b of pack) b.hit = true;
      for (let i = 0; i <= n; i++) {
        const k = i / n, a = -3.4 + i * .95;
        T.x = home + (to - home) * Math.min(1, k * 1.25); T.y = Math.round(5 * Math.sin(k * Math.PI));
        T.knight = { ...K.cut, blade: a, hand: [8 + 4 * Math.cos(a), -18], feet: i % 4 < 2 ? K.cut.feet : K.ready.feet, jaw: 3 };
        const p = T.knight; over = g => sweep(g, a - 2.4, a, p);
        const near = pack.filter(b => !b.dead && Math.abs(b.x - T.x) < 34);
        if (near.length) { hurt(near.length / pack.length, 700 + Math.floor(Math.random() * 500)); fell(near); shake = 9; }
        if (i % 3 === 0) fly("smoke", T.x + between(-8, 8), GROUND - 2, between(-1.5, 1.5), -.3, 9);
        yield;
      }
      over = null; T.y = 0; shake = 10;
      fell(pack.filter(b => !b.dead));
      yield* turn(3, K.down, () => { const [x] = along(30); sparks(x, GROUND - 1, 3); });
      yield* hold(14);
      yield* turn(6, K.rest);
    }
    /** Up out of the picture, and down again with all of that iron. */
    function* slam(pack) {
      yield* closer(pack, { ...K.high, drop: 6 });
      yield* hold(4);
      const from = T.x, to = Math.max(stage()[0] - 6, lead(pack) + 24);
      for (let i = 1; i <= 7; i++) { T.y = Math.round(74 * Math.sin(i / 7 * Math.PI / 2)); T.x = from + (to - from) * i / 9; T.knight = K.leap; if (i === 1) { shake = 6; burst("smoke", T.x, 8, 2, .8, 9); } yield; }
      T.hide = true;
      for (const b of pack) b.hit = true;
      for (let i = 0; i < 9; i++) { dark = .1 + i * .04; const r = 2 + i * 2; fx = g => { g.fillStyle = "#050205"; g.fillRect(Math.round(to - 16 - r), GROUND - 1, 2 * r, 2); }; yield; }
      T.hide = false; T.x = to; T.knight = K.dive;
      for (const y of [40, 14]) { T.y = y; over = g => { for (let k = -2; k < 3; k++) line(g, to + k * 5, 0, to + k * 5, GROUND - y - 30, k ? C.q : C.R); }; yield; }
      T.y = 0; T.knight = K.down; over = null; dark = 0; bright = .5; stark = 3; shake = 26;
      hurt(1, 6666); fell(pack, false);
      const x0 = to - 24;
      for (let i = 0; i < 16; i++) {
        // the ground breaks open to the left and to the right
        fx = g => { for (let k = 0; k < 9; k++) for (const q of [-1, 1]) { const h = Math.round((34 - k * 3 - k % 2 * 6) * Math.sin(Math.min(1, Math.max(0, (i + 2 - k * .5) / 9)) * Math.PI)), x = x0 + q * (4 + k * 8), top = x + q * h * .35; if (h > 2) { Knight.poly(g, [[x - 6, GROUND], [x + 6, GROUND], [top, GROUND - h]], C.R); Knight.poly(g, [[x - 4, GROUND], [x + 5, GROUND], [top, GROUND - h + 3]], "#2a0a10"); line(g, x - q * 2, GROUND - 2, top, GROUND - h + 2, "#87524a"); } } };
        if (i < 6) for (const q of [-1, 1]) { fly("ember", x0 + q * i * 11, GROUND - 4, q * .8, -between(1, 2.4), 14); fly("smoke", x0 + q * i * 11, GROUND - 3, q * .6, -.5, 12); }
        yield;
      }
      fx = null;
      yield* hold(8);
      yield* turn(8, K.rest);
    }
    /** The lights go out. What moves in there has one red eye. */
    function* rush(pack) {
      yield* closer(pack);
      for (let i = 0; i < 10; i++) { dark = i * .09; yield; }
      for (const b of pack) b.hit = true;
      const home = T.x, left = Math.max(SERVER + 26, Math.min(...pack.map(b => b.x)) - 16), cuts = [];
      T.hide = true;
      for (let k = 0; k < 5; k++) {
        const a = k % 2 ? left : home, b = k % 2 ? home : left, y0 = GROUND - pick([34, 22, 10]), y1 = GROUND - pick([30, 18, 8]);
        cuts.push([a, y0, b, y1]);
        for (let i = 1; i <= 3; i++) {
          const u = i / 3, x = a + (b - a) * u, y = y0 + (y1 - y0) * u;
          over = g => { for (const c of cuts.slice(0, -1)) line(g, ...c, C.q); line(g, a, y0, x, y, C.R); line(g, a, y0 + 1, x, y + 1, C.R); disc(g, x, y, 2, C.R); disc(g, x, y, 1, C.W); };
          yield;
        }
        hurt(.19, k % 2 ? 0 : 1000 + Math.floor(Math.random() * 999)); shake = 6;
      }
      T.x = Math.max(stage()[0], left + 30); T.dir = 1; T.hide = false; T.knight = K.cut;
      over = g => { for (const c of cuts) line(g, ...c, C.R); };
      yield* hold(5);
      over = null;
      yield* turn(5, { ...K.guard, wind: .8 });
      yield* hold(5);
      stark = 2; dark = 0; shake = 14; hurt(1, 9999); fell(pack);
      yield* hold(8);
      if (Math.random() < .6) say(pick(["Too slow.", "They never saw me.", "Next."]), 2);
      yield* hold(16);
      yield* turn(6, K.rest);
    }
    /** The boss's place: something with a mouth as big as its hunger. It is cut from top to bottom. */
    function* apostle(pack) {
      yield* closer(pack, K.rest);
      for (const b of pack) b.hit = true;
      T.dir = -1;
      if (T.x < 154) { yield* stride(Math.min(154, stage()[1]), 2, K.rest); T.dir = -1; }
      const B = { x: Math.max(SERVER + 46, T.x - 80), up: 0, jaw: 0, dx: 0, claw: 0 }, X = () => Math.round(B.x + B.dx);
      fight.own = 42; for (const [i, b] of pack.entries()) b.x = B.x + 4 - i;
      const thing = g => {
        const h = Math.min(APOSTLE.height, Math.round(B.up)), x = X() - 23, y = GROUND + 1 - h, j = Math.round(B.jaw), m = Math.min(h, 21);
        if (j) { g.fillStyle = C.e; g.fillRect(x + 9, y + 18, 28, j + 5); }
        g.drawImage(APOSTLE, 0, 0, 46, m, x, y - j, 46, m);
        if (h > 21) g.drawImage(APOSTLE, 0, 21, 46, h - 21, x, y + 21, 46, h - 21);
        if (B.claw) for (let k = 0; k < 3; k++) { const x0 = x + 40 + k * 2, y0 = GROUND - 30 + k * 4; for (let i = 0; i < B.claw * 5; i++) { g.fillStyle = i > B.claw * 5 - 5 ? C.W : C.R; g.fillRect(Math.round(x0 + i * 1.3), Math.round(y0 + i * i * .02 + i * .45), 2, 2); } }
      };
      fx = thing;
      yield* turn(5, K.ready);
      for (let i = 0; i < 20; i++) { B.up = i * 1.6; B.dx = i % 2; dark = Math.min(.25, i * .02); if (i % 4 === 0) shake = 5; for (const q of [-1, 1]) fly(i % 2 ? "gore" : "smoke", B.x + q * between(4, 18), GROUND - 2, q * .8, -between(.6, 2), 12); if (i === 6) say(pick(["There you are.", "Finally. A big one.", "You are the one they are afraid of?"]), 2.4); yield; }
      B.up = 99; B.dx = 0;
      for (let i = 0; i < 14; i++) { B.jaw = Math.min(6, i); B.dx = i % 2 ? 1 : -1; shake = 8; T.knight = { ...K.ready, wind: 1 }; if (i % 7 === 0) fly("RAAAH", B.x + 26, GROUND - 38, .9, -.2, 12, C.R); yield; }
      B.jaw = 1; B.dx = 0;
      // its claw, on the flat of the sword
      yield* turn(4, K.block);
      for (let i = 1; i <= 4; i++) { B.claw = i; yield; }
      shake = 14; stark = 1; const [sx, sy] = along(24); sparks(sx, sy, 18); fly("CLANG", T.x - 40, GROUND - 46, 0, -.4, 10, C.W);
      const pushed = T.x;
      for (let i = 1; i <= 8; i++) { T.x = Math.min(stage()[1], pushed + 24 * (1 - (1 - i / 8) ** 2)); B.claw = i < 3 ? 4 : 0; fly("smoke", T.x - 10, GROUND - 1, -.6, -.3, 8); fly("ember", T.x - 12, GROUND - 1, -1, -.8, 8); yield; }
      yield* hold(5);
      // a shot into the open mouth
      yield* turn(4, { ...K.aim, cannon: true }, i => { B.jaw = 1 + i; });
      say(pick(["Eat this.", "Say aah."]), 1.4);
      yield* hold(5);
      const [x, y] = muzzle();
      bright = .4; shake = 18; hurt(.45, 4000 + Math.floor(Math.random() * 999));
      for (let i = 0; i < 8; i++) {
        T.knight = { ...K.aim, cannon: true, arm: [19, -26], lean: -3, wind: 1 };
        fx = g => { thing(g); for (const [c, q] of [[C.R, 0], [C.O, 2], [C.E, 4]]) { const r = 9 - i - q; if (r > 0) { for (let k = 0; k < 9; k++) disc(g, x + (B.x + 8 - x) * k / 8, y + (GROUND - 16 - y) * k / 8, Math.max(1, Math.round(r / 2)), c); disc(g, B.x, GROUND - 16, r + 3, c); } } };
        B.dx = i % 2 ? -2 : -4; if (i < 5) { fly("smoke", B.x + between(-10, 10), GROUND - 18, between(-1, 1), -1, 16); fly("gore", B.x, GROUND - 16, between(-2, 2), -between(.6, 2.4), 14); }
        yield;
      }
      fx = thing; B.jaw = 4; B.dx = -3;
      yield* turn(4, { ...K.high, drop: 6 });
      // and now from above
      const from = T.x, to = B.x + 34;
      for (let i = 1; i <= 8; i++) { T.y = Math.round(40 * Math.sin(i / 8 * Math.PI * .6)); T.x = from + (to - from) * i / 8; T.knight = K.leap; if (i === 1) shake = 6; yield; }
      for (let i = 1; i <= 2; i++) { T.y = 40 - i * 20; T.knight = blend(K.leap, K.down, i / 2); const p = T.knight; over = g => sweep(g, -2.3, p.blade, p); yield; }
      T.y = 0; T.knight = K.down; over = null; stark = 4; shake = 28; hurt(1, 66666);
      fight.hp = 0;
      const seam = B.x - 3;
      for (let i = 0; i < 9; i++) { over = g => { g.fillStyle = C.W; g.fillRect(Math.round(seam), 0, i < 3 ? 2 : 1, GROUND); }; yield; }
      over = null;
      for (let i = 0; i < 18; i++) {
        fx = g => { for (const q of [0, 1]) { const x = Math.round(seam - 23 + q * 23 + (q ? 1 : -1) * i * .8), y = GROUND + 1 - APOSTLE.height + Math.round(i * i * .1); g.drawImage(APOSTLE, q * 23, 0, 23, Math.max(1, GROUND + 1 - y), x, y, 23, Math.max(1, GROUND + 1 - y)); } };
        if (i < 12) for (let k = 0; k < 3; k++) fly("gore", seam + between(-3, 3), GROUND - between(4, 26), between(-1.8, 1.8), -between(.8, 2.8), 16);
        if (i === 3) { shake = 12; fell(pack, false); }
        yield;
      }
      fx = null; dark = 0;
      yield* turn(6, { ...K.guard, blood: 1 });
      say(pick(["I have met worse. On Tuesdays.", "Big mouth. Nothing behind it.", "Is that all of you?"]), 3);
      yield* hold(30);
      yield* turn(6, K.rest);
    }
    const HUNT = [[bolts, cleave], [blast, whirl], [slam, rush]], lately = [];
    /** A wave of ads in Berserk mode. The bigger it is, the worse is what happens to it. */
    function* hunt(pack, training = false) {
      const n = ads(pack), size = training ? Math.random() : bigness(n), want = size < 1 / 3 ? 0 : size < 2 / 3 ? 1 : 2;
      const free = HUNT.flat().filter(m => !lately.includes(m)), off = m => Math.abs(HUNT.findIndex(x => x.includes(m)) - want) + Math.random() * .9;
      let move = training ? pick(free) : free.map(m => [off(m), m]).sort((a, b) => a[0] - b[0])[0][1];
      if (!training && flooded()) { move = berserk; due.storm = frame + 20 * MIN; }
      else if (!training && frame >= due.boss && (size >= .5 || frame >= due.boss + 2 * MIN)) { move = apostle; due.boss = frame + between(9, 11) * MIN; }
      else { lately.push(move); if (lately.length > 3) lately.shift(); }
      fight = { lv: move === berserk ? 6 : move === apostle ? 5 : HUNT.findIndex(x => x.includes(move)) + 2, hp: 1, pack, training };
      keep();
      yield* move(pack);
      fight = null; fought = frame;
      if (move === berserk || move === apostle) yield* DARK.camp(true);
    }

    /** The armour closes around Tux. */
    function* don(word) {
      T.doom = true; T.form = "guts"; T.knight = null; T.fall = false; T.y = 0; T.dir = -1; T.prop = null;
      // the mark on his neck begins to bleed, and the sun goes out
      const mark = g => { const x = Math.round(T.x) - 1, y = GROUND - 9; g.fillStyle = frame % 4 < 2 ? C.R : "#ff8d86"; for (const [i, j] of [[0, 0], [2, 0], [1, 1], [1, 2], [0, 3], [1, 3], [2, 3], [1, 4]]) g.fillRect(x + i, y + j, 1, 1); };
      fx = null; over = mark;
      for (let i = 0; i < 26; i++) { T.pose = { eyes: i < 9 || i > 20 ? "shut" : "open", l: "down", r: "down" }; dark = Math.min(.45, i * .02); if (i > 5 && i % 3 === 0) { fly("gore", T.x, GROUND - 6, between(-.3, .3), .2, 10); shake = 2; } yield; }
      // plate by plate, and every plate makes him bigger
      T.hide = true;
      for (let i = 0; i < 25; i++) {
        const size = .5 + .1 * Math.min(5, Math.floor(i / 5)), rage = 6 + i;
        over = g => {
          for (let k = 0; k < 14; k++) { const a = k - 6.5, h = Math.round((10 + (k * 7 + frame * 5) % 11) * (1 + i / 22)); g.fillStyle = k % 4 ? "#050205" : C.q; g.fillRect(Math.round(T.x + a * (1.6 + i * .06) + Math.sin(frame + k) * 1.5), GROUND + 1 - h, 2, h); }
          Knight.draw(g, T.x, GROUND + 1, { ...K.kneel, drop: 5 - i * .2, two: false, hand: [-9, -12], blade: null, dir: -1, t: frame, wind: Math.min(1, rage / 30), ink: "#050205", size });
        };
        if (i % 5 === 0) { fly("CLANG", T.x + (i % 10 ? 14 : -36), GROUND - between(14, 34), 0, -.5, 9, C.G); shake = 7; sparks(T.x + between(-9, 9), GROUND - between(8, 24), 5); }
        dark = .45 + i * .015;
        yield;
      }
      // a moment of nothing. Then an eye.
      for (let i = 0; i < 13; i++) {
        dark = .95;
        over = i < 5 ? null : g => { const x = Math.round(T.x) - 7, y = GROUND - 28; g.fillStyle = C.R; g.fillRect(x, y, 5, 1); g.fillRect(x + 3, y - 1, 3, 1); if (i > 6) { g.fillRect(x - 1, y + 1, 3, 1); g.fillStyle = C.W; g.fillRect(x + 1, y, 2, 1); } if (i > 8) { g.fillStyle = C.q; g.fillRect(x + 6, y - 1, (i - 8) * 5, 1); } };
        yield;
      }
      T.hide = false; T.form = "berserk"; T.knight = K.roar; dark = 0; stark = 3; bright = .5; gloom = 1;
      say(word, 3);
      yield* DARK.howl(20);
      yield* turn(3, K.high);
      yield* swing(K.high, K.cut, { wait: 1, after: 7, hit: () => { shake = 12; const [x] = along(); sparks(x, GROUND - 1, 14); } });
      yield* turn(7, K.rest);
      T.doom = false;
    }
    /** Berserk mode was switched on on the admin page, or its hour is over. */
    function* armour(on) {
      if (on) { yield* pose(3, {}); yield* don("BERSERK."); suit = true; T.form = ""; yield* hold(14); return; }
      yield* turn(8, K.guard);
      say("The hour is over.", 3);
      yield* hold(16);
      yield* turn(10, K.kneel);
      yield* hold(10, i => { if (i % 3 === 0) { shake = 2; sparks(T.x + between(-8, 8), GROUND - between(8, 24), 3); } });
      bright = .6; shake = 10; suit = false; T.knight = null; T.form = "guts";
      for (let i = 0; i < 16; i++) fly(i % 2 ? "plate" : "smoke", T.x + between(-9, 9), GROUND - between(4, 26), between(-2.6, 2.6), -between(.6, 2.6), 18);
      yield* pose(16, { eyes: "shut" }, planted(16));
      say(pick(["That thing is heavy.", "I need a fish. And a nap.", "Did we win? We won."]), 3.4);
      yield* pose(26, { eyes: "open", l: "hold", r: "hold" }, planted(16));
      T.form = "";
      yield* pose(14, { eyes: "happy" }, planted(16));
      burst("smoke", T.x - 16, 8, 1, 1.4, 12);
      yield* pose(6, { eyes: "happy" });
    }
    // the sword in the ground, without him
    const SWORD = canvas(16, 36); Knight.sword(SWORD.getContext("2d"), 8, 9, Math.PI / 2);
    const planted = x => (g, at, y) => g.drawImage(SWORD, Math.round(at - x) - 8, y - 36);

    /** What he does while the armour is on. The names are those of the ordinary acts where there is one. */
    const DARK = {
      /** Hands on the sword, eyes on the road. */
      * guard() {
        T.dir = -1;
        yield* turn(7, K.guard, i => { if (i === 6) { shake = 4; sparks(T.x - 18, GROUND - 1, 6); } });
        if (Math.random() < .5) say(growl(), 3);
        for (let i = 0; i < 4; i++) { yield* hold(18); T.knight = { ...K.guard, nod: i % 2 }; }
        yield* turn(6, K.rest);
      },
      /** Up and down, and the ground feels every step. */
      * walk() { yield* stride(T.x > W * .33 ? stage()[0] + 6 : stage()[1] - 6, 1.2); yield* hold(20); if (Math.random() < .4) say(growl(), 3); yield* hold(16); },
      /** The sword drags behind him and draws a line of sparks. */
      * drag() {
        const p = { ...K.rest, hand: [-12, -13], blade: -3.55, arm: [11, -10], lean: 2 };
        yield* turn(5, p);
        yield* stride(T.x > W * .33 ? stage()[0] + 10 : stage()[1] - 10, 1, p, () => { const x = T.x - T.dir * 50; if (frame % 2) { fly("ember", x, GROUND - 1, -T.dir * between(0, 1), -between(.4, 1.6), 9); fly("spark", x, GROUND - 1, T.dir * .3, -.9, 5); } });
        yield* hold(10);
        yield* turn(6, K.rest);
      },
      /** Three blows at nobody. The air does not enjoy it. */
      * kata() {
        T.dir = T.x > W * .3 ? -1 : 1;
        yield* swing(K.high, K.cut, { wait: 7, hit: () => { shake = 6; } });
        yield* swing({ ...K.cut, blade: .16 }, { ...K.high, blade: -2.95, jaw: 1 }, { wait: 2, n: 4, after: 5 });
        for (let i = 0; i < 14; i++) { const a = -2.95 + i * .9, p = T.knight = { ...K.cut, blood: 0, blade: a, hand: [8 + 4 * Math.cos(a), -18] }; over = g => sweep(g, a - 2.2, a, p); if (i % 3 === 0) fly("smoke", T.x + between(-9, 9), GROUND - 2, between(-1.6, 1.6), -.3, 9); yield; }
        over = null;
        yield* turn(3, K.down); shake = 14; { const [x] = along(30); sparks(x, GROUND - 1, 14); }
        yield* hold(16);
        yield* turn(8, K.rest);
      },
      * howl(n = 26) {
        const at = T.x, rings = g => { const y = GROUND - 26; for (let k = 0; k < 3; k++) { const r = (frame * 5 + k * 17) % 52 + 14; g.fillStyle = k ? C.q : C.R; for (let i = 0; i < 46; i++) { const a = i / 46 * 2 * Math.PI, y1 = y + Math.sin(a) * r * .6; if (y1 < GROUND) g.fillRect(Math.round(at + Math.cos(a) * r), Math.round(y1), 2, 1); } } };
        yield* turn(3, K.roar);
        for (let i = 0; i < n; i++) { shake = 5; fx = rings; T.knight = { ...K.roar, nod: -(i % 2), jaw: i % 4 < 3 ? 3 : 2 }; if (i % 2) fly("smoke", at + between(-26, 26), GROUND - 1, between(-1.6, 1.6), -.3, 9); yield; }
        fx = null;
      },
      * roar() { T.dir = -1; yield* turn(6, { ...K.ready, drop: 5 }); yield* hold(6); yield* DARK.howl(); yield* turn(7, K.rest); },
      /** Something else lives in this armour. It would like to come out. */
      * beast() {
        if (T.x > router() - 90) yield* stride(router() - 96, 1.4);
        T.dir = -1;
        yield* turn(6, { ...K.guard, nod: 1, eye: .3 });
        let open = 0, seen = 0;
        // it stands behind him, three times his size, with its jaws around his head
        const shadow = g => {
          const x = T.x + 46 + (frame % 8 < 4 ? 1 : 0), y = GROUND - 12 - 2 * Math.round(open);
          g.globalAlpha = seen;
          for (let k = 0; k < 22; k++) { const h = 12 + (k * 11 + frame * 2) % 17 + Math.min(k, 21 - k); g.fillStyle = "#050205"; g.fillRect(Math.round(x - 16 + k * 3 + Math.sin(frame * .3 + k) * 2), GROUND - h, 4, h); }
          Knight.beast(g, x, y, 3, Math.round(open), -1);
          g.globalAlpha = 1;
        };
        fx = shadow;
        for (let i = 0; i < 26; i++) { seen = Math.min(.95, i * .05); if (i === 14) say("...", 1.6); yield; }
        for (let i = 0; i < 10; i++) { open = Math.min(4, i); shake = i > 3 ? 9 : 2; if (i === 4) fly("GRRR", T.x + 66, GROUND - 40, .3, -.2, 16, C.R); yield; }
        for (let i = 0; i < 12; i++) { shake = 5; yield; }
        yield* turn(2, { ...K.guard, eye: 1 }); shake = 12; sparks(T.x - 18, GROUND - 1, 10);
        say(pick(["Down. This is MY fight.", "Not yet.", "Stay on your chain."]), 2.6);
        for (let i = 0; i < 9; i++) { seen = Math.max(0, .95 - i * .11); open = 0; yield; }
        fx = null;
        yield* hold(18);
        yield* turn(6, K.rest);
      },
      /** A fire, a fish and the sword within reach. */
      * camp(hungry = false) {
        T.dir = -1;
        yield* turn(8, { ...K.kneel, eye: .5 });
        const p = { ...K.kneel, two: false, blade: null, hand: [12, -9], arm: [14, -10], eye: .35 };
        let fish = true;
        T.prop = (g, x, y) => {
          planted(-20)(g, x, y);
          const fx0 = Math.round(x) - 28;
          g.fillStyle = C.n; g.fillRect(fx0 - 5, y - 2, 11, 2); g.fillStyle = C.N; g.fillRect(fx0 - 3, y - 3, 7, 1);
          for (let i = -4; i <= 4; i++) { const h = Math.max(1, 9 - Math.abs(i) * 2 + (frame * 3 + i * 5 & 3)); g.fillStyle = C.R; g.fillRect(fx0 + i, y - 2 - h, 1, h); g.fillStyle = C.O; g.fillRect(fx0 + i, y - 2 - Math.floor(h * .7), 1, Math.floor(h * .7)); g.fillStyle = C.E; g.fillRect(fx0 + i, y - 2 - Math.floor(h * .3), 1, Math.floor(h * .3)); }
          if (fish) { line(g, x - 15, y - 9, fx0 + 1, y - 14, C.N); g.drawImage(pic.fish, fx0 - 5, y - 18); }
        };
        yield* turn(4, p);
        say(hungry ? "Meat." : pick(["Quiet. I do not trust quiet.", "They come back. They always come back.", "Sleep. I am on watch."]), 3);
        yield* hold(hungry ? 40 : 60, i => { if (i % 3 === 0) fly("ember", T.x - 28 + between(-3, 3), GROUND - 10, between(-.2, .2), -.9, 14); });
        if (hungry) { fish = false; for (let i = 0; i < 12; i++) { T.knight = { ...p, jaw: i % 4 < 2 ? 2 : 0, arm: [15, -21] }; if (i % 4 === 0) { fly("bone", T.x - 14, GROUND - 22, -.8, -1, 12); fly("CRUNCH", T.x - 42, GROUND - 40, -.1, -.3, 8, C.E); } yield; } yield* hold(10); }
        T.prop = null; T.knight = K.kneel; burst("smoke", T.x - 28, 5, .6, 1, 9);
        yield* turn(8, K.rest);
      },
      * train() {
        yield* stride(Math.max(150, stage()[0] + 58), 2, K.rest);
        T.dir = -1;
        const pack = [0, 1, 2, 3].map(i => ({ x: T.x - 48 - i * 11, i, n: 0, hit: false, dummy: true, lv: 1 }));
        bugs.push(...pack);
        for (const b of pack) burst("smoke", b.x, 2, 1, 1, 8);
        say(pick(["Wood. It will have to do.", "Nobody left to fight. Again.", "The sword gets bored."]), 2.4);
        for (let i = 0; i < 26; i++) { if (waiting().length) { for (const b of pack) b.dead = true; return; } T.knight = { ...K.rest, lift: frame % 18 < 9 ? 0 : 1 }; yield; }
        yield* hunt(pack, true);
      },
      /** For the tests: one fight by its name, against ads that do not count. */
      * show(name) {
        const move = [...HUNT.flat(), apostle, berserk].find(m => m.name === name), pack = [0, 1, 2, 3, 4].map(i => ({ x: T.x - 84 - i * 9, i, n: 1, hit: false }));
        bugs.push(...pack);
        fight = { lv: move === berserk ? 6 : move === apostle ? 5 : HUNT.findIndex(x => x.includes(move)) + 2, hp: 1, pack };
        yield* move(pack);
        fight = null; fought = frame;
      },
      // things that happen on the router
      * hello(n) { T.dir = 1; yield* turn(5, K.rest); say(n.length > 1 ? `${n.length} new devices. Stay behind me.` : `Device ${n[0]}. Stay behind me.`, 3.4); yield* turn(5, K.raise); yield* hold(16); yield* turn(6, K.rest); },
      * bye(n) { T.dir = 1; say(n.length > 1 ? `${n.length} devices left. Alive.` : `Device ${n[0]} left. Alive.`, 3); yield* hold(26); },
      * score(rate) { say(`${rate}. Faster than ever.`, 4); yield* DARK.kata(); },
      * levelup(n) { say(`Level ${n}. The sword feels lighter.`, 4); yield* turn(5, K.raise); for (let i = 0; i < 8; i++) { const [x, y] = along(); fly("spark", x + between(-2, 2), Math.max(3, y), between(-1, 1), -.3, 9); yield* hold(3); } yield* turn(6, K.rest); },
      * back() { say("The line lives.", 4); yield* turn(4, K.raise); yield* DARK.howl(14); yield* turn(6, K.rest); },
      * puzzled() { say("No word from the internet. I do not like it.", 5); T.dir = 1; yield* turn(7, K.guard); for (let i = 0; v?.net.state === "unknown"; i++) { yield* hold(20); if (i % 5 === 4) T.dir = -T.dir; } },
      * repair() {
        say(v.net.state === "no_uplink" ? "Somebody pulled the plug. Bad idea." : "Something cut the line. I will find it.", 5);
        yield* stride(gap() - 22, 2.4, K.rest);
        T.dir = 1;
        yield* turn(6, K.grip);
        for (let n = 0; broken(); n++) {
          yield* hold(24, i => { if (i % 3 === 0) sparks(gap() + between(-3, 3), GROUND - 4, 2); if (i % 8 === 0) shake = 3; });
          if (n % 5 === 3) say(pick(["Hold. HOLD.", "Not like this.", "I have held worse things together."]), 3);
        }
      },
    };
    const growl = () => {
      const q = ["Come.", "Next.", "Bring more.", "Step into my range.", "This sword was made for bigger things.", "I am still standing. Are you?", "No ad gets out of here alive.", "Behind me is a router. You will not touch it."];
      if (v?.dns?.blocked) q.push(`${v.dns.blocked.toLocaleString("en")} of them. I remember none.`);
      return pick(q);
    };
    let hours = []; // what he does next
    function brood() {
      if (!hours.length) { const rest = ["walk", "kata", "drag", "roar", "camp"].sort(() => Math.random() - .5); hours = ["guard", ...rest.slice(0, 2), "beast", ...rest.slice(2, 4), "guard", ...rest.slice(4)]; }
      return play(hours.shift());
    }

    /** Level 6, only in a real flood of ads: a hundred of them, and one of him. */
    function* berserk(pack) {
      const own = suit;
      if (own) yield* closer(pack); else yield* far();
      T.doom = true;
      const home = Math.max(T.x, stage()[0] + 58), left = SERVER + 40;
      const horde = Array.from({ length: 40 }, (_, i) => ({ x: SERVER + 24 + (i * 37 % 40) / 40 * Math.max(20, home - SERVER - 74), y: [0, 5, 0, 9, 3, 14][i % 6], at: i * .6, i, dead: false }));
      let since = 0;
      sky = g => { for (const h of horde) if (!h.dead && since > h.at) g.drawImage(DEMON[(frame + h.i * 2) % 6 < 3 ? 0 : 1], Math.round(h.x) - 5, GROUND - 8 - h.y - ((frame + h.i) % 9 < 2 ? 1 : 0)); };
      if (own) T.knight = K.ready; else T.pose = { view: "side", l: "mid", feet: "a", eyes: "open" };
      say(own ? "A hundred. Good." : "That is not a wave. That is a FLOOD.", 2.6);
      for (; since < 28; since++) { if (since % 5 === 0) shake = 3; yield; }
      if (!own) { yield* knocked(pack); fx = null; dark = 0; yield* don("BERSERK."); T.doom = true; }
      for (const b of pack) b.hit = true;
      const kill = (from, to, group) => { let n = 0; for (const h of horde) if (!h.dead && h.i % 5 <= group && h.x >= Math.min(from, to) - 26 && h.x <= Math.max(from, to) + 26) { h.dead = true; n++; fly(h.i % 2 ? "top" : "low", h.x, GROUND - 5 - h.y, between(-2.2, 2.2), -between(.8, 2.8), 14); if (n < 9) fly("gore", h.x, GROUND - 5 - h.y, between(-2, 2), -between(.6, 2.4), 12); } };
      // through them, and back, and again
      for (let k = 0; k < 4; k++) {
        const a = T.x, b = k % 2 ? home : left;
        T.dir = b < a ? -1 : 1;
        yield* turn(2, { ...K.ready, drop: 6, lean: 7 });
        for (let i = 1; i <= 5; i++) {
          T.x = a + (b - a) * i / 5; T.y = Math.round(Math.sin(i / 5 * Math.PI) * (2 + k * 3));
          const p = T.knight = { ...blend(K.high, K.cut, Math.min(1, i / 3)), wind: 1, jaw: 3, feet: i % 2 ? K.cut.feet : K.ready.feet };
          over = g => sweep(g, K.high.blade, p.blade, p);
          kill(a, T.x, k);
          yield;
        }
        T.y = 0; hurt(.15, 66000 + Math.floor(Math.random() * 6000)); shake = 11; if (k % 2) stark = 1;
        yield* hold(2); over = null;
      }
      T.dir = -1;
      // the last one comes from above
      yield* turn(3, { ...K.high, drop: 6 });
      const x1 = Math.max(left + 14, Math.min(home, lead(pack) + 26)), x2 = T.x;
      for (let i = 1; i <= 7; i++) { T.y = Math.round(72 * Math.sin(i / 7 * Math.PI / 2)); T.x = x2 + (x1 - x2) * i / 7; T.knight = K.leap; yield; }
      for (let i = 0; i < 7; i++) { dark = i * .06; yield; }
      for (const y of [38, 12]) { T.y = y; T.knight = K.dive; yield; }
      T.y = 0; T.knight = K.down; dark = 0; bright = .5; stark = 4; shake = 28; kill(0, W, 9); hurt(1, 666666); fell(pack, false);
      for (let i = 0; i < 12; i++) { over = g => { for (let k = 0; k < 4; k++) { const r = i * 16 - k * 9; if (r > 0) for (const q of [-1, 1]) { g.fillStyle = [C.W, "#ff8d86", C.R, C.q][k]; g.fillRect(Math.round(x1 - 24 + q * r), GROUND - 24 + i, 3, 25 - i); } } }; if (i < 7) for (const q of [-1, 1]) fly(i % 2 ? "smoke" : "ember", x1 - 24 + q * i * 14, GROUND - 3, q * .7, -between(.6, 2), 14); yield; }
      over = null; sky = null;
      yield* hold(10);
      yield* turn(7, { ...K.guard, blood: 1 });
      say(pick(["Too big to be called an ad blocker.", "The flood is over.", "Still standing."]), 3.2);
      yield* hold(32);
      T.doom = false;
      if (own) { yield* turn(6, K.rest); return; }
      yield* turn(6, K.kneel);
      bright = .5; T.form = "guts"; T.knight = null; for (let i = 0; i < 14; i++) fly(i % 2 ? "plate" : "smoke", T.x + between(-9, 9), GROUND - between(4, 26), between(-2.6, 2.6), -between(.6, 2.6), 16);
      yield* pose(24, { eyes: "shut" }, planted(16));
      T.form = "";
    }
    /** Level 5: the boss. The snow gun only tickles it, so Tux goes over 9000. */
    function* ultimate(pack) {
      yield* far();
      const x = () => lead(pack) - 5, gold = g => aura(g, ...glow, power);
      let glow = [C.Y, C.O];
      let power = .3, berg = null, r = 0, on = false;
      const held = (g, tx, y) => g.drawImage(pic.gun, tx - 20 + frame % 2, y - 10);
      T.pose = AIM; T.prop = held;
      for (let i = 0; i < 8; i++) { balls.push({ x0: T.x - 21, n: 0, t: Math.max(2, Math.round((T.x - 21 - x()) / 8)), b: pack[0], land: () => { hurt(.002, i % 3 ? 0 : 1); burst("snow", x() + 8, 1, 1.2, 1.4, 7); } }); yield; yield; }
      say("Uh-oh.", 1.4);
      yield* pose(12, AIM, held);
      yield* knocked(pack);
      // golden
      T.fall = false; fx = gold;
      for (let i = 0; i < 40; i++) {
        T.form = i > 22 || (i > 6 && i % 8 < 4) ? "gold" : ""; power = .3 + Math.min(.9, i / 34); T.y = Math.round(Math.max(0, i - 24) * .7);
        T.pose = { l: "out", r: "out", eyes: i < 23 ? "shut" : "open", feet: T.y ? "tuck" : "stand" };
        if (i === 23) { bright = .55; shake = 12; burst("star", T.x, 14, 2.6, 2.6, 16); say("It's over 9000!", 2.6); }
        if (i % 2) fly("ice", T.x + between(-24, 24), GROUND, 0, -1.5, 14);
        yield;
      }
      for (const b of pack) b.hit = true;
      T.pose = { l: "up", r: "up", eyes: "open", feet: "tuck" };
      for (let k = 0; k < 3; k++) {
        fx = g => { gold(g); zig(g, x() + between(-14, 14), 0, x(), GROUND - 12, 6, 1); };
        hurt(.15, 9001 + Math.floor(Math.random() * 990)); shake = 5; burst("bolt", x(), 3, 1.8, 2, 12);
        for (let i = 0; i < 5; i++) yield;
        fx = gold; for (let i = 0; i < 4; i++) yield;
      }
      // it strikes back, but now nothing hits any more
      const spot = T.x, shot = lead(pack) + 8;
      T.form = "instinct"; glow = [C.W, C.B]; bright = .55; shake = 8; power = .9;
      say("Ultra instinct.", 2.6);
      T.pose = { l: "down", r: "down", eyes: "open", feet: "tuck" };
      for (let i = 0; i < 12; i++) { fx = gold; if (i % 2) fly("snow", T.x + between(-20, 20), GROUND, 0, -1.4, 12); yield; }
      for (const side of [12, -10, 13, 0]) {
        const was = T.x;
        for (let i = 1; i <= 6; i++) {
          T.x = was + (spot + side - was) * Math.min(1, i / 2); T.pose = { view: "side", l: side > 0 ? "back" : "mid", feet: i < 3 ? "b" : "a", eyes: "open" };
          fx = g => {
            gold(g);
            const p = tux({ ...T.pose, form: "instinct" }), y = GROUND - T.y - 9, at = shot + (spot + 70 - shot) * i / 6;
            for (const [k, a] of [[.35, .5], [.7, .25]]) { g.save(); g.globalAlpha = i < 5 ? a : 0; g.translate(Math.round(T.x + (was - T.x) * k), GROUND + 1 - T.y); g.scale(-1, 1); g.drawImage(p, -14, -23); g.restore(); }
            disc(g, at, y, 3, C.R); disc(g, at, y, 1, C.Y);
          };
          yield;
        }
      }
      T.x = spot; fx = gold;
      // back on the ground for the beam
      say("Ka... me... ha... me... BRRR!", 3.4);
      T.dir = -1; T.pose = AIM;
      fx = g => {
        gold(g);
        const at = T.x - 14, y = GROUND - T.y - 8, end = SERVER + 20;
        if (on) { const h = 5 + frame % 2; for (const [c, k] of [[C.b, h + 1], [C.B, h], [C.W, 2]]) { g.fillStyle = c; g.fillRect(end, y - k, at - end, 2 * k + 1); } disc(g, end, y, h + 4, C.B); disc(g, end, y, h + 1, C.W); }
        if (r) { disc(g, at, y, Math.round(r) + 1, C.B); disc(g, at, y, Math.round(r), C.W); }
      };
      for (let i = 0; i < 28; i++) { T.y = Math.max(0, T.y - 1); r = i / 5; const a = between(0, 6.28); fly("ice", T.x - 14 + Math.cos(a) * 14, GROUND - T.y - 8 + Math.sin(a) * 9, -Math.cos(a) * 1.6, -Math.sin(a), 8); yield; }
      on = true; shake = 18;
      for (let i = 0; i < 18; i++) { if (i % 6 === 0) hurt(.12, 20000 + Math.floor(Math.random() * 990)); burst("ice", lead(pack), 1, 1.5, 1.5, 9); yield; }
      on = false; r = 0;
      // and the last word
      say("sudo rm -rf /ads", 2.6);
      T.pose = { l: "up", r: "up", eyes: "open" };
      for (let i = 0; i < 16; i++) yield;
      over = g => { if (berg != null) g.drawImage(pic.berg, Math.round(x() - 13), Math.round(berg - 20)); };
      for (let i = 0; i <= 8; i++) { berg = -6 + (GROUND + 8) * (i / 8) ** 2; yield; }
      bright = .5; shake = 14; hurt(1, 99999); finish(pack); burst("snow", x(), 30, 3, 2.6, 20);
      for (let i = 0; i < 16; i++) { dark = Math.max(0, .7 - i * .06); yield; }
      burst("ice", x(), 14, 1.6, 1.8, 14); burst("snow", x(), 12, 2, 1.6, 14); over = null;
      for (let i = 0; i < 8; i++) { power = 1 - i / 8; yield; }
      fx = null; dark = 0; T.form = "";
      say(pick(["GG.", "Game over, ads.", "Achievement unlocked."]), 3);
      yield* pose(16, { l: "up", r: "up", eyes: "happy" });
    }

    function* repair() {
      say(v.net.state === "no_uplink" ? "Who pulled the plug?!" : "No internet! I'm on it.", 6);
      yield* go(gap() - 14, 3);
      T.dir = 1;
      for (let n = 0; broken(); n++) {
        for (let i = 0; i < 10; i++) {
          if (i % 3 === 0) fly("star", gap() + between(-3, 3), GROUND - 4, between(-.4, .4), -.6, 8);
          yield* pose(3, { view: "side", l: i % 2 ? "fore" : "mid", feet: "a" });
        }
        if (n % 4 === 2) { say(pick(["Have you tried turning it off and on?", "Still no internet...", "It's always DNS. Is it DNS?"])); }
        for (let i = 0; i < 6; i++) yield* pose(3, { l: i % 2 ? "up" : "out", r: i % 2 ? "out" : "up", eyes: "dizzy" });
      }
    }

    function quip() {
      const n = v?.devices?.length ?? 0, q = ["Hello, OSSC!", "Free as in freedom.", "Wave back, I can wait.", "Did you star the repo?"];
      if (n) q.push(`${n} device${n > 1 ? "s" : ""} online.`, `${n} device${n > 1 ? "s" : ""}, one router, no drama.`);
      if (v?.net.ping_ms) q.push(`${Math.round(v.net.ping_ms)} ms to the internet and back.`);
      if (v?.dns?.blocking && v.dns.blocked) q.push(`${v.dns.blocked.toLocaleString("en")} ads zapped. I counted.`);
      if (v?.temp.c && !v.temp.hot) q.push(`${v.temp.c.toFixed(0)} °C in here. Nice.`);
      if (v?.uptime_s > 86400) q.push(`${Math.floor(v.uptime_s / 86400)} days without a reboot!`);
      if (mbit() > 20) q.push(`${Math.round(mbit())} Mbit/s? Someone is busy.`);
      if (n && mbit() < .1) q.push("So quiet... is everybody asleep?");
      return pick(q);
    }

    const play = (name, x) => { doing = name; return (suit && DARK[name] ? DARK : GAGS)[name](x); };

    /** What comes next: trouble first, then news, then whatever Tux feels like. */
    function next() {
      calm();
      if (coming) return GAGS.arrive();
      if (armed() !== suit) return armour(armed());
      const mine = suit ? { ...EVENTS, ...DARK } : EVENTS;
      if (broken()) return suit ? DARK.repair() : repair();
      if (v?.net.state === "unknown") return mine.puzzled();
      if (todo.length) { const [name, x] = todo.shift(); return mine[name](x); }
      if (!shot && waiting().length) { shot = true; return EVENTS.zap(); }
      shot = false;
      if (online() && frame - fought > 75 * FPS) return play("train");
      if (suit) return brood();
      if (v?.temp.hot && Math.random() < .4) return GAGS.cool();
      if (mbit() > 40 && Math.random() < .35) return GAGS.surf();
      if (doing !== "sleep" && (mbit() < .2 || new Date().getHours() < 6) && Math.random() < .2) return play("sleep");
      // like a pack of cards: every act has its turn, and the guitar comes first and then every few acts
      if (!deck.length) {
        const rest = ["walk", "wave", "dance", "code", "fish", "juggle", "moonwalk", "hop", "spin", "trip"].sort(() => Math.random() - .5);
        deck.push("rock", ...rest.slice(0, 3), "rock", ...rest.slice(3, 6), "rock", ...rest.slice(6));
      }
      return play(deck.shift());
    }

    // ---------------------------------------------------------------- drawing

    const night = () => { const h = new Date().getHours(); return h < 6 || h >= 18; };

    /** The same town under a black sun. Only while Berserk mode is on. */
    let under = canvas(1, 1);
    const sunX = () => Math.round(W * .45);
    function eclipse() {
      under = canvas(W, H);
      const g = under.getContext("2d"), bands = ["#0f0309", "#18050a", "#25070c", "#340a10", "#470d13", "#5c1218", "#73181c"], ends = [0, 8, 16, 24, 32, 39, 46, GROUND];
      bands.forEach((c, i) => { g.fillStyle = c; g.fillRect(0, ends[i], W, H); if (i) for (let y = 0; y < 3; y++) for (let x = (y + i) % 2; x < W; x += 2 + (2 - y) * 2) g.fillRect(x, ends[i] - 1 - y, 1, 1); });
      let r = 11;
      const rnd = n => (r = r * 16807 % 2147483647) % n;
      // what is left of the town: broken roofs, and here and there a fire
      for (const [c, high] of [["#2a0a10", 26], ["#12050a", 15]]) for (let x = -6; x < W;) {
        const w = 12 + rnd(16), h = 6 + rnd(high);
        g.fillStyle = c;
        for (let i = 0, cut = rnd(5); i < w; i++) { if (i % 3 === 0) cut = Math.max(0, cut + rnd(5) - 2); g.fillRect(x + i, GROUND - h + cut, 1, h - cut); }
        g.fillStyle = "#c2411d"; for (let i = 0; i < 4; i++) if (!rnd(3)) g.fillRect(x + 3 + rnd(Math.max(1, w - 6)), GROUND - 3 - rnd(Math.max(1, h - 5)), 1, 2);
        x += w + rnd(9);
      }
      const cx = Math.round(W * .32);
      sign(g, "OSSC", cx - 7, GROUND - 35, "#d0392f");
      g.fillStyle = BG; g.fillRect(0, GROUND, W, H); g.fillStyle = "#5c1218"; g.fillRect(0, GROUND, W, 1);
    }
    /** What moves in that sky: the ring of the sun, clouds and embers. */
    function burning(g) {
      const x = sunX(), y = 20, beat = Math.floor(frame / 4) % 3;
      for (let i = 0; i < 24; i++) { const a = i / 24 * 2 * Math.PI, r = 17 + (i * 5 + beat * 3) % 7; line(g, x + Math.cos(a) * 14, y + Math.sin(a) * 14, x + Math.cos(a) * r, y + Math.sin(a) * r, i % 2 ? "#8f2524" : C.R); }
      disc(g, x, y, 15, "#a82a26"); disc(g, x, y, 14, C.O); disc(g, x, y, 13, C.E); disc(g, x, y, 12, "#050106");
      g.fillStyle = "rgba(10,2,6,.55)"; for (let i = 0; i < 9; i++) g.fillRect(Math.round((i * 97 + frame * (.35 + i % 3 * .2)) % (W + 90)) - 90, 4 + i * 13 % 34, 40 + i % 4 * 14, 1 + i % 3);
      for (let i = 0; i < 34; i++) { const up = (frame * (.35 + i % 5 * .16) + i * 37) % GROUND; g.fillStyle = up < 18 ? C.O : up < 34 ? C.R : C.q; g.fillRect(Math.round((i * 53 + frame * (i % 3 - 1) * .25 + Math.sin(frame * .1 + i) * 3 + W) % W), Math.round(GROUND - up), 1, 1); }
    }

    /** A quiet town at the back and the ground line: drawn once, kept until the size or the time of day changes. */
    function backdrop() {
      const key = night() + "," + W;
      if (key === backKey) return;
      backKey = key;
      eclipse();
      back = canvas(W, H);
      const g = back.getContext("2d");
      g.fillStyle = BG; g.fillRect(0, 0, W, H);
      // the same "random" town every time
      let r = 5;
      const rnd = n => (r = r * 16807 % 2147483647) % n;
      const lit = night() ? "#5d5030" : "#1f2635";
      for (let x = -4; x < W;) {
        const w = 14 + rnd(14), h = 8 + rnd(15);
        g.fillStyle = TOWN; g.fillRect(x, GROUND - h, w, h);
        g.fillStyle = lit;
        for (let wy = GROUND - h + 3; wy < GROUND - 9; wy += 4) for (let wx = x + 3; wx < x + w - 3; wx += 4) if (rnd(9) < 2) g.fillRect(wx, wy, 1, 1);
        x += w + 3 + rnd(12);
      }
      // the club's own roof sign
      const cx = Math.round(W * .32);
      g.fillStyle = TOWN; g.fillRect(cx - 15, GROUND - 27, 31, 27);
      g.fillRect(cx - 7, GROUND - 29, 1, 2); g.fillRect(cx + 7, GROUND - 29, 1, 2);
      sign(g, "OSSC", cx - 7, GROUND - 35, C.O);
      g.fillStyle = lit;
      for (let y = GROUND - 23; y < GROUND - 9; y += 5) for (let x = cx - 11; x < cx + 12; x += 5) g.fillRect(x, y, 2, 2);
      g.fillStyle = LINE; g.fillRect(0, GROUND, W, 1);
      if (night()) { g.fillStyle = "#4a5266"; for (let i = 0; i < W / 22; i++) g.fillRect((i * 73 + 11) % W, (i * 29) % 17 + 3, 1, 1); }
      const mx = Math.round(W * .88);
      g.fillStyle = night() ? "#cfd6e4" : C.Y;
      for (let y = -4; y <= 4; y++) { const w = Math.round(Math.sqrt(19 - y * y)); g.fillRect(mx - w, 13 + y, 2 * w + 1, 1); }
      if (night()) { g.fillStyle = BG; for (let y = -4; y <= 4; y++) { const w = Math.round(Math.sqrt(19 - y * y)); g.fillRect(mx - w + 3, 12 + y, 2 * w + 1, 1); } }
    }

    const half = canvas(1, 1);
    /** The world cut in two along a line, with nothing in between. Tux comes later and stays whole. */
    function tear(g) {
      const { x: x0, y: y0, m, d } = rift;
      half.width = W; half.height = H;
      half.getContext("2d").drawImage(box, 0, 0);
      g.save();
      g.setTransform(1, 0, 0, 1, 0, 0);
      for (let x = 0; x < W; x++) {
        const y = Math.min(H - 1, Math.max(1, Math.round(y0 + (x - x0) * m)));
        if (d) {
          g.fillStyle = "#05030a"; g.fillRect(x, 0, 1, H);
          if (y > d) g.drawImage(half, x, d, 1, y - d, x, 0, 1, y - d);
          if (y + d < H) g.drawImage(half, x, y, 1, H - y - d, x, y + d, 1, H - y - d);
          g.fillStyle = C.M; g.fillRect(x, y - d, 1, 1); g.fillRect(x, y + d - 1, 1, 1);
          if ((x * 7 + frame) % 23 === 0) g.fillRect(x, y - d + (x * 5 + frame) % (2 * d), 1, 1);
        } else { g.fillStyle = C.M; g.fillRect(x, y - 1, 1, 3); g.fillStyle = C.W; g.fillRect(x, y, 1, 1); }
      }
      g.restore();
    }

    function draw() {
      const g = view, R = router();
      g.imageSmoothingEnabled = false;
      g.drawImage(back, 0, 0);
      if (gloom > 0) { g.globalAlpha = gloom; g.drawImage(under, 0, 0); g.globalAlpha = 1; if (gloom > .5) burning(g); }
      if (sky) sky(g);
      if (shake) g.setTransform(1, 0, 0, 1, frame % 2 ? 1 : -1, shake > 6 && frame % 4 < 2 ? 1 : 0);

      // the server, with its lights
      g.drawImage(pic.server, SERVER - 1, GROUND - 29);
      for (let i = 0; i < 5; i++) for (let k = 0; k < 3; k++) {
        const on = !lost && (i * 3 + k + Math.floor(frame / (3 + k))) % 4;
        g.fillStyle = on ? (k === 2 ? C.O : C.L) : "#232b3b";
        g.fillRect(SERVER + 8 + k * 2, GROUND - 25 + i * 5, 1, 1);
      }
      // two lanes between the server and the router: download on top, upload below
      const a = SERVER + 16, b = R, cy = GROUND - 4, cut = broken();
      const cable = (from, to) => { g.fillStyle = LINE; g.fillRect(from, cy - 2, to - from, 1); g.fillRect(from, cy + 2, to - from, 1); };
      if (cut) {
        const m = gap();
        cable(a, m - 9); cable(m + 11, b);
        g.drawImage(pic.socket, m - 10, cy - 4); g.drawImage(pic.plug, m + 3, cy - 4);
        if (frame % 6 < 3) { g.fillStyle = C.Y; g.fillRect(m - 2, cy - 5, 1, 3); g.fillRect(m, cy - 3, 1, 3); g.fillRect(m - 1, cy - 3, 1, 1); g.fillRect(m + 2, cy + 1, 1, 2); }
        // a warning sign on a post
        const sx = m + 18, sy = cy - 21;
        g.fillStyle = C.s; g.fillRect(sx, sy + 10, 1, 13);
        g.fillStyle = frame % 12 < 8 ? C.R : "#8f2524"; g.fillRect(sx - 5, sy, 11, 11);
        g.fillStyle = C.W; for (let i = 0; i < 7; i++) { g.fillRect(sx - 3 + i, sy + 2 + i, 1, 1); g.fillRect(sx + 3 - i, sy + 2 + i, 1, 1); }
      } else cable(a, b);
      g.fillStyle = C.B; for (const p of down) g.fillRect(p.x, cy - 3, 3, 3);
      g.fillStyle = C.U; for (const p of up) g.fillRect(p.x, cy + 1, 3, 3);

      // the router: the little Tux on its LED matrix, and Wi-Fi from the aerial
      g.drawImage(pic.board, R - 1, GROUND - 20);
      if (!lost) g.drawImage(pic.led, R + 4 + (Math.floor(frame / 10) % 6 === 5 ? 1 : 0), GROUND - 13);
      if (v?.wifi?.length && !lost) for (let i = 1; i <= 3; i++) if (Math.floor(frame / 4) % 4 >= i) {
        g.fillStyle = C.S;
        for (let k = -.85; k <= .86; k += .85 / (i * 3)) g.fillRect(Math.round(R + 22 + Math.sin(k) * i * 4), Math.round(GROUND - 18 - Math.cos(k) * i * 4), 1, 1);
      }

      // the devices: a screen is lit while its device is busy; guests are yellow
      const list = v?.devices ?? [], n = Math.min(list.length, list.length > room() ? room() - 1 : room());
      for (let i = 0; i < n; i++) {
        const d = list[i], busy = !lost && !cut && (d.down ?? 0) + (d.up ?? 0) > 1e5, x = phoneX(i), y = GROUND - 7, c = d.net === "guest" ? C.Y : C.B;
        g.drawImage(pic.phone, x - 1, GROUND - 11);
        if (busy) { g.fillStyle = c; g.fillRect(x + 1, y - 2, 6, 8); }
        g.fillStyle = busy ? C.K : c;
        g.fillRect(x + 2, y, 1, 1 + busy); g.fillRect(x + 5, y, 1, 1 + busy);
        if (cut) { g.fillRect(x + 3, y + 3, 2, 1); g.fillRect(x + 2, y + 4, 1, 1); g.fillRect(x + 5, y + 4, 1, 1); }
        else g.fillRect(x + 2, y + 3, 4, 1);
        const s = String(d.n);
        sign(g, s, x + 4 - wide(s) / 2, GROUND + 4, LABEL);
      }
      if (list.length > n) { const s = "+" + (list.length - n); sign(g, s, phoneX(n), GROUND - 6, LABEL); }
      sign(g, "SERVER", SERVER - 3, GROUND + 4, LABEL);
      sign(g, "ROUTER", R + 2, GROUND + 4, LABEL);

      if (dark) { g.fillStyle = `rgba(5,6,12,${dark})`; g.fillRect(0, 0, W, H); }
      if (fx) fx(g);
      const wild = suit ? 0 : levelOf(plan(bigness(ads(waiting()))));
      for (const pack of [waiting(), bugs.filter(b => b.dummy && !b.hit), fight?.pack.filter(b => b.hit && !b.dead) ?? []]) {
        if (fight?.own && fight.pack.includes(pack[0])) continue; // drawn by its own fight
        const lv = pack[0]?.dummy ? pack[0].lv : pack.length && fight?.pack.includes(pack[0]) ? fight.lv : wild;
        // a level 5 wave has grown together into one boss
        if (flat && fight?.pack.includes(pack[0])) for (const b of pack) {
          const x = Math.round(b.x) - 6;
          g.fillStyle = C.K; g.fillRect(x - 6, GROUND - 4, 12, 5); g.fillStyle = b.dummy ? C.N : C.L; g.fillRect(x - 5, GROUND - 3, 10, 3);
          g.fillStyle = C.K; for (const k of [-3, 2]) g.fillRect(x + k, GROUND - 2, 1, 1);
        }
        else if (lv === 5 && !suit) { const x = Math.round(lead(pack)); if (x > SERVER + 24) g.drawImage(pack[0].dummy ? DUMMY_BOSS : pic.boss, x - 15, GROUND - 16 - (frame % 8 < 4 ? 1 : 0)); }
        else if (pack[0]?.dummy) for (const b of pack) g.drawImage(DUMMY, Math.round(b.x) - 5, GROUND - 10);
        else for (const b of pack) if (b.x > SERVER + 20) g.drawImage((big() ? DEMON : BUGS[lv - 1] ?? BUGS[0])[frame % 6 < 3 ? 0 : 1], Math.round(b.x) - 5, GROUND - 8);
      }
      if (fight && fight.hp > 0) {
        const x = Math.round(lead(fight.pack)) - 16, y = GROUND - (fight.own ?? (fight.lv === 5 ? 21 : 13));
        g.fillStyle = C.s; g.fillRect(x, y, 24, 3); g.fillStyle = C.K; g.fillRect(x + 1, y + 1, 22, 1);
        g.fillStyle = fight.hp > .5 ? C.L : fight.hp > .25 ? C.Y : C.R; g.fillRect(x + 1, y + 1, Math.ceil(22 * fight.hp), 1);
        sign(g, fight.training ? "TRAINING" : fight.lv === 6 ? "FLOOD" : "LV" + fight.lv, x, y - 7, fight.training ? C.O : fight.lv > 3 ? C.R : LABEL);
      }
      if (rift) tear(g);
      for (const b of balls) { const k = Math.min(1, b.n / b.t), c = b.big ? pic.giant : pic.pellet; g.drawImage(c, Math.round(b.x0 + (b.b.x - b.x0) * k - c.width / 2), Math.round(GROUND - 6 + 2 * k - (b.big ? 14 * k * (1 - k) : 0) - c.height / 2)); }

      // Tux
      const x = Math.round(T.x), y = GROUND + 1 - T.y, heavy = big();
      if (heavy && !T.hide) {
        const p = { ...(T.knight ?? K.rest), dir: T.dir, t: frame, floor: T.y }, eye = Knight.draw(g, x, y, p);
        // the eye leaves a line of light behind it
        trail.push(eye); if (trail.length > 6) trail.shift();
        for (let i = 1; i < trail.length; i++) if (Math.abs(trail[i][0] - trail[i - 1][0]) < 60) { line(g, ...trail[i - 1], ...trail[i], i > 3 ? C.R : C.q); if (i > 4) line(g, trail[i - 1][0], trail[i - 1][1] + 1, trail[i][0], trail[i][1] + 1, C.R); }
        if (T.prop) T.prop(g, x, y);
      } else trail.length = 0;
      if (!heavy && !T.hide) {
      const p = tux(T.form ? { ...T.pose, form: T.form } : T.pose);
      g.save();
      g.translate(x, y);
      g.scale(T.sx, T.sy);
      if (T.fall) { g.translate(0, -8); g.rotate(Math.PI / 2 * T.dir); g.drawImage(p, -14, -13); }
      else { if (T.pose.view === "side" && T.dir < 0) g.scale(-1, 1); g.drawImage(p, -14, -23); }
      g.restore();
      if (T.prop) T.prop(g, x, y);
      }
      if (over) over(g);
      if (v?.temp.hot && !lost && !T.hide && !heavy && frame % 12 < 8) { g.fillStyle = C.B; g.fillRect(x + 8, y - 19 + frame % 12, 1, 2); g.fillRect(x - 9, y - 16 + frame % 12, 1, 2); }

      for (const b of bits) if (pic[b.what]) g.drawImage(pic[b.what], Math.round(b.x) - 4, Math.round(b.y) - 4); else {
        for (const [i, k] of [[-1, 0], [1, 0], [0, -1], [0, 1]]) sign(g, b.what, Math.round(b.x) + i, Math.round(b.y) + k, C.K);
        sign(g, b.what, b.x, b.y, b.colour);
      }
      if (stark > 0) {
        // one blow, black on white
        g.fillStyle = "#f3e9df"; g.fillRect(0, 0, W, GROUND);
        g.fillStyle = "#14060a"; for (let i = 0; i < 26; i++) { const a = i / 26 * 2 * Math.PI + frame, c = Math.cos(a), q = Math.sin(a) * .6; line(g, x + c * (52 + i % 3 * 9), GROUND - 20 + q * 52, x + c * 260, GROUND - 20 + q * 260, "#14060a"); }
        g.fillStyle = BG; g.fillRect(0, GROUND, W, H);
        for (const b of fight?.pack ?? []) if (!b.dead && !fight.own) g.drawImage(SHADE, Math.round(b.x) - 5, GROUND - 8);
        if (heavy && !T.hide) Knight.draw(g, x, y, { ...(T.knight ?? K.rest), dir: T.dir, t: frame, floor: T.y, ink: "#14060a" });
        if (over) over(g);
      }
      // Tux's level and the way to the next one
      const [own, part] = xp() ?? [];
      if (own && !lost) { sign(g, "TUX LV" + own, 6, 7, heavy ? "#d9b3b0" : LABEL); g.fillStyle = LINE; g.fillRect(6, 14, 31, 2); g.fillStyle = C.Y; g.fillRect(6, 14, Math.round(31 * part), 2); }
      if (bright > 0) { g.fillStyle = `rgba(255,250,225,${bright})`; g.fillRect(0, 0, W, H); }
      g.setTransform(1, 0, 0, 1, 0, 0);
    }

    // ---------------------------------------------------------------- one frame

    const age = list => { for (let i = list.length - 1; i >= 0; i--) if (list[i].gone) list.splice(i, 1); };
    /** Packets a frame for a speed: a few at 100 kbit/s, a stream at 100 Mbit/s. */
    const density = bps => bps > 1e4 ? Math.min(.5, .04 + Math.log10(1 + bps / 1e5) * .16) : 0;
    let nextDown = 0, nextUp = 0;

    function step() {
      frame++;
      const a = SERVER + 16, b = router();
      if (online()) {
        // evenly spaced: the faster, the closer together
        if ((nextDown += density(v.down)) >= 1) { nextDown--; down.push({ x: a }); }
        if ((nextUp += density(v.up)) >= 1) { nextUp--; up.push({ x: b - 4 }); }
      }
      for (const p of down) { p.x += 4; p.gone = p.x > b - 4; }
      for (const p of up) { p.x -= 4; p.gone = p.x < a; }
      for (const u of bugs) {
        if (!u.hit && !u.dummy && !fight?.training) u.x += Math.min(Math.max(Math.max(SERVER + 21, T.x - (suit ? 50 + u.i * 9 : 42 + u.i * 11)) - u.x, -1.6), suit ? 1.9 : .8); // they keep their distance
        u.gone = u.dead;
      }
      for (const s of balls) if (++s.n >= s.t) { s.gone = true; s.land(); }
      if (shake) shake--;
      if (stark) stark--;
      gloom = big() || T.doom ? Math.min(1, gloom + .04) : Math.max(0, gloom - .05);
      bright = Math.max(0, bright - .14);
      for (const q of bits) { q.x += q.dx; q.y += q.dy; if (q.what !== "Z" && q.what !== "note" && pic[q.what] && q.what !== "heart") q.dy += .08; q.gone = --q.life < 0; }
      [down, up, bugs, balls, bits].forEach(age);
      if (broken()) { down.length = up.length = 0; }
      if (words && --words === 0) sayBox.hidden = true;
      act ??= next();
      if (act.next().done) act = next();
    }
    function tick() {
      if (paused || document.hidden) return;
      backdrop();
      if (!lost) step();
      draw();
      place();
    }

    function size() {
      const w = box.parentElement.clientWidth, h = box.parentElement.clientHeight;
      const s = Math.max(2, Math.round(h / H));
      if (!w || !h || (s === scale && Math.ceil(w / s) === W && box.width === W)) return;
      scale = s;
      W = Math.ceil(w / scale);
      box.width = W; box.height = H;
      box.style.width = W * scale + "px"; box.style.height = H * scale + "px";
      T.x = Math.min(Math.max(T.x, stage()[0]), stage()[1]);
      drop();
      backdrop(); draw();
    }
    new ResizeObserver(size).observe(box.parentElement);
    size();
    box.addEventListener("click", () => { if (paused || lost || broken()) return; calm(); coming = false; act = suit ? play(pick(["kata", "roar", "beast"].filter(n => n !== doing))) : play(doing === "rock" ? pick(["dance", "spin", "hop", "wave"]) : "rock"); });

    return {
      /** The numbers of /api/live, once a second. */
      data(live) {
        const was = v;
        v = live;
        const now = live.devices && new Map(live.devices.map(d => [d.n, d]));
        if (now && seen) {
          const come = [...now.keys()].filter(n => !seen.has(n)), left = [...seen.keys()].filter(n => !now.has(n));
          if (come.length) todo.push(["hello", come]);
          if (left.length) todo.push(["bye", left]);
        }
        seen = now;
        const b = live.dns?.blocking ? live.dns.blocked : null;
        if (!document.hidden) { flow.push(0); if (flow.length > 60) flow.shift(); }
        if (b != null && blocked != null && b > blocked && !lost) {
          // up to three bugs at a time (seven in Berserk mode); more ads make them stronger
          let n = b - blocked;
          if (!document.hidden) flow[flow.length - 1] = n;
          for (let i = waiting().length, most = suit ? 7 : 3; i < most && n > 0; i++, n--) bugs.push({ x: SERVER + 20 - i * 12, i, n: 1, hit: false });
          for (let i = 0, all = waiting(); n > 0 && all.length; n--) all[i++ % all.length].n++;
        }
        if (!document.hidden) usual += (flow.reduce((x, y) => x + y, 0) - usual) / 1800;
        const own = xp()?.[0] ?? 0;
        if (rank && own > rank) todo.push(["levelup", own]);
        rank = own;
        if (was?.dns && live.dns && !was.dns.berserk_until !== !live.dns.berserk_until) if (!fight) drop(); // next() sees to it
        blocked = b;
        if (was && live.net.state === "unknown" && was.net.state !== "unknown") drop();
        if (was && broken() && !["offline", "no_uplink"].includes(was.net.state)) { drop(); todo.length = 0; }
        if (was && online() && !reached(was)) { drop(); todo.unshift(["back"]); }
        while (todo.length > 4) todo.shift();
      },
      /** The busiest minute so far (bit/s) and how to say it. */
      score(bps, words) { if (best && bps > best * 1.05 && bps > 5e6) todo.push(["score", words]); best = Math.max(best, bps); },
      /** No answer from the router: everything stands still, Tux looks for it. */
      lost(on) {
        if (on === lost) return;
        lost = on;
        [down, up, bugs, balls, bits].forEach(l => { l.length = 0; });
        calm(); coming = suit = false; gloom = 0; act = null; seen = blocked = null; words = 0; rank = 0; sayBox.hidden = true;
        T.prop = null; T.fall = false; T.y = 0; T.pose = on ? { view: "back", eyes: "none" } : {};
        if (on) say("Router? Hello? ...", 1e6);
        draw(); place();
      },
      pause(on) {
        paused = on;
        clearInterval(timer);
        if (!on) timer = setInterval(tick, 1000 / FPS);
        else { calm(); coming = false; act = null; T.pose = lost ? T.pose : {}; if (!lost) sayBox.hidden = true; draw(); }
      },
      /** While paused: only the still picture follows the numbers. */
      still() { if (paused) { suit = armed(); gloom = +suit; [down, up, bugs, balls, bits].forEach(l => { l.length = 0; }); backdrop(); draw(); } },
      /** For the tests: play one gag now. */
      play(name, x) { calm(); coming = false; act = suit && name === "fight" ? DARK.show(x) : play(name, x); },
    };
  };
})();
