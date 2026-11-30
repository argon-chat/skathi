#include <Arduino.h>
#include <Preferences.h>
#include "esp_ota_ops.h"
#include "esp_partition.h"
#include "esp32-hal-tinyusb.h"
#include "tusb.h"
#include "device/usbd_pvt.h"
#include "soc/rtc_cntl_reg.h"
#include "functions.h"
#include "protocol.h"

namespace probe {
namespace {

const uint32_t kMountDeadlineMs = 10000;
const uint16_t kEpSize = 64;
const uint16_t kBlockLen = TUD_HID_INOUT_DESC_LEN + TUD_VENDOR_DESC_LEN;

#define PROBE_VENDOR_COLLECTION                                                        \
  HID_USAGE_PAGE_N(HID_USAGE_PAGE_VENDOR, 2), HID_USAGE(0x01),                         \
      HID_COLLECTION(HID_COLLECTION_APPLICATION), HID_LOGICAL_MIN(0x00),               \
      HID_LOGICAL_MAX_N(0xff, 2), HID_REPORT_SIZE(8),                                  \
      HID_REPORT_ID(kReportData) HID_USAGE(0x01), HID_REPORT_COUNT(kDataLen),          \
      HID_INPUT(HID_DATA | HID_VARIABLE | HID_ABSOLUTE), HID_USAGE(0x01),              \
      HID_OUTPUT(HID_DATA | HID_VARIABLE | HID_ABSOLUTE),                              \
      HID_REPORT_ID(kReportCounter) HID_USAGE(0x02), HID_REPORT_COUNT(kCounterLen),    \
      HID_INPUT(HID_DATA | HID_VARIABLE | HID_ABSOLUTE),                               \
      HID_REPORT_ID(kReportMemory) HID_USAGE(0x03), HID_REPORT_COUNT(kMemoryLen),      \
      HID_FEATURE(HID_DATA | HID_VARIABLE | HID_ABSOLUTE),                             \
      HID_REPORT_ID(kReportReboot) HID_USAGE(0x04), HID_REPORT_COUNT(kRebootLen),      \
      HID_FEATURE(HID_DATA | HID_VARIABLE | HID_ABSOLUTE), HID_COLLECTION_END

const uint8_t kReportPlain[] = {PROBE_VENDOR_COLLECTION};
const uint8_t kReportKbd[] = {PROBE_VENDOR_COLLECTION,
                              TUD_HID_REPORT_DESC_KEYBOARD(HID_REPORT_ID(kReportKeyboard))};

static_assert(sizeof(kInterfaceGuid) == 39, "a braced GUID");
const uint16_t kMsOsLen = 10 + 8 + 8 + 20 + 10 + 2 * 21 + 2 * (sizeof(kInterfaceGuid) + 1);

const uint8_t kBos[] = {
    TUD_BOS_DESCRIPTOR(TUD_BOS_DESC_LEN + TUD_BOS_MICROSOFT_OS_DESC_LEN, 1),
    TUD_BOS_MS_OS_20_DESCRIPTOR(kMsOsLen, kMsOsVendorCode),
};

uint8_t msOs[kMsOsLen];

void buildMsOs(uint8_t firstItf) {
  uint8_t *p = msOs;
  auto u8 = [&](uint8_t v) { *p++ = v; };
  auto u16 = [&](uint16_t v) {
    u8(v & 0xff);
    u8(v >> 8);
  };
  auto wide = [&](const char *s) {
    while (*s) u16(*s++);
    u16(0);
  };
  u16(10);
  u16(MS_OS_20_SET_HEADER_DESCRIPTOR);
  u16(0x0000);
  u16(0x0603);
  u16(kMsOsLen);
  u16(8);
  u16(MS_OS_20_SUBSET_HEADER_CONFIGURATION);
  u8(0);
  u8(0);
  u16(kMsOsLen - 10);
  u16(8);
  u16(MS_OS_20_SUBSET_HEADER_FUNCTION);
  u8(firstItf);
  u8(0);
  u16(kMsOsLen - 18);
  u16(20);
  u16(MS_OS_20_FEATURE_COMPATBLE_ID);
  for (char c : {'W', 'I', 'N', 'U', 'S', 'B', '\0', '\0'}) u8(c);
  for (int i = 0; i < 8; i++) u8(0);
  u16(kMsOsLen - 46);
  u16(MS_OS_20_FEATURE_REG_PROPERTY);
  u16(7);
  u16(2 * 21);
  wide("DeviceInterfaceGUIDs");
  u16(2 * (sizeof(kInterfaceGuid) + 1));
  wide(kInterfaceGuid);
  u16(0);
}

HidProfile profile = HidProfile::Plain;
Layout lay{};
volatile bool wantDownloader = false;

struct Output {
  uint8_t len;
  uint8_t data[kDataLen];
};
QueueHandle_t echoQueue;
uint8_t memory[kMemoryLen];
volatile uint8_t streamId = 0;
volatile uint32_t streamLeft = 0;
uint32_t streamCount = 0;

enum class Mode : uint8_t { Echo, Source, Sink };
volatile Mode mode = Mode::Echo;
volatile uint32_t sourceLeft = 0;
uint8_t sourceNext = 0;
volatile uint16_t delayMs = 0;
volatile bool holding = false;
uint32_t holdUntil = 0;
volatile uint32_t rxBytes = 0;
volatile uint32_t txBytes = 0;
uint8_t counters[8];

uint16_t reportLen() {
  return profile == HidProfile::Kbd ? sizeof kReportKbd : sizeof kReportPlain;
}

uint16_t loadDescriptors(uint8_t *dst, uint8_t *itf) {
  lay.hidItf = *itf;
  lay.vendorItf = *itf + 1;
  uint8_t hidStr = tinyusb_add_string_descriptor("Skathi probe HID");
  uint8_t vendorStr = tinyusb_add_string_descriptor("Skathi probe vendor");
  uint8_t hidIn = 0x80 | lay.hidEp;
  uint8_t vendorIn = 0x80 | lay.vendorEp;
  uint8_t block[kBlockLen] = {
      TUD_HID_INOUT_DESCRIPTOR(lay.hidItf, hidStr, HID_ITF_PROTOCOL_NONE, reportLen(), lay.hidEp,
                               hidIn, kEpSize, 1),
      TUD_VENDOR_DESCRIPTOR(lay.vendorItf, vendorStr, lay.vendorEp, vendorIn, kEpSize),
  };
  buildMsOs(lay.vendorItf);
  *itf += 2;
  memcpy(dst, block, sizeof block);
  return sizeof block;
}

void setMode(Mode m) {
  sourceLeft = 0;
  mode = m;
  tud_vendor_read_flush();
  rxBytes = 0;
  txBytes = 0;
}

RTC_NOINIT_ATTR uint32_t crashes;

uint8_t buildId[32];
bool proven = false;
uint32_t reconnectAt = 0;

// The image hash: any rebuilt binary counts as unproven, whatever file changed.
void loadBuildId() {
  esp_partition_get_sha256(esp_ota_get_running_partition(), buildId);
  uint8_t stored[sizeof buildId];
  Preferences prefs;
  prefs.begin("probe", true);
  proven = prefs.getBytes("build", stored, sizeof stored) == sizeof stored &&
           memcmp(stored, buildId, sizeof buildId) == 0;
  prefs.end();
}

void storeBuildId() {
  Preferences prefs;
  prefs.begin("probe", false);
  prefs.putBytes("build", buildId, sizeof buildId);
  prefs.end();
  proven = true;
}

void serviceHid() {
  if (!tud_hid_ready()) return;
  Output o;
  uint8_t buf[kDataLen] = {};
  if (xQueueReceive(echoQueue, &o, 0) == pdTRUE) {
    memcpy(buf, o.data, o.len);
    tud_hid_report(kReportData, buf, kDataLen);
  } else if (streamLeft) {
    uint32_t c = streamCount++;
    if (streamId == kReportCounter) {
      tud_hid_report(kReportCounter, &c, kCounterLen);
    } else {
      memcpy(buf, &c, sizeof c);
      tud_hid_report(kReportData, buf, kDataLen);
    }
    streamLeft = streamLeft - 1;
  }
}

void serviceVendor() {
  if (!tud_vendor_mounted()) return;
  uint8_t buf[kEpSize];
  Mode m = mode;
  bool ready = m == Mode::Echo ? tud_vendor_available() > 0 : m == Mode::Source && sourceLeft > 0;
  if (!ready) return;
  if (delayMs) {
    if (!holding) {
      holding = true;
      holdUntil = millis() + delayMs;
    }
    if (static_cast<int32_t>(millis() - holdUntil) < 0) return;
    holding = false;
    delayMs = 0;
  }
  uint32_t room = min<uint32_t>(tud_vendor_write_available(), sizeof buf);
  if (!room) {
    tud_vendor_write_flush();
    return;
  }
  uint32_t n;
  if (m == Mode::Echo) {
    n = tud_vendor_read(buf, room);
    rxBytes = rxBytes + n;
  } else {
    n = min<uint32_t>(room, uint32_t(sourceLeft));
    for (uint32_t i = 0; i < n; i++) buf[i] = sourceNext++;
    sourceLeft = sourceLeft - n;
  }
  tud_vendor_write(buf, n);
  tud_vendor_write_flush();
}

// A build no host has mounted yet may never be reachable, and nobody can press BOOT. A build
// that was mounted once waits for the host, which may take longer than this after a cold boot.
void worker(void *) {
  bool mounted = false;
  for (;;) {
    if (wantDownloader) enterDownloader();
    if (reconnectAt && static_cast<int32_t>(millis() - reconnectAt) >= 0) {
      reconnectAt = 0;
      tud_connect();
    }
    if (!mounted) {
      mounted = tud_mounted();
      if (mounted) {
        crashes = 0;
        if (!proven) storeBuildId();
      } else if (!proven && millis() > kMountDeadlineMs) {
        enterDownloader();
      }
    }
    serviceHid();
    serviceVendor();
    vTaskDelay(1);
  }
}

}  // namespace

bool registerFunctions(HidProfile p) {
  profile = p;
  lay.hidEp = tinyusb_get_free_duplex_endpoint();
  lay.vendorEp = tinyusb_get_free_duplex_endpoint();
  echoQueue = xQueueCreate(16, sizeof(Output));
  return lay.hidEp && lay.vendorEp && echoQueue &&
         tinyusb_enable_interface(USB_INTERFACE_CUSTOM, kBlockLen, loadDescriptors) == ESP_OK;
}

const Layout &layout() { return lay; }
HidProfile hidProfile() { return profile; }

bool hidSend(uint8_t id, uint32_t n) {
  if (id != kReportData && id != kReportCounter) return false;
  streamLeft = 0;
  streamId = id;
  streamCount = 0;
  streamLeft = n;
  return true;
}

void requestDownloader() { wantDownloader = true; }
bool downloaderRequested() { return wantDownloader; }

void enterDownloader() {
  delay(50);
  usb_persist_restart(RESTART_BOOTLOADER);
  REG_WRITE(RTC_CNTL_OPTION1_REG, RTC_CNTL_FORCE_DOWNLOAD_BOOT);
  esp_restart();
}

// A crash before the host mounts us restarts too soon for the mount deadline to ever pass.
bool crashLooping() {
  esp_reset_reason_t why = esp_reset_reason();
  bool crashed = why == ESP_RST_PANIC || why == ESP_RST_INT_WDT || why == ESP_RST_TASK_WDT ||
                 why == ESP_RST_WDT;
  crashes = crashed ? min<uint32_t>(crashes, 3) + 1 : 0;
  if (crashes < 3) return false;
  crashes = 0;
  return true;
}

void startWorker() {
  loadBuildId();
  xTaskCreate(worker, "probe", 4096, nullptr, 2, nullptr);
}

bool buildProven() { return proven; }

void forgetBuild() {
  Preferences prefs;
  prefs.begin("probe", false);
  prefs.remove("build");
  prefs.end();
}

void stayOffBus(uint32_t ms) {
  tud_disconnect();
  reconnectAt = ms ? max<uint32_t>(millis() + ms, 1) : 0;
}

}  // namespace probe

