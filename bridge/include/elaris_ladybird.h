#ifndef ELARIS_LADYBIRD_H
#define ELARIS_LADYBIRD_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct ElarisLadybird ElarisLadybird;
typedef struct ElarisLadybirdView ElarisLadybirdView;
typedef struct ElarisLadybirdWaker ElarisLadybirdWaker;

typedef enum {
    ELARIS_LADYBIRD_NAVIGATION = 1,
    ELARIS_LADYBIRD_TITLE = 2,
    ELARIS_LADYBIRD_LOADING = 3,
    ELARIS_LADYBIRD_FRAME = 4,
    ELARIS_LADYBIRD_HISTORY = 5, /* Whether the view can go back or forward changed. */
    ELARIS_LADYBIRD_FAVICON = 6,
    ELARIS_LADYBIRD_NEW_TAB,
    ELARIS_LADYBIRD_CONTEXT_MENU,
    ELARIS_LADYBIRD_CLIPBOARD,
    ELARIS_LADYBIRD_IME_CARET,
    ELARIS_LADYBIRD_NAVIGATION_COMMITTED = 11,
    ELARIS_LADYBIRD_DOWNLOAD = 12,
    ELARIS_LADYBIRD_FIND_RESULT = 13,
    ELARIS_LADYBIRD_SELECTED_TEXT = 14,
    ELARIS_LADYBIRD_PEEK = 15,
    ELARIS_LADYBIRD_LOAD_ERROR = 16,
    ELARIS_LADYBIRD_HOVERED_LINK = 17,
    ELARIS_LADYBIRD_TOOLTIP = 18,
    ELARIS_LADYBIRD_CURSOR = 19,
    ELARIS_LADYBIRD_PAGE_DIALOG = 20,
    ELARIS_LADYBIRD_CLOSE_DECISION = 21,
    ELARIS_LADYBIRD_FORM_PICKER = 22,      /* JSON in text, empty when dismissed. */
    ELARIS_LADYBIRD_NAVIGATION_ITEMS = 23, /* JSON session history targets in text; request_id echoes the request. */
    ELARIS_LADYBIRD_PERMISSION_PROMPT = 24,
    ELARIS_LADYBIRD_PERMISSION_SAVED = 25,
    ELARIS_LADYBIRD_PERMISSION_USE = 26, /* Permission key in text, visible flag in value. */
    ELARIS_LADYBIRD_WEB_FULLSCREEN = 27, /* Whether the page entered element fullscreen. */
    ELARIS_LADYBIRD_POPUP = 28,          /* Pending popup handle in request_id, activation in value. */
    ELARIS_LADYBIRD_POPUP_CLOSED = 29,
    /* URL in text, initiator origin in destination, application in selection. Value 1 asks to open the
     * link, 2 reports that it cannot be opened, and 0 clears the notice. */
    ELARIS_LADYBIRD_EXTERNAL_URL = 30,
    /* Browser-level, so view_id is 0. request_id echoes clear_browsing_data; value 0 reports a failure. */
    ELARIS_LADYBIRD_BROWSING_DATA_CLEARED = 31,
    /* JSON in text while accessibility is on. Value 1 is a whole tree {"seq","nodes"}, 2 a change
     * {"base","seq","nodes","removed"}, and 3 a focus change {"focus"}. */
    ELARIS_LADYBIRD_ACCESSIBILITY = 32,
    /* A wheel event finished. Value 1 when the page cancelled it with preventDefault, 2 when its scrolling moved
     * a scroller along the x axis, otherwise 0. Other scrolls, and elastic overscroll, do not count, so the host
     * may still use a sideways wheel that scrolls nothing sideways for a history swipe. */
    ELARIS_LADYBIRD_WHEEL_RESULT = 33,
    /* Whether the page is playing audio, in value. */
    ELARIS_LADYBIRD_PLAYING_AUDIO = 34,
    /* The page's process ended: value 1 when it crashed, 2 when it was ended for its memory use, and 0 once a reload
     * recovers the tab. The failed URL is in text. */
    ELARIS_LADYBIRD_CRASHED = 35,
    /* A screenshot was saved, its path in text, with value 1; or it failed, the reason in text, with value 0. */
    ELARIS_LADYBIRD_SCREENSHOT = 36,
    /* What the page can be translated into, as JSON in text: {"offered","translated","items":[{"language","label",
     * "checked","download","enabled"}]}. */
    ELARIS_LADYBIRD_TRANSLATION = 37,
    /* Answers elaris_ladybird_discard: value 1 once the tab's state is kept and its view may close, 0 when the tab
     * stays loaded, with Ladybird's DiscardBlockers bits saying why in request_id. */
    ELARIS_LADYBIRD_DISCARD = 38,
    /* The Compositor shows the view's frames in a CoreAnimation context of its own, whose ID is request_id
     * (0 when it no longer does). The host shows it with a CALayerHost. macOS only. */
    ELARIS_LADYBIRD_REMOTE_LAYER = 39,
    /* A frame snapshot the host asked for (elaris_ladybird_request_snapshot), in the favicon pixel fields;
     * they are empty when the view had no frame. request_id echoes the requested revision. */
    ELARIS_LADYBIRD_SNAPSHOT = 40,
    /* The tab holding this page's source (elaris_ladybird_view_source), pending in request_id. The host adopts it
     * with elaris_ladybird_adopt_popup. */
    ELARIS_LADYBIRD_SOURCE_TAB = 41,
    /* The image a context menu was opened on, for elaris_ladybird_copy_context_image, in the favicon pixel
     * fields. */
    ELARIS_LADYBIRD_CONTEXT_IMAGE = 42,
    /* The step of a passkey ceremony the page's user must see, as JSON in text, with value 1 and the step's id in
     * request_id. A step with the same id is an update, and value 0 takes the step away. The JSON is described in
     * src/passkey/passkey_prompter.h. */
    ELARIS_LADYBIRD_PASSKEY = 43,
    /* Test-only. What a probed renderer reported (elaris_ladybird_extension_probe): the probe id in request_id and
     * the report in text. Hosts other than tests ignore it. */
    ELARIS_LADYBIRD_EXTENSION_PROBE = 44,
    /* An extension's background service worker changed state. text is the extension ID, request_id the generation it
     * runs under and value an ElarisExtensionWorkerState. */
    ELARIS_LADYBIRD_EXTENSION_WORKER = 45,
    /* An event sent to an extension's worker was answered. text is the extension ID, request_id the event id from
     * elaris_ladybird_extension_event_dispatch and value an ElarisExtensionEventResult. */
    ELARIS_LADYBIRD_EXTENSION_EVENT = 46,
    /* An extension asked to be reloaded (chrome.runtime.reload). text is the extension ID. The host decides whether to.
     */
    ELARIS_LADYBIRD_EXTENSION_RELOAD = 47,
    /* A browser-owned extension popup document changed its bounded content size. */
    ELARIS_LADYBIRD_EXTENSION_POPUP_SIZE = 48,
} ElarisLadybirdEventKind;

