// rdash: the numbers of the dashboard, from /api/live (every second) and /api/day (every minute).
"use strict";
const $ = id => document.getElementById(id);
const SVG = "http://www.w3.org/2000/svg";
const LOST_MS = 6000, KEEP = 600;

// ------------------------------------------------------------------ words

const dash = "–";
const num = (v, d = 0) => v.toLocaleString("en", { minimumFractionDigits: d, maximumFractionDigits: d });
const three = v => num(v, v < 9.995 ? 2 : v < 99.95 ? 1 : 0);
function rate(v) {
  if (v == null) return [dash, ""];
  if (v >= 1e9) return [three(v / 1e9), "Gbit/s"];
  if (v >= 1e6) return [three(v / 1e6), "Mbit/s"];
  return [num(v / 1e3), "kbit/s"];
}
const rateText = v => rate(v).join(" ").trim();
function bytes(v) {
  if (v == null) return dash;
  for (const [n, u] of [[1e12, "TB"], [1e9, "GB"], [1e6, "MB"]]) if (v >= n) return three(v / n) + " " + u;
  return num(v / 1e3) + " kB";
}
function span(s) {
  if (s == null) return dash;
  const d = Math.floor(s / 86400), h = Math.floor(s / 3600) % 24, m = Math.floor(s / 60) % 60;
  return d ? `${d} d ${h} h` : h ? `${h} h ${m} min` : m ? `${m} min` : `${Math.floor(s)} s`;
}
const clock = ms => new Date(ms).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
const text = (id, v) => { const e = $(id); if (e.textContent !== v) e.textContent = v; };

function el(tag, attrs = {}, ...kids) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) e.setAttribute(k, v);
  e.append(...kids);
  return e;
}
function svg(tag, attrs = {}, ...kids) {
  const e = document.createElementNS(SVG, tag);
  for (const [k, v] of Object.entries(attrs)) e.setAttribute(k, v);
  e.append(...kids);
  return e;
}
const icon = name => svg("svg", { class: "i", "aria-hidden": "true" }, svg("use", { href: "#i-" + name }));

// ------------------------------------------------------------------ charts

/** The next round number at or above v: 1, 2 or 5 times a power of ten. */
function nice(v) {
  const p = 10 ** Math.floor(Math.log10(v));
  return [1, 2, 5, 10].find(m => m * p >= v * 0.999) * p;
}

/** Traffic as columns of dots on one scale, brighter with height: download above the line, upload below it. */
class Chart {
  constructor(box, label) {
    this.box = box;
    this.view = null;
    this.at = null;
    this.svg = svg("svg", { role: "img", "aria-label": label });
    this.tip = el("div", { class: "tip", hidden: "" });
    this.box.append(this.svg, this.tip);
    this.box.addEventListener("pointermove", e => { this.at = e.clientX - this.box.getBoundingClientRect().left; this.hover(); });
    this.box.addEventListener("pointerleave", () => { this.at = null; this.hover(); });
    new ResizeObserver(() => this.draw()).observe(this.box);
  }

  /** points: [ms, down, up]; ticks: [ms, label]; when(from, to) names a column's time. */
  set(points, from, to, ticks, when) {
    this.view = { points, from, to, ticks, when };
    this.draw();
  }

