// ossc_matrix: Tux and "OSSC" on the UNO Q's 8x13 LED matrix, forever (OpenSource Students Club DBIT).
// v2 (2026-12-14): cleaner frames: Tux alone (no arc), steady brightness (no breathing), a blink; "OSSC" in a bold
// 5x7 font scrolling slowly and pausing on "OS" and on "SC" (all four letters need 23 columns; the matrix has 13).
// v3 (2026-12-15): night mode. Two RPCs through Arduino_RouterBridge, called from Linux (ledd) over the router:
//   led_level(int 0..7) -> int   0 = matrix off, 7 = full; scales every grey level; returns the level now in force
//   led_get()           -> int   the level now in force
// Bridge.provide() handlers run in the bridge's own thread (Bridge.update() in a loop), not in loop(): they only
// store the level (an atomic); loop() draws, and its waits redraw at once when the level changes. Out-of-range
// levels are refused with an RPC error. Without Linux (no router answering) Bridge.begin() waits in setup(), so
// the first Tux frame is drawn before it.
// Build on the board: arduino-cli compile -b arduino:zephyr:unoq --output-dir ~/mcu-matrix/build ~/mcu-matrix/ossc_matrix
// Flash: sudo ~/mcu-matrix/flash-sketch-only ... (writes ONLY the sketch slot 0x08100000; never the loader).
#include <Arduino_RouterBridge.h>
#include "Arduino_LED_Matrix.h"

Arduino_LED_Matrix matrix;

static const uint8_t W = 13, H = 8;
static uint8_t frame[W * H];   // the current picture at full brightness
static uint8_t shown[W * H];   // what was drawn (frame scaled to the level)

// 0 = off .. 7 = full; written by the RPC handler (bridge thread), read by loop()
static atomic_t level = ATOMIC_INIT(7);
static int drawnLevel = -1;

// Grayscale 0..7. B body (medium), Y beak and feet (full), 0 off (eyes, belly, background).
#define B 4
#define Y 7
static const uint8_t TUX[H][W] = {
  {0, 0, 0, 0, 0, B, B, B, 0, 0, 0, 0, 0},
  {0, 0, 0, 0, B, 0, B, 0, B, 0, 0, 0, 0},
  {0, 0, 0, 0, B, Y, Y, Y, B, 0, 0, 0, 0},
  {0, 0, 0, B, B, 0, 0, 0, B, B, 0, 0, 0},
  {0, 0, B, B, 0, 0, 0, 0, 0, B, B, 0, 0},
  {0, 0, B, B, 0, 0, 0, 0, 0, B, B, 0, 0},
  {0, 0, 0, B, B, 0, 0, 0, B, B, 0, 0, 0},
  {0, 0, 0, Y, Y, Y, 0, Y, Y, Y, 0, 0, 0},
};
#undef B
#undef Y

// 5x7 glyphs, one byte per column (bit 0 = top row).
static const uint8_t GLYPH_O[5] = {0x3E, 0x41, 0x41, 0x41, 0x3E};
static const uint8_t GLYPH_S[5] = {0x46, 0x49, 0x49, 0x49, 0x31};
static const uint8_t GLYPH_C[5] = {0x3E, 0x41, 0x41, 0x41, 0x22};
static const uint8_t *const TEXT[] = {GLYPH_O, GLYPH_S, GLYPH_S, GLYPH_C};
static const int TEXT_COLS = 4 * 5 + 3;  // letters + one blank column between them
static const int OFF_OS = -1;            // window shows exactly " OS " (columns 1..11)
static const int OFF_SC = 11;            // window shows exactly " SC "

static uint8_t textColumn(int c) {
  if (c < 0 || c >= TEXT_COLS) return 0;
  int letter = c / 6, x = c % 6;
  return (x == 5) ? 0 : TEXT[letter][x];
}

// Scale to the level, rounding up so a dim level still shows every lit pixel (7 -> unchanged, 0 -> off).
static void show() {
  int l = (int)atomic_get(&level);
  for (uint8_t i = 0; i < W * H; i++) shown[i] = (uint8_t)((frame[i] * l + 6) / 7);
  drawnLevel = l;
  matrix.draw(shown);
}

// delay() that redraws as soon as the level changes (an RPC arrived), so "off" is immediate.
static void wait(unsigned long ms) {
  unsigned long start = millis();
  while (millis() - start < ms) {
    if ((int)atomic_get(&level) != drawnLevel) show();
    delay(20);
  }
}

static void drawTux(bool eyesClosed) {
  for (uint8_t r = 0; r < H; r++)
    for (uint8_t c = 0; c < W; c++) frame[r * W + c] = TUX[r][c];
  if (eyesClosed) {  // fill the two eye holes with the body shade
    frame[1 * W + 5] = 4;
    frame[1 * W + 7] = 4;
  }
  show();
}

static void drawText(int off) {
  for (uint8_t c = 0; c < W; c++) {
    uint8_t bits = textColumn(off + c);
    for (uint8_t r = 0; r < H; r++) frame[r * W + c] = (r < 7 && ((bits >> r) & 1)) ? 7 : 0;
  }
  show();
}

static void clearAll() {
  for (uint8_t i = 0; i < W * H; i++) frame[i] = 0;
  show();
}

// RPC handlers (bridge thread): store the level only; never touch the matrix here.
static RpcResponseWrapper<int> ledLevel(int l) {
  RpcResponseWrapper<int> out((int)atomic_get(&level));
  if (l < 0 || l > 7) return out.throw_err(MALFORMED_CALL_ERR, "led_level: level must be 0..7");
  atomic_set(&level, l);
  out.output = l;
  return out;
}

static int ledGet() { return (int)atomic_get(&level); }

void setup() {
  matrix.begin();
  matrix.setGrayscaleBits(3);  // values 0..7
  drawTux(false);
  if (Bridge.begin()) {
    Bridge.provide("led_level", ledLevel);
    Bridge.provide("led_get", ledGet);
  }
}

void loop() {
  drawTux(false);
  wait(1300);
  drawTux(true);  // blink
  wait(150);
  drawTux(false);
  wait(1200);
  clearAll();
  wait(250);
  for (int off = -(int)W; off <= TEXT_COLS; off++) {
    drawText(off);
    wait((off == OFF_OS || off == OFF_SC) ? 1100 : 110);
  }
  clearAll();
  wait(300);
}
