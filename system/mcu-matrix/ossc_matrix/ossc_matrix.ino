// ossc_matrix: Tux on the UNO Q's 8x13 LED matrix (OpenSource Students Club DBIT).
// v2 (2026-12-14): Tux with a blink, "OSSC" scrolling.             source: system/mcu-matrix/v2/
// v3 (2026-12-15): night mode: led_level / led_get.                source: system/mcu-matrix/v3/
// v4 (2026-12-15): Tux animations, generated from system/mcu-matrix/anim/tux.anim into anims.h:
//   - booting: Tux runs across, again and again ("boot"), until ledd says the router is up (led_mode 1 or 2);
//     without ledd, after BOOT_TIMEOUT_MS anyway. The lap is finished, then "arrive" once: Tux runs in from the
//     left and stops in the middle. Every idle animation starts and ends with Tux there (gen.py checks it), so
//     one runs into the next without a jump.
//   - idle (mode 1): "rest" (stands and blinks), now and then a random "idle" animation (peeking, waving, ...)
//   - calm (mode 2): "rest" only
//   - led_event(1): a new device joined: "heart"; led_event(2): a known device came back: "hello" (Tux waves).
//     Not while booting, not at level 0. An event cuts short what is playing: an idle animation fades out
//     (Tux may be anywhere), the event fades in from Tux at home; from "rest" (Tux already home) it starts at
//     once. A heart cuts a hello short, never the other way round; both pending: heart first, then hello;
//     events asked again while pending collapse into one.
// RPCs (Arduino_RouterBridge; called by ledd through the arduino-router):
//   led_level(int 0..7) -> int   0 = matrix off, 7 = full; scales every grey level; the level now in force
//   led_get()           -> int   the level now in force
//   led_mode(int 0..2)  -> int   0 = booting, 1 = idle with animations, 2 = idle, calm; the mode now in force
//   led_event(int)      -> int   1 = heart, 2 = hello; answers 1 if it will play, 0 if not (booting or level 0)
// Out-of-range values are refused with an RPC error. Bridge.provide() handlers run in the bridge's own thread:
// they only store atomics; loop() draws, and its waits notice the atomics every 20 ms.
// Build on the board: arduino-cli compile -b arduino:zephyr:unoq --output-dir ~/mcu-matrix/build ~/mcu-matrix/ossc_matrix
// Flash: sudo ~/mcu-matrix/flash-sketch-only ... (writes ONLY the sketch slot 0x08100000; never the loader).
#include <Arduino_RouterBridge.h>
#include "Arduino_LED_Matrix.h"
#include "anims.h"

Arduino_LED_Matrix matrix;

static const uint8_t W = 13, H = 8;
static const unsigned long BOOT_TIMEOUT_MS = 120000;  // no led_mode by then: go idle anyway
static const uint8_t MODE_BOOT = 0, MODE_IDLE = 1;  // 2 = calm: rest only

static uint8_t frame[W * H];  // the current picture at full brightness
static uint8_t shown[W * H];  // what was drawn (frame scaled to the level)

// written by the RPC handlers (bridge thread), read by loop()
static atomic_t level = ATOMIC_INIT(7);
static atomic_t mode = ATOMIC_INIT(0);
static atomic_t modeSet = ATOMIC_INIT(0);  // led_mode was called at least once
static atomic_t events = ATOMIC_INIT(0);  // EV_* bits
#define EV_HEART 1
#define EV_HELLO 2
static int drawnLevel = -1;
static int fadeMul = 7;  // 0..7: the transition fade, on top of the level
static bool arrived = false;
static unsigned long started;
static uint32_t rng = 0;

// Scale to the level, rounding up so a dim level still shows every lit pixel (7 -> unchanged, 0 -> off).
static void show() {
  int l = (int)atomic_get(&level);
  for (uint8_t i = 0; i < W * H; i++) shown[i] = (uint8_t)((frame[i] * l * fadeMul + 48) / 49);
  drawnLevel = l;
  matrix.draw(shown);
}

static void compose(const AnimStep &st) {
  for (uint8_t i = 0; i < W * H; i++) frame[i] = 0;
  for (uint8_t k = 0; k < st.n; k++) {
    const AnimLayer &ly = st.l[k];
    const AnimSprite &s = SPRITES[ly.s];
    for (int r = 0; r < s.h; r++) {
      int y = ly.y + r;
      if (y < 0 || y >= H) continue;
      for (int c = 0; c < s.w; c++) {
        int x = ly.x + c;
        uint8_t v = s.px[r * s.w + c];
        if (v && x >= 0 && x < W) frame[y * W + x] = v;
      }
    }
  }
}

// What may cut an animation short (plain defines: the Arduino builder puts its function prototypes above any
// enum declared here).
#define CUT_NONE 0
#define CUT_HEART 1  // a heart is pending
#define CUT_EVENT 2  // any event is pending

static bool bootOver() {
  if ((int)atomic_get(&mode) != MODE_BOOT) return true;
  if (!atomic_get(&modeSet) && millis() - started >= BOOT_TIMEOUT_MS) {
    atomic_set(&mode, MODE_IDLE);
    return true;
  }
  return false;
}

static bool cutNow(uint8_t cut) {
  if (cut == CUT_NONE || atomic_get(&level) == 0) return false;
  long e = (long)atomic_get(&events);
  return cut == CUT_HEART ? (e & EV_HEART) != 0 : e != 0;
  return false;
}

