#include "../src/snapshot.h"

#include <cstdlib>
#include <iostream>

int main() {
    auto require = [](bool condition) {
        if (!condition) {
            std::cerr << "snapshot regression failed\n";
            std::exit(1);
        }
    };
    auto short_frame = snapshot_crop(1920, 50);
    require(short_frame.width == 80 && short_frame.height == 45);
    require(short_frame.left == 920 && short_frame.source_width == 80 && short_frame.source_height == 45);
    auto tall_frame = snapshot_crop(1920, 2000);
    require(tall_frame.width == 320 && tall_frame.height == 180);
    require(tall_frame.source_width == 1920 && tall_frame.source_height == 1080);
    auto color = snapshot_edge_color(1920, 2000, [&](int x, int y) {
        require(x == 1919 || y == 1999);
        return std::array<uint8_t, 3>{10, 20, 30};
    });
    require(color == std::array<uint8_t, 3>{10, 20, 30});
}
