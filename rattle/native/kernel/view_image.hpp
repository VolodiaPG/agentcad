// Images in memory, named by a number like shapes are.
#pragma once
#include "kernel.hpp"
#include <chrono>
#include <cstdio>
#include <vector>

// 1 channel (a mask) or 3 (RGB), rows from the top.
struct Image {
  int w = 0, h = 0, channels = 3;
  std::vector<uint8_t> data;
  Image() = default;
  Image(int w, int h, int channels) : w(w), h(h), channels(channels), data(size_t(w) * h * channels) {}
  uint8_t* row(int y) { return data.data() + size_t(y) * w * channels; }
  const uint8_t* row(int y) const { return data.data() + size_t(y) * w * channels; }
};

int64_t keep_image(Image image);
Image& image_of(const Json& request, const char* key = "image");

// With AGENTCAD_VIEW_TIMINGS set, one line on stderr for each step.
struct Timing {
  const char* step;
  std::chrono::steady_clock::time_point start = std::chrono::steady_clock::now();
  Timing(const char* step) : step(step) {}
  ~Timing() {
    static const bool on = getenv("AGENTCAD_VIEW_TIMINGS") != nullptr;
    if (on) fprintf(stderr, "view-time %s %.2f ms\n", step, std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - start).count());
  }
};