/* Permission event text is the origin and selection is the permission key.
 * Prompt value 1 is a question, 2 is an OS denial notice, and 0 clears the prompt.
 * Saved value 1 is Allow and 2 is Block. */
int32_t elaris_ladybird_reply_to_permission(ElarisLadybirdView*, uint64_t request_id, int32_t choice);
/* Replace the ordinary session's site decisions with rows of [origin, key, choice]. */
int32_t elaris_ladybird_set_permissions(ElarisLadybird*, char const* json);
int32_t elaris_ladybird_set_permission_default(ElarisLadybird*, char const* key, int32_t blocked);
/* Bind a popup opened by source to a host view id. */
int32_t elaris_ladybird_adopt_popup(ElarisLadybird*, uint64_t source, uint64_t request_id, uint64_t view_id,
                                    ElarisLadybirdView**);
int32_t elaris_ladybird_exit_web_fullscreen(ElarisLadybirdView*);
/* Starts or stops reporting the page's accessibility tree as ACCESSIBILITY events. Starting asks for
 * the whole tree again, which also recovers from a change that did not apply. */
int32_t elaris_ladybird_set_accessibility(ElarisLadybirdView*, int32_t enabled);
/* Asks the page to "press", "focus" or "scroll_into_view" an accessibility node. */
int32_t elaris_ladybird_accessibility_action(ElarisLadybirdView*, int64_t node_id, char const* action);
/* Sets the caret or selection in a text node, in Unicode character offsets. */
int32_t elaris_ladybird_accessibility_select(ElarisLadybirdView*, int64_t node_id, int32_t start, int32_t end);
/* Answers the view's current EXTERNAL_URL event; stale request ids are ignored. */
int32_t elaris_ladybird_reply_to_external_url(ElarisLadybirdView*, uint64_t request_id, int32_t open);
/* Answers a PASSKEY step: choice is the index of the option the user chose, or -1 when the user cancelled or closed
 * the step. Stale request ids are ignored. */
int32_t elaris_ladybird_reply_to_passkey(ElarisLadybirdView*, uint64_t request_id, int32_t choice);
/* Answers a PASSKEY step that asks for a PIN, in UTF-8; null when the user gave none. */
int32_t elaris_ladybird_reply_to_passkey_pin(ElarisLadybirdView*, uint64_t request_id, char const* pin);
/* Choice 0 resets a permission, 1 allows it, and 2 blocks it. */
int32_t elaris_ladybird_set_permission(ElarisLadybird*, char const* origin, char const* key, int32_t choice);
/* Private view only. Choice -1 reads; 0 resets, 1 allows, 2 blocks. A stale origin returns -1 in result. */
int32_t elaris_ladybird_private_site_permission(ElarisLadybirdView*, char const* origin, char const* key,
                                                int32_t choice, int32_t* result);

/* Package files of extensions. The engine serves `chrome-extension://<id>/<path>` from the browser process, which asks
 * this provider; the renderer never reads a package and never says who is asking. `initiator_origin` is the serialized
 * origin of the document the browser process knows to be asking ("null" for an opaque one); `has_initiator` is 0 for
 * the user (a typed URL, UI navigation). The provider fills `out` and returns 0, or returns nonzero to refuse. Every
 * pointer in `out` must stay valid until the provider is called again on this thread; the bridge copies them at once.
 * `headers_json` is a JSON array of [name, value] pairs. Without a provider the scheme serves nothing. */
typedef struct {
    const char* url;
    int32_t has_initiator;
    const char* initiator_origin;
    int32_t is_private;
} ElarisExtensionResourceRequest;
typedef struct {
    const char* headers_json;
    const uint8_t* body;
    size_t body_len;
} ElarisExtensionResource;
typedef int32_t (*ElarisExtensionResourceProvider)(void* context, const ElarisExtensionResourceRequest* request,
                                                   ElarisExtensionResource* out);
/* Test-only, and refused unless ELARIS_EXTENSION_PROBES=1 is set in the host's environment. Asks the
 * view's renderer to act as a compromised one: action is "diagnostics", "environment" or "resource", and url is what it
 * asks for. `environment_of_probe` names the environment ID to claim: the one an earlier "environment" probe reported
 * (by its probe id), 0 for a random one, and UINT64_MAX for none. `page_id` is the page to claim for a "resource"
 * request, or 0 for the view's own. The answer arrives as an EXTENSION_PROBE event. */
int32_t elaris_ladybird_extension_probe(ElarisLadybirdView*, uint64_t probe_id, char const* action, char const* url,
                                        uint64_t environment_of_probe, uint64_t page_id);
/* Test-only, and refused unless ELARIS_EXTENSION_PROBES=1. The view's renderer sends the browser a messaging request as
 * a compromised renderer would, with ids it was not given: action is "open_channel", "open_channel_foreign",
 * "post_message", "close_port", "context_closed", "open_context" (port_id is the page ID to claim), "list_contexts",
 * "request_reload" or "diagnostics". The renderer reports what it did, as an ELARIS_LADYBIRD_EXTENSION_PROBE event. */
int32_t elaris_ladybird_extension_probe_messaging(ElarisLadybirdView*, uint64_t probe_id, char const* action,
                                                  uint64_t context_id, uint64_t port_id, char const* text);
/* The same from the extension's background worker, for the actions "open_channel", "post_message", "close_port",
 * "context_closed" and "diagnostics"; any other is reported as "unsupported". The report comes back with view_id 0. */
int32_t elaris_ladybird_extension_probe_worker_messaging(ElarisLadybird*, char const* extension, uint64_t probe_id,
                                                         char const* action, uint64_t context_id, uint64_t port_id,
                                                         char const* text);
