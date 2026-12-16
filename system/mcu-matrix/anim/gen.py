#!/usr/bin/env python3
"""Turn tux.anim into the sketch's frame tables and a browser preview.

  python3 gen.py                       writes ../ossc_matrix/anims.h, preview.html next to this file and
                                       crates/ledd/src/anims.rs (what led_play can play, for the admin page)
  python3 gen.py --check               parse and validate only; print each animation's length
  python3 gen.py --header H --preview P   other output paths

No dependencies beyond the standard library. The format is described at the top of tux.anim.
"""
import json
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
W, H = 13, 8
PIX = {".": 0, "d": 2, "b": 4, "Y": 7, "#": 7}
PIX.update({str(i): i for i in range(8)})
REQUIRED = ("boot", "arrive", "rest", "heart", "hello")
# Tux's home pose: every idle animation starts and ends with a Tux sprite here, so one runs into the next smoothly
HOME = (2, 0)


class AnimError(Exception):
    pass


def parse(text):
    sprites, anims, order = {}, {}, []
    # comments are whole lines starting with '#' outside sprites (inside a sprite, '#' is a lit pixel)
    lines = [(n + 1, l.rstrip()) for n, l in enumerate(text.splitlines())]
    i = 0

    def err(n, msg):
        raise AnimError(f"line {n}: {msg}")

    def content(line):
        s = line.strip()
        return "" if s.startswith("#") or not s else s

    while i < len(lines):
        n, raw = lines[i]
        s = content(raw)
        i += 1
        if not s:
            continue
        words = s.split()
        if words[0] == "sprite" and len(words) == 2:
            name = words[1]
            if name in sprites:
                err(n, f"sprite {name} defined twice")
            rows = []
            while True:
                if i >= len(lines):
                    err(n, f"sprite {name}: no end")
                m, r = lines[i]
                i += 1
                r = r.strip()
                if r == "end":
                    break
                if not r:
                    err(m, f"sprite {name}: empty row")
                bad = [c for c in r if c not in PIX]
                if bad:
                    err(m, f"sprite {name}: unknown pixel {bad[0]!r}")
                rows.append([PIX[c] for c in r])
            if not rows or len({len(r) for r in rows}) != 1:
                err(n, f"sprite {name}: rows must all have the same width")
            w, h = len(rows[0]), len(rows)
            if w > W or h > H:
                err(n, f"sprite {name}: {w}x{h} is larger than {W}x{H}")
            sprites[name] = {"w": w, "h": h, "px": [p for r in rows for p in r]}
        elif words[0] == "anim" and len(words) in (2, 3):
            name = words[1]
            if name in anims:
                err(n, f"anim {name} defined twice")
            if len(words) == 3 and words[2] != "idle":
                err(n, f"anim {name}: unknown flag {words[2]!r} (only 'idle')")
            body = []
            depth = 1
            while True:
                if i >= len(lines):
                    err(n, f"anim {name}: no end")
                m, r = lines[i]
                i += 1
                r = content(r)
                if not r:
                    continue
                if r.split()[0] == "repeat":
                    depth += 1
                elif r == "end":
                    depth -= 1
                    if depth == 0:
                        break
                body.append((m, r))
            steps = expand(body, sprites, err)
            if not steps:
                err(n, f"anim {name}: no steps")
            anims[name] = {"idle": len(words) == 3, "steps": steps}
            order.append(name)
        else:
            err(n, f"expected 'sprite NAME' or 'anim NAME [idle]', got {s!r}")
    for r in REQUIRED:
        if r not in anims:
            raise AnimError(f"anim {r!r} is required (the sketch plays it)")
    if not any(a["idle"] for a in anims.values()):
        raise AnimError("no idle animation")
    for nm, a in anims.items():
        if not (a["idle"] or nm in ("arrive", "heart", "hello")):
            continue
        # events fade in from their first frame: they start at home too
        ends = [("start", a["steps"][0])] if a["idle"] or nm in ("heart", "hello") else []
        ends.append(("end", a["steps"][-1]))
        for which, st in ends:
            if not any(l[0].startswith("tux") and (l[1], l[2]) == HOME for l in st["l"]):
                raise AnimError(f"anim {nm}: must {which} with Tux at home ({HOME[0]},{HOME[1]}), for smooth transitions")
    return sprites, anims, order