  draw() {
    const v = this.view, w = this.box.clientWidth, h = this.box.clientHeight;
    if (!v || w < 120 || h < 60) return;
    const L = 76, T = 8, B = 22, CW = 4, BH = 4;
    const n = Math.floor((w - L) / CW), bin = (v.to - v.from) / n, last = Math.floor(v.to / bin);
    const x = k => L + (n - 1 - (last - k)) * CW;
    // the mean of what fell into each column; one without a sample stays empty
    const cols = new Map();
    for (const [t, d, u] of v.points) {
      const k = Math.floor(t / bin);
      if (d == null || u == null || last - k >= n || k > last) continue;
      const c = cols.get(k) ?? { n: 0, d: 0, u: 0 };
      c.n++; c.d += d; c.u += u;
      cols.set(k, c);
    }
    let maxD = 5e5, maxU = 0;
    for (const c of cols.values()) { c.d /= c.n; c.u /= c.n; maxD = Math.max(maxD, c.d); maxU = Math.max(maxU, c.u); }
    const plot = h - T - B, step = nice((maxD + maxU) / (plot > 130 ? 5 : 3)), top = Math.ceil(maxD / step - 1e-6) * step;
    const px = (plot - 6) / (top + Math.max(maxU * 1.05, top * .1)), y0 = Math.round(T + top * px);
    const out = [], [, unit] = rate(top), div = { "Gbit/s": 1e9, "Mbit/s": 1e6 }[unit] ?? 1e3;
    const mark = (b, y, words) => {
      if (b) out.push(svg("line", { class: "grid", x1: L, x2: L + n * CW, y1: y, y2: y }));
      out.push(svg("text", { x: L - 10, y: y + 4, "text-anchor": "end" }, words));
    };
    for (let b = 0; b <= top * 1.001; b += step) {
      const label = b ? num(b / div, step / div % 1 ? 1 : 0) : "0";
      mark(b, y0 - Math.round(b * px), b + step > top * 1.001 ? `${label} ${unit}` : label);
    }
    for (let b = step; b <= maxU * 1.05; b += step) mark(b, y0 + 2 + Math.round(b * px), num(b / div, step / div % 1 ? 1 : 0));
    let free = Infinity; // labels from the right; one that would touch its neighbour is left out
    for (const [t, label] of [...v.ticks].sort((a, b) => b[0] - a[0])) {
      const xx = L + (t - v.from) / (v.to - v.from) * n * CW, wide = label.length * 7.3;
      if (xx < L - 1 || xx > w + 1) continue;
      const mid = Math.min(Math.max(xx, L + wide / 2), w - wide / 2);
      if (mid + wide / 2 > free - 10) continue;
      free = mid - wide / 2;
      out.push(svg("text", { x: mid, y: h - 3, "text-anchor": "middle" }, label));
    }
    const blocks = bps => Math.round(bps * px / BH) || (bps * px > .4 ? 1 : 0);
    let dd = "", uu = "", base = "";
    for (const [k, c] of cols) {
      const xx = x(k), d = blocks(c.d), u = blocks(c.u);
      if (d) dd += `M${xx} ${y0}v${-d * BH}h${CW - 1}v${d * BH}z`;
      if (u) uu += `M${xx} ${y0 + 2}v${u * BH}h${CW - 1}v${-u * BH}z`;
      base += `M${xx} ${y0}h${CW}v2h${-CW}z`; // no line where there is no measurement
    }
    // the gaps between the blocks
    let gaps = "";
    for (let y = y0 - BH; y > T - BH; y -= BH) gaps += `M${L} ${y}h${n * CW}v1h${-n * CW}z`;
    for (let y = y0 + 1 + BH; y < h - B; y += BH) gaps += `M${L} ${y}h${n * CW}v1h${-n * CW}z`;
    for (let k = 0; k < n; k++) gaps += `M${L + k * CW + CW - 1} ${T - BH}h1V${h - B}h-1z`;
    const id = this.box.id + "-c", ramp = (name, y1, y2, a, b) => svg("linearGradient", { id: this.box.id + name, gradientUnits: "userSpaceOnUse", x1: 0, x2: 0, y1, y2 },
      svg("stop", { offset: 0, "stop-color": a }), svg("stop", { offset: 1, "stop-color": b }));
    out.push(ramp("-d", y0, T, "#2a63c9", "#62d6fa"), ramp("-u", y0, y0 + Math.max(40, h - B - y0), "#b03f92", "#ff94cb"));
    out.push(svg("clipPath", { id }, svg("path", { d: dd + uu || "M0 0" })));
    out.push(svg("path", { fill: `url(#${this.box.id}-d)`, d: dd }), svg("path", { fill: `url(#${this.box.id}-u)`, d: uu }));
    out.push(svg("path", { class: "gaps", d: gaps, "clip-path": `url(#${id})` }), svg("path", { class: "axis", d: base }));
    this.marks = svg("g");
    this.geo = { x, y0, T, w, h, B, CW, last, n, L, bin, cols, height: b => blocks(b) * BH };
    this.svg.setAttribute("viewBox", `0 0 ${w} ${h}`);
    this.svg.replaceChildren(...out, this.marks);
    this.hover();
  }

