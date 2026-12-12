#pragma once

#include <AK/JsonObject.h>
#include <AK/Types.h>

#include <string>

namespace Elaris {

// Turns the DOM tree Ladybird reads for its inspector into a flat list of the page's own elements, as JSON:
// {"target":INDEX,"elements":[[ID,PARENT,NAME,{ATTRIBUTE:VALUE}],...]}. Parents come before their children, PARENT is
// an index or -1, and only attributes useful in a selector are kept. An element that isn't HTML has its namespace as a
// fifth item, which is empty when it has none.
//
// `target` is the element for `node`. A node inside a frame or a shadow tree, which the page's style rules can't reach,
// is answered with the frame or the shadow host. The result is empty when the page has no such node or is too large.
// The tree comes from the page's process, so nothing in it is trusted to be well formed.
std::string flatten_element_tree(AK::JsonObject const& document, i64 node);

} // namespace Elaris
