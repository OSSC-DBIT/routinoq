// rweb: /app.js?v=<hash>, loaded with defer under script-src 'self'. Progressive enhancement only:
// every page and form works without it. It keeps you where you are: a change is sent in the
// background, followed (GET /api/change) until `rweb apply` has done it, and then the page's content
// is renewed in place; the More list and the sidebar stay where they were scrolled to. It also
// switches the appearance without a reload, refreshes the overview's numbers from GET /api/live
// (same session cookie; it changes nothing), counts down a firewall change that waits for its
// Confirm, closes confirmation sheets with Escape, filters lists, shows/hides passwords, drives
// steppers and reloads a page whose diagnostic or check is still running. No third parties.
(function () {
  "use strict";
  var d = document, root = d.documentElement;
  root.classList.add("js");
  var THEMES = ["auto", "light", "dark"];
  var ICON = { auto: "sun-moon", light: "sun", dark: "moon" };
  var LABEL = { auto: "Auto", light: "Light", dark: "Dark" };

  function current() {
    var t = root.getAttribute("data-theme");
    return THEMES.indexOf(t) < 0 ? "auto" : t;
  }

  function setTheme(t) {
    if (THEMES.indexOf(t) < 0) t = "auto";
    if (t === "auto") root.removeAttribute("data-theme"); else root.setAttribute("data-theme", t);
    d.cookie = "rweb_theme=" + t + "; Path=/; Max-Age=31536000; SameSite=Strict";
    var scheme = d.querySelector('meta[name="color-scheme"]');
    if (scheme) scheme.setAttribute("content", t === "auto" ? "light dark" : t);
    d.querySelectorAll("[data-theme-set]").forEach(function (b) {
      var on = b.value === t;
      b.classList.toggle("on", on);
      b.setAttribute("aria-pressed", String(on));
    });
    var next = THEMES[(THEMES.indexOf(t) + 1) % 3];
    d.querySelectorAll("[data-theme-cycle]").forEach(function (b) {
      b.value = next;
      b.setAttribute("aria-label", "Appearance: " + LABEL[t]);
      var use = b.querySelector("use");
      if (use && d.getElementById("i-" + ICON[t])) use.setAttribute("href", "#i-" + ICON[t]);
    });
  }

  function keep(k, v) {
    try {
      if (v === undefined) return sessionStorage.getItem(k);
      sessionStorage.setItem(k, v);
    } catch (e) { /* private window: nothing is remembered */ }
    return null;
  }
  function here() { return location.pathname + location.search; }
  function icon(name) {
    var s = d.createElementNS("http://www.w3.org/2000/svg", "svg"), u = d.createElementNS("http://www.w3.org/2000/svg", "use");
    s.setAttribute("class", "i");
    s.setAttribute("aria-hidden", "true");
    u.setAttribute("href", "#i-" + name);
    s.appendChild(u);
    return s;
  }

  // ---- the status line: one region that is always there, so screen readers hear what changes ---
  var line = d.createElement("div"), lineTimer = 0;
  line.className = "toasts";
  line.setAttribute("role", "status");
  d.body.appendChild(line);
  // kind: "busy" (stays until the next one), "ok" (a few seconds), "stay" and "err" (until tapped)
  function say(text, kind) {
    var t = line.querySelector(".toast"), p = d.createElement("p");
    if (t && t.lastChild.textContent === text && t.getAttribute("data-kind") === kind) return;
    clearTimeout(lineTimer);
    var n = d.createElement("div");
    n.className = "toast" + (t ? " same" : "");
    n.setAttribute("data-kind", kind);
    if (kind === "busy") { var w = d.createElement("i"); w.className = "spin"; n.appendChild(w); } else n.appendChild(icon(kind === "err" ? "circle-alert" : "circle-check"));
    p.textContent = text;
    n.appendChild(p);
    line.textContent = "";
    line.appendChild(n);
    var out = function () {
      n.classList.add("out");
      setTimeout(function () { n.remove(); }, 300);
    };
    if (kind !== "busy") n.addEventListener("click", out);
    if (kind === "ok") lineTimer = setTimeout(out, 5000);
  }

  function idle(b) {
    if (!b) return;
    b.classList.remove("busy");
    b.removeAttribute("aria-busy");
  }
  function closeSheet() { if (location.hash.indexOf("#sheet-") === 0) location.replace("#close"); }

  // ---- the page's content, renewed in place ----------------------------------------------------
  // `from`: the form that was sent; what is typed into any other form is never thrown away
  function typing(from) {
    if (location.hash.indexOf("#sheet-") === 0) return true; // an open sheet stays open
    var m = d.getElementById("main"), a = d.activeElement;
    var text = function (el) { return /^(text|password|number|search|time|textarea|select-one)$/.test(el.type); };
    if (a && a.form && a.form !== from && m.contains(a) && text(a)) return true;
    return Array.prototype.some.call(m.querySelectorAll("form"), function (f) {
      return f !== from && Array.prototype.some.call(f.elements, function (el) {
        if (el.type === "checkbox" || el.type === "radio") return el.checked !== el.defaultChecked;
        return /^(text|password|number|time|textarea|file)$/.test(el.type) && el.value !== el.defaultValue;
      });
    });
  }
  function renew(from) {
    return fetch(here(), { credentials: "same-origin", cache: "no-store" }).then(function (r) { return r.text(); }).then(function (t) {
      var doc = new DOMParser().parseFromString(t, "text/html"), m = d.getElementById("main"), n = doc.getElementById("main");
      if (!m || !n || !doc.body.classList.contains("in")) { location.assign("/login"); return; }
      var bar = d.querySelector(".hold"), nbar = doc.querySelector(".hold");
      if (nbar) nbar = d.importNode(nbar, true);
      if (bar && nbar) { nbar.classList.add("same"); bar.replaceWith(nbar); } else if (bar) bar.remove(); else if (nbar) d.body.insertBefore(nbar, d.querySelector(".tabs"));
      count();
      if (typing(from)) return;
      var y = window.scrollY, words = {}, open = [], old = d.querySelector("svg.sprite"), sprite = doc.querySelector("svg.sprite");
      m.querySelectorAll("input[data-filter]").forEach(function (i) { words[i.getAttribute("data-filter")] = i.value; });
      m.querySelectorAll("details").forEach(function (x) { open.push(x.open); });
      n = d.importNode(n, true);
      n.querySelectorAll(".toast").forEach(function (x) { x.remove(); });
      n.classList.add("same");
      if (old && sprite) old.replaceWith(d.importNode(sprite, true));
      m.replaceWith(n);
      d.title = doc.title;
      ready(n);
      n.querySelectorAll("details").forEach(function (x, i) { if (open[i] !== undefined) x.open = open[i]; });
      n.querySelectorAll("input[data-filter]").forEach(function (i) {
        i.value = words[i.getAttribute("data-filter")] || "";
        if (i.value) i.dispatchEvent(new Event("input"));
      });
      window.scrollTo(0, y);
    });
  }

  // ---- a change on its way: ask until `rweb apply` has done it -----------------------------------
  function ask(id) {
    var c = new AbortController(), t = setTimeout(function () { c.abort(); }, 3000);
    return fetch("/api/change?id=" + id, { credentials: "same-origin", cache: "no-store", signal: c.signal }).then(function (r) {
      if (r.status === 401) { location.assign("/login"); return new Promise(function () {}); }
      if (!r.ok) throw new Error("HTTP " + r.status);
      return r.json();
    }).finally(function () { clearTimeout(t); });
  }
  function follow(id, from, button, text) {
    var t0 = Date.now(), quiet = !!text;
    say(text || "Applying the change", text ? "stay" : "busy");
    var again = function (j) {
      var s = (Date.now() - t0) / 1000;
      if (j && j.done) {
        idle(button);
        return renew(j.ok ? from : null).catch(function () {}).then(function () {
          say(j.text, !j.ok ? "err" : j.stay ? "stay" : "ok");
          // the restarted service writes its new state a moment later
          if (j.ok) setTimeout(function () { renew(null).catch(function () {}); }, 3500);
        });
      }
      if (s > (j ? 120 : 600)) {
        idle(button);
        say(j ? "Not applied after two minutes. See Changes, or try again." : "The router does not answer. Reload this page when it is back.", "err");
        return;
      }
      // no answer: the Wi-Fi, or this page's own service, restarts with the change
      if (!quiet && !j && s > 2.5) say("Waiting for the router. If your Wi-Fi changed, join it again.", "busy");
      setTimeout(function () { ask(id).then(again, function () { again(null); }); }, s < 5 ? 350 : 1500);
    };
    again({});
  }

  // these answer with a file, another page, or end the session: sent the ordinary way
  var PLAIN = /^\/(login|logout|theme|backup|diag)(\/|$)/;
  d.addEventListener("submit", function (e) {
    var f = e.target, s = e.submitter;
    if (f.matches && f.matches("form.theme") && s && s.name === "theme") {
      e.preventDefault();
      setTheme(s.value);
      return;
    }
    var btn = s && s.classList && s.classList.contains("btn") ? s : null;
    var url = new URL(f.getAttribute("action") || "", location.href);
    var plain = f.method !== "post" || f.enctype === "multipart/form-data" || url.origin !== location.origin || PLAIN.test(url.pathname) || !window.DOMParser;
    if (url.pathname === "/logout") keep("at", "");
    if (!plain) {
      e.preventDefault();
      if (btn && btn.classList.contains("busy")) return;
      send(f, s, btn, url);
    }
    if (btn) {
      // after the form data is taken, so the button's own name/value still goes with it
      setTimeout(function () {
        btn.classList.add("busy");
        btn.setAttribute("aria-busy", "true");
      }, 0);
    }
  });
  function send(f, s, btn, url) {
    var data = new FormData(f);
    if (s && s.name) data.append(s.name, s.value);
    f.querySelectorAll(".note.n-err").forEach(function (x) { x.remove(); });
    fetch(url.href, { method: "POST", credentials: "same-origin", body: new URLSearchParams(data) }).then(function (r) {
      return r.text().then(function (t) {
        var to = new URL(r.url), id = to.searchParams.get("queued"), stay = /^\/firewall\/(confirm|reapply)$/.test(url.pathname);
        if (r.ok && r.redirected && !stay && to.pathname !== location.pathname) { location.assign(to.href); return; }
        if (r.ok && id) {
          closeSheet();
          follow(id, f, btn, url.pathname === "/system/poweroff" ? "Shutting down. Pull the router's cable while the infinity symbol plays, otherwise it starts again by itself." : "");
          return;
        }
        var doc = new DOMParser().parseFromString(t, "text/html"), why = doc.querySelector("#main .note.n-err p"), told = doc.querySelector("#main .toast p");
        setTimeout(function () { idle(btn); }, 0);
        if (why) { refuse(f, btn, why.textContent); return; }
        // done at once (nothing to apply); or the form is too old (logged in again meanwhile)
        if (r.ok) { closeSheet(); renew(f).then(function () { if (told) say(told.textContent, "ok"); }); return; }
        location.reload();
      });
    }).catch(function () {
      setTimeout(function () { idle(btn); }, 0);
      say("The router did not answer. Look at the page again before you repeat it.", "err");
    });
  }
  // refused: the reason next to the button, and what was typed stays
  function refuse(f, btn, why) {
    if (f.closest(".sheet") || f.classList.contains("hold")) { closeSheet(); say(why, "err"); return; }
    var n = d.createElement("div"), p = d.createElement("p"), acts = f.querySelector(".acts");
    n.className = "note n-err";
    n.setAttribute("role", "status");
    p.textContent = why;
    n.appendChild(icon("circle-alert"));
    n.appendChild(p);
    if (!acts) { say(why, "err"); return; }
    acts.parentNode.insertBefore(n, acts);
    clearTimeout(lineTimer);
    line.textContent = "";
    n.scrollIntoView({ block: "center" });
  }

  // back from the browser cache: no stale spinners
  window.addEventListener("pageshow", function () { d.querySelectorAll(".btn.busy").forEach(idle); });

  // ---- a firewall change that waits for its Confirm: the time left ------------------------------
  var counter = 0;
  function count() {
    clearInterval(counter);
    var el = d.querySelector(".hold [data-left]");
    if (!el) return;
    var end = Date.now() + 1000 * parseInt(el.getAttribute("data-left"), 10);
    counter = setInterval(function () {
      var s = Math.max(0, Math.round((end - Date.now()) / 1000));
      el.textContent = Math.floor(s / 60) + ":" + ("0" + s % 60).slice(-2);
      if (s) return;
      clearInterval(counter);
      setTimeout(function () { renew(null).then(function () { if (!d.querySelector(".hold")) say("Not confirmed in time: the change was undone.", "err"); }, function () {}); }, 1500);
    }, 1000);
  }
  count();

  // ---- the More list and the sidebar stay where they were ---------------------------------------
  if (location.pathname === "/more") {
    var last = keep("more-at"), row = last && d.querySelector('#main a.row[href="' + last.replace(/[^\w\/-]/g, "") + '"]');
    window.scrollTo(0, +keep("more-y") || 0);
    if (row) row.classList.add("was");
    keep("more-at", "");
    window.addEventListener("pagehide", function () { keep("more-y", String(Math.round(window.scrollY))); });
    d.addEventListener("click", function (e) {
      var a = e.target.closest && e.target.closest("#main a.row");
      if (a) keep("more-at", a.getAttribute("href"));
    });
  }
  var side = d.querySelector(".side");
  if (side && side.offsetParent !== null) {
    side.scrollTop = +keep("side-y") || 0;
    var on = side.querySelector(".nav a.on");
    if (on) {
      var a = on.getBoundingClientRect(), b = side.getBoundingClientRect();
      if (a.top < b.top + 8 || a.bottom > b.bottom - 8) side.scrollTop += a.top - b.top - side.clientHeight / 2;
    }
    window.addEventListener("pagehide", function () { keep("side-y", String(Math.round(side.scrollTop))); });
  }
  // the tab you are on: back to its top, without loading it again
  d.addEventListener("click", function (e) {
    var t = e.target.closest && e.target.closest(".tabs a");
    if (!t || t.getAttribute("href") !== here() || e.ctrlKey || e.metaKey || e.shiftKey) return;
    e.preventDefault();
    window.scrollTo({ top: 0, behavior: matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth" });
  });

  // ---- live numbers (overview) ------------------------------------------------------------
  if (d.body && d.body.getAttribute("data-live")) {
    var busy = false, timer = 0;
    var apply = function (j) {
      d.querySelectorAll("[data-live-k]").forEach(function (el) {
        var v = j[el.getAttribute("data-live-k")];
        if (typeof v === "string" && el.textContent !== v) {
          el.textContent = v;
          el.classList.remove("flash");
          void el.offsetWidth;
          el.classList.add("flash");
        }
      });
      d.querySelectorAll("progress[data-live-p]").forEach(function (el) {
        var v = j[el.getAttribute("data-live-p")];
        if (typeof v === "number" && isFinite(v)) el.value = Math.max(0, Math.min(el.max, v));
      });
      d.querySelectorAll("[data-live-r]").forEach(function (el) {
        var v = j[el.getAttribute("data-live-r")];
        if (typeof v === "number" && isFinite(v)) el.setAttribute("stroke-dasharray", Math.max(0, Math.min(100, v)).toFixed(1) + " 100");
      });
    };
    var tick = function () {
      if (d.hidden || busy) return;
      busy = true;
      fetch("/api/live", { credentials: "same-origin", cache: "no-store", headers: { Accept: "application/json" } })
        .then(function (r) {
          if (r.status === 401) { clearInterval(timer); throw new Error("logged out"); }
          if (!r.ok) throw new Error("HTTP " + r.status);
          return r.json();
        })
        .then(apply)
        .catch(function () {})
        .then(function () { busy = false; });
    };
    timer = setInterval(tick, 5000);
    d.addEventListener("visibilitychange", function () { if (!d.hidden) tick(); });
  }

  // ---- a page with something still running (diagnostic, backup check): reload it ----------
  var reload = d.body && parseInt(d.body.getAttribute("data-reload") || "0", 10);
  if (reload > 0) {
    var again = function () { if (d.hidden) d.addEventListener("visibilitychange", again, { once: true }); else location.reload(); };
    setTimeout(again, reload * 1000);
  }

  // ---- the status line after a redirect ----------------------------------------------------------
  var first = d.querySelector("#main .toast"), change = new URLSearchParams(location.search).get("queued");
  if (/[?&](queued|ignored|saved)=/.test(location.search)) {
    var q = location.search.replace(/^\?/, "").split("&").filter(function (p) {
      return p && !/^(queued|ignored|saved)=/.test(p);
    });
    history.replaceState(history.state, "", location.pathname + (q.length ? "?" + q.join("&") : "") + location.hash);
  }
  if (first) {
    var words = first.querySelector("p").textContent;
    first.remove();
    if (!/^\d{12}-[0-9a-f]{8}$/.test(change || "")) say(words, "ok");
  }
  if (/^\d{12}-[0-9a-f]{8}$/.test(change || "")) follow(change, null, null, "");

  // ---- logged out in between (idle, or the page's service restarted): back to the same page -----
  if (d.body.classList.contains("in")) keep("at", here());
  else {
    var gate = d.querySelector("form.login"), at = keep("at");
    if (gate && at) {
      var h = d.createElement("input");
      h.type = "hidden";
      h.name = "next";
      h.value = at;
      gate.appendChild(h);
    }
  }

  // ---- confirmation sheets (:target): Escape closes, the first button gets focus -----------
  function openSheet() {
    var id = location.hash.slice(1);
    var el = id.indexOf("sheet-") === 0 && d.getElementById(id);
    if (el) {
      // Cancel first: Enter must not confirm by accident
      var b = el.querySelector(".sheet-acts a.btn") || el.querySelector(".sheet-acts .btn");
      if (b) setTimeout(function () { b.focus({ preventScroll: true }); }, 30);
    }
  }
  window.addEventListener("hashchange", openSheet);
  openSheet();
  d.addEventListener("keydown", function (e) {
    if (e.key === "Escape" && location.hash.indexOf("#sheet-") === 0) location.replace("#close");
  });

  // ---- what a page's content needs, also when it is renewed --------------------------------------
  var waits = 0;
  function ready(box) {
    // something is starting: look again, for two minutes at most
    var w = box.querySelector("[data-renew]");
    if (w && ++waits <= 40) setTimeout(function () { renew(null).catch(function () {}); }, 1000 * w.getAttribute("data-renew"));

    // a select that shows one of several panes (the LED page's Demo card)
    box.querySelectorAll("select[data-pane-switch]").forEach(function (sel) {
      var key = sel.getAttribute("data-pane-switch");
      var f = sel.closest("form");
      var go = f && f.querySelector("button");
      if (go) go.hidden = true;
      var pick = function () {
        box.querySelectorAll('[data-pane="' + key + '"]').forEach(function (p) {
          p.hidden = p.getAttribute("data-pane-value") !== sel.value;
        });
      };
      sel.addEventListener("change", pick);
      pick();
    });

    // filters, password reveal, steppers
    box.querySelectorAll("input[data-filter]").forEach(function (inp) {
      var list = d.getElementById(inp.getAttribute("data-filter"));
      var hid = inp.closest("[hidden]");
      if (hid) hid.hidden = false;
      if (!list) return;
      inp.addEventListener("input", function () {
        var q = inp.value.trim().toLowerCase();
        list.querySelectorAll("[data-row]").forEach(function (r) {
          r.hidden = q !== "" && r.textContent.toLowerCase().indexOf(q) < 0;
        });
      });
    });
    box.querySelectorAll(".pw .reveal").forEach(function (b) {
      var inp = b.parentNode.querySelector("input");
      b.hidden = false;
      b.addEventListener("click", function () {
        var show = inp.type === "password";
        inp.type = show ? "text" : "password";
        b.setAttribute("aria-label", show ? "Hide password" : "Show password");
        var use = b.querySelector("use");
        if (use && d.getElementById(show ? "i-eye-off" : "i-eye")) use.setAttribute("href", show ? "#i-eye-off" : "#i-eye");
      });
    });
    box.querySelectorAll(".stepper").forEach(function (s) {
      var inp = s.querySelector("input");
      s.querySelectorAll("button[data-step]").forEach(function (b) {
        b.addEventListener("click", function () {
          var v = (parseInt(inp.value, 10) || 0) + parseInt(b.getAttribute("data-step"), 10);
          if (inp.min !== "") v = Math.max(parseInt(inp.min, 10), v);
          if (inp.max !== "") v = Math.min(parseInt(inp.max, 10), v);
          inp.value = String(v);
          inp.dispatchEvent(new Event("change", { bubbles: true }));
        });
      });
    });
  }
  ready(d);
})();