  hover() {
    if (!this.marks) return;
    const g = this.geo;
    let best = null;
    if (this.at != null) {
      const k = g.last - (g.n - 1 - Math.floor((this.at - g.L) / g.CW));
      for (let i = 0; i < 6 && best == null; i++) best = [k - i, k + i].find(q => g.cols.has(q)) ?? null;
    }
    this.tip.hidden = best == null;
    if (best == null) { this.marks.replaceChildren(); return; }
    const c = g.cols.get(best), x = g.x(best), up = g.height(c.d), dn = g.height(c.u);
    this.marks.replaceChildren(svg("rect", { class: "cross", x: x - 2, y: g.y0 - up - 3, width: g.CW + 3, height: up + dn + 8 }));
    this.tip.replaceChildren(
      el("div", {}, this.view.when(best * g.bin, (best + 1) * g.bin)),
      el("div", {}, el("i", { class: "key down" }), "Download ", el("b", {}, rateText(c.d))),
      el("div", {}, el("i", { class: "key up" }), "Upload ", el("b", {}, rateText(c.u))),
    );
    const tw = this.tip.offsetWidth;
    this.tip.style.left = (x + 20 + tw > g.w ? Math.max(4, x - 16 - tw) : x + 20) + "px";
  }
}

/** The same numbers as text: `body` is rows of [when, download, upload, highest download]. */
function table(box, head, body) {
  const cell = (r, i) => el("td", i ? { class: "n" } : {}, r[i]);
  box.replaceChildren(el("table", {},
    el("thead", {}, el("tr", {}, ...head.map((h, i) => el("th", i ? { class: "n" } : {}, h)))),
    el("tbody", {}, ...body.map(r => el("tr", {}, ...head.map((_, i) => cell(r, i)))))));
}

/** Means over `ms`, oldest first: [when, download, upload, highest download]. */
function means(points, ms) {
  const m = new Map(), zone = new Date().getTimezoneOffset() * 60000; // full hours on the clock here
  for (const [t, d, u] of points) {
    if (d == null) continue;
    const k = Math.floor((t - zone) / ms) * ms + zone, g = m.get(k) ?? { n: 0, d: 0, u: 0, top: 0 };
    g.n++; g.d += d; g.u += u; g.top = Math.max(g.top, d);
    m.set(k, g);
  }
  return [...m].sort((a, b) => a[0] - b[0]).map(([k, g]) => [k, g.d / g.n, g.u / g.n, g.top]);
}
const rows = (points, ms, when) => means(points, ms).reverse().map(r => [when(r[0]), ...r.slice(1).map(rateText)]);

// ------------------------------------------------------------------ state

const S = { run: "", samples: [], offset: 0, day: null, dayAt: 0, okAt: 0, since: Date.now(), busy: new Map() };
const liveChart = new Chart($("live-p"), "Download and upload speed over the last 10 minutes");
const dayChart = new Chart($("day-p"), "Download and upload speed over the last 24 hours");
/** Router seconds to this computer's clock: the router has no clock of its own to trust. */
const local = t => t * 1000 + S.offset;

function toggle(button, plot, box, fill) {
  button.addEventListener("click", () => {
    const on = button.getAttribute("aria-pressed") !== "true";
    button.setAttribute("aria-pressed", on);
    plot.hidden = on;
    box.hidden = !on;
    fill();
  });
}
toggle($("live-b"), $("live-p"), $("live-t"), () => drawLive());
toggle($("day-b"), $("day-p"), $("day-t"), () => drawDay());

function drawLive() {
  const to = Date.now(), from = to - KEEP * 1000;
  const pts = S.samples.map(p => [local(p[0]), p[1], p[2]]);
  if (!$("live-t").hidden) {
    const f = ms => new Date(ms).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit" });
    table($("live-t"), ["From", "Download", "Upload", "Highest download"], rows(pts, 30000, f));
    return;
  }
  const ticks = [10, 8, 6, 4, 2, 0].map(m => [to - m * 60000, m ? `${m} min ago` : "now"]);
  liveChart.set(pts, from, to, ticks, (a, b) => {
    const s = Math.round((Date.now() - b) / 1000);
    return s < 2 ? "now" : s < 60 ? `${s} s ago` : `${Math.floor(s / 60)} min ${s % 60} s ago`;
  });
}

