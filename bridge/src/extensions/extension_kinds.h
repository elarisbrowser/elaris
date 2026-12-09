#pragma once

#include <AK/Types.h>

namespace Elaris::Extensions {

// Where an extension's JavaScript runs. The browser process decides which of these a renderer's code is, from its own
// records, and never from what the renderer says.
enum class ContextKind : u8 {
    ContentScript,
    ExtensionPage,
    ServiceWorker,
};

// Why a port closed, as the other end is told. Chrome's own errors are chosen from these by the receiving renderer, so
// nothing but `Error` carries text a renderer wrote, and that is bounded and only ever reaches a context of the same
// extension.
enum class DisconnectReason : u8 {
    // An ordinary disconnect, or the other end went away. No error.
    Closed = 0,
    // Nothing was listening: no context of the extension, or none with a listener, could take the message.
    NoReceiver = 1,
    // A receiver was listening but closed without answering.
    NoResponse = 2,
    // A receiver's listener threw, or its promise rejected, and says so. The text follows.
    Error = 3,
};

} // namespace Elaris::Extensions
