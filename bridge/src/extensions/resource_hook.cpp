#include "resource_hook.h"

namespace Web::ElarisExtensions {

static ResourceHandler& handler() {
    static auto& handler = *new ResourceHandler;
    return handler;
}

void set_resource_handler(ResourceHandler new_handler) {
    handler() = move(new_handler);
}

ResourceHandler const& resource_handler() {
    return handler();
}

} // namespace Web::ElarisExtensions
