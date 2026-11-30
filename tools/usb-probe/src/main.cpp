// A composite device: CDC (interfaces 0-1), HID, and a vendor interface that Windows binds to
// WinUSB by itself (MS OS 2.0 descriptors). Constants are in protocol.h.
//
// CDC, text commands ending in '\n':
//   info                       one JSON line: line coding, DTR/RTS now and their history, the
//                              interface numbers and endpoint addresses
//   clear                      forget the DTR/RTS history
//   echo <n>                   "ok", then the next n bytes come back as they arrive
//   send <n> <chunk> <gap_ms>  n bytes (0,1,2..255,0..) in chunks with a pause between
//   stall <ms>                 "ok", then nothing is read for that long
//   unplug <ms>                leave the bus, come back after that long
//   hid send <id> <n>          "ok", then n input reports with id 1 or 2 carrying a counter
//                              (u32 LE, from 0; report 1 pads it with zeros)
//   hid profile                "plain" or "kbd"
//   hid plain | hid kbd        store the HID profile and restart with it
//   bootloader                 restart into the ROM downloader
//   noenum                     forget that this build was mounted, restart and stay off the
//                              bus, so the mount guard has to act
//   offbus <ms>                restart and stay off the bus that long, keeping what was proven
//   crashloop                  restart into a crash at every boot, so the crash guard has to act
// Setting 1200 baud also restarts into the downloader, and so does a third crash in a row before
// any mount. A build that no host has mounted yet does too when not mounted within 10 s of boot;
// once mounted, its image hash is stored and later boots wait for the host as long as it takes.
//
// HID: a vendor collection (page 0xFF00, usage 1). Output report 1 comes back as input report 1;
// feature report 3 keeps what was set; feature report 4 set to "BOOT" restarts into the
// downloader. Profile "kbd" adds a keyboard collection (report 5) that never sends anything.
//
// Vendor: bulk OUT and IN. Requests (vendor, to the interface; no data stage unless noted):
//   kReqEcho / kReqSink        OUT comes back on IN / is dropped; both zero the counters
//   kReqSource                 wValue bytes 0,1,2.. on IN, OUT is dropped; zeroes the counters
//   kReqDelay                  the next IN data waits wValue ms
//   kReqStallIn / kReqStallOut halt that endpoint until the host clears it
//   kReqCounters               IN, 8 bytes: received and sent, u32 LE each
//   kReqBootloader             wValue kBootloaderMagic: restart into the downloader
#include <Arduino.h>
#include <Preferences.h>
#include "USB.h"
#include "USBCDC.h"
#include "esp32-hal-tinyusb.h"
#include "tusb.h"
#include "functions.h"
#include "protocol.h"

using namespace probe;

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

static const uint32_t kNoEnumMagic = 0x4E4F454E;
static const uint32_t kCrashBootMagic = 0x43524153;
RTC_NOINIT_ATTR static uint32_t noEnum;
RTC_NOINIT_ATTR static uint32_t noEnumMs;
RTC_NOINIT_ATTR static uint32_t crashBoot;

static void reply(const String &s);

static void restartOffBus(uint32_t ms) {
  reply("ok");
  delay(50);
  noEnum = kNoEnumMagic;
  noEnumMs = ms;
  esp_restart();
}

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
    if (baud == 1200) requestDownloader();
  }
}

static void writeAll(const uint8_t *p, size_t n) {
  // USBCDC::write drops everything while DTR is low, and TinyUSB lets its FIFO overwrite
  // itself then; the tests need whole replies with DTR low too.
  while (n > 0 && tud_mounted() && !downloaderRequested()) {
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

static const char *profileName() { return hidProfile() == HidProfile::Kbd ? "kbd" : "plain"; }

static void info() {
  static const char *kParity[] = {"none", "odd", "even", "mark", "space"};
  static const char *kStop[] = {"1", "1.5", "2"};
  const Layout &l = layout();
  String s = "{\"fw\":2,\"baudRate\":";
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
  s += "],\"bcdDevice\":";
  s += String(kBcdDevice);
  s += ",\"proven\":";
  s += buildProven() ? "true" : "false";
  s += ",\"hidProfile\":\"";
  s += profileName();
  s += "\",\"cdc\":{\"interfaces\":[0,1],\"notify\":133,\"out\":3,\"in\":132}";
  s += ",\"hid\":{\"interface\":";
  s += String(l.hidItf);
  s += ",\"out\":";
  s += String(l.hidEp);
  s += ",\"in\":";
  s += String(0x80 | l.hidEp);
  s += "},\"vendor\":{\"interface\":";
  s += String(l.vendorItf);
  s += ",\"out\":";
  s += String(l.vendorEp);
  s += ",\"in\":";
  s += String(0x80 | l.vendorEp);
  s += ",\"guid\":\"";
  s += kInterfaceGuid;
  s += "\"}}";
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

static void restartWithProfile(HidProfile p) {
  Preferences prefs;
  prefs.begin("probe", false);
  prefs.putUChar("hid", static_cast<uint8_t>(p));
  prefs.end();
  reply("ok");
  delay(50);
  esp_restart();
}

static void hid(const String &args) {
  int sp = args.indexOf(' ');
  String sub = sp < 0 ? args : args.substring(0, sp);
  if (sub == "send") {
    long id = 0, n = 0;
    sscanf(args.c_str() + sp + 1, "%ld %ld", &id, &n);
    reply(sp >= 0 && n >= 0 && hidSend(id, n) ? "ok" : "err");
  } else if (sub == "profile") {
    reply(profileName());
  } else if (sub == "plain") {
    restartWithProfile(HidProfile::Plain);
  } else if (sub == "kbd") {
    restartWithProfile(HidProfile::Kbd);
  } else {
    reply("err");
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
  } else if (cmd == "hid") {
    hid(sp < 0 ? String() : line.substring(sp + 1));
  } else if (cmd == "bootloader") {
    requestDownloader();
  } else if (cmd == "noenum") {
    forgetBuild();
    restartOffBus(0);
  } else if (cmd == "offbus") {
    restartOffBus(a > 0 ? a : 1);
  } else if (cmd == "crashloop") {
    forgetBuild();
    reply("ok");
    delay(50);
    crashBoot = kCrashBootMagic;
    esp_restart();
  } else if (cmd.length()) {
    reply("err");
  }
}

void setup() {
  if (crashLooping()) {
    crashBoot = 0;
    enterDownloader();
  }
  if (crashBoot == kCrashBootMagic) abort();
  Preferences prefs;
  prefs.begin("probe", true);
  uint8_t stored = prefs.getUChar("hid", 0);
  prefs.end();
  registerFunctions(stored == 1 ? HidProfile::Kbd : HidProfile::Plain);

  USB.VID(kVid);
  USB.PID(kPid);
  USB.firmwareVersion(kBcdDevice);
  USB.usbVersion(0x0210);
  USB.usbClass(TUSB_CLASS_MISC);
  USB.usbSubClass(MISC_SUBCLASS_COMMON);
  USB.usbProtocol(MISC_PROTOCOL_IAD);
  USB.manufacturerName("Skathi");
  USB.productName("Skathi USB probe");
  USB.serialNumber("SKPROBE01");
  USB.onEvent(onUsb);
  Port.onEvent(onUsb);
  Port.enableReboot(false);
  Port.setRxBufferSize(4096);
  Port.begin();
  bool offBus = noEnum == kNoEnumMagic;
  noEnum = 0;
  USB.begin();
  if (offBus) stayOffBus(noEnumMs);
  startWorker();
}

void loop() {
  static String line;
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
