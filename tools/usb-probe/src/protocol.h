#pragma once
#include <stdint.h>

namespace probe {

constexpr uint16_t kVid = 0x1209;
constexpr uint16_t kPid = 0x0001;
constexpr uint16_t kBcdDevice = 0x0200;
constexpr char kInterfaceGuid[] = "{1784C3D8-0A50-4E1C-988D-B3F50E5CB592}";
constexpr uint8_t kMsOsVendorCode = 0x20;

constexpr uint8_t kReportData = 1;
constexpr uint8_t kReportCounter = 2;
constexpr uint8_t kReportMemory = 3;
constexpr uint8_t kReportReboot = 4;
constexpr uint8_t kReportKeyboard = 5;
constexpr uint8_t kDataLen = 63;
constexpr uint8_t kCounterLen = 4;
constexpr uint8_t kMemoryLen = 16;
constexpr uint8_t kRebootLen = 4;
constexpr char kRebootMagic[] = "BOOT";

constexpr uint8_t kReqEcho = 0x01;
constexpr uint8_t kReqSource = 0x02;
constexpr uint8_t kReqSink = 0x03;
constexpr uint8_t kReqDelay = 0x04;
constexpr uint8_t kReqStallIn = 0x05;
constexpr uint8_t kReqStallOut = 0x06;
constexpr uint8_t kReqCounters = 0x07;
constexpr uint8_t kReqBootloader = 0x08;
constexpr uint16_t kBootloaderMagic = 0xB007;

}  // namespace probe