function drawDay() {
  if (!S.day) return;
  const to = Date.now(), from = to - 86400000;
  const pts = S.day.map(p => [local(p[0]), p[1], p[2]]);
  if (!$("day-t").hidden) {
    table($("day-t"), ["Hour from", "Download", "Upload", "Highest minute"], rows(pts, 3600000, clock));
    return;
  }
  const ticks = [], h = new Date(to);
  h.setMinutes(0, 0, 0);
  for (let i = 0; i < 25; i++) {
    const t = h.getTime() - i * 3600000;
    if (new Date(t).getHours() % 4 === 0) ticks.push([t, clock(t)]);
  }
  dayChart.set(pts, from, to, ticks, (a, b) => `${clock(a)} to ${clock(b)}`);
}

// ------------------------------------------------------------------ the page

function state(kind, name, words) {
  $("state").className = "state " + kind;
  $("state-i").setAttribute("href", "#i-" + name);
  text("state-t", words);
}

const NET = {
  online: ["good", "check", "online"],
  slow: ["slow", "alert", "internet is slow"],
  offline: ["bad", "alert", "no internet"],
  no_uplink: ["bad", "alert", "no uplink"],
  unknown: ["", "wait", "internet state unknown"],
};

function signal(dbm) {
  if (dbm == null) return [0, "unknown"];
  return dbm >= -55 ? [4, "Strong"] : dbm >= -67 ? [3, "Good"] : dbm >= -75 ? [2, "Fair"] : [1, "Weak"];
}

/** What a device did in the last seconds, as dots: one step is about a factor of six, from 10 kbit/s. */
function spark(n) {
  const past = S.busy.get(n) ?? [], N = 24;
  let on = "", idle = "";
  for (let i = 0; i < N; i++) {
    const bps = past[past.length - N + i] ?? 0, up = bps > 1e4 ? Math.min(5, 1 + Math.floor(Math.log10(bps / 1e4) * 1.25)) : 0;
    for (let k = 0; k < up; k++) on += `M${i * 4} ${16 - k * 4}h3v3h-3z`;
    if (!up) idle += `M${i * 4} 16h3v3h-3z`;
  }
  return svg("svg", { class: "spark", "aria-hidden": "true" }, svg("path", { class: "idle", d: idle }), svg("path", { d: on }));
}

/** btop's block meter: green, then yellow, then red. */
function meter(id, percent) {
  const box = $(id), N = 28;
  if (!box.children.length) for (let i = 0; i < N; i++) box.append(el("i"));
  const lit = percent == null ? 0 : Math.max(1, Math.round(Math.min(100, percent) / 100 * N));
  const mix = (a, b, k) => `rgb(${a.map((c, i) => Math.round(c + (b[i] - c) * k)).join()})`;
  const G = [80, 210, 140], Y = [240, 200, 80], R = [235, 75, 75];
  [...box.children].forEach((e, i) => { const k = i / (N - 1); e.style.backgroundColor = i < lit ? (k < .6 ? mix(G, Y, k / .6) : mix(Y, R, (k - .6) / .4)) : ""; });
  if (percent == null) box.removeAttribute("aria-valuenow"); else box.setAttribute("aria-valuenow", Math.round(percent));
}

function deviceRow(d) {
  const [bars, word] = signal(d.signal_dbm);
  const meter = el("span", { class: bars === 1 ? "bars weak" : "bars", "aria-hidden": "true" });
  for (let i = 0; i < 4; i++) meter.append(el("i", { class: i < bars ? "on" : "" }));
  const used = d.down_bytes == null ? null : d.down_bytes + (d.up_bytes ?? 0);
  const n = v => el("td", { class: "n" }, v);
  return el("tr", {},
    el("td", {}, `Device ${d.n}`, ...(d.net === "guest" ? [el("small", { class: "guest" }, "guest")] : [])),
    el("td", {}, spark(d.n)),
    el("td", { title: d.link_mbps == null ? "" : `Wi-Fi link ${num(d.link_mbps)} Mbit/s` }, meter, word, el("small", { class: "dbm" }, d.signal_dbm == null ? "" : `${d.signal_dbm} dBm`)),
    n(rateText(d.down)), n(rateText(d.up)), el("td", { class: "n used" }, bytes(used)), n(span(d.connected_s)));
}

