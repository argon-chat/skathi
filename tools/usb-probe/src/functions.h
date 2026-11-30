#pragma once
#include <stdint.h>

namespace probe {

enum class HidProfile : uint8_t { Plain = 0, Kbd = 1 };

struct Layout {
  uint8_t hidItf;
  uint8_t vendorItf;
  uint8_t hidEp;
  uint8_t vendorEp;
};

bool registerFunctions(HidProfile profile);
const Layout &layout();
HidProfile hidProfile();
bool hidSend(uint8_t id, uint32_t n);

void requestDownloader();
bool downloaderRequested();
void enterDownloader();
bool crashLooping();
void startWorker();
bool buildProven();
void forgetBuild();
void stayOffBus(uint32_t ms);

}  // namespace probe
