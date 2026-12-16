// ossc_matrix: Tux on the UNO Q's 8x13 LED matrix (OpenSource Students Club DBIT).
// v2 (2026-12-14): Tux with a blink, "OSSC" scrolling.             source: system/mcu-matrix/v2/
// v3 (2026-12-15): night mode: led_level / led_get.                source: system/mcu-matrix/v3/
// v5 (2026-12-15): the 16x2 LCD: lcd_text. v5.1 (2026-12-16): 8 own characters (mini Tux, bar cells), codes 1..8
// and 0x7F (full block) passed through. v5.2: the LCD's Tux is animated (blinks, looks, waves, waddles, hops).
// v6 (2026-12-16): demos from the admin page: led_play (any animation on the matrix), lcd_tux (a move of the LCD's
// Tux).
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
//   lcd_text(str, str)  -> int   the two lines for the 16x2 LCD (v5): the LCD's I2C address if one is attached,
//                                0 if none, -1 if the previous text is still being taken (try again)
//   led_play(int)       -> int   (v6) play animation N of anims.h (not "rest") as an event: after the heart and
//                                the hello, cut short by any later event; "boot" is a lap, then "arrive".
//                                1 if it will play, 0 if not (booting or level 0)
//   lcd_tux(int 1..5)   -> int   (v6) the LCD's Tux: 1 blinks, 2 looks around, 3 waves, 4 waddles, 5 hops (then
//                                he carries on as usual); the LCD's address, 0 if none
// LCD (v5): an HD44780 16x2 with a PCF8574 backpack on the SDA/SCL pins next to AREF (Wire = I2C2, PB11/PB10),
// powered from 3.3V. Found by address (0x27, 0x3F, then the rest of 0x20-0x27/0x38-0x3F), looked for again
// every 10 s while missing; a failed write drops it. Shows "OSSC Router / Starting..." until ledd sends text.
// Only changed characters are rewritten, from loop() (never from the bridge thread). The backlight follows the
// matrix: off at level 0. In the text '{' is a down arrow, '}' an up arrow, '|' a heart, '`' a degree sign.
// Out-of-range values are refused with an RPC error. Bridge.provide() handlers run in the bridge's own thread:
// they only store atomics; loop() draws, and its waits notice the atomics every 20 ms.
// Build on the board: arduino-cli compile -b arduino:zephyr:unoq --output-dir ~/mcu-matrix/build ~/mcu-matrix/ossc_matrix
// Flash: sudo ~/mcu-matrix/flash-sketch-only ... (writes ONLY the sketch slot 0x08100000; never the loader).
#include <Arduino_RouterBridge.h>
#include "Arduino_LED_Matrix.h"
#include "anims.h"
#include <Wire.h>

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
#define EV_PLAY 4
static atomic_t playReq = ATOMIC_INIT(0);  // led_play: the animation + 1
static atomic_t tuxReq = ATOMIC_INIT(0);   // lcd_tux: the move
static int drawnLevel = -1;
static int fadeMul = 7;  // 0..7: the transition fade, on top of the level
static void lcdService();  // the LCD's upkeep, from wait()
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
    lcdService();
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
    long bit = (e & EV_HEART) ? EV_HEART : (e & EV_HELLO) ? EV_HELLO : EV_PLAY;
    uint8_t a = bit == EV_HEART ? ANIM_HEART : bit == EV_HELLO ? ANIM_HELLO : (uint8_t)(atomic_get(&playReq) - 1);
    atomic_and(&events, ~bit);
    if (away) {
      fade(false);
      compose(ANIMS[a].steps[0]);
      fade(true);
    }
    if (bit == EV_PLAY) {  // a demo: any later event cuts it short; the boot lap brings Tux back with "arrive"
      away = !play(a, CUT_EVENT) || (a == ANIM_BOOT && !play(ANIM_ARRIVE, CUT_EVENT));
    } else {
      away = !play(a, bit == EV_HELLO ? CUT_HEART : CUT_NONE);  // a hello cut by a heart: fade into the heart
    }
    any = true;
  }
}

