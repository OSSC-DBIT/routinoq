// rweb: /app.js?v=<hash>, loaded with defer under script-src 'self'. Progressive enhancement only:
// every page and form works without it. It switches the appearance without a reload, refreshes
// the overview's numbers from GET /api/live (same session cookie; it changes nothing), floats the
// post-redirect status line as a toast, marks a submitting button busy, closes confirmation sheets
// with Escape, filters lists, shows/hides passwords, drives steppers and reloads a page whose
// diagnostic or check is still running. No third parties.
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

  d.addEventListener("submit", function (e) {
    var f = e.target, s = e.submitter;
    if (f.matches && f.matches("form.theme") && s && s.name === "theme") {
      e.preventDefault();
      setTheme(s.value);
      return;
    }
    if (s && s.classList && s.classList.contains("btn")) {
      // after the form data is taken, so the button's own name/value still goes with it
      setTimeout(function () {
        s.classList.add("busy");
        s.setAttribute("aria-busy", "true");
      }, 0);
    }
  });
  // back from the browser cache: no stale spinners
  window.addEventListener("pageshow", function () {
    d.querySelectorAll(".btn.busy").forEach(function (b) {
      b.classList.remove("busy");
      b.removeAttribute("aria-busy");
    });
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

  // ---- toasts: the status line after a redirect -----------------------------------------
  var toasts = d.querySelectorAll(".toast");
  toasts.forEach(function (t) {
    setTimeout(function () {
      t.classList.add("out");
      setTimeout(function () { t.remove(); }, 350);
    }, 5000);
  });
  if (toasts.length && window.history && history.replaceState) {
    var q = location.search.replace(/^\?/, "").split("&").filter(function (p) {
      return p && !/^(queued|ignored|saved)=/.test(p);
    });
    history.replaceState(history.state, "", location.pathname + (q.length ? "?" + q.join("&") : "") + location.hash);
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

  // ---- a select that shows one of several panes (the LED page's Demo card) -----------------
  d.querySelectorAll("select[data-pane-switch]").forEach(function (sel) {
    var key = sel.getAttribute("data-pane-switch");
    var f = sel.closest("form");
    var go = f && f.querySelector("button");
    if (go) go.hidden = true;
    var pick = function () {
      d.querySelectorAll('[data-pane="' + key + '"]').forEach(function (p) {
        p.hidden = p.getAttribute("data-pane-value") !== sel.value;
      });
    };
    sel.addEventListener("change", pick);
    pick();
  });

  // ---- filters, password reveal, steppers ------------------------------------------------
  d.querySelectorAll("input[data-filter]").forEach(function (inp) {
    var list = d.getElementById(inp.getAttribute("data-filter"));
    var box = inp.closest("[hidden]");
    if (box) box.hidden = false;
    if (!list) return;
    inp.addEventListener("input", function () {
      var q = inp.value.trim().toLowerCase();
      list.querySelectorAll("[data-row]").forEach(function (r) {
        r.hidden = q !== "" && r.textContent.toLowerCase().indexOf(q) < 0;
      });
    });
  });
  d.querySelectorAll(".pw .reveal").forEach(function (b) {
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
  d.querySelectorAll(".stepper").forEach(function (s) {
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
})();