/* The renderer-visible ID of the view's page, for forging a request with a page that is not its own. */
int32_t elaris_ladybird_view_page_id(ElarisLadybirdView*, uint64_t* page_id);
int32_t elaris_ladybird_set_extension_resource_provider(ElarisLadybird*, ElarisExtensionResourceProvider,
                                                        void* context);

/* The cross-process ID (namespace, local) of the view's active top-level document; fails if it has none yet. It names
 * that document and no other, even after a navigation to the same URL, so a host plans an extension run for it rather
 * than for a URL. */
int32_t elaris_ladybird_view_document_id(ElarisLadybirdView*, uint64_t* namespace_id, uint64_t* local_id);

/* Extensions. Content scripts run in an isolated JavaScript world of the page's renderer, never in the page's own
 * world. The host decides what runs where; the renderer re-checks the document before it runs anything.
 *
 * Runs scripts in the active top-level document of the view. `request` is JSON:
 *   {"op":"run","extension":<32 letters a-p>,"generation":<u64>,"document":{"namespace":<u64>,"local":<u64>} (from
 * elaris_ladybird_view_document_id),
 *
 *    "scripts":[{"name":<string>,"source":<string>}]}
 * The renderer ignores the request if the active document is no longer the one with that ID (a navigation to the same
 * URL makes a new document with a new ID) or the generation is older than the extension's newest revocation. Delivery
 * is asynchronous and there is no result. */
int32_t elaris_ladybird_extension_run(ElarisLadybirdView*, char const* request);
/* Background service workers of extensions. The browser process starts one, in a process of its own that hosts nothing
 * else, from the extension's package; no page or renderer can register, start or revive one. The worker's identity is
 * what this call names and nothing the worker says. */
typedef enum {
    ELARIS_EXTENSION_WORKER_STOPPED = 0,
    ELARIS_EXTENSION_WORKER_STARTING = 1,
    ELARIS_EXTENSION_WORKER_RUNNING = 2,
    ELARIS_EXTENSION_WORKER_STOPPING = 3,
} ElarisExtensionWorkerState;
typedef struct {
    uint32_t state; /* ElarisExtensionWorkerState */
    int32_t pid;    /* The worker's process, 0 when there is none. */
    uint64_t generation;
    uint64_t starts; /* How many processes have been started for it. */
} ElarisExtensionWorkerInfo;
/* Registers and starts the worker of `extension` from `script_url`, a `chrome-extension://<extension>/` URL, as a
 * module worker if `is_module`. A registration replaces any earlier one. Fails for a generation below the extension's
 * revocation floor. Needs the resource provider. */
int32_t elaris_ladybird_extension_worker_start(ElarisLadybird*, char const* extension, uint64_t generation,
                                               char const* script_url, int32_t is_module);
/* Ends the worker's process but keeps the registration. */
int32_t elaris_ladybird_extension_worker_stop(ElarisLadybird*, char const* extension);
int32_t elaris_ladybird_extension_worker_info(ElarisLadybird*, char const* extension, ElarisExtensionWorkerInfo* out);
/* The events the browser process can send a worker. A worker that is not running is started for one, and one that is
 * revoked or was never registered is not: the call fails. */
typedef enum {
    ELARIS_EXTENSION_EVENT_INSTALL = 0,
    ELARIS_EXTENSION_EVENT_ACTIVATE = 1,
} ElarisExtensionEventKind;
typedef enum {
    ELARIS_EXTENSION_EVENT_FAILED = 0,     /* The worker could not take it, or went away first. */
    ELARIS_EXTENSION_EVENT_DISPATCHED = 1, /* The worker dispatched it to its global scope. */
    ELARIS_EXTENSION_EVENT_TIMED_OUT = 2,  /* The worker did not answer in time and was ended. */
} ElarisExtensionEventResult;
int32_t elaris_ladybird_extension_event_dispatch(ElarisLadybird*, char const* extension, uint32_t kind,
                                                 uint64_t* event_id);
/* What the browser process knows of an enabled extension, for chrome.runtime: its generation, its manifest as JSON and
 * whether it may run in private windows. Content scripts are run, and contexts opened, only for an extension registered
 * here at the generation of the run. `apis_json` is a JSON array of the API permissions the user granted that the host
 * implements (such as "storage"); a context gets `chrome.<api>` only for those, and null grants none. Registering again
 * replaces it; revoking forgets it. */
int32_t elaris_ladybird_extension_register(ElarisLadybird*, char const* extension, uint64_t generation,
                                           char const* manifest_json, int32_t allowed_in_private,
                                           char const* apis_json);
/* Answers the chrome.storage calls of extensions. The data lives with the host, never in a renderer: the engine only
 * routes a call, already checked for who made it and for which extension, as JSON `request_json` and sends back what
 * the handler returns, also JSON. The returned string must stay valid until the handler is called again on this thread;
 * the bridge copies it at once. Returning null answers the call with an error. Without a handler every call is refused.
 */
typedef const char* (*ElarisExtensionStorageHandler)(void* context, const char* extension, const char* request_json);
int32_t elaris_ladybird_set_extension_storage_handler(ElarisLadybird*, ElarisExtensionStorageHandler, void* context);
/* Completes a deferred, browser-owned extension host request with JSON `response_json`. Only the live context/request
 * pair the router deferred can be completed; stale and unknown requests are refused. */
int32_t elaris_ladybird_extension_host_response(ElarisLadybird*, uint64_t context, uint64_t request,
                                                char const* response_json);
/* chrome.runtime lifecycle, chrome.action.onClicked, and browser tabs/windows events. Detail-bearing events require an
 * object or argument array in `details_json`; startup takes no details. Delivered to the extension's worker, starting
 * it if it has none. */
typedef enum {
    ELARIS_EXTENSION_RUNTIME_INSTALLED = 0,
    ELARIS_EXTENSION_RUNTIME_STARTUP = 1,
    ELARIS_EXTENSION_RUNTIME_ACTION_CLICKED = 2,
    ELARIS_EXTENSION_TABS_ACTIVATED = 3,
    ELARIS_EXTENSION_TABS_UPDATED = 4,
    ELARIS_EXTENSION_TABS_REMOVED = 5,
    ELARIS_EXTENSION_WINDOWS_FOCUS_CHANGED = 6,
} ElarisExtensionRuntimeEvent;
int32_t elaris_ladybird_extension_runtime_event(ElarisLadybird*, char const* extension, uint32_t kind,
                                                char const* details_json, uint64_t* event_id);
