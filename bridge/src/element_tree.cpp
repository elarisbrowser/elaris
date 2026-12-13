#include "element_tree.h"

#include <AK/JsonArray.h>
#include <AK/Vector.h>

namespace Elaris {

static constexpr size_t MAXIMUM_NODES = 500'000;
static constexpr size_t MAXIMUM_ELEMENTS = 100'000;
static constexpr size_t MAXIMUM_TEXT_SIZE = 16 * MiB;
// Longer values are no use in a selector. An exact match on a shorter value can't match them either.
static constexpr size_t MAXIMUM_VALUE_SIZE = 256;

static constexpr auto HTML_NAMESPACE = "http://www.w3.org/1999/xhtml"sv;

static JsonObject selector_attributes(JsonObject const& node) {
    JsonObject kept;
    auto attributes = node.get_object("attributes"sv);
    if (!attributes.has_value())
        return kept;
    // Whole, since a selector matches a single class or a case variant in them.
    for (auto name : {"id"sv, "class"sv}) {
        if (auto value = attributes->get_string(name); value.has_value())
            kept.set(name, *value);
    }
    for (auto name :
         {"name"sv, "aria-label"sv, "data-testid"sv, "data-test-id"sv, "title"sv, "alt"sv, "src"sv, "href"sv}) {
        if (auto value = attributes->get_string(name); value.has_value() && value->bytes().size() <= MAXIMUM_VALUE_SIZE)
            kept.set(name, *value);
    }
    return kept;
}

// Adds the size of the row's text to `text_size`.
static JsonArray element_row(JsonObject const& node, i64 id, i64 parent, bool html_document, size_t& text_size) {
    auto name = node.get_string("name"sv).value_or({});
    auto name_space = node.get_string("namespace"sv).value_or({});
    auto attributes = selector_attributes(node);
    auto is_html = name_space == HTML_NAMESPACE;
    if (is_html && html_document)
        name = name.to_ascii_lowercase();
    text_size += name.bytes().size();
    attributes.for_each_member([&](auto const&, auto const& value) { text_size += value.as_string().bytes().size(); });

    JsonArray row;
    row.must_append(id);
    row.must_append(parent);
    row.must_append(move(name));
    row.must_append(move(attributes));
    if (!is_html) {
        text_size += name_space.bytes().size();
        row.must_append(move(name_space));
    }
    return row;
}

std::string flatten_element_tree(JsonObject const& document, i64 target_node) {
    struct Visit {
        JsonObject const* node;
        // The closest element of the page itself, or -1.
        i64 parent;
        // The node is in a frame or a shadow tree of `parent`.
        bool nested;
    };
    Vector<Visit> pending;
    JsonArray elements;
    i64 target = -1;
    size_t visited = 0;
    size_t text_size = 0;
    bool html_document = false;

    pending.append({&document, -1, false});
    while (!pending.is_empty()) {
        auto [node, parent, nested] = pending.take_last();
        if (++visited > MAXIMUM_NODES)
            return {};
        auto type = node->get_string("type"sv).value_or({});
        auto id = node->get_integer<i64>("id"sv).value_or(0);
        auto index = parent;
        if (type == "element"sv && !nested) {
            index = static_cast<i64>(elements.size());
            // Names are in upper case in HTML documents only. In XHTML, `div` and `DIV` are different elements.
            if (elements.is_empty())
                html_document = node->get_string("name"sv) == "HTML"sv;
            auto row = element_row(*node, id, parent, html_document, text_size);
            if (elements.size() >= MAXIMUM_ELEMENTS || text_size > MAXIMUM_TEXT_SIZE)
                return {};
            elements.must_append(move(row));
        } else if (type == "shadow-root"sv || (type == "document"sv && parent >= 0)) {
            nested = true;
        }
        if (id != 0 && id == target_node)
            target = index;

        auto children = node->get_array("children"sv);
        if (!children.has_value())
            continue;
        // Last first, so that siblings are taken in document order.
        for (size_t i = children->size(); i-- > 0;) {
            if (auto const& child = children->at(i); child.is_object())
                pending.append({&child.as_object(), index, nested});
        }
    }
    if (target < 0)
        return {};

    JsonObject result;
    result.set("target"sv, target);
    result.set("elements"sv, move(elements));
    auto json = result.serialized();
    auto bytes = json.bytes_as_string_view();
    return {bytes.characters_without_null_termination(), bytes.length()};
}

} // namespace Elaris