def faded(sprites, name, lvl):
    """The sprite with every pixel scaled to at most lvl (rounded up, as the sketch's brightness)."""
    if lvl == 7:
        return name
    fn = f"{name}__{lvl}"
    if fn not in sprites:
        s = sprites[name]
        sprites[fn] = {"w": s["w"], "h": s["h"], "px": [(v * lvl + 6) // 7 for v in s["px"]]}
    return fn


def layer(tok, sprites, err, n):
    """SPR@X,Y or SPR@X,Y/L (L 1..7: faded)."""
    if "@" not in tok:
        err(n, f"{tok!r}: expected SPRITE@X,Y")
    name, at = tok.split("@", 1)
    if name not in sprites:
        err(n, f"unknown sprite {name!r} (sprites must come before the animations using them)")
    lvl = 7
    if "/" in at:
        at, l = at.split("/", 1)
        if not l.isdigit() or not 1 <= int(l) <= 7:
            err(n, f"{tok!r}: fade level is 1..7")
        lvl = int(l)
    x, y = point(at, err, n)
    return [faded(sprites, name, lvl), x, y]


def point(s, err, n):
    try:
        x, y = (int(v) for v in s.split(","))
    except ValueError:
        err(n, f"{s!r}: expected X,Y")
    if not (-64 <= x <= 64 and -64 <= y <= 64):
        err(n, f"{s!r}: out of range")
    return x, y


def ms_of(s, err, n):
    try:
        v = int(s)
    except ValueError:
        err(n, f"{s!r}: expected a time in ms")
    if not 1 <= v <= 60000:
        err(n, f"{v} ms: use 1..60000")
    return v


def expand(body, sprites, err):
    steps = []
    i = 0
    while i < len(body):
        n, s = body[i]
        i += 1
        w = s.split()
        if w[0] == "repeat":
            if len(w) != 2 or not w[1].isdigit() or not 1 <= int(w[1]) <= 50:
                err(n, "repeat N: N is 1..50")
            # the block runs to the matching end
            depth, j = 1, i
            while j < len(body):
                ww = body[j][1].split()
                if ww[0] == "repeat":
                    depth += 1
                elif body[j][1] == "end":
                    depth -= 1
                    if depth == 0:
                        break
                j += 1
            inner = expand(body[i:j], sprites, err)
            steps += inner * int(w[1])
            i = j + 1
        elif w[0] == "end":
            err(n, "end without repeat")
        elif w[0] == "pong":
            # pong MS SPR X,Y DX,DY N: SPR bounces between two paddles (sprite "paddle") that follow it
            if len(w) != 6 or not w[5].isdigit() or not 1 <= int(w[5]) <= 500:
                err(n, "expected: pong MS SPR X,Y DX,DY N (N 1..500)")
            ms = ms_of(w[1], err, n)
            if w[2] not in sprites or "paddle" not in sprites:
                err(n, f"pong needs sprites {w[2]!r} and 'paddle'")
            b, pd = sprites[w[2]], sprites["paddle"]
            x, y = point(w[3], err, n)
            dx, dy = point(w[4], err, n)
            xmin, xmax, ymax = pd["w"], W - pd["w"] - b["w"], H - b["h"]
            if not (xmin <= x <= xmax and 0 <= y <= ymax) or abs(dx) != 1 or abs(dy) > 1:
                err(n, "pong: start inside the court, DX = +-1, DY = -1..1")
            for _ in range(int(w[5])):
                cy = y + b["h"] // 2 - pd["h"] // 2
                py = max(0, min(H - pd["h"], cy))
                # the paddle on the side the ball moves to follows it; the other one lags one row behind
                lag = max(0, min(H - pd["h"], cy - dy))
                lp, rp = (py, lag) if dx < 0 else (lag, py)
                steps.append({"ms": ms, "l": [["paddle", 0, lp], ["paddle", W - pd["w"], rp], [w[2], x, y]]})
                if not xmin <= x + dx <= xmax:
                    dx = -dx
                if not 0 <= y + dy <= ymax:
                    dy = -dy
                x, y = x + dx, y + dy
        elif w[0] == "move":
            # move MS A[,B..] X0,Y0 -> X1,Y1 [+ SPR@X,Y ...]
            if len(w) < 6 or w[4] != "->":
                err(n, "expected: move MS A[,B..] X0,Y0 -> X1,Y1 [+ SPR@X,Y ...]")
            ms = ms_of(w[1], err, n)
            names = w[2].split(",")
            for nm in names:
                if nm not in sprites:
                    err(n, f"unknown sprite {nm!r}")
            x0, y0 = point(w[3], err, n)
            x1, y1 = point(w[5], err, n)
            extra = []
            if len(w) > 6:
                if w[6] != "+" or len(w) == 7:
                    err(n, "after the end point: + SPR@X,Y ...")
                extra = [layer(t, sprites, err, n) for t in w[7:]]
            k = max(abs(x1 - x0), abs(y1 - y0))
            for t in range(k + 1):
                x = x0 + round((x1 - x0) * t / k) if k else x0
                y = y0 + round((y1 - y0) * t / k) if k else y0
                steps.append({"ms": ms, "l": extra + [[names[t % len(names)], x, y]]})
        else:
            ms = ms_of(w[0], err, n)
            if w[1:] == ["-"]:
                steps.append({"ms": ms, "l": []})
            elif len(w) < 2:
                err(n, "expected: MS SPR@X,Y ... or MS -")
            else:
                steps.append({"ms": ms, "l": [layer(t, sprites, err, n) for t in w[1:]]})
    return steps


def header(sprites, anims, order, src):
    names = list(sprites)
    idx = {nm: k for k, nm in enumerate(names)}
    max_layers = max(max((len(s["l"]) for s in a["steps"]), default=0) for a in anims.values())
    max_layers = max(max_layers, 1)
    out = [
        f"// Generated by system/mcu-matrix/anim/gen.py from {src}: do not edit, edit the .anim file and run gen.py.",
        "#pragma once",
        "#include <stdint.h>",
        "",
        f"#define ANIM_MAX_LAYERS {max_layers}",
        "struct AnimSprite { uint8_t w, h; const uint8_t *px; };  // px: w*h levels 0..7, row by row",
        "struct AnimLayer { uint8_t s; int8_t x, y; };",
        "struct AnimStep { uint16_t ms; uint8_t n; AnimLayer l[ANIM_MAX_LAYERS]; };",
        "struct Anim { const AnimStep *steps; uint16_t n; };",
        "",
    ]
    for nm in names:
        s = sprites[nm]
        out.append(f"static const uint8_t PX_{nm}[{s['w'] * s['h']}] = {{{', '.join(map(str, s['px']))}}};")
    out.append("static const AnimSprite SPRITES[] = {")
    for nm in names:
        s = sprites[nm]
        out.append(f"  {{{s['w']}, {s['h']}, PX_{nm}}},  // {idx[nm]} {nm}")
    out.append("};")
    out.append("")
    for nm in order:
        out.append(f"static const AnimStep ST_{nm}[] = {{")
        for st in anims[nm]["steps"]:
            ls = ", ".join(f"{{{idx[l[0]]}, {l[1]}, {l[2]}}}" for l in st["l"]) or "{0, 0, 0}"
            out.append(f"  {{{st['ms']}, {len(st['l'])}, {{{ls}}}}},")
        out.append("};")
    out.append("static const Anim ANIMS[] = {")
    for k, nm in enumerate(order):
        out.append(f"  {{ST_{nm}, {len(anims[nm]['steps'])}}},  // {k} {nm}")
    out.append("};")
    for k, nm in enumerate(order):
        out.append(f"#define ANIM_{nm.upper()} {k}")
    idle = [nm for nm in order if anims[nm]["idle"]]
    out.append(f"static const uint8_t IDLE_ANIMS[] = {{{', '.join('ANIM_' + nm.upper() for nm in idle)}}};")
    out.append(f"#define IDLE_COUNT {len(idle)}")
    out.append(f"#define ANIM_COUNT {len(order)}")
    return "\n".join(out) + "\n"


# Button labels on the admin page (ledd's status); the rest: the name with spaces, capitalised.
LABELS = {"boot": "Boot run", "heart": "Heart (new device)", "hello": "Hello wave (device back)",
          "peek_left": "Peek left", "peek_up": "Peek up", "peek_right": "Peek right", "spin": "Spin round",
          "lookaround": "Look around", "pong": "Ping-pong", "rock": "Rock guitar", "fish": "Fish snack",
          "snow": "Snowfall", "trip": "Trip over", "bonk": "Bonk the wall"}
# Not offered: "rest" is what plays between them anyway.
NOT_PLAYABLE = ("rest",)


def label(nm):
    return LABELS.get(nm, nm.replace("_", " ").capitalize())


def rust(anims, order, src_name):
    out = [f"//! Generated by system/mcu-matrix/anim/gen.py from {src_name}: do not edit.",
           "",
           "/// What `led_play` can play (sketch v6): (name, id in the sketch's ANIMS, button label).",
           "pub const PLAYABLE: &[(&str, u8, &str)] = &["]
    for k, nm in enumerate(order):
        if nm not in NOT_PLAYABLE:
            out.append(f'    ("{nm}", {k}, "{label(nm)}"),')
    out.append("];")
    return "\n".join(out) + "\n"


def preview(sprites, anims, order, template):
    data = {"w": W, "h": H, "sprites": sprites, "order": order,
            "anims": {nm: {"idle": anims[nm]["idle"], "steps": anims[nm]["steps"]} for nm in order}}
    js = json.dumps(data, separators=(",", ":")).replace("</", "<\\/")
    return template.replace("/*ANIM_DATA*/null", js)


def main(argv):
    src = os.path.join(HERE, "tux.anim")
    hdr = os.path.join(HERE, "..", "ossc_matrix", "anims.h")
    prv = os.path.join(HERE, "preview.html")
    rs = os.path.join(HERE, "..", "..", "..", "crates", "ledd", "src", "anims.rs")
    check = False
    a = list(argv)
    while a:
        f = a.pop(0)
        if f == "--check":
            check = True
        elif f in ("--header", "--preview", "--source") and a:
            v = a.pop(0)
            if f == "--header":
                hdr = v
            elif f == "--preview":
                prv = v
            else:
                src = v
        else:
            print(__doc__, file=sys.stderr)
            return 2
    try:
        with open(src, encoding="utf-8") as f:
            sprites, anims, order = parse(f.read())
    except AnimError as e:
        print(f"gen.py: {os.path.basename(src)}: {e}", file=sys.stderr)
        return 1
    for nm in order:
        a_ = anims[nm]
        print(f"{nm:12} {len(a_['steps']):4} frames {sum(s['ms'] for s in a_['steps']) / 1000:6.1f} s{'  idle' if a_['idle'] else ''}")
    if check:
        return 0
    with open(hdr, "w", encoding="utf-8") as f:
        f.write(header(sprites, anims, order, os.path.basename(src)))
    with open(os.path.join(HERE, "preview.template.html"), encoding="utf-8") as f:
        tpl = f.read()
    with open(prv, "w", encoding="utf-8") as f:
        f.write(preview(sprites, anims, order, tpl))
    with open(rs, "w", encoding="utf-8") as f:
        f.write(rust(anims, order, os.path.basename(src)))
    print(f"wrote {os.path.relpath(hdr)}, {os.path.relpath(prv)} and {os.path.relpath(rs)}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