/* The bounds on what the browser process waits for. Every field is milliseconds and must not be zero. */
typedef struct {
    uint64_t idle_ms;        /* A worker with nothing outstanding for this long is ended. */
    uint64_t event_ms;       /* An event or a hold unfinished by then ends the worker. */
    uint64_t start_ms;       /* A worker whose script has not run by then is ended. */
    uint64_t close_grace_ms; /* A process that was asked to close is killed after this. */
    uint64_t backoff_ms;     /* After an unexpected end an event is refused for this long, doubling each time... */
    uint64_t backoff_max_ms; /* ...up to this. */
    uint64_t stable_ms;      /* A worker up this long without ending unexpectedly is forgiven its failures. */
} ElarisExtensionWorkerLimits;
int32_t elaris_ladybird_set_extension_worker_limits(ElarisLadybird*, ElarisExtensionWorkerLimits const*);
/* Keeps a starting or running worker from going idle while the host does work for it, such as answering an
 * asynchronous extension API call, until the hold is released or `event_ms` passes, when the worker is ended. */
int32_t elaris_ladybird_extension_worker_hold(ElarisLadybird*, char const* extension, uint64_t* hold);
int32_t elaris_ladybird_extension_worker_release(ElarisLadybird*, char const* extension, uint64_t hold);
/* The hosts an extension's own pages and background worker may read without the other side's consent (CORS), as Chrome
 * match patterns in a JSON array: what the user has granted of its `host_permissions`. The extension must be registered
 * at `generation`; a request for another generation, or for an extension that is not registered, fails. Replaces the
 * earlier list and sends it to the processes of that extension and to no other. The exemption covers CORS and nothing
 * else (not TLS verification, cookies, or request-server isolation), is asked again at every redirect and when the
 * response arrives, and never applies to a content script, whose requests are its page's. A revocation forgets the
 * list. At most 4096 patterns of 2048 bytes. */
int32_t elaris_ladybird_extension_set_host_access(ElarisLadybird*, char const* extension, uint64_t generation,
                                                  char const* patterns_json);
/* What every context of the extension needs to answer `runtime.getURL` and `chrome.i18n` without asking the browser, as
 * a JSON object: {"dynamic":{"host":string,"patterns":[string]},"i18n":{"ui_language":string,"accept_languages":
 * [string],"messages":{name:text}}}. `dynamic.host` and `patterns` name the URLs of resources listed with
 * `use_dynamic_url`; the browser process, not the engine, decides whether a request for one is served. `i18n.messages`
 * maps a lowercase message name to its text with placeholders already expanded, the predefined `@@` messages included.
 * The extension must be registered at `generation`; any other fails. Replaces the earlier object, reaches contexts
 * opened afterwards (not ones already open), and is forgotten by a revocation. At most 32 MiB. */
int32_t elaris_ladybird_extension_set_environment(ElarisLadybird*, char const* extension, uint64_t generation,
                                                  char const* environment_json);
/* Stops an extension everywhere. Its content-script worlds are revoked in every renderer: the engine refuses to enter
 * any function of their realms, whichever way the work was scheduled. The renderer process pinned to its pages is
 * killed, so they stop at once and their tabs show the crash page. Any request for it with a generation below `floor`
 * is ignored from now on. The extension's background worker, if any, is killed and forgotten, and none is started below
 * `floor`. */
int32_t elaris_ladybird_extension_revoke(ElarisLadybird*, char const* extension, uint64_t floor);

typedef enum {
    ELARIS_LADYBIRD_DIALOG_CLOSED = 0,
    ELARIS_LADYBIRD_DIALOG_ALERT = 1,
    ELARIS_LADYBIRD_DIALOG_CONFIRM,
    ELARIS_LADYBIRD_DIALOG_PROMPT,
    ELARIS_LADYBIRD_DIALOG_BEFORE_UNLOAD,
} ElarisLadybirdDialogKind;

typedef enum {
    ELARIS_LADYBIRD_DOWNLOAD_IN_PROGRESS = 1,
    ELARIS_LADYBIRD_DOWNLOAD_PAUSED,
    ELARIS_LADYBIRD_DOWNLOAD_COMPLETED,
    ELARIS_LADYBIRD_DOWNLOAD_CANCELLED,
    ELARIS_LADYBIRD_DOWNLOAD_FAILED,
} ElarisLadybirdDownloadStatus;

/* Bit flags for HISTORY events' value. */
#define ELARIS_LADYBIRD_HISTORY_BACK 1
#define ELARIS_LADYBIRD_HISTORY_FORWARD 2

typedef struct {
    ElarisLadybirdEventKind kind;
    uint64_t view_id;            /* The id the host gave the view that raised the event. */
    const char* text;            /* Borrowed until the callback returns; empty when unused. */
    int32_t value;               /* LOADING state, HISTORY flags, or SNAPSHOT original edge colour as 0x01RRGGBB. */
    const uint8_t* favicon_rgba; /* Borrowed RGBA8 pixels for FAVICON and SNAPSHOT, null when there are none. */
    int32_t favicon_width;
    int32_t favicon_height;
    int32_t favicon_stride;
    uint64_t request_id;
    const char* selection;
    int32_t caret[4]; /* Device pixels, relative to the viewport. */
    uint64_t download_id;
    uint64_t bytes_downloaded;
    uint64_t total_bytes;
    int32_t has_total_bytes;
    ElarisLadybirdDownloadStatus download_status;
    const char* destination; /* Borrowed UTF-8 path, valid until the callback returns. */
    const char* error;       /* Borrowed UTF-8 error, valid until the callback returns. */
    uint64_t current_match_index;
    uint64_t total_match_count;
    int32_t has_total_match_count;
    int32_t width;
    int32_t height;
} ElarisLadybirdEvent;

typedef void (*ElarisLadybirdEventCallback)(void* context, const ElarisLadybirdEvent* event);

/* Returned by elaris_ladybird_frame() while the view has not presented a frame yet. */
#define ELARIS_LADYBIRD_NO_FRAME 1
/* Returned by elaris_ladybird_gpu_frame() while every GPU surface is still in the host's hands. Ask again after
 * elaris_ladybird_release_frames(). */
#define ELARIS_LADYBIRD_BUSY 2
/* The displayed frame is a CPU bitmap, not a DMA-BUF. */
#define ELARIS_LADYBIRD_BITMAP_FRAME 3

