#pragma once

#include <algorithm>
#include <array>
#include <cstdint>
#include <map>

struct SnapshotCrop {
    int left;
    int source_width;
    int source_height;
    int width;
    int height;
};

inline SnapshotCrop snapshot_crop(int width, int height) {
    auto crop = std::min(width / 16, height / 9);
    auto units = std::min(crop, 20);
    return {(width - crop * 16) / 2, crop * 16, crop * 9, units * 16, units * 9};
}

template <typename Pixel> std::array<uint8_t, 3> snapshot_edge_color(int width, int height, Pixel pixel) {
    std::map<std::array<uint8_t, 3>, int> counts;
    for (int i = 0; i < 64; ++i) {
        ++counts[pixel(width - 1, static_cast<int>(int64_t{i} * height / 64))];
        ++counts[pixel(static_cast<int>(int64_t{i} * width / 64), height - 1)];
    }
    return std::max_element(counts.begin(), counts.end(),
                            [](auto const& a, auto const& b) { return a.second < b.second; })
        ->first;
}
