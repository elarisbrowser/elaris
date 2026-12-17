// SPDX-License-Identifier: GPL-3.0-only

import AppKit
import Darwin
import WebKit

@MainActor
private func makeView(store: WKWebsiteDataStore) -> WKWebView {
    let configuration = WKWebViewConfiguration()
    configuration.websiteDataStore = store
    return WKWebView(frame: .zero, configuration: configuration)
}

@MainActor
private final class Navigation: NSObject, WKNavigationDelegate {
    var finished = 0
    var failure: Error?

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        finished += 1
    }

    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
        failure = error
    }

    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
        failure = error
    }

    func expectFinish(_ count: Int) async throws {
        for _ in 0..<200 {
            if let failure { throw failure }
            if finished >= count { return }
            try await Task.sleep(nanoseconds: 50_000_000)
        }
        throw ProbeError.failed("navigation timed out")
    }
}

private enum ProbeError: Error {
    case failed(String)
}

@MainActor
private func require(_ condition: Bool, _ reason: String) throws {
    if !condition { throw ProbeError.failed(reason) }
}

@MainActor
private func cookies(in store: WKWebsiteDataStore) async -> [HTTPCookie] {
    await withCheckedContinuation { continuation in
        store.httpCookieStore.getAllCookies { continuation.resume(returning: $0) }
    }
}

@MainActor
private func smoke(window: NSWindow, web: WKWebView, store: WKWebsiteDataStore) async throws {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false)
    defer { try? FileManager.default.removeItem(at: directory) }
    let first = directory.appendingPathComponent("first.html")
    let second = directory.appendingPathComponent("second.html")
    try "<title>First</title><p id='probe'>WebKit rendered this.</p>".write(to: first, atomically: true, encoding: .utf8)
    try "<title>Second</title><p>Second page.</p>".write(to: second, atomically: true, encoding: .utf8)

    let navigation = Navigation()
    web.navigationDelegate = navigation
    web.loadFileURL(first, allowingReadAccessTo: directory)
    try await navigation.expectFinish(1)
    let value = try await web.evaluateJavaScript("document.querySelector('#probe').textContent")
    try require(value as? String == "WebKit rendered this.", "unexpected document content")

    web.loadFileURL(second, allowingReadAccessTo: directory)
    try await navigation.expectFinish(2)
    try require(web.title == "Second" && web.canGoBack, "missing second page or back history")
    web.goBack()
    try await navigation.expectFinish(3)
    try require(web.title == "First" && web.canGoForward, "back navigation did not restore first page")
    web.goForward()
    try await navigation.expectFinish(4)
    try require(web.title == "Second", "forward navigation did not restore second page")

    window.contentView = NSView()
    window.contentView = web
    try require(web.title == "Second" && web.canGoBack, "reattaching lost page or history")
    print("PASS: native view, document content, navigation history and view reattachment")

    let otherStore = WKWebsiteDataStore.nonPersistent()
    guard let cookie = HTTPCookie(properties: [
        .domain: "probe.invalid", .path: "/", .name: "webkit_probe", .value: "first-profile"
    ]) else { throw ProbeError.failed("could not create synthetic cookie") }
    await withCheckedContinuation { (completion: CheckedContinuation<Void, Never>) in
        store.httpCookieStore.setCookie(cookie) { completion.resume() }
    }
    let sameStoreCookies = await cookies(in: store)
    let otherCookies = await cookies(in: otherStore)
    try require(!store.isPersistent && !otherStore.isPersistent, "an ephemeral store became persistent")
    try require(sameStoreCookies.contains { $0.name == cookie.name && $0.value == cookie.value }, "cookie missing from original store")
    try require(!otherCookies.contains { $0.name == cookie.name }, "cookie crossed into another store")
    print("PASS: synthetic cookie did not cross between ephemeral stores")
}

@main
private enum WebKitProbe {
    @MainActor static func main() {
        let args = Array(CommandLine.arguments.dropFirst())
        let testing = args == ["--smoke"]
        let url = URL(string: args.first ?? "https://example.com")
        if !testing && (args.count > 1 || url?.scheme != "https" || url?.host == nil) {
            fputs("Usage: webkit-probe [https://example.com | --smoke]\n", stderr)
            exit(2)
        }

        let app = NSApplication.shared
        app.setActivationPolicy(testing ? .accessory : .regular)
        let store = WKWebsiteDataStore.nonPersistent()
        let view = makeView(store: store)
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 960, height: 640),
            styleMask: [.titled, .closable, .resizable],
            backing: .buffered,
            defer: false
        )
        window.title = "Elaris WebKit experiment"
        window.contentView = view
        window.center()

        if testing {
            // An independent watchdog also bounds a hung WebKit callback.
            DispatchQueue.global().asyncAfter(deadline: .now() + 60) {
                fputs("FAIL: WebKit smoke test exceeded 60 seconds\n", stderr)
                exit(1)
            }
            Task { @MainActor in
                do {
                    try await smoke(window: window, web: view, store: store)
                    exit(0)
                } catch {
                    fputs("FAIL: \(error)\n", stderr)
                    exit(1)
                }
            }
        } else if let url {
            window.makeKeyAndOrderFront(nil)
            app.activate(ignoringOtherApps: true)
            view.load(URLRequest(url: url))
        }
        withExtendedLifetime(window) { app.run() }
    }
}