// delay() that redraws as soon as the level changes (an RPC arrived), so "off" is immediate.
// false: cut short.
static bool wait(unsigned long ms, uint8_t cut) {
  unsigned long start = millis();
  while (millis() - start < ms) {
    if ((int)atomic_get(&level) != drawnLevel) show();
    if (cutNow(cut)) return false;
    delay(20);
  }
  return true;
}

static bool play(uint8_t a, uint8_t cut) {
  const Anim &an = ANIMS[a];
  for (uint16_t i = 0; i < an.n; i++) {
    compose(an.steps[i]);
    show();
    if (!wait(an.steps[i].ms, cut)) return false;
  }
  return true;
}

// The whole picture fades out (to 0) or in (from 0) in about 1/4 s: the transition into an event.
static void fade(bool in) {
  static const uint8_t OUT[4] = {5, 3, 1, 0}, IN[4] = {1, 3, 5, 7};
  for (uint8_t k = 0; k < 4; k++) {
    fadeMul = in ? IN[k] : OUT[k];
    show();
    delay(60);
  }
  fadeMul = 7;
}

// Play the pending events, heart first. away: Tux was cut away from home (fade out, fade the event in).
static bool runEvents(bool away) {
  bool any = false;
  for (;;) {
    long e = (long)atomic_get(&events);
    if (!e) return any;
    if (atomic_get(&level) == 0) {  // asked, then the matrix went off: dropped
      atomic_set(&events, 0);
      return any;
    }
    long bit = (e & EV_HEART) ? EV_HEART : EV_HELLO;
    uint8_t a = bit == EV_HEART ? ANIM_HEART : ANIM_HELLO;
    atomic_and(&events, ~bit);
    if (away) {
      fade(false);
      compose(ANIMS[a].steps[0]);
      fade(true);
    }
    away = !play(a, bit == EV_HELLO ? CUT_HEART : CUT_NONE);  // a hello cut by a heart: fade into the heart
    any = true;
  }
}

static uint32_t nextRandom() {  // xorshift32
  rng ^= rng << 13;
  rng ^= rng >> 17;
  rng ^= rng << 5;
  return rng;
}

// RPC handlers (bridge thread): store only; never touch the matrix here.
static RpcResponseWrapper<int> ledLevel(int l) {
  RpcResponseWrapper<int> out((int)atomic_get(&level));
  if (l < 0 || l > 7) return out.throw_err(MALFORMED_CALL_ERR, "led_level: level must be 0..7");
  atomic_set(&level, l);
  if (l == 0) atomic_set(&events, 0);
  out.output = l;
  return out;
}

static int ledGet() { return (int)atomic_get(&level); }

static RpcResponseWrapper<int> ledMode(int m) {
  RpcResponseWrapper<int> out((int)atomic_get(&mode));
  if (m < 0 || m > 2) return out.throw_err(MALFORMED_CALL_ERR, "led_mode: 0 boot, 1 idle, 2 calm");
  atomic_set(&mode, m);
  atomic_set(&modeSet, 1);
  out.output = m;
  return out;
}

static RpcResponseWrapper<int> ledEvent(int e) {
  RpcResponseWrapper<int> out(0);
  if (e != 1 && e != 2) return out.throw_err(MALFORMED_CALL_ERR, "led_event: 1 = heart, 2 = hello");
  if ((int)atomic_get(&mode) == MODE_BOOT || atomic_get(&level) == 0) return out;
  atomic_or(&events, e == 1 ? EV_HEART : EV_HELLO);
  out.output = 1;
  return out;
}

void setup() {
  started = millis();
  matrix.begin();
  matrix.setGrayscaleBits(3);  // values 0..7
  compose(ANIMS[ANIM_BOOT].steps[0]);
  show();
  if (Bridge.begin()) {
    Bridge.provide("led_level", ledLevel);
    Bridge.provide("led_get", ledGet);
    Bridge.provide("led_mode", ledMode);
    Bridge.provide("led_event", ledEvent);
  }
}

void loop() {
  static uint8_t lastIdle = 255;
  static uint8_t rests = 0;
  if (!bootOver()) {
    play(ANIM_BOOT, CUT_NONE);  // a whole lap: Tux runs off the right edge, then "arrive" brings him in from the left
    return;
  }
  if (!arrived) {
    arrived = true;
    rng = (uint32_t)micros() ^ 0x9E3779B9u;  // the boot's length varies: a different sequence each time
    if (rng == 0) rng = 1;
    play(ANIM_ARRIVE, CUT_NONE);
  }
  if (runEvents(false)) return;  // asked during "arrive": Tux is home
  if (!play(ANIM_REST, CUT_EVENT)) {  // Tux is home: the event starts at once
    runEvents(false);
    return;
  }
  if ((int)atomic_get(&mode) != MODE_IDLE) return;
  if (rests > 0) {
    rests--;
    return;
  }
  uint8_t k = (uint8_t)(nextRandom() % IDLE_COUNT);
  if (IDLE_COUNT > 1 && k == lastIdle) k = (uint8_t)((k + 1) % IDLE_COUNT);
  lastIdle = k;
  if (!play(IDLE_ANIMS[k], CUT_EVENT)) {  // Tux may be anywhere (off screen, a mini ball...): fade over
    runEvents(true);
    return;
  }
  rests = (uint8_t)(nextRandom() % 3);  // 0..2 more rests (7 s each) before the next one
}
