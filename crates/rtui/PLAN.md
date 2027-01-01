# rtui v2 — a rich terminal dashboard for the OSSC Router

**Goal:** turn `crates/rtui` into a full, good-looking terminal UI that mirrors the web dashboard
(`crates/rdash`) — smooth graphs, icons, a proper header, themes, optional character art and even a
background image — not the plain first-pass skin that exists now. Think *btop / k9s / lazygit* class,
not a status printout. Runs over SSH on the router.

This file is the handoff for continuing in a fresh chat (ideally Opus 5.6). It is self-contained: read
it top to bottom, then start at Phase 0.

---

## 1. Where things stand right now (2026-12-31)

**Phases 0 to 4 are done, and of Phase 5 the pictures of the strip** (Kitty graphics only: no sixel, no iTerm2 images, no
wallpaper). Not committed. On the board (Phase 7); the server's window is left, steps in `docs/MORNING-CHECKLIST.md`.

| Part | What it is |
|------|-----------|
| `src/status.rs` | reads the status files (`Router`): what is new since the last look is a `Look`; limits every number that comes in |
| `src/sample.rs` | counts: rates, minutes, devices, from one `Look` after the other |
| `src/remote.rs` | `--feed` (the router's side: looks and sends, nothing else) and `--ssh HOST` (this side; connects again by itself) |
| `src/app.rs`, `src/view/` | what is shown and what the keys do; pages Overview, Devices, History, Services, Tux; the settings panel |
| `src/settings.rs` | one table (`ENTRIES`) for the panel, the file and `--set`; the file is changed line by line and replaced whole |
| `src/graph.rs`, `src/theme.rs` | graphs of solid bars (eighth blocks); ten themes and 15 colours of one's own, icons or not |
| `src/scene/world.rs`, `tux.rs`, `dark.rs`, `knight.rs`, `art.rs` | the web dashboard's strip, written again in Rust: 58 acts to play by hand, and all that comes by itself. Must stay pixel by pixel what the web page draws |
| `src/scene/mod.rs` (`Strip`), `stage.rs`, `camera.rs` | what comes next; the strip's clock, size and output; the piece of the street that is seen (all of it, except block characters at size large). A mistake in it ends the strip, never the numbers |
| `src/scene/smooth.rs`, `tiles.rs`, `kitty.rs` | outlines followed and cut smooth; the picture in tiles of which only the changed ones are sent; an own small PNG writer |
| `src/scene/paint.rs` | octants, quadrants or letters where there are no pictures |
| `src/term.rs`, `src/main.rs` | the terminal, its way back on every exit, options, main loop |

**No script engine, ever** (the user's rule): the acts are `async fn`s, one frame ends at each `frame().await`. A new act on
the web page has to be ported by hand to `src/scene/`.

How the port was checked: the original `scene.js` and the port ran side by side on the same random numbers, outside the
repository: every act at four widths, and long runs with random router events; no pixel was different.

**The look was rebuilt on 2026-12-31** after the user called the first version below average: solid graphs instead of braille,
big digits, quiet boxes, a bottom line with the keys of the page, short notes after a key, clickable headings and keys, a line
about each act. Judge it from captures of a real Ghostty window, at 74x40 first (the user's window manager gives a new window
half the screen), then 150x41 and 80x24.

**Third round, the same evening** ("far better", but the art still a little too pixelated; more to do with it, more to choose,
as few resources as possible, and **on the router above all**): smooth outlines, camera, settings, a strip that can be clicked,
and the split into two computers. (The camera is gone again, see below.) `auto` shapes are the finest where another computer draws and smooth where the router does.

Measured on the Mac (`results/2026-12-31-rtui.txt`): the router's side of `--ssh` takes about 0.5 ms of CPU a second, 0.6 KB/s
and 2.3 MB; drawing on the router 7 to 11 ms, 27 to 54 KB/s and 6 MB. The computer that draws: 1 to 3 % of a core, 6 to 7 MB.
To compare speed use the time per picture on identical
frames; CPU percentages move by a factor of two with whatever else the Mac does.

**Fourth round, the same evening** ("why is he right at my face", "things are going everywhere", "half cooked"): the zoom and
the camera were a mistake. The strip shows the whole street, still, in a quarter of the window's height and at most 10 rows
(`tux.size` at 168x42: small 7, medium 10, large 14). `tux.effects = calm` is the usual: no shaking, and a sudden light comes up over some frames
(`World::draw`, the last lines); `full` is what the web page does, and what the comparison with it uses. A chosen fight is no
longer ended by real ads. Only block characters at size large still have a camera. The user's verdict: "looks good". The one in
the armour is called **Berserker** (their choice; the settings still understand the first name).

**On the router since 2026-12-31 19:34** (their decisions, the same evening): it opens by itself at
every ssh login while the board is a router (`system/router/rtui-login.sh`, `sudo deploy terminal`), so nothing of it runs
while nobody looks. Drawing there costs about 13 % of one core (6.9 % at 6 pictures a second), the feed 0.1 %. On the server's
monitor a terminal window with `rtui --ssh` takes the place of the web page
(`system/server/router-screen install`; `--ssh-config FILE` is there for it, and the interval goes over the line because its key
may only run `rtui --feed`). That one is still to do (by the user, on the server).
The web page is switched off, not deleted (`sudo deploy dashboard-off`).

**Fifth round, 2027-01-01** ("the animations lack gravity and weight"): calm had taken the shaking away, the web page's own is one dot,
too little in a strip this low, and sparks hardly fell. `src/scene/weight.rs` makes a picture of `World::shake` (how hard something
hit): stop, shake, wave, debris, dust, cracks. `tux.effects`: strong (the usual), calm, full (the web page's, pixel by pixel, which is
what a comparison with it needs). On the router since the same day. To look at it: `FILM=DIR ACTS="Slam,Launcher" cargo test --release -p rtui film -- --ignored`.

What is below is the original plan, kept for its reasons.

---

## 2. The vision (what "rich" means here)

A terminal can do far more than boxes. Target features, roughly in order of payoff:

1. **Smooth graphs** — braille-cell line charts (2×4 subpixel resolution per cell) for live download/upload
   and for the in-memory history, instead of a one-row block sparkline. Per-device mini-graphs too.
2. **Gauges & meters** — ratatui `Gauge`/`LineGauge` for cpu/mem/temp with the web's green→yellow→red ramp.
3. **A real header** — a FIGlet / ASCII-art banner ("OSSC ROUTER") + live state dot, clock, uptime, ping.
4. **Icons** — Nerd Font glyphs (wifi, device, thermometer, shield, up/down arrows) **with an ASCII
   fallback** when the font/terminal can't show them (detect, or a `--ascii` flag).
5. **Themes** — a small theme system (truecolor), with a palette that matches the web dashboard, including
   the Berserker look the user likes (memory `rdash-dashboard-status`, `dashboard-art-taste`).
6. **Layout / navigation** — a responsive grid that reflows on resize; tabbed views
   (Overview · Devices · History · Services), keyboard nav (and mouse if easy), `q`/Ctrl-C to quit,
   a key to cycle themes, a key to pause.
7. **Character art panel** — port the web's animated scene (the Tux / Berserk homage) to the terminal as
   half-block (`▀`, 2× vertical res) or braille art. Optional, behind a key/flag. Honor the user's taste
   rule: homages must be full redraws with their own silhouette/world/moves (memory `dashboard-art-taste`).
8. **Images / "wallpaper"** — real inline images via the Kitty graphics protocol / sixel / iTerm2 inline
   images (crate: `ratatui-image`), for a logo or a background, **with capability detection and an ASCII
   fallback**. Note: images render in the *local* terminal emulator, so over SSH this needs the user's Mac
   terminal (iTerm2 / Kitty / WezTerm) to support it — plan for graceful absence.

Everything degrades gracefully: on a dumb terminal it's still a clean boxes-and-text dashboard.

---

## 3. Architecture decision

**Adopt `ratatui` + `crossterm`.** Rationale:
- It's the standard Rust TUI stack; gives layout, widgets (Table, Gauge, Chart/Canvas with braille,
  Tabs, Paragraph, Scrollbar), resize, and mouse/keys for free. Building all that by hand (as `ui.rs`/
  `term.rs` do now) is weeks of work for a worse result.
- Cross-compiles cleanly to `aarch64-unknown-linux-gnu` (crossterm is pure-ish, no exotic C deps).
- The earlier "keep it tiny, no framework" choice was made when the priority was a minimal board binary.
  The user has now explicitly chosen richness over binary size. Binary grows to ~1–2 MB — fine for the board.
- **The data engine (`status.rs`, `sample.rs`, `fmt.rs`) is framework-independent and stays.** Only the
  rendering/terminal layer changes. No work is thrown away.

Keep `--once` working (plain, ANSI-stripped snapshot for scripts/pipes) by rendering the `View` to text
without the TUI event loop.

### Dependencies to add (check latest versions at build time)
- `ratatui` (pulls `crossterm`), or `ratatui` + explicit `crossterm`.
- Optional, by phase: `ratatui-image` (Kitty/sixel/iTerm2 images), a FIGlet crate (or embed one font and
  render it ourselves — simplest is a tiny embedded font), `chrono`? no — use the existing time handling.
- Follow repo conventions: pin sensibly, prefer workspace deps where shared, keep features minimal.
  **Never run `cargo fmt`** (memory `no-cargo-fmt`; repo isn't rustfmt-clean).

---

## 4. Phased plan

Each phase ends green on **all** of: `cargo test --workspace`,
`cargo clippy --workspace --all-targets -- -D warnings`, and the aarch64 build
(`cargo zigbuild -p rtui --release --target aarch64-unknown-linux-gnu.2.36`). Build incrementally.

- **Phase 0 — ratatui scaffold at parity.** Add ratatui/crossterm. New `app.rs` (state) + `view/` module.
  Replace `term.rs` with a crossterm terminal guard (raw mode, alt screen, restore on drop/panic/signal —
  the current `term.rs` has the right behaviours to preserve). Port the existing four panels to ratatui
  `Block`+widgets so it looks at least as good as today. Keep `--once`. Delete `ui.rs`/`term.rs` once
  replaced. Keep all unit tests passing (they test the data layer, which is unchanged).

- **Phase 1 — graphs & gauges.** Braille `Chart`/`Canvas` for live down/up over the rolling history;
  `Gauge` for cpu/mem/temp with the green→yellow→red ramp; signal bars for devices. This alone makes it
  look serious.

- **Phase 2 — layout, tabs, nav, theme.** Responsive constraint-based layout mirroring the web grid.
  Tabbed views (Overview / Devices / History / Services). Keyboard (tab switch, theme cycle, pause, quit)
  and mouse. A `Theme` struct (truecolor) with 2–3 themes incl. the Berserker palette; `--theme`.

- **Phase 3 — typography & icons.** FIGlet/ASCII-art header banner. Nerd Font glyphs with ASCII fallback
  (`--ascii` or auto-detect). Polish spacing/alignment at several widths.

- **Phase 4 — character art panel (optional).** Port the web scene to half-block/braille art, behind a key.
  Respect the art-taste rule (full redraw, own silhouette/world/moves — a recoloured Tux was rejected).

- **Phase 5 — images / wallpaper (optional, flashy).** `ratatui-image`: detect Kitty/sixel/iTerm2 support,
  show a logo/background when available, fall back to ASCII otherwise. Document the SSH/local-terminal caveat.

- **Phase 6 — history source.** For now, history is the in-memory rolling buffer the sampler already keeps
  (fills as rtui runs). If a true 24h history (like the web's `/api/day`) is wanted later, decide between:
  rtui keeping a longer buffer, a small shared history file, or reading rdash — but rdash's API is
  firewall-locked to the monitor server, so a file or longer buffer is likelier. Leave as a later option.

- **Phase 7 — put it on the board.** Needs the user's go-ahead (board safety rules) and the board back from
  being lent out. Decide delivery: just `scp` the aarch64 binary and run over SSH (simplest, no systemd),
  or add it to `system/deploy` (power-cut-safe `put`/`place`/`swap_in`, never bare `cp`; end with `sync`).
  Then update `docs/OSSC-ROUTER.md` and the checklist (memory `keep-docs-updated`).

---

## 5. Guardrails (from AGENTS.md + project memory — do not break)

- **Green everywhere, every phase:** `cargo test --workspace`; clippy clean on host **and** aarch64;
  release builds. Split slow commands to run in parallel; keep measuring scripts ~1 min.
- **Never run `cargo fmt`** (rewrites 41 files; repo isn't rustfmt-clean).
- **Status files are a contract** (`docs/status-files.md`): additive changes only. rtui only *reads* them.
- **No `unsafe`** unless unavoidable (crossterm removes the need for the current hand-rolled FFI).
- **Commit/push only when asked.** No `Co-authored-by:` trailer, for a person or an AI, unless the user asks. Public repo `OSSC-DBIT/routinoq`: no device
  MACs/names, chat ids, the server's addresses/account, saved Wi-Fi names, or secrets. rtui shows no
  names/MACs/IPs by design — keep it that way.
- **Board safety:** ask before any board change (installs, units, deploy). Board has no RTC (tolerate clock
  jumps — the monotonic-clock staleness logic already does). Power cuts normal → power-cut-safe deploy only.
  Board is currently lent out as a desktop; `switch-mode` brings the router back.
- **After any change, update `docs/OSSC-ROUTER.md`** and the checklist.

---

## 6. How to build / test / run

```sh
cargo test -p rtui
cargo clippy -p rtui --all-targets -- -D warnings
cargo zigbuild -p rtui --release --target aarch64-unknown-linux-gnu.2.36   # board binary
cargo run -p rtui                 # live dashboard on your Mac terminal (q to quit)
cargo run -p rtui -- --once       # one plain snapshot
```

To see it with realistic data without the board, point the env roots at a fake `/run` tree
(`RTUI_RUN`, `RTUI_PROC`, `RTUI_SYS`) — see the fixtures the tests build in `sample.rs::tests`, or the
throwaway tree used during the first build. On the board it just reads `/run`, `/proc`, `/sys` directly.

---

## 7. First questions to resolve in the new chat

1. **Which terminal does the user run on the Mac?** (iTerm2 / Kitty / WezTerm / Terminal.app / Ghostty)
   — decides whether images/wallpaper (Phase 5) are possible and which protocol.
2. **Nerd Font installed?** If not, default to ASCII icons (and optionally suggest installing one).
3. **How far to go:** is the animation scene (Phase 4) and the image/wallpaper (Phase 5) wanted, or is a
   great graphs+gauges+themes dashboard (Phases 0–3) enough for v1?
4. **Theme:** match the current web look, or a specific one (Berserker)?
5. **Confirm ratatui is acceptable** (vs. staying fully hand-rolled). Recommended: yes.

Start at Phase 0.