using namespace probe;

// Linked with --wrap: the core's own BOS points Windows at its MS OS 2.0 set, which names interface 0.
extern "C" uint8_t const *__wrap_tud_descriptor_bos_cb(void) { return kBos; }

extern "C" bool tinyusb_vendor_control_request_cb(uint8_t rhport, uint8_t stage,
                                                  tusb_control_request_t const *r) {
  if (r->bmRequestType_bit.type != TUSB_REQ_TYPE_VENDOR) {
    // A cleared halt leaves the OUT endpoint without a transfer until the class queues one.
    if (stage == CONTROL_STAGE_SETUP && r->bmRequestType_bit.recipient == TUSB_REQ_RCPT_ENDPOINT &&
        r->bRequest == TUSB_REQ_CLEAR_FEATURE && tu_u16_low(r->wIndex) == lay.vendorEp) {
      tud_vendor_read_flush();
    }
    return true;
  }
  if (r->bmRequestType_bit.recipient == TUSB_REQ_RCPT_DEVICE) {
    if (r->bRequest != kMsOsVendorCode || r->wIndex != 7) return false;
    return stage != CONTROL_STAGE_SETUP || tud_control_xfer(rhport, r, msOs, sizeof msOs);
  }
  if (r->bmRequestType_bit.recipient != TUSB_REQ_RCPT_INTERFACE ||
      tu_u16_low(r->wIndex) != lay.vendorItf) {
    return false;
  }
  if (stage != CONTROL_STAGE_SETUP) return true;
  switch (r->bRequest) {
    case kReqEcho:
      setMode(Mode::Echo);
      break;
    case kReqSink:
      setMode(Mode::Sink);
      break;
    case kReqSource:
      setMode(Mode::Source);
      sourceNext = 0;
      sourceLeft = r->wValue;
      break;
    case kReqDelay:
      holding = false;
      delayMs = r->wValue;
      break;
    case kReqStallIn:
      usbd_edpt_stall(rhport, 0x80 | lay.vendorEp);
      break;
    case kReqStallOut:
      usbd_edpt_stall(rhport, lay.vendorEp);
      break;
    case kReqCounters: {
      uint32_t rx = rxBytes, tx = txBytes;
      memcpy(counters, &rx, 4);
      memcpy(counters + 4, &tx, 4);
      return tud_control_xfer(rhport, r, counters, min<uint16_t>(r->wLength, sizeof counters));
    }
    case kReqBootloader:
      if (r->wValue != kBootloaderMagic) return false;
      wantDownloader = true;
      break;
    default:
      return false;
  }
  return tud_control_status(rhport, r);
}