typedef enum {
    /* Four bytes per pixel in R, G, B, A order; alpha is always opaque (255). */
    ELARIS_LADYBIRD_PIXEL_FORMAT_RGBA8 = 1,
} ElarisLadybirdPixelFormat;

/* The frame on display, described in device pixels. */
typedef struct {
    int32_t width;
    int32_t height;
    int32_t stride; /* Bytes per row elaris_ladybird_copy_frame() writes: width * 4. */
    ElarisLadybirdPixelFormat format;
    double device_pixel_ratio;
    /* What changed since the last copy (the whole frame after a size change). Empty when nothing did. */
    int32_t damage_x;
    int32_t damage_y;
    int32_t damage_width;
    int32_t damage_height;
    uint64_t serial; /* Increases with every frame the view presents. */
} ElarisLadybirdFrame;

/* The frame on display, shared with the host's GPU instead of copied.
 *
 * macOS: io_surface is a borrowed IOSurfaceRef of exactly width x height pixels, the bridge's own copy of the frame,
 * which stays unchanged until elaris_ladybird_release_frames() reports a newer frame drawn.
 *
 * Linux: dmabuf_fd is a descriptor the host owns for the frame's single-plane dmabuf (DRM format dmabuf_format, at
 * dmabuf_offset with rows of dmabuf_stride bytes, laid out by dmabuf_modifier). The dmabuf is dmabuf_width x
 * dmabuf_height pixels, the size its layout was made for, and the frame is its top-left width x height corner.
 * bitmap_id names the backing store, whose dmabuf the same descriptor refers to every time it shows a frame.
 * Ladybird does not paint into the store again until elaris_ladybird_release_frames() reports this frame, or a newer
 * one, read. */
typedef struct {
    void* io_surface;
    int32_t dmabuf_fd;
    uint32_t dmabuf_offset;
    uint32_t dmabuf_stride;
    uint32_t dmabuf_format;
    uint64_t dmabuf_modifier;
    int32_t dmabuf_width;
    int32_t dmabuf_height;
    int32_t bitmap_id;
    int32_t width;
    int32_t height;
    double device_pixel_ratio;
    uint64_t serial; /* As in ElarisLadybirdFrame. */
} ElarisLadybirdGpuFrame;

typedef enum {
    ELARIS_LADYBIRD_MOUSE_DOWN = 1,
    ELARIS_LADYBIRD_MOUSE_UP = 2,
    ELARIS_LADYBIRD_MOUSE_MOVE = 3,
    ELARIS_LADYBIRD_MOUSE_LEAVE = 4,
    ELARIS_LADYBIRD_MOUSE_WHEEL = 5,
    ELARIS_LADYBIRD_MOUSE_CANCEL = 6,
} ElarisLadybirdMouseType;

/* Bit flags for buttons. */
#define ELARIS_LADYBIRD_BUTTON_PRIMARY 1
#define ELARIS_LADYBIRD_BUTTON_SECONDARY 2
#define ELARIS_LADYBIRD_BUTTON_MIDDLE 4
/* A mouse's back and forward buttons. Releasing one traverses the view's history unless the page
 * cancels the mouseup, as in Ladybird's own views. */
#define ELARIS_LADYBIRD_BUTTON_BACKWARD 8
#define ELARIS_LADYBIRD_BUTTON_FORWARD 16

/* Bit flags for modifiers. SUPER is Command on macOS. */
#define ELARIS_LADYBIRD_MOD_ALT 1
#define ELARIS_LADYBIRD_MOD_CTRL 2
#define ELARIS_LADYBIRD_MOD_SHIFT 4
#define ELARIS_LADYBIRD_MOD_SUPER 8

/* Where a touchpad scroll is in its gesture. Plain wheel notches have no gesture. */
typedef enum {
    ELARIS_LADYBIRD_WHEEL_PHASE_NONE = 0,
    ELARIS_LADYBIRD_WHEEL_PHASE_ONGOING = 1,  /* Fingers on the touchpad. */
    ELARIS_LADYBIRD_WHEEL_PHASE_MOMENTUM = 2, /* Coasting after the fingers lifted. */
    ELARIS_LADYBIRD_WHEEL_PHASE_ENDED = 3,    /* The fingers lifted, or the momentum stopped. */
} ElarisLadybirdWheelPhase;

typedef struct {
    ElarisLadybirdMouseType type;
    int32_t x; /* Device pixels from the view's top-left. */
    int32_t y;
    int32_t button;  /* The button that changed, for DOWN and UP. */
    int32_t buttons; /* Every button held after the event. */
    int32_t modifiers;
    /* WHEEL only: logical pixels to scroll the page by; positive scrolls toward its end (down, right). */
    double wheel_delta_x;
    double wheel_delta_y;
    int32_t wheel_precise; /* Nonzero for touchpad-like pixel deltas rather than wheel notches. */
    ElarisLadybirdWheelPhase wheel_phase;
    int32_t click_count;
} ElarisLadybirdMouseEvent;

/* A trackpad pinch, which zooms the page's visual viewport about the pointer as Ladybird's own UI does. */
typedef struct {
    int32_t x; /* Device pixels from the view's top-left. */
    int32_t y;
    int32_t modifiers;
    double scale_delta;        /* Scale by 1 + scale_delta; positive zooms in. */
    int32_t continues_gesture; /* Nonzero for every step of a pinch after its first. */
} ElarisLadybirdPinchEvent;

typedef enum {
    ELARIS_LADYBIRD_KEY_PRESS = 1,
    ELARIS_LADYBIRD_KEY_RELEASE = 2,
} ElarisLadybirdKeyType;