function show(v) {
  state(...(NET[v.net.state] ?? NET.unknown));
  text("ping", v.net.ping_ms == null ? dash : `${num(v.net.ping_ms)} ms`);
  text("count", v.devices ? String(v.devices.length) : dash);
  text("uptime", span(v.uptime_s));
  for (const k of ["down", "up"]) {
    const [n, u] = rate(v[k]);
    text(k, n);
    text(k + "-u", u);
  }

  $("alerts").hidden = !v.alerts.length;
  const said = JSON.stringify(v.alerts);
  if (S.said !== said) {
    S.said = said;
    $("alerts").replaceChildren(...v.alerts.map(a => el("li", { class: a.level }, icon("alert"), a.text)));
  }

  for (const n of S.busy.keys()) if (!v.devices?.some(d => d.n === n)) S.busy.delete(n);
  for (const d of v.devices ?? []) {
    const past = S.busy.get(d.n) ?? S.busy.set(d.n, []).get(d.n);
    past.push((d.down ?? 0) + (d.up ?? 0));
    if (past.length > 24) past.shift();
  }
  for (const [k, i] of [["down-top", 1], ["up-top", 2]]) text(k, S.samples.length ? rateText(S.samples.reduce((m, p) => Math.max(m, p[i] ?? 0), 0)) : dash);
  $("dev").replaceChildren(...(v.devices ?? []).map(deviceRow));
  $("dev-0").hidden = !!v.devices?.length;
  text("dev-0", v.devices ? "Nobody is connected." : "The Wi-Fi service is not reporting.");
  const busy = (v.devices ?? []).filter(d => (d.down ?? 0) + (d.up ?? 0) > 1e5).length;
  text("dev-n", v.devices?.length ? `${busy} active` : "");

  text("day-d", bytes(v.day.down_bytes));
  text("day-u", bytes(v.day.up_bytes));
  text("day-c", v.day.covered_s > 40000 ? "" : `counting for ${span(v.day.covered_s)}`);

  const main = v.wifi?.find(w => w.net === "main") ?? v.wifi?.[0], guest = v.wifi?.find(w => w.net === "guest");
  text("wifi", main ? main.ssid : v.wifi ? "Off" : dash);
  text("wifi-s", main ? `${main.band} GHz, channel ${main.channel}${main.width ? `, ${main.width} MHz` : ""}${guest ? ", guest on" : ""}` : "");

  const d = v.dns, asked = d?.queries || 0;
  text("dns", d?.rates ? `${num(d.rates.qps, d.rates.qps < 10 ? 1 : 0)} a second` : dash);
  text("dns-s", d ? `${num(asked)} lookups so far` : "");
  text("ads", !d ? dash : d.blocking ? num(d.blocked) : "Off");
  text("ads-s", d?.berserk_until ? `Berserk mode until ${clock(d.berserk_until * 1000)}` : d?.blocking ? `${num(asked ? 100 * d.blocked / asked : 0, 1)}% of lookups, ${num(d.listed)} on the list` : "");

  text("temp", v.temp.c == null ? dash : `${num(v.temp.c, 1)} °C`);
  if (v.temp.hot) $("temp").append(icon("alert"), "hot");
  meter("temp-m", v.temp.c == null ? null : 100 * v.temp.c / (v.temp.limit_c ?? 90));
  text("temp-s", v.temp.limit_c == null ? "" : `alert above ${num(v.temp.limit_c)} °C`);
  text("cpu", v.cpu == null ? dash : `${num(v.cpu)}%`);
  meter("cpu-m", v.cpu);
  text("mem", v.mem_used_mb == null ? dash : `${num(100 * v.mem_used_mb / v.mem_total_mb)}%`);
  text("mem-s", v.mem_used_mb == null ? "" : `${num(v.mem_used_mb)} MB of ${num(v.mem_total_mb / 1024, 1)} GB`);
  meter("mem-m", v.mem_used_mb == null ? null : 100 * v.mem_used_mb / v.mem_total_mb);

  text("vpn", !v.vpn ? "Off" : `${v.vpn.online} of ${v.vpn.peers} online`);
  text("vpn-s", !v.vpn ? "" : v.vpn.client ? `internet through a VPN: ${v.vpn.client}` : "devices away from the club");
  text("sqm", !v.sqm ? dash : v.sqm.on ? (v.sqm.auto ? "Auto" : "On") : "Off");
  text("sqm-s", v.sqm?.on ? `${num(v.sqm.down_kbit / 1000)} down, ${num(v.sqm.up_kbit / 1000)} up (Mbit/s)` : "");
}