extern "C" void tud_vendor_tx_cb(uint8_t, uint32_t sent) { txBytes = txBytes + sent; }

// Dropped data is counted here, in the USB task, so a counters request that follows sees it.
extern "C" void tud_vendor_rx_cb(uint8_t) {
  if (mode == Mode::Echo) return;
  uint8_t buf[kEpSize];
  while (uint32_t n = tud_vendor_read(buf, sizeof buf)) rxBytes = rxBytes + n;
}

extern "C" uint8_t const *tud_hid_descriptor_report_cb(uint8_t) {
  return profile == HidProfile::Kbd ? kReportKbd : kReportPlain;
}

static uint16_t reportSize(uint8_t id) {
  switch (id) {
    case kReportData: return kDataLen;
    case kReportMemory: return kMemoryLen;
    case kReportReboot: return kRebootLen;
    default: return 0;
  }
}

extern "C" uint16_t tud_hid_get_report_cb(uint8_t, uint8_t id, hid_report_type_t type, uint8_t *buf,
                                          uint16_t len) {
  if (type != HID_REPORT_TYPE_FEATURE) return 0;
  // A host may ask for the start of a report only.
  if (id == kReportMemory) {
    uint16_t n = len < kMemoryLen ? len : kMemoryLen;
    memcpy(buf, memory, n);
    return n;
  }
  if (id == kReportReboot) {
    uint16_t n = len < kRebootLen ? len : kRebootLen;
    memset(buf, 0, n);
    return n;
  }
  return 0;
}

extern "C" void tud_hid_set_report_cb(uint8_t, uint8_t id, hid_report_type_t type,
                                      uint8_t const *buf, uint16_t len) {
  if (id == 0) {
    // Interrupt OUT data: the report ID is the first byte.
    if (!len) return;
    id = buf[0];
    buf++;
    len--;
    type = HID_REPORT_TYPE_OUTPUT;
  } else if (len == reportSize(id) + 1 && buf[0] == id) {
    buf++;
    len--;
  }
  if (type == HID_REPORT_TYPE_OUTPUT && id == kReportData) {
    Output o;
    o.len = min<uint16_t>(len, kDataLen);
    memcpy(o.data, buf, o.len);
    xQueueSend(echoQueue, &o, 0);
  } else if (type == HID_REPORT_TYPE_FEATURE && id == kReportMemory) {
    memcpy(memory, buf, min<uint16_t>(len, kMemoryLen));
  } else if (type == HID_REPORT_TYPE_FEATURE && id == kReportReboot && len >= kRebootLen &&
             memcmp(buf, kRebootMagic, kRebootLen) == 0) {
    wantDownloader = true;
  }
}