typedef enum {
    ELARIS_LADYBIRD_KEY_CHARACTER = 1, /* The key that types code_point. */
    ELARIS_LADYBIRD_KEY_RETURN,
    ELARIS_LADYBIRD_KEY_BACKSPACE,
    ELARIS_LADYBIRD_KEY_DELETE,
    ELARIS_LADYBIRD_KEY_TAB,
    ELARIS_LADYBIRD_KEY_ESCAPE,
    ELARIS_LADYBIRD_KEY_LEFT,
    ELARIS_LADYBIRD_KEY_RIGHT,
    ELARIS_LADYBIRD_KEY_UP,
    ELARIS_LADYBIRD_KEY_DOWN,
    ELARIS_LADYBIRD_KEY_HOME,
    ELARIS_LADYBIRD_KEY_END,
    ELARIS_LADYBIRD_KEY_PAGE_UP,
    ELARIS_LADYBIRD_KEY_PAGE_DOWN,
    ELARIS_LADYBIRD_KEY_INSERT,
    ELARIS_LADYBIRD_KEY_PRINTSCREEN,
    ELARIS_LADYBIRD_KEY_SCROLLLOCK,
    ELARIS_LADYBIRD_KEY_PAUSE,
    ELARIS_LADYBIRD_KEY_SHIFTLEFT,
    ELARIS_LADYBIRD_KEY_SHIFTRIGHT,
    ELARIS_LADYBIRD_KEY_CONTROLLEFT,
    ELARIS_LADYBIRD_KEY_CONTROLRIGHT,
    ELARIS_LADYBIRD_KEY_ALTLEFT,
    ELARIS_LADYBIRD_KEY_ALTRIGHT,
    ELARIS_LADYBIRD_KEY_SUPERLEFT,
    ELARIS_LADYBIRD_KEY_SUPERRIGHT,
    ELARIS_LADYBIRD_KEY_F1 = 32,
    ELARIS_LADYBIRD_KEY_F12 = 43,
} ElarisLadybirdKey;

typedef struct {
    ElarisLadybirdKeyType type;
    ElarisLadybirdKey key;
    int32_t modifiers;
    uint32_t code_point; /* CHARACTER only. */
    int32_t repeat;
} ElarisLadybirdKeyEvent;

/* Development and test switches as bit flags. The Rust host sets them only in debug builds, and tests set them from
 * their own environment; release builds never set them, so the bridge reads no environment variables of its own. */
#define ELARIS_LADYBIRD_DEV_SANDBOX_OFF 1u
#define ELARIS_LADYBIRD_DEV_TEST_LOCATION 2u
#define ELARIS_LADYBIRD_DEV_MICROPHONE_DENIED 4u
#define ELARIS_LADYBIRD_DEV_GPU_FRAMES 8u
/* Call before elaris_ladybird_create. */
void elaris_ladybird_set_dev_options(uint32_t options);
/* Whether the host shows frames from GPU memory (Linux: as dmabufs it reads in place, or hands to the window system),
 * as ELARIS_LADYBIRD_DEV_GPU_FRAMES also asks. Call before elaris_ladybird_create. */
void elaris_ladybird_request_gpu_frames(int32_t requested);
/* The DRM device (dev_t) the window system presents on, for the Compositor to paint on that GPU too. Linux only; 0 is
 * unknown. Call before elaris_ladybird_create. */
void elaris_ladybird_set_presentation_device(uint64_t device, const uint64_t* modifiers, size_t count);
/* All calls, including callbacks, run on the thread that initializes the bridge. resource_dir may be NULL to use
 * the resources Ladybird finds beside its helper processes. */
int32_t elaris_ladybird_create(const char* resource_dir, const char* profile_dir, ElarisLadybirdEventCallback callback,
                               void* context, ElarisLadybird** out_bridge);
/* An optional per-application destination override. NULL restores the operating system Downloads directory. */
int32_t elaris_ladybird_set_download_directory(ElarisLadybird* bridge, const char* path);
/* Starts an HTTP(S) URL through Ladybird's request server and returns its Ladybird-side ID. */
int32_t elaris_ladybird_start_download(ElarisLadybird* bridge, const char* url, const char* suggested_filename,
                                       uint64_t* out_download_id);
/* Starts an HTTP(S) URL to a destination the user chose, replacing any file already there. */
int32_t elaris_ladybird_start_download_to(ElarisLadybird* bridge, const char* url, const char* destination,
                                          uint64_t* out_download_id);
int32_t elaris_ladybird_cancel_download(ElarisLadybird* bridge, uint64_t download_id);
/* Cancels every in-flight download. */
int32_t elaris_ladybird_cancel_active_downloads(ElarisLadybird* bridge);
/* Pauses (pause 1) or resumes (pause 0) a download. DOWNLOAD events' value carries bit 1 for a private
 * window's download, bit 2 when it can resume, and bit 4 while it waits to retry. */
int32_t elaris_ladybird_pause_download(ElarisLadybird* bridge, uint64_t download_id, int32_t pause);
/* Before shutdown: pauses resumable downloads, which Ladybird restores next launch, and cancels the rest. */
int32_t elaris_ladybird_suspend_downloads(ElarisLadybird* bridge);
/* Creates a view; every event it raises carries view_id, which the host chooses. */
int32_t elaris_ladybird_create_view(ElarisLadybird* bridge, uint64_t view_id, ElarisLadybirdView** out_view);
/* Creates a view in the shared private session. Its cookies, storage and cache never reach disk. */
int32_t elaris_ladybird_create_private_view(ElarisLadybird*, uint64_t view_id, ElarisLadybirdView** out_view);
enum {
    ELARIS_LADYBIRD_CLEAR_CACHE = 1,
    ELARIS_LADYBIRD_CLEAR_SITE_DATA = 2,
    ELARIS_LADYBIRD_CLEAR_DOWNLOAD_HISTORY = 4,
};
/* Clears the selected engine data last used at or after since_ms (Unix milliseconds; negative clears all
 * time). Completion arrives as BROWSING_DATA_CLEARED with the same request id. */
int32_t elaris_ladybird_clear_browsing_data(ElarisLadybird*, int64_t since_ms, int32_t flags, uint64_t request_id);
/* Describes every Ladybird process, as Ladybird's Task Manager shows them, in a JSON array written to *out_json. Each
 * entry is {"id", "pid", "kind", "private", "title", "site", "owner", "cpu", "memory", "spare", "tabs", "frames"}:
 * "id" is the process's child ID, which never names another process, "kind" its process name, "site" the site it
 * works for (empty for none), "owner" the child ID of the process it works for (null for none), "memory" bytes, and
 * "cpu" percent of one core. "tabs" are [{"view", "title"}] with the host's view id, or 0 for a view Elaris does not
 * own, and "frames" are [{"name", "url", "sandboxed"}]. Free the string with elaris_ladybird_free_string(). */
int32_t elaris_ladybird_processes(ElarisLadybird*, char** out_json);
/* Ends the process with this child ID; a process that is already gone counts as ended. */
int32_t elaris_ladybird_end_process(ElarisLadybird*, uint64_t child_id);
void elaris_ladybird_free_string(char*);
/* Replaces the autoplay default and site exceptions. Policies are 0 allow, 1 block audio, 2 block all;
 * json is an array of [origin, policy] rows. */