// ------------------------------------------------------------------ 16x2 LCD (HD44780 via PCF8574)
// PCF8574 bits: P0 RS, P1 RW, P2 E, P3 backlight, P4..P7 D4..D7
static const uint8_t LCD_RS = 0x01, LCD_E = 0x04, LCD_BL = 0x08;
static uint8_t lcdAddr = 0;            // 0: no LCD found
static unsigned long lcdProbeAt = 0;   // next search while missing
static char lcdWant[2][17] = {"  OSSC Router   ", "  Starting...   "};
static char lcdShown[2][17];           // what the LCD shows (0 = unknown)
static int lcdBl = -1;                 // the backlight state written last
// lcd_text hand-over (bridge thread -> loop): 0 free, 1 being written, 2 ready, 3 being read
static atomic_t lcdState = ATOMIC_INIT(0);
static char lcdIn[2][17];

static bool lcdRaw(uint8_t v) {  // one PCF8574 write
  Wire.beginTransmission(lcdAddr);
  Wire.write(v);
  return Wire.endTransmission() == 0;
}

// One byte as two nibbles, each latched with E; rs: data (1) or command (0).
static bool lcdSend(uint8_t b, uint8_t rs) {
  uint8_t bl = (lcdBl > 0) ? LCD_BL : 0;
  uint8_t hi = (b & 0xF0) | rs | bl, lo = (uint8_t)(b << 4) | rs | bl;
  Wire.beginTransmission(lcdAddr);
  Wire.write(hi | LCD_E);
  Wire.write(hi);
  Wire.write(lo | LCD_E);
  Wire.write(lo);
  return Wire.endTransmission() == 0;
}

static bool lcdNibble(uint8_t n) {  // init only: the high nibble alone
  return lcdRaw((n << 4) | LCD_E | LCD_BL) && lcdRaw((n << 4) | LCD_BL);
}

// The LCD's 8 own characters (CGRAM). ledd sends codes 1..8 for them (8 is CGRAM 0) and 0x7F for a full block.
static const uint8_t LCD_GLYPHS[8][8] = {
  {0x1E, 0x1E, 0x1E, 0x1E, 0x1E, 0x1E, 0x1E, 0x00},  // 0 (code 8) bar, 4 columns
  {0x04, 0x04, 0x04, 0x04, 0x15, 0x0E, 0x04, 0x00},  // 1 down arrow
  {0x04, 0x0E, 0x15, 0x04, 0x04, 0x04, 0x04, 0x00},  // 2 up arrow
  {0x00, 0x0A, 0x1F, 0x1F, 0x0E, 0x04, 0x00, 0x00},  // 3 heart
  {0x0E, 0x15, 0x0E, 0x1F, 0x11, 0x11, 0x0E, 0x1B},  // 4 mini Tux: eyes, beak, flippers, white belly, feet
  {0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x00},  // 5 bar, 1 column
  {0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x00},  // 6 bar, 2 columns
  {0x1C, 0x1C, 0x1C, 0x1C, 0x1C, 0x1C, 0x1C, 0x00},  // 7 bar, 3 columns
};

static bool lcdInit() {
  lcdBl = 1;
  delay(50);
  bool ok = lcdNibble(3);
  delay(5);
  ok = ok && lcdNibble(3);
  delayMicroseconds(150);
  ok = ok && lcdNibble(3) && lcdNibble(2);  // 4-bit mode
  ok = ok && lcdSend(0x28, 0) && lcdSend(0x0C, 0) && lcdSend(0x01, 0);  // 2 lines; display on, no cursor; clear
  delay(3);
  ok = ok && lcdSend(0x06, 0);  // entry mode: left to right
  ok = ok && lcdSend(0x40, 0);  // CGRAM address 0: glyphs 0..7
  for (uint8_t g = 0; ok && g < 8; g++)
    for (uint8_t r = 0; ok && r < 8; r++) ok = lcdSend(LCD_GLYPHS[g][r], LCD_RS);
  memset(lcdShown, ' ', sizeof lcdShown);  // cleared
  return ok;
}

