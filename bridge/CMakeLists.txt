# Included through CMAKE_PROJECT_ladybird_INCLUDE. Defer target creation until
# Ladybird has declared its libraries, while keeping Ladybird the top-level
# project for its Rust rules and helper-process paths.
set(ELARIS_BRIDGE_DIR "${CMAKE_CURRENT_LIST_DIR}")

include("${ELARIS_BRIDGE_DIR}/Peek.cmake")

function(elaris_add_ladybird_bridge)
    elaris_patch_ladybird(peek
        Libraries/LibWeb/DOM/Element.cpp
        Libraries/LibWeb/Page/EventHandler.cpp
        Libraries/LibWebView/WebContentPage.cpp
        Libraries/LibWebView/ViewImplementation.h)
    elaris_patch_ladybird(color-picker-cancel Libraries/LibWeb/HTML/HTMLInputElement.cpp)
    elaris_patch_ladybird(file-picker-document Libraries/LibWeb/Page/Page.cpp)
    elaris_patch_ladybird(external-url-host Libraries/LibWebView/ViewImplementation.cpp)
    elaris_patch_ladybird(audio-output Libraries/LibWebView/HelperProcess.cpp)
    # Tells the host whether a wheel event scrolled sideways, so a sideways swipe over a scroller does not go back.
    elaris_patch_ladybird(wheel-scroll-result
        Libraries/LibWebCommon/Page/EventResult.h
        Libraries/LibWeb/HTML/EventLoop/EventLoop.cpp
        Libraries/LibWeb/HTML/LocalNavigable.cpp
        Libraries/LibWeb/HTML/LocalNavigable.h)
    elaris_patch_ladybird(disable-reporting
        Libraries/LibWebView/ReportSubmission.cpp
        Libraries/LibWebView/Settings.h)
    # Reports name the Elaris version that sent them.
    file(STRINGS "${ELARIS_BRIDGE_DIR}/../Cargo.toml" elaris_version_line REGEX "^version = " LIMIT_COUNT 1)
    string(REGEX REPLACE "^version = \"([^\"]+)\".*" "\\1" elaris_version "${elaris_version_line}")
    target_compile_definitions(LibWebView PRIVATE "ELARIS_APPLICATION_VERSION=\"${elaris_version}\"")
    target_include_directories(LibWebView PRIVATE "${ELARIS_BRIDGE_DIR}/src")
    elaris_patch_ladybird(private-request-servers
        Libraries/LibWebView/Application.cpp
        Libraries/LibWebView/RequestServerManager.cpp
        Libraries/LibWebView/RequestServerManager.h)
    # Content scripts run in isolated extension worlds inside WebContent. The world code is Elaris's own and is
    # built into the renderer; the patch only routes the browser's "elaris-extension" request to it.
    elaris_patch_ladybird(extension-worlds
        Services/WebContent/ConnectionFromClient.cpp
        Services/WebContent/ConnectionFromClient.h)
    # Typed messages between the browser process and WebContent for extension scripts and package resources.
    elaris_patch_ladybird_ipc(extension-ipc
        Services/WebContent/WebContentServer.ipc
        Services/WebContent/WebContentClient.ipc
        Services/WebContent/WebWorkerServer.ipc
        Services/WebContent/WebWorkerClient.ipc)
    target_sources(webcontentservice PRIVATE
        "${ELARIS_BRIDGE_DIR}/src/extensions/extension_worlds.cpp"
        "${ELARIS_BRIDGE_DIR}/src/extensions/extension_loader.cpp"
        "${ELARIS_BRIDGE_DIR}/src/extensions/extension_probe.cpp"
        "${ELARIS_BRIDGE_DIR}/src/extensions/chrome_api.cpp"
        "${ELARIS_BRIDGE_DIR}/src/extensions/extension_messages.cpp")
    target_include_directories(webcontentservice PRIVATE "${ELARIS_BRIDGE_DIR}/src")
    # The hook LibWeb asks for package files through lives in LibWeb, so the loader (in WebContent) can install it.
    # Revoking an extension makes the engine refuse to enter the functions of its realms, whichever way their work was
    # scheduled. The check is one global in LibJS (its object library); Elaris installs it.
    elaris_patch_ladybird(extension-revocation
        Libraries/LibJS/Runtime/AbstractOperations.cpp
        Libraries/LibWeb/Bindings/MainThreadVM.cpp
        Libraries/LibWeb/HTML/WindowOrWorkerGlobalScope.cpp
        Libraries/LibWeb/HTML/WindowOrWorkerGlobalScope.h
        Libraries/LibWeb/HTML/Timer.cpp
        Libraries/LibWeb/HTML/Timer.h)
    target_sources(LibJSObjects PRIVATE "${ELARIS_BRIDGE_DIR}/src/extensions/realm_revocation.cpp")
    target_include_directories(LibJSObjects PRIVATE "${ELARIS_BRIDGE_DIR}/src")
    target_include_directories(LibWeb PRIVATE "${ELARIS_BRIDGE_DIR}/src")
    # An extension's background service worker runs on a thread of a process of its own, hosted as upstream hosts any
    # worker, with a ServiceWorkerGlobalScope and no owner. The browser process starts it and answers its requests.
    elaris_patch_ladybird(extension-workers
        Services/WebContent/Worker/ConnectionFromClient.cpp
        Services/WebContent/Worker/ConnectionFromClient.h
        Services/WebContent/Worker/WorkerHost.cpp
        Services/WebContent/Worker/WorkerHost.h
        Libraries/LibWeb/HTML/WorkerGlobalScope.cpp
        Libraries/LibWeb/HTML/Scripting/Environments.cpp
        Libraries/LibWeb/ServiceWorker/ServiceWorkerGlobalScope.h
        Libraries/LibWeb/ServiceWorker/ServiceWorkerGlobalScope.cpp)
    # This revision of the binding generator has no exposure set for a service worker's global scope. Elaris generates it
    # from the generator's own modules, after the main generator has run, and builds it into LibWeb.
    set(service_worker_bindings_directory "${CMAKE_BINARY_DIR}/Libraries/LibWeb/Bindings")
    set(service_worker_bindings
        "${service_worker_bindings_directory}/ServiceWorkerExposedInterfaces.cpp"
        "${service_worker_bindings_directory}/ServiceWorkerExposedInterfaces.h")
    add_custom_command(
        OUTPUT ${service_worker_bindings}
        COMMAND "${Python3_EXECUTABLE}" "${ELARIS_BRIDGE_DIR}/tools/generate_service_worker_bindings.py"
            --ladybird-source "${LADYBIRD_SOURCE_DIR}"
            --depfile "${service_worker_bindings_directory}/LibWebBindings.d"
            -o "${service_worker_bindings_directory}"
        DEPENDS "${ELARIS_BRIDGE_DIR}/tools/generate_service_worker_bindings.py"
            "${service_worker_bindings_directory}/ServiceWorkerGlobalScope.h"
        COMMENT "Generating the interfaces exposed to service workers"
        VERBATIM)
    add_custom_target(elaris_generate_service_worker_bindings DEPENDS ${service_worker_bindings})
    add_dependencies(elaris_generate_service_worker_bindings generate_bindings)
    add_dependencies(LibWeb elaris_generate_service_worker_bindings)
    target_sources(LibWeb PRIVATE "${service_worker_bindings_directory}/ServiceWorkerExposedInterfaces.cpp")
    elaris_patch_ladybird(extension-worker-host
        Libraries/LibWebView/RequestServerSiteBindings.cpp
        Libraries/LibWebView/RequestServerSiteBindings.h
        Libraries/LibWebView/WorkerAgentManager.cpp
        Libraries/LibWebView/WorkerAgentManager.h
        Libraries/LibWebView/WebWorkerClient.cpp
        Libraries/LibWebView/WebWorkerClient.h)
    # The browser process answers those requests from the packages it has verified.
    elaris_patch_ladybird(extension-browser-process
        Libraries/LibWebView/WebContentClient.cpp
        Libraries/LibWebView/WebContentClient.h
        Libraries/LibWebView/WebContentPage.h
        Libraries/LibWebView/NavigationLoader.cpp
        Libraries/LibWebView/NavigationLoader.h
        Libraries/LibWebView/CanonicalDocument.cpp
        Libraries/LibWebView/CanonicalDocument.h
        Libraries/LibWebView/CanonicalNavigable.cpp
        Libraries/LibWebView/CanonicalTraversable.cpp)
    target_sources(LibWebView PRIVATE
        "${ELARIS_BRIDGE_DIR}/src/extensions/host_access_broker.cpp"
        "${ELARIS_BRIDGE_DIR}/src/extensions/resource_broker.cpp"
        "${ELARIS_BRIDGE_DIR}/src/extensions/message_router.cpp")
    # `chrome` for an extension's own pages: LibWeb offers a document's window to a hook as it is set up, and the renderer
    # decides (by asking the browser process) whether the document is an extension's. LibWeb knows nothing more.
    elaris_patch_ladybird(extension-bindings
        Libraries/LibWeb/HTML/Scripting/WindowEnvironmentSettingsObject.cpp)
    target_sources(LibWeb PRIVATE "${ELARIS_BRIDGE_DIR}/src/extensions/window_hook.cpp")
    # chrome-extension: URLs: a tuple origin per extension, a secure context, and a scheme fetch that asks the browser
    # process through a hook (in LibFetch, so WebContent can install a handler) for files of the package.
    elaris_patch_ladybird(extension-scheme
        Libraries/LibURL/URL.cpp
        Libraries/LibWebCommon/SecureContexts/AbstractOperations.cpp
        Libraries/LibWebCommon/Fetch/Infrastructure/URL.cpp
        Libraries/LibFetch/Fetch/Fetching/Fetching.cpp
        Libraries/LibFetch/Fetch/Infrastructure/ClientContextSnapshot.h
        Libraries/LibWeb/Fetch/Fetching/ClientContextSnapshots.cpp)
    target_sources(LibFetch PRIVATE
        "${ELARIS_BRIDGE_DIR}/src/extensions/host_access.cpp"
        "${ELARIS_BRIDGE_DIR}/src/extensions/resource_hook.cpp"
        "${ELARIS_BRIDGE_DIR}/src/extensions/extension_fetch.cpp")
    target_include_directories(LibFetch PRIVATE "${ELARIS_BRIDGE_DIR}/src")
    # LibWeb builds the snapshot, so it needs the patched header ahead of the original.
    target_include_directories(LibWeb BEFORE PRIVATE "${CMAKE_BINARY_DIR}/elaris-extension-scheme/compiled/Libraries")
    if(TARGET harfbuzz AND ELARIS_VCPKG_PREFIX)
        # The installed vcpkg config incorrectly publishes `//include/harfbuzz`.
        set_property(TARGET harfbuzz PROPERTY INTERFACE_INCLUDE_DIRECTORIES
            "${ELARIS_VCPKG_PREFIX}/include/harfbuzz")
    endif()

    if(ELARIS_VCPKG_PREFIX)
        foreach(helper IN LISTS ladybird_helper_processes)
            if(TARGET ${helper})
                target_link_options(${helper} PRIVATE
                    "-Wl,-rpath,${CMAKE_BINARY_DIR}/lib"
                    "-Wl,-rpath,${ELARIS_VCPKG_PREFIX}/lib")
            endif()
        endforeach()
    endif()

    add_library(elaris_ladybird SHARED
        "${ELARIS_BRIDGE_DIR}/src/bridge.cpp"
        "${ELARIS_BRIDGE_DIR}/src/extensions/background_workers.cpp"
        "${ELARIS_BRIDGE_DIR}/src/passkey/passkey_prompter.cpp")
    if(TARGET ladybird_build_resource_files)
        # Ladybird's UI target stages the pages, templates, PDF.js viewer and fonts that the helper processes load. Build
        # that step with the bridge, so a clean build has the resources it needs.
        add_dependencies(elaris_ladybird ladybird_build_resource_files)
    endif()
    if(APPLE)
        set(objc_sources
            "${ELARIS_BRIDGE_DIR}/src/notification_backend_macos.mm"
            "${ELARIS_BRIDGE_DIR}/src/external_url_handler_macos.mm"
            "${ELARIS_BRIDGE_DIR}/src/spell_checker_macos.mm"
            "${ELARIS_BRIDGE_DIR}/src/frame_blitter_macos.mm"
            "${ELARIS_BRIDGE_DIR}/src/picture_in_picture_macos.mm"
            "${ELARIS_BRIDGE_DIR}/src/media_controls_macos.mm"
            "${LADYBIRD_SOURCE_DIR}/UI/Qt/MicrophoneAuthorizerMacOS.mm")
        # Ladybird's macOS translator reaches Apple's Translation framework through its Swift library, which Ladybird's
        # UI builds only with Swift and a recent enough SDK. Without it, pages are not offered translation.
        if(TARGET ladybird_translation_service)
            list(APPEND objc_sources
                "${LADYBIRD_SOURCE_DIR}/UI/Qt/TranslatorMac.mm"
                "${LADYBIRD_SOURCE_DIR}/UI/Qt/Conversions.mm")
            target_link_libraries(elaris_ladybird PRIVATE ladybird_translation_service "-framework NaturalLanguage")
            target_link_options(elaris_ladybird PRIVATE "LINKER:-weak_framework,Translation")
            target_compile_definitions(elaris_ladybird PRIVATE ELARIS_HAS_TRANSLATOR)
        endif()
        target_sources(elaris_ladybird PRIVATE ${objc_sources})
        set_source_files_properties(${objc_sources} PROPERTIES COMPILE_FLAGS "-fobjc-arc")
        target_link_libraries(elaris_ladybird PRIVATE
            "-framework AVFoundation" "-framework CoreServices" "-framework UserNotifications" "-framework Cocoa"
            "-framework MediaPlayer" "-framework QuartzCore" "-framework Metal" "-framework IOSurface")
    elseif(LINUX)
        find_package(PkgConfig REQUIRED)
        pkg_check_modules(ELARIS_GIO REQUIRED IMPORTED_TARGET gio-2.0)
        target_sources(elaris_ladybird PRIVATE "${ELARIS_BRIDGE_DIR}/src/external_url_handler_linux.cpp")
        target_link_libraries(elaris_ladybird PRIVATE PkgConfig::ELARIS_GIO)
        # The GPU the window system presents on, for the Compositor to paint on.
        if(USE_VULKAN_DMABUF_IMAGES)
            target_sources(elaris_ladybird PRIVATE "${ELARIS_BRIDGE_DIR}/src/presentation_gpu_linux.cpp")
            target_link_libraries(elaris_ladybird PRIVATE Vulkan::Vulkan)
        endif()
    endif()
    target_compile_features(elaris_ladybird PRIVATE cxx_std_20)
    target_include_directories(elaris_ladybird PUBLIC "${ELARIS_BRIDGE_DIR}/include")
    target_compile_definitions(elaris_ladybird PRIVATE
        "ELARIS_LADYBIRD_HELPER_DIR=\"$<TARGET_FILE_DIR:WebContent>\"")
    if(ELARIS_VCPKG_PREFIX)
        set_property(TARGET elaris_ladybird APPEND PROPERTY BUILD_RPATH "${ELARIS_VCPKG_PREFIX}/lib")
        target_link_options(elaris_ladybird PRIVATE "-Wl,-rpath,${ELARIS_VCPKG_PREFIX}/lib")
    endif()
    get_target_property(patched_headers LibWebView ELARIS_PATCHED_INCLUDE_DIRS)
    get_target_property(patched_common_headers LibWebCommon ELARIS_PATCHED_INCLUDE_DIRS)
    list(APPEND patched_headers ${patched_common_headers})
    target_include_directories(elaris_ladybird SYSTEM BEFORE PRIVATE ${patched_headers})
    target_include_directories(elaris_ladybird SYSTEM PRIVATE
        "${LADYBIRD_SOURCE_DIR}"
        "${LADYBIRD_SOURCE_DIR}/Libraries"
        "${LADYBIRD_SOURCE_DIR}/Services"
        "${CMAKE_BINARY_DIR}"
        "${CMAKE_BINARY_DIR}/Libraries"
        "${CMAKE_BINARY_DIR}/Services"
    )
    target_link_libraries(elaris_ladybird PRIVATE AK LibWebView LibWebCommon LibCore LibFileSystem LibGfx LibHTTP LibIPC LibURL LibUnicode)

    if(CMAKE_CXX_COMPILER_ID MATCHES "Clang|GNU")
        target_compile_options(elaris_ladybird PRIVATE -Wall -Wextra -Wpedantic)
    endif()
    if(CMAKE_CXX_COMPILER_ID MATCHES "Clang")
        # Ladybird's application declaration macro expands AK::TRY's GNU statement expression.
        target_compile_options(elaris_ladybird PRIVATE -Wno-gnu-statement-expression-from-macro-expansion)
    endif()

    if(ELARIS_BUILD_SMOKE_TESTS)
        add_executable(elaris_snapshot_test "${ELARIS_BRIDGE_DIR}/tests/snapshot.cpp")
        target_compile_features(elaris_snapshot_test PRIVATE cxx_std_20)
        add_test(NAME elaris_snapshot_test COMMAND elaris_snapshot_test)
        target_compile_definitions(elaris_ladybird PRIVATE ELARIS_BUILD_SMOKE_TESTS)
        add_executable(elaris_ladybird_smoke "${ELARIS_BRIDGE_DIR}/tests/smoke.cpp")
        target_compile_features(elaris_ladybird_smoke PRIVATE cxx_std_20)
        target_link_libraries(elaris_ladybird_smoke PRIVATE elaris_ladybird)
        if(ELARIS_VCPKG_PREFIX)
            set_property(TARGET elaris_ladybird_smoke APPEND PROPERTY BUILD_RPATH "${ELARIS_VCPKG_PREFIX}/lib")
            target_link_options(elaris_ladybird_smoke PRIVATE "-Wl,-rpath,${ELARIS_VCPKG_PREFIX}/lib")
        endif()
        add_test(NAME elaris_ladybird_smoke
            COMMAND elaris_ladybird_smoke
                "${LADYBIRD_SOURCE_DIR}/Base/res"
                "${CMAKE_BINARY_DIR}/elaris-smoke-profile"
                "${ELARIS_BRIDGE_DIR}/tests/smoke.html"
        )
        add_test(NAME elaris_ladybird_form_pickers
            COMMAND elaris_ladybird_smoke
                "${LADYBIRD_SOURCE_DIR}/Base/res"
                "${CMAKE_BINARY_DIR}/elaris-picker-smoke-profile"
                "${ELARIS_BRIDGE_DIR}/tests/smoke.html"
                --form-pickers
        )
        if(APPLE)
            set_tests_properties(elaris_ladybird_smoke elaris_ladybird_form_pickers PROPERTIES
                ENVIRONMENT "DYLD_LIBRARY_PATH=${CMAKE_BINARY_DIR}/lib:${ELARIS_VCPKG_PREFIX}/lib")
        elseif(UNIX)
            set_tests_properties(elaris_ladybird_smoke elaris_ladybird_form_pickers PROPERTIES
                ENVIRONMENT "LD_LIBRARY_PATH=${CMAKE_BINARY_DIR}/lib:${ELARIS_VCPKG_PREFIX}/lib")
        endif()

        add_executable(elaris_ladybird_download_smoke "${ELARIS_BRIDGE_DIR}/tests/download_smoke.cpp")
        target_compile_features(elaris_ladybird_download_smoke PRIVATE cxx_std_20)
        target_link_libraries(elaris_ladybird_download_smoke PRIVATE elaris_ladybird)
        if(ELARIS_VCPKG_PREFIX)
            set_property(TARGET elaris_ladybird_download_smoke APPEND PROPERTY BUILD_RPATH "${ELARIS_VCPKG_PREFIX}/lib")
            target_link_options(elaris_ladybird_download_smoke PRIVATE "-Wl,-rpath,${ELARIS_VCPKG_PREFIX}/lib")
        endif()
        add_test(NAME elaris_ladybird_download_smoke
            COMMAND elaris_ladybird_download_smoke
                "${LADYBIRD_SOURCE_DIR}/Base/res"
                "${CMAKE_BINARY_DIR}/elaris-download-smoke"
        )
        if(APPLE)
            set_tests_properties(elaris_ladybird_download_smoke PROPERTIES
                ENVIRONMENT "DYLD_LIBRARY_PATH=${CMAKE_BINARY_DIR}/lib:${ELARIS_VCPKG_PREFIX}/lib")
        elseif(UNIX)
            set_tests_properties(elaris_ladybird_download_smoke PROPERTIES
                ENVIRONMENT "LD_LIBRARY_PATH=${CMAKE_BINARY_DIR}/lib:${ELARIS_VCPKG_PREFIX}/lib")
        endif()

        if(APPLE)
            add_executable(elaris_ladybird_picture_in_picture "${ELARIS_BRIDGE_DIR}/tests/picture_in_picture.cpp")
            target_compile_features(elaris_ladybird_picture_in_picture PRIVATE cxx_std_20)
            target_link_libraries(elaris_ladybird_picture_in_picture PRIVATE elaris_ladybird)
            if(ELARIS_VCPKG_PREFIX)
                set_property(TARGET elaris_ladybird_picture_in_picture APPEND PROPERTY BUILD_RPATH "${ELARIS_VCPKG_PREFIX}/lib")
                target_link_options(elaris_ladybird_picture_in_picture PRIVATE "-Wl,-rpath,${ELARIS_VCPKG_PREFIX}/lib")
            endif()
            add_test(NAME elaris_ladybird_picture_in_picture
                COMMAND elaris_ladybird_picture_in_picture
                    "${LADYBIRD_SOURCE_DIR}/Base/res"
                    "${CMAKE_BINARY_DIR}/elaris-picture-in-picture-profile"
                    "${ELARIS_BRIDGE_DIR}/tests/picture_in_picture.html"
                    "${LADYBIRD_SOURCE_DIR}/Tests/LibMedia/vp9_in_webm.webm"
            )
            set_tests_properties(elaris_ladybird_picture_in_picture PROPERTIES
                ENVIRONMENT "DYLD_LIBRARY_PATH=${CMAKE_BINARY_DIR}/lib:${ELARIS_VCPKG_PREFIX}/lib")
        endif()

        add_executable(elaris_ladybird_passkey_prompter
            "${ELARIS_BRIDGE_DIR}/tests/passkey_prompter.cpp"
            "${ELARIS_BRIDGE_DIR}/src/passkey/passkey_prompter.cpp")
        target_compile_features(elaris_ladybird_passkey_prompter PRIVATE cxx_std_20)
        target_include_directories(elaris_ladybird_passkey_prompter SYSTEM BEFORE PRIVATE ${patched_headers})
        target_include_directories(elaris_ladybird_passkey_prompter SYSTEM PRIVATE
            "${LADYBIRD_SOURCE_DIR}" "${LADYBIRD_SOURCE_DIR}/Libraries" "${LADYBIRD_SOURCE_DIR}/Services"
            "${CMAKE_BINARY_DIR}" "${CMAKE_BINARY_DIR}/Libraries" "${CMAKE_BINARY_DIR}/Services")
        target_link_libraries(elaris_ladybird_passkey_prompter PRIVATE elaris_ladybird AK LibWebView LibWebCommon LibCore LibURL)
        if(ELARIS_VCPKG_PREFIX)
            set_property(TARGET elaris_ladybird_passkey_prompter APPEND PROPERTY BUILD_RPATH "${ELARIS_VCPKG_PREFIX}/lib")
            target_link_options(elaris_ladybird_passkey_prompter PRIVATE "-Wl,-rpath,${ELARIS_VCPKG_PREFIX}/lib")
        endif()
        add_test(NAME elaris_ladybird_passkey_prompter
            COMMAND elaris_ladybird_passkey_prompter
                "${LADYBIRD_SOURCE_DIR}/Base/res"
                "${CMAKE_BINARY_DIR}/elaris-passkey-prompter-profile"
        )
        if(APPLE)
            set_tests_properties(elaris_ladybird_passkey_prompter PROPERTIES
                ENVIRONMENT "DYLD_LIBRARY_PATH=${CMAKE_BINARY_DIR}/lib:${ELARIS_VCPKG_PREFIX}/lib")
        elseif(UNIX)
            set_tests_properties(elaris_ladybird_passkey_prompter PROPERTIES
                ENVIRONMENT "LD_LIBRARY_PATH=${CMAKE_BINARY_DIR}/lib:${ELARIS_VCPKG_PREFIX}/lib")
        endif()

        add_executable(elaris_ladybird_engine_features "${ELARIS_BRIDGE_DIR}/tests/engine_features.cpp")
        target_compile_features(elaris_ladybird_engine_features PRIVATE cxx_std_20)
        target_link_libraries(elaris_ladybird_engine_features PRIVATE elaris_ladybird AK LibWebView LibWebCommon LibURL)
        if(ELARIS_VCPKG_PREFIX)
            set_property(TARGET elaris_ladybird_engine_features APPEND PROPERTY BUILD_RPATH "${ELARIS_VCPKG_PREFIX}/lib")
            target_link_options(elaris_ladybird_engine_features PRIVATE "-Wl,-rpath,${ELARIS_VCPKG_PREFIX}/lib")
        endif()
        add_test(NAME elaris_ladybird_engine_features
            COMMAND elaris_ladybird_engine_features
                "${LADYBIRD_SOURCE_DIR}/Base/res"
                "${CMAKE_BINARY_DIR}/elaris-engine-features-profile"
                "${ELARIS_BRIDGE_DIR}/tests/sample.pdf"
        )
        if(APPLE)
            set_tests_properties(elaris_ladybird_engine_features PROPERTIES
                ENVIRONMENT "DYLD_LIBRARY_PATH=${CMAKE_BINARY_DIR}/lib:${ELARIS_VCPKG_PREFIX}/lib")
        elseif(UNIX)
            set_tests_properties(elaris_ladybird_engine_features PROPERTIES
                ENVIRONMENT "LD_LIBRARY_PATH=${CMAKE_BINARY_DIR}/lib:${ELARIS_VCPKG_PREFIX}/lib")
        endif()

        # Runs extension worlds in a real view: isolation, stale-request rejection and revocation.
        add_executable(elaris_ladybird_extensions "${ELARIS_BRIDGE_DIR}/tests/extensions.cpp")
        target_compile_features(elaris_ladybird_extensions PRIVATE cxx_std_20)
        target_link_libraries(elaris_ladybird_extensions PRIVATE elaris_ladybird)
        if(ELARIS_VCPKG_PREFIX)
            set_property(TARGET elaris_ladybird_extensions APPEND PROPERTY BUILD_RPATH "${ELARIS_VCPKG_PREFIX}/lib")
            target_link_options(elaris_ladybird_extensions PRIVATE "-Wl,-rpath,${ELARIS_VCPKG_PREFIX}/lib")
        endif()
        add_test(NAME elaris_ladybird_extensions
            COMMAND elaris_ladybird_extensions
                "${LADYBIRD_SOURCE_DIR}/Base/res"
                "${CMAKE_BINARY_DIR}/elaris-extensions-profile"
        )
        if(APPLE)
            set_tests_properties(elaris_ladybird_extensions PROPERTIES
                ENVIRONMENT "DYLD_LIBRARY_PATH=${CMAKE_BINARY_DIR}/lib:${ELARIS_VCPKG_PREFIX}/lib")
        elseif(UNIX)
            set_tests_properties(elaris_ladybird_extensions PROPERTIES
                ENVIRONMENT "LD_LIBRARY_PATH=${CMAKE_BINARY_DIR}/lib:${ELARIS_VCPKG_PREFIX}/lib")
        endif()

        # Runs extension background service workers: classic and module scripts from the package, their own process and
        # origin, idle and revocation stops.
        add_executable(elaris_ladybird_extension_workers "${ELARIS_BRIDGE_DIR}/tests/extension_workers.cpp")
        target_compile_features(elaris_ladybird_extension_workers PRIVATE cxx_std_20)
        target_link_libraries(elaris_ladybird_extension_workers PRIVATE elaris_ladybird)
        if(APPLE)
            set_property(TARGET elaris_ladybird_extension_workers APPEND PROPERTY BUILD_RPATH "${ELARIS_VCPKG_PREFIX}/lib")
            target_link_options(elaris_ladybird_extension_workers PRIVATE "-Wl,-rpath,${ELARIS_VCPKG_PREFIX}/lib")
        endif()
        add_test(NAME elaris_ladybird_extension_workers
            COMMAND elaris_ladybird_extension_workers
                "${LADYBIRD_SOURCE_DIR}/Base/res"
                "${CMAKE_BINARY_DIR}/elaris-extension-workers-profile"
        )
        if(APPLE)
            set_tests_properties(elaris_ladybird_extension_workers PROPERTIES
                ENVIRONMENT "DYLD_LIBRARY_PATH=${CMAKE_BINARY_DIR}/lib:${ELARIS_VCPKG_PREFIX}/lib")
        elseif(UNIX)
            set_tests_properties(elaris_ladybird_extension_workers PROPERTIES
                ENVIRONMENT "LD_LIBRARY_PATH=${CMAKE_BINARY_DIR}/lib:${ELARIS_VCPKG_PREFIX}/lib")
        endif()

        # Network access of extension pages and background workers.
        add_executable(elaris_ladybird_extension_network "${ELARIS_BRIDGE_DIR}/tests/extension_network.cpp")
        target_compile_features(elaris_ladybird_extension_network PRIVATE cxx_std_20)
        target_link_libraries(elaris_ladybird_extension_network PRIVATE elaris_ladybird)
        if(APPLE)
            set_property(TARGET elaris_ladybird_extension_network APPEND PROPERTY BUILD_RPATH "${ELARIS_VCPKG_PREFIX}/lib")
            target_link_options(elaris_ladybird_extension_network PRIVATE "-Wl,-rpath,${ELARIS_VCPKG_PREFIX}/lib")
        endif()
        add_test(NAME elaris_ladybird_extension_network
            COMMAND elaris_ladybird_extension_network
                "${LADYBIRD_SOURCE_DIR}/Base/res"
                "${CMAKE_BINARY_DIR}/elaris-extension-network-profile"
                "${ELARIS_BRIDGE_DIR}/tests/fixtures/tls"
        )
        if(APPLE)
            set_tests_properties(elaris_ladybird_extension_network PROPERTIES
                ENVIRONMENT "DYLD_LIBRARY_PATH=${CMAKE_BINARY_DIR}/lib:${ELARIS_VCPKG_PREFIX}/lib")
        elseif(UNIX)
            set_tests_properties(elaris_ladybird_extension_network PROPERTIES
                ENVIRONMENT "LD_LIBRARY_PATH=${CMAKE_BINARY_DIR}/lib:${ELARIS_VCPKG_PREFIX}/lib")
        endif()

        # chrome.runtime messaging between content scripts, an extension page and the background worker, and the
        # requests a compromised renderer could forge.
        add_executable(elaris_ladybird_extension_messaging "${ELARIS_BRIDGE_DIR}/tests/extension_messaging.cpp")
        target_compile_features(elaris_ladybird_extension_messaging PRIVATE cxx_std_20)
        target_link_libraries(elaris_ladybird_extension_messaging PRIVATE elaris_ladybird)
        if(APPLE)
            set_property(TARGET elaris_ladybird_extension_messaging APPEND PROPERTY BUILD_RPATH "${ELARIS_VCPKG_PREFIX}/lib")
            target_link_options(elaris_ladybird_extension_messaging PRIVATE "-Wl,-rpath,${ELARIS_VCPKG_PREFIX}/lib")
        endif()
        add_test(NAME elaris_ladybird_extension_messaging
            COMMAND elaris_ladybird_extension_messaging
                "${LADYBIRD_SOURCE_DIR}/Base/res"
                "${CMAKE_BINARY_DIR}/elaris-extension-messaging-profile"
        )
        if(APPLE)
            set_tests_properties(elaris_ladybird_extension_messaging PROPERTIES
                ENVIRONMENT "DYLD_LIBRARY_PATH=${CMAKE_BINARY_DIR}/lib:${ELARIS_VCPKG_PREFIX}/lib")
        elseif(UNIX)
            set_tests_properties(elaris_ladybird_extension_messaging PROPERTIES
                ENVIRONMENT "LD_LIBRARY_PATH=${CMAKE_BINARY_DIR}/lib:${ELARIS_VCPKG_PREFIX}/lib")
        endif()
    endif()

    # After every patch is applied, so every patched header directory is known.
    elaris_prefer_patched_headers()
endfunction()

cmake_language(DEFER DIRECTORY "${CMAKE_BINARY_DIR}" CALL elaris_add_ladybird_bridge)
