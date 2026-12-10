#include "extension_probe.h"

#include <LibWeb/DOM/Document.h>
#include <LibWeb/HTML/LocalNavigable.h>
#include <LibWeb/HTML/Scripting/Environments.h>
#include <LibWeb/Page/Page.h>

#include <WebContent/ConnectionFromClient.h>
#include <WebContent/PageClient.h>

namespace Elaris::Extensions {} // namespace Elaris::Extensions

namespace WebContent {

// The message a hostile renderer would send. Each action is one thing such a renderer could do; the browser process
// must refuse or contain all of them.
//
//   diagnostics        reports the extension worlds this process holds
//   environment        reports the environment ID of the page's active document
//   resource           asks for the package file in `url`, claiming `environment_id` and `page_id`
void ConnectionFromClient::elaris_probe_extension_host(u64 probe_id, Web::PageId page_id, String action, URL::URL url,
                                                       Web::HTML::EnvironmentId environment_id) {
    auto report = [this, probe_id](String text, Web::HTML::EnvironmentId id) {
        async_elaris_extension_probe_result(probe_id, move(text), move(id));
    };

    // A forged request does not need a page of this process, and the page it names may not be one.
    if (action == "resource"sv) {
        Elaris::Extensions::forge_resource_request(page_id, url, environment_id, move(report));
        return;
    }

    auto page = this->page(page_id);
    if (!page.has_value() || !page->page().has_local_traversable()) {
        report("no page"_string, {});
        return;
    }
    auto navigable = page->page().local_traversable();
    auto document = navigable->active_document();
    if (!document) {
        report("no document"_string, {});
        return;
    }

    if (action == "diagnostics"sv) {
        report(Elaris::Extensions::diagnostics(), {});
    } else if (action == "environment"sv) {
        report("environment"_string, document->relevant_settings_object().id);
    } else {
        report("unknown action"_string, {});
    }
}

} // namespace WebContent
