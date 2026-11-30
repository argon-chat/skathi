// One CDC port, driven by text commands ending in '\n':
//   info                       one JSON line: line coding, DTR/RTS now and their history
//   clear                      forget the DTR/RTS history
//   echo <n>                   "ok", then the next n bytes come back as they arrive
//   send <n> <chunk> <gap_ms>  n bytes (0,1,2..255,0..) in chunks with a pause between
//   stall <ms>                 "ok", then nothing is read for that long
//   unplug <ms>                leave the bus, come back after that long
//   bootloader                 restart into the ROM downloader
// Setting 1200 baud also restarts into the downloader.
#include <Arduino.h>
#include "USB.h"
#include "USBCDC.h"
#include "esp32-hal-tinyusb.h"
#include "tusb.h"

static USBCDC Port(0);

struct LineEvent {
  uint32_t at;
  bool dtr;
  bool rts;
};

static const size_t kHistory = 32;
static LineEvent history[kHistory];
static volatile size_t historyLen = 0;
static volatile bool dtrNow = false;
static volatile bool rtsNow = false;
static volatile uint32_t baud = 0;
static volatile uint8_t dataBits = 0;
static volatile uint8_t parity = 0;
static volatile uint8_t stopBits = 0;
static volatile bool wantBootloader = false;

static void onUsb(void *, esp_event_base_t base, int32_t id, void *data) {
  if (base != ARDUINO_USB_CDC_EVENTS) return;
  auto *e = static_cast<arduino_usb_cdc_event_data_t *>(data);
  if (id == ARDUINO_USB_CDC_LINE_STATE_EVENT) {
    dtrNow = e->line_state.dtr;
    rtsNow = e->line_state.rts;
    if (historyLen < kHistory) {
      history[historyLen] = {millis(), e->line_state.dtr, e->line_state.rts};
      historyLen = historyLen + 1;
    }
  } else if (id == ARDUINO_USB_CDC_LINE_CODING_EVENT) {
    baud = e->line_coding.bit_rate;
    dataBits = e->line_coding.data_bits;
    parity = e->line_coding.parity;
    stopBits = e->line_coding.stop_bits;
    if (baud == 1200) wantBootloader = true;
  }
}

static void writeAll(const uint8_t *p, size_t n) {
  // USBCDC::write drops everything while DTR is low, and TinyUSB lets its FIFO overwrite
  // itself then; the tests need whole replies with DTR low too.
  while (n > 0 && tud_mounted() && !wantBootloader) {
    uint32_t room = tud_cdc_n_write_available(0);
    if (room == 0) {
      tud_cdc_n_write_flush(0);
      delay(1);
      continue;
    }
    uint32_t w = tud_cdc_n_write(0, p, min<uint32_t>(room, n));
    tud_cdc_n_write_flush(0);
    p += w;
    n -= w;
  }
}

static void reply(const String &s) {
  writeAll(reinterpret_cast<const uint8_t *>(s.c_str()), s.length());
  writeAll(reinterpret_cast<const uint8_t *>("\n"), 1);
}

static void info() {
  static const char *kParity[] = {"none", "odd", "even", "mark", "space"};
  static const char *kStop[] = {"1", "1.5", "2"};
  String s = "{\"fw\":1,\"baudRate\":";
  s += String(static_cast<uint32_t>(baud));
  s += ",\"dataBits\":";
  s += String(static_cast<int>(dataBits));
  s += ",\"parity\":\"";
  s += parity < 5 ? kParity[parity] : "?";
  s += "\",\"stopBits\":\"";
  s += stopBits < 3 ? kStop[stopBits] : "?";
  s += "\",\"dtr\":";
  s += dtrNow ? "true" : "false";
  s += ",\"rts\":";
  s += rtsNow ? "true" : "false";
  s += ",\"now\":";
  s += String(millis());
  s += ",\"history\":[";
  size_t n = historyLen;
  for (size_t i = 0; i < n; i++) {
    if (i) s += ",";
    s += "[";
    s += String(history[i].at);
    s += history[i].dtr ? ",1," : ",0,";
    s += history[i].rts ? "1]" : "0]";
  }
  s += "]}";
  reply(s);
}

static void echo(size_t n) {
  uint8_t buf[256];
  while (n > 0) {
    int got = Port.read(buf, min(n, sizeof buf));
    if (got <= 0) {
      delay(1);
      continue;
    }
    writeAll(buf, got);
    n -= got;
  }
}

static void sendPattern(size_t n, size_t chunk, uint32_t gap) {
  uint8_t buf[256];
  size_t sent = 0;
  if (chunk == 0 || chunk > sizeof buf) chunk = sizeof buf;
  while (sent < n) {
    size_t now = min(chunk, n - sent);
    for (size_t i = 0; i < now; i++) buf[i] = static_cast<uint8_t>(sent + i);
    writeAll(buf, now);
    sent += now;
    if (sent < n && gap) delay(gap);
  }
}

static void run(const String &line) {
  int sp = line.indexOf(' ');
  String cmd = sp < 0 ? line : line.substring(0, sp);
  long a = 0, b = 0, c = 0;
  if (sp >= 0) sscanf(line.c_str() + sp + 1, "%ld %ld %ld", &a, &b, &c);

  if (cmd == "info") {
    info();
  } else if (cmd == "clear") {
    historyLen = 0;
    reply("ok");
  } else if (cmd == "echo") {
    reply("ok");
    echo(a);
  } else if (cmd == "send") {
    sendPattern(a, b, c);
  } else if (cmd == "stall") {
    reply("ok");
    delay(a);
  } else if (cmd == "unplug") {
    reply("ok");
    delay(20);
    tud_disconnect();
    delay(a);
    tud_connect();
  } else if (cmd == "bootloader") {
    wantBootloader = true;
  } else if (cmd.length()) {
    reply("err");
  }
}

void setup() {
  USB.VID(0x1209);
  USB.PID(0x0001);
  USB.manufacturerName("Skathi");
  USB.productName("Skathi serial probe");
  USB.serialNumber("SKPROBE01");
  USB.onEvent(onUsb);
  Port.onEvent(onUsb);
  Port.enableReboot(false);
  Port.setRxBufferSize(4096);
  Port.begin();
  USB.begin();
}

void loop() {
  static String line;
  if (wantBootloader) {
    delay(50);
    usb_persist_restart(RESTART_BOOTLOADER);
  }
  while (Port.available()) {
    char ch = static_cast<char>(Port.read());
    if (ch == '\n') {
      String cmd = line;
      line = "";
      cmd.trim();
      run(cmd);
    } else if (line.length() < 120) {
      line += ch;
    }
  }
  delay(1);
}
