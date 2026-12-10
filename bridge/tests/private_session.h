#pragma once

#include <elaris_ladybird.h>

extern "C" int32_t elaris_ladybird_test_create_private_view(ElarisLadybird*, uint64_t, ElarisLadybirdView**);
extern "C" int32_t elaris_ladybird_test_reset_private_session(ElarisLadybird*);
extern "C" int32_t elaris_ladybird_test_start_private_download(ElarisLadybirdView*, char const* url,
                                                               char const* filename);
extern "C" uint64_t elaris_ladybird_test_private_request_servers(ElarisLadybird*);

// An extension worker, as the engine knows it, and an answer submitted as that worker: for the tests that speak as one.
extern "C" uint64_t elaris_ladybird_test_extension_worker_agent(ElarisLadybird*, char const* extension);
extern "C" int32_t elaris_ladybird_test_submit_extension_event_answer(ElarisLadybird*, uint64_t agent,
                                                                      uint64_t event_id, int32_t dispatched);