int32_t elaris_ladybird_set_autoplay(ElarisLadybird*, int32_t default_policy, char const* json);
/* Turns force dark mode on or off: pages without a dark theme of their own are darkened. */
int32_t elaris_ladybird_set_force_dark(ElarisLadybird*, int32_t enabled, char const* site_overrides_json);
int32_t elaris_ladybird_set_private_force_dark(ElarisLadybird*, int32_t enabled, char const* site_overrides_json);
/* Turns the content blocker on or off. Filter lists refresh while it is on, so turning it on fetches them. json is an
 * array of built-in list identifiers to enable; other built-in lists are disabled. Custom subscriptions keep their
 * enabled state. Enabling a list while the blocker is on fetches it straight away. */
int32_t elaris_ladybird_set_content_blocking(ElarisLadybird*, int32_t enabled, char const* json);
/* Adds and immediately downloads an HTTP(S) filter subscription. */
int32_t elaris_ladybird_add_content_blocker_subscription(ElarisLadybird*, char const* url);
/* Reads user-added filter list identifiers, names, and subscription URLs as a JSON array. */
int32_t elaris_ladybird_content_blocker_lists(ElarisLadybird*, char** out_json);
/* Removes a user-added subscription or local list and its managed list file. */
int32_t elaris_ladybird_remove_content_blocker_list(ElarisLadybird*, char const* identifier);
/* Imports a local filter list into Ladybird's managed profile storage. */
int32_t elaris_ladybird_import_content_blocker_list(ElarisLadybird*, char const* name, char const* contents);
/* Replaces the custom adblock rules applied to every page. */
int32_t elaris_ladybird_set_custom_content_blocker_filters(ElarisLadybird*, char const* filters);
/* Starts a fresh private session. Fails while any private view is open. */
int32_t elaris_ladybird_reset_private_session(ElarisLadybird*);
/* Sets the maximum frame rate reported to pages and used by Ladybird's compositor. */
int32_t elaris_ladybird_set_display_refresh_rate(ElarisLadybirdView* view, double refresh_rate);
/* A display ID of zero uses timer-based pacing. */
int32_t elaris_ladybird_set_display_metadata(ElarisLadybirdView* view, uint32_t display_id, double refresh_rate);
int32_t elaris_ladybird_load(ElarisLadybirdView* view, const char* url);
int32_t elaris_ladybird_navigation_items(ElarisLadybirdView* view, int32_t direction, uint64_t request);
int32_t elaris_ladybird_traverse_to_step(ElarisLadybirdView* view, int32_t step);
int32_t elaris_ladybird_reload(ElarisLadybirdView* view);
int32_t elaris_ladybird_reload_bypassing_cache(ElarisLadybirdView* view);
/* Opens the page's highlighted source in a new tab, reported as an ELARIS_LADYBIRD_POPUP. */
int32_t elaris_ladybird_view_source(ElarisLadybirdView* view);
int32_t elaris_ladybird_set_zoom(ElarisLadybirdView* view, double zoom);
int32_t elaris_ladybird_stop_loading(ElarisLadybirdView* view);
/* Moves through the view's session history: -1 goes back, 1 forward. */
int32_t elaris_ladybird_traverse_history(ElarisLadybirdView* view, int32_t delta);
/* Whether the view is on screen. Hidden views stop painting and pages see document.hidden. */
int32_t elaris_ladybird_set_visible(ElarisLadybirdView* view, int32_t visible);
/* Sets the viewport in device pixels and the device pixel ratio (display scale) it is laid out at. */
int32_t elaris_ladybird_resize(ElarisLadybirdView* view, int32_t width, int32_t height, double device_pixel_ratio);
/* Enables bounded content-size reports for this dedicated temporary extension popup view. */
int32_t elaris_ladybird_set_extension_popup_size_reporting(ElarisLadybirdView* view, int32_t enabled);
/* Describes the frame on display, or returns ELARIS_LADYBIRD_NO_FRAME. */
int32_t elaris_ladybird_frame(ElarisLadybirdView* view, ElarisLadybirdFrame* out_frame);
/* Copies the frame on display into rgba, which holds exactly stride * height bytes of the frame
 * elaris_ladybird_frame() last described, and clears its damage. The copy is the caller's; no Ladybird memory
 * outlives this call. */
int32_t elaris_ladybird_copy_frame(ElarisLadybirdView* view, uint8_t* rgba, size_t length);
/* Whether this build can share frames with the host's GPU: macOS always, Linux when Ladybird was built with Vulkan
 * dmabuf images and Vulkan starts on this machine. Elaris shows frames through the CPU otherwise. */
int32_t elaris_ladybird_gpu_frames_supported(void);
/* Makes elaris_ladybird_gpu_frame() available for the view (macOS and Linux): frames are shared with the host's GPU
 * and sampled in place, with no CPU copy. */
int32_t elaris_ladybird_set_gpu_frames(ElarisLadybirdView* view, int32_t enabled);
/* Whether the Compositor shows the view's frames itself, in a remote layer (REMOTE_LAYER events), rather than
 * handing them to the host. macOS only. */
int32_t elaris_ladybird_set_remote_layer(ElarisLadybirdView* view, int32_t enabled);
/* Asks for a top-aligned 16:9 preview, at most 320 pixels wide, as a SNAPSHOT event. */
int32_t elaris_ladybird_request_snapshot(ElarisLadybirdView* view, uint64_t revision);
/* Returns a GPU frame or a status: NO_FRAME, BUSY, or BITMAP_FRAME (read with copy_frame). */
int32_t elaris_ladybird_gpu_frame(ElarisLadybirdView* view, ElarisLadybirdGpuFrame* out_frame);
/* Reports the newest frame serial the host's GPU has finished with (macOS: drawn; Linux: read), freeing the surfaces
 * of older frames. */