static void lcdFind() {
  static const uint8_t ADDRS[] = {0x27, 0x3F, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26,
                                  0x38, 0x39, 0x3A, 0x3B, 0x3C, 0x3D, 0x3E};
  for (uint8_t a : ADDRS) {
    Wire.beginTransmission(a);
    if (Wire.endTransmission() == 0) {
      lcdAddr = a;
      if (lcdInit()) return;
      lcdAddr = 0;
      return;
    }
  }
}

static char lcdMap(char c) {
  switch (c) {
    case '{': return 1;
    case '}': return 2;
    case '|': return 3;
    case '`': return (char)0xDF;  // degree sign in the ROM
    case 0x7F: return (char)0xFF;  // full block in the ROM
    default:
      if (c >= 1 && c <= 8) return c;  // the own characters (8 = CGRAM 0; 0 itself is never sent)
 return (c >= 0x20 && c < 0x7F && c != '\\' && c != '~') ? c : ' ';
  }
}

// The LCD's Tux (own character 4) moves: blinks, looks around, waves, hops. Each frame is written into CGRAM 4,
// so wherever ledd puts code 4 he is animated; frame, then how long it stays (ms).
static const uint8_t TUX_FRAMES[][8] = {
  {0x0E, 0x15, 0x0E, 0x1F, 0x11, 0x11, 0x0E, 0x1B},  // 0 stand
  {0x0E, 0x1F, 0x0E, 0x1F, 0x11, 0x11, 0x0E, 0x1B},  // 1 blink
  {0x0E, 0x0B, 0x0E, 0x1F, 0x11, 0x11, 0x0E, 0x1B},  // 2 look left
  {0x0E, 0x1A, 0x0E, 0x1F, 0x11, 0x11, 0x0E, 0x1B},  // 3 look right
  {0x0E, 0x15, 0x0F, 0x1E, 0x11, 0x11, 0x0E, 0x1B},  // 4 right flipper up (wave)
  {0x00, 0x0E, 0x15, 0x0E, 0x1F, 0x11, 0x0E, 0x1B},  // 5 squat
  {0x15, 0x0E, 0x1F, 0x11, 0x11, 0x0E, 0x1B, 0x00},  // 6 hop
  {0x0E, 0x15, 0x0E, 0x1F, 0x11, 0x11, 0x0E, 0x0B},  // 7 waddle: left foot
  {0x0E, 0x15, 0x0E, 0x1F, 0x11, 0x11, 0x0E, 0x1A},  // 8 waddle: right foot
};
static const uint16_t TUX_SCRIPT[][2] = {
  {0, 2500}, {1, 150}, {0, 2000}, {2, 700}, {0, 250}, {3, 700}, {0, 1500},
  {4, 250}, {0, 250}, {4, 250}, {0, 250}, {4, 250}, {0, 1800},
  {7, 250}, {8, 250}, {7, 250}, {8, 250}, {0, 1500}, {1, 150}, {0, 150}, {1, 150},
  {0, 1800}, {5, 200}, {6, 300}, {5, 150}, {0, 2000},
};
static const uint8_t TUX_STEPS = sizeof TUX_SCRIPT / sizeof TUX_SCRIPT[0];
static uint8_t tuxStep = 0;
static unsigned long tuxAt = 0;

// lcd_tux's moves: where each starts in TUX_SCRIPT (1 blink, 2 look around, 3 wave, 4 waddle, 5 hop)
static const uint8_t TUX_MOVES[6] = {0, 18, 3, 7, 13, 22};

static bool lcdTux() {
  long q = atomic_clear(&tuxReq);
  if (q >= 1 && q <= 5) {
    tuxStep = (uint8_t)((TUX_MOVES[q] + TUX_STEPS - 1) % TUX_STEPS);  // the next frame is the move's first
    tuxAt = millis();
  }
  if ((long)(millis() - tuxAt) < 0) return true;
  tuxStep = (tuxStep + 1) % TUX_STEPS;
  tuxAt = millis() + TUX_SCRIPT[tuxStep][1];
  const uint8_t *f = TUX_FRAMES[TUX_SCRIPT[tuxStep][0]];
  bool ok = lcdSend(0x40 | (4 << 3), 0);  // CGRAM 4; the text is always written with its DDRAM address first
  for (uint8_t r = 0; ok && r < 8; r++) ok = lcdSend(f[r], LCD_RS);
  return ok;
}