function lost() {
  document.body.classList.add("lost");
  state("bad", "alert", S.okAt ? `router not answering since ${clock(S.okAt)}` : "router not answering");
  play(w => w.lost(true));
}

/** The busiest whole minute of the last 24 hours. */
function score() {
  const top = S.day.slice(0, -1).reduce((m, p) => Math.max(m, p[1] ?? 0), 0);
  text("hi", top ? rateText(top) : dash);
  if (top) play(w => w.score(top, rateText(top)));
}

// ------------------------------------------------------------------ fetching

async function json(url) {
  const r = await fetch(url, { cache: "no-store", signal: AbortSignal.timeout(4000) });
  if (!r.ok) throw new Error(r.status);
  return r.json();
}

function take(v) {
  if (v.run !== S.run) {
    [S.run, S.samples, S.day, S.dayAt] = [v.run, [], null, 0];
    S.offset = Date.now() - v.t * 1000;
  }
  // the clocks drift apart slowly; a late answer must not make the graph jump
  const off = Date.now() - v.t * 1000;
  if (Math.abs(off - S.offset) > 3000) S.offset = off;
  const last = S.samples.length ? S.samples[S.samples.length - 1][0] : -1;
  S.samples.push(...v.samples.filter(p => p[0] > last));
  S.samples.splice(0, S.samples.length - KEEP);
}

async function poll() {
  try {
    const last = S.samples.length ? S.samples[S.samples.length - 1][0] : 0;
    const v = await json(`/api/live?run=${encodeURIComponent(S.run)}&since=${last}`);
    // a newer page is installed on the router: load it, once
    const mine = new URL(document.querySelector("script[src]").src).searchParams.get("v");
    if (v.build !== mine && sessionStorage.getItem("build") !== v.build) {
      sessionStorage.setItem("build", v.build);
      location.reload();
      return;
    }
    take(v);
    S.okAt = Date.now();
    document.body.classList.remove("lost", "wait");
    show(v);
    play(w => { w.lost(false); w.data(v); });
    if (Date.now() - S.dayAt > 60000) {
      S.dayAt = Date.now();
      json("/api/day").then(d => { S.day = d.points; drawDay(); score(); }, () => { S.dayAt = 0; });
    }
  } catch (e) {
    if (!(e instanceof TypeError) && e.name !== "TimeoutError" && e.name !== "AbortError") console.error(e);
    if (Date.now() - (S.okAt || S.since) > LOST_MS) lost();
  }
  if (!document.hidden) { drawLive(); play(w => w.still()); }
  setTimeout(poll, document.hidden ? 5000 : 1000);
}

// ------------------------------------------------------------------ Tux and the clock

/** Tux is decoration: a mistake in the scene must never stop the numbers. */
function play(what) {
  try { what(world); } catch (e) { console.error("scene:", e); }
}

let world = null;
play(() => { world = Scene($("world"), $("say")); });
let paused = localStorage.getItem("tux") === "paused" || (localStorage.getItem("tux") == null && matchMedia("(prefers-reduced-motion: reduce)").matches);
function pause() {
  play(w => w.pause(paused));
  $("pause").setAttribute("aria-pressed", paused);
  text("pause", paused ? "play" : "pause");
}
$("pause").addEventListener("click", () => {
  paused = !paused;
  localStorage.setItem("tux", paused ? "paused" : "playing");
  pause();
});
pause();

function wall() {
  const d = new Date();
  text("clock", d.toLocaleDateString([], { weekday: "short", day: "numeric", month: "short" }) + " " + clock(d));
}
wall();
setInterval(wall, 1000);
poll();