int32_t elaris_ladybird_release_frames(ElarisLadybirdView* view, uint64_t completed_serial);
int32_t elaris_ladybird_mouse_event(ElarisLadybirdView* view, const ElarisLadybirdMouseEvent* event);
int32_t elaris_ladybird_pinch_event(ElarisLadybirdView* view, const ElarisLadybirdPinchEvent* event);
typedef enum {
    ELARIS_EDIT_COPY,
    ELARIS_EDIT_CUT,
    ELARIS_EDIT_PASTE,
    ELARIS_EDIT_SELECT_ALL,
    ELARIS_EDIT_MARK,
    ELARIS_EDIT_COMMIT,
} ElarisEdit;
int32_t elaris_ladybird_edit(ElarisLadybirdView*, ElarisEdit, const uint8_t* text, size_t length);
int32_t elaris_ladybird_discard_prepared(ElarisLadybirdView*, uint64_t request);
int32_t elaris_ladybird_load_prepared(ElarisLadybirdView*, uint64_t source, uint64_t request);
int32_t elaris_ladybird_open_context_target(ElarisLadybirdView*, uint64_t request, int32_t new_tab);
/* Keeps the link a context menu was opened on as a prepared navigation under the menu's request, for
 * elaris_ladybird_load_prepared to load in another view. */
int32_t elaris_ladybird_prepare_context_target(ElarisLadybirdView*, uint64_t request);
/* Opens the link a context menu was opened on in Peek, as a Shift click on it would. */
int32_t elaris_ladybird_peek_context_target(ElarisLadybirdView*, uint64_t request);
/* Raises ELARIS_LADYBIRD_CONTEXT_IMAGE with the image the context menu `request` was opened on. A menu
 * whose CONTEXT_MENU value has bit 128 set has one. */
int32_t elaris_ladybird_copy_context_image(ElarisLadybirdView*, uint64_t request);
/* Releases the retained image after the menu action has consumed it. Ignores superseded requests. */
int32_t elaris_ladybird_dismiss_context_menu(ElarisLadybirdView*, uint64_t request);
/* Applies a media context menu action to the media the menu was opened on. */
typedef enum {
    ELARIS_LADYBIRD_MEDIA_TOGGLE_PLAY = 1,
    ELARIS_LADYBIRD_MEDIA_TOGGLE_MUTE = 2,
    ELARIS_LADYBIRD_MEDIA_TOGGLE_PICTURE_IN_PICTURE = 3,
} ElarisLadybirdMediaAction;
int32_t elaris_ladybird_media_action(ElarisLadybirdView*, int32_t action);
/* Mutes or unmutes every page of the view, including pages it loads later. */
int32_t elaris_ladybird_set_muted(ElarisLadybirdView*, int32_t muted);
/* Searches case-insensitively, highlights all matches, and reports the request ID with the result. */
int32_t elaris_ladybird_find(ElarisLadybirdView*, const char* query, uint64_t request_id);
int32_t elaris_ladybird_find_next(ElarisLadybirdView*, uint64_t request_id);
int32_t elaris_ladybird_find_previous(ElarisLadybirdView*, uint64_t request_id);
/* PAGE_DIALOG events carry the dialog kind in value and prompt default in selection. */
int32_t elaris_ladybird_reply_to_dialog(ElarisLadybirdView*, uint64_t request_id, int32_t accepted,
                                        const uint8_t* response, size_t response_size);
/* A null response cancels. File paths use the platform filesystem encoding, separated by NUL bytes. */
int32_t elaris_ladybird_reply_to_picker(ElarisLadybirdView*, uint64_t request_id, const uint8_t* response,
                                        size_t response_size);
int32_t elaris_ladybird_preflight_close(ElarisLadybirdView*);
int32_t elaris_ladybird_find_end(ElarisLadybirdView*);
/* Reads the current webpage selection and returns it asynchronously with the request ID. */
int32_t elaris_ladybird_selected_text(ElarisLadybirdView*, uint64_t request_id);
/* Saves a PNG of the visible page, or of the whole page when full is nonzero, to the download directory. */
int32_t elaris_ladybird_take_screenshot(ElarisLadybirdView*, int32_t full);
/* Asks to put a hidden tab to sleep. Ladybird has its pages save their state, then answers with
 * ELARIS_LADYBIRD_DISCARD. With force nonzero, only a visible tab stays loaded: a tab Ladybird would keep, such as one
 * playing audio, sleeps too and keeps its history but not its sessionStorage. Once accepted, the host destroys the
 * view. */
int32_t elaris_ladybird_discard(ElarisLadybirdView*, int32_t memory_pressure, int32_t force);
/* Gives a new view with the sleeping tab's ID the history and state it had. Returns 1 when restored, 0 when there is
 * nothing to restore, and the host loads the page itself. */
int32_t elaris_ladybird_restore_discarded(ElarisLadybirdView*);
/* Forgets what a sleeping tab had, when it closes without waking. */
void elaris_ladybird_forget_discarded(uint64_t view_id);
/* Translates the page into language, or downloads what that needs when download is nonzero. An empty language shows
 * the page as it was. */
int32_t elaris_ladybird_translate(ElarisLadybirdView*, char const* language, int32_t download);
int32_t elaris_ladybird_key_event(ElarisLadybirdView* view, const ElarisLadybirdKeyEvent* event);
int32_t elaris_ladybird_set_focus(ElarisLadybirdView* view, int32_t focused);
/* Sets the colour scheme every page sees through prefers-color-scheme: nonzero for dark, zero for light. It is
 * Ladybird's website colour scheme setting, kept in the profile, so pages created later start in it too. */
int32_t elaris_ladybird_set_color_scheme(ElarisLadybird* bridge, int32_t dark);
/* The page text selection colour, as 0xAARRGGBB, for light and dark pages: open views now and later ones. */
int32_t elaris_ladybird_set_selection_colors(ElarisLadybird* bridge, uint32_t light, uint32_t dark);
/* Polls available Ladybird work without waiting; call regularly from the host event loop. */
int32_t elaris_ladybird_pump(ElarisLadybird* bridge);
/* Runs Ladybird work, blocking until there is some or timeout_us passes; a negative timeout waits until woken. For a
 * host that gives Ladybird a thread of its own. */
int32_t elaris_ladybird_wait(ElarisLadybird* bridge, int32_t timeout_us);
/* Wakes elaris_ladybird_wait from any thread. Create it on the bridge's thread; it stays safe to wake and destroy from
 * any thread, also after the bridge is gone. */
ElarisLadybirdWaker* elaris_ladybird_create_waker(ElarisLadybird* bridge);
void elaris_ladybird_wake(ElarisLadybirdWaker* waker);
void elaris_ladybird_destroy_waker(ElarisLadybirdWaker* waker);
void elaris_ladybird_destroy_view(ElarisLadybirdView* view);
void elaris_ladybird_destroy(ElarisLadybird* bridge);
const char* elaris_ladybird_last_error(void);

#ifdef __cplusplus
}
#endif
#endif