// From wait(): take new text, then rewrite what changed (a few ms). Never blocks without an LCD.
static void lcdService() {
  if (atomic_cas(&lcdState, 2, 3)) {
    memcpy(lcdWant, lcdIn, sizeof lcdWant);
    atomic_set(&lcdState, 0);
  }
  if (!lcdAddr) {
    if ((long)(millis() - lcdProbeAt) < 0) return;
    lcdProbeAt = millis() + 10000;
    lcdFind();
    if (!lcdAddr) return;
  }
  int bl = atomic_get(&level) > 0 ? 1 : 0;
  bool ok = true;
  if (bl != lcdBl) {
    lcdBl = bl;
    ok = lcdRaw(bl ? LCD_BL : 0);
  }
  for (uint8_t r = 0; ok && r < 2; r++) {
    for (uint8_t c = 0; ok && c < 16; c++) {
      char ch = lcdMap(lcdWant[r][c]);
      if (lcdShown[r][c] == ch) continue;
      ok = lcdSend(0x80 | (r ? 0x40 : 0) | c, 0) && lcdSend((uint8_t)ch, LCD_RS);  // DDRAM address, then the char
      if (ok) lcdShown[r][c] = ch;
    }
  }
  if (ok && bl) ok = lcdTux();  // in the dark he rests
  if (!ok) {  // unplugged: look for it again later
    lcdAddr = 0;
    lcdProbeAt = millis() + 10000;
  }
}

static void lcdCopy(char *dst, const String &src) {
  uint8_t n = 0;
  for (; n < 16 && n < src.length(); n++) dst[n] = src[n];
  for (; n < 16; n++) dst[n] = ' ';
  dst[16] = 0;
}

static RpcResponseWrapper<int> lcdText(String a, String b) {
  RpcResponseWrapper<int> out(-1);
  if (!atomic_cas(&lcdState, 0, 1) && !atomic_cas(&lcdState, 2, 1)) return out;  // loop is reading: busy
  lcdCopy(lcdIn[0], a);
  lcdCopy(lcdIn[1], b);
  atomic_set(&lcdState, 2);
  out.output = lcdAddr;
  return out;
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

static RpcResponseWrapper<int> ledPlay(int a) {
  RpcResponseWrapper<int> out(0);
  if (a < 0 || a >= ANIM_COUNT || a == ANIM_REST) return out.throw_err(MALFORMED_CALL_ERR, "led_play: an animation of anims.h, not rest");
  if ((int)atomic_get(&mode) == MODE_BOOT || atomic_get(&level) == 0) return out;
  atomic_set(&playReq, a + 1);
  atomic_or(&events, EV_PLAY);
  out.output = 1;
  return out;
}

static RpcResponseWrapper<int> lcdTuxMove(int m) {
  RpcResponseWrapper<int> out(0);
  if (m < 1 || m > 5) return out.throw_err(MALFORMED_CALL_ERR, "lcd_tux: 1 blink, 2 look, 3 wave, 4 waddle, 5 hop");
  atomic_set(&tuxReq, m);
  out.output = lcdAddr;
  return out;
}

void setup() {
  started = millis();
  matrix.begin();
  matrix.setGrayscaleBits(3);  // values 0..7
  compose(ANIMS[ANIM_BOOT].steps[0]);
  show();
  Wire.begin();
  lcdService();  // "OSSC Router / Starting..." if an LCD is attached
  if (Bridge.begin()) {
    Bridge.provide("led_level", ledLevel);
    Bridge.provide("led_get", ledGet);
    Bridge.provide("led_mode", ledMode);
    Bridge.provide("led_event", ledEvent);
    Bridge.provide("lcd_text", lcdText);
    Bridge.provide("led_play", ledPlay);
    Bridge.provide("lcd_tux", lcdTuxMove);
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
