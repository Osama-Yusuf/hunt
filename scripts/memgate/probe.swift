import AppKit
import WebKit

func fail(_ reason: String) -> Never {
    FileHandle.standardError.write(Data(("probe: " + reason + "\n").utf8))
    exit(2)
}

var args = CommandLine.arguments.dropFirst().makeIterator()
guard let address = args.next(), let url = URL(string: address) else { fail("expected URL") }
var seconds = 300.0, pre = "", js = ""
var collections = [Double]()
var profilePID: Int32?
while let flag = args.next() {
    guard let value = args.next() else { fail("missing argument") }
    switch flag {
    case "--profile-pid":
        guard let id = Int32(value), id > 0 else { fail("invalid server PID") }
        profilePID = id
    case "--pre": pre = value
    case "--js": js = value
    case "--seconds", "--gc":
        guard let n = Double(value), n.isFinite, n >= 0 else { fail("invalid duration") }
        if flag == "--gc" { collections.append(n) } else { seconds = n }
    default: fail("unknown option")
    }
}

let roles = ["WebContent", "GPU", "Networking"]
func webKitProcesses() -> [Int: String] {
    let task = Process(), pipe = Pipe()
    task.executableURL = URL(fileURLWithPath: "/bin/ps")
    task.arguments = ["-axo", "pid=,comm="]
    task.standardOutput = pipe
    guard (try? task.run()) != nil else { return [:] }
    let output = pipe.fileHandleForReading.readDataToEndOfFile()
    task.waitUntilExit()
    var result = [Int: String]()
    for line in String(decoding: output, as: UTF8.self).split(separator: "\n") {
        let parts = line.split(maxSplits: 1, whereSeparator: { $0 == " " })
        if parts.count == 2, let pid = Int(parts[0]),
           let role = roles.first(where: { parts[1].hasSuffix("/com.apple.WebKit." + $0) }) {
            result[pid] = role
        }
    }
    return result
}

let activity = ProcessInfo.processInfo.beginActivity(options: [.userInitiated, .idleSystemSleepDisabled],
                                                     reason: "Measure Hunt memory")
let existing = profilePID == nil ? Set(webKitProcesses().keys) : []
let app = NSApplication.shared
app.setActivationPolicy(.accessory)
let config = WKWebViewConfiguration()
config.websiteDataStore = .nonPersistent()
if #available(macOS 14.0, *) { config.preferences.inactiveSchedulingPolicy = .none }
config.userContentController.addUserScript(WKUserScript(source: pre, injectionTime: .atDocumentStart,
                                                       forMainFrameOnly: true))
if let server = profilePID {
    config.userContentController.addScriptMessageHandler(ProfileSampler(server: server), contentWorld: .page,
                                                       name: "perfSample")
}
let pool = config.processPool
guard let screen = NSScreen.main else { fail("no screen for the WebKit probe") }
let frame = NSRect(origin: screen.visibleFrame.origin, size: NSSize(width: 1400, height: 850))
let window = NSWindow(contentRect: frame, styleMask: .borderless, backing: .buffered, defer: false)
let view = WKWebView(frame: NSRect(origin: .zero, size: frame.size), configuration: config)
window.contentView = view
// Keep the page on-screen even behind a maximized app, without taking input or focus.
window.alphaValue = 0.02
window.ignoresMouseEvents = true
window.hasShadow = false
window.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
window.level = .floating
window.orderFrontRegardless()

func signalEvent(_ event: String) {
    print(event)
    fflush(stdout)
}

// Read the same physical-footprint and CPU counters as Hunt's process table.
// The page requests samples, so warm-up and tab changes share its timeline.
final class ProfileSampler: NSObject, WKScriptMessageHandlerWithReply {
    let server: Int32
    var webPID: Int32?
    var collected = false
    var timebase = mach_timebase_info_data_t()

    init(server: Int32) {
        self.server = server
        super.init()
        guard mach_timebase_info(&timebase) == KERN_SUCCESS else { fail("no Mach timebase") }
    }

    func usage(_ id: Int32) -> rusage_info_v0 {
        var info = rusage_info_v0()
        let status = withUnsafeMutablePointer(to: &info) { ptr in
            ptr.withMemoryRebound(to: rusage_info_t?.self, capacity: 1) {
                proc_pid_rusage(id, RUSAGE_INFO_V0, $0)
            }
        }
        guard status == 0 else { fail("cannot read resource counters for PID " + String(id)) }
        return info
    }

    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage,
                               replyHandler: @escaping (Any?, String?) -> Void) {
        guard message.frameInfo.isMainFrame, let web = message.webView else {
            replyHandler(nil, "sample outside main frame")
            return
        }
        let id = Int32(pid(web, "_webProcessIdentifier"))
        guard id > 0, webPID == nil || webPID == id else { fail("WebContent PID missing or changed") }
        webPID = id
        if message.body as? String == "collect" {
            let selector = NSSelectorFromString("_garbageCollectJavaScriptObjectsForTesting")
            guard pool.responds(to: selector) else { fail("WebKit GC hook unavailable") }
            _ = pool.perform(selector)
            collected = true
            replyHandler(true, nil)
            return
        }
        guard message.body as? String == "sample" else { fail("unexpected profile message") }
        let stamp = ProcessInfo.processInfo.systemUptime
        let app = usage(server), content = usage(id)
        func cpu(_ info: rusage_info_v0) -> Double {
            Double(info.ri_user_time + info.ri_system_time) * Double(timebase.numer) / Double(timebase.denom) / 1e9
        }
        let sample = [stamp, Double(app.ri_phys_footprint + content.ri_phys_footprint) / 1048576,
                      cpu(app), cpu(content)]
        signalEvent((collected ? "gc-sample " : "sample ") + String(decoding: try! JSONEncoder().encode(sample), as: UTF8.self))
        collected = false
        replyHandler(true, nil)
    }
}

final class Navigation: NSObject, WKNavigationDelegate {
    var started = false
    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        guard !started else { return }
        started = true
        // Allow the script to await all tour stops before starting its GC timers.
        webView.callAsyncJavaScript(js,
                                    arguments: [:], in: nil, in: .page) { result in
            switch result {
            case .failure(let error):
                let message = (error as NSError).userInfo["WKJavaScriptExceptionMessage"] as? String
                fail("post-load JavaScript failed: " + (message ?? error.localizedDescription))
            case .success(let value):
                if profilePID != nil {
                    guard let metrics = value as? [String: Any],
                          let data = try? JSONSerialization.data(withJSONObject: metrics)
                    else { fail("missing page metrics") }
                    signalEvent("page " + String(decoding: data, as: UTF8.self))
                } else if let text = value as? String {
                    // A tour may report findings as a JSON string; single line for the log reader.
                    let data = try! JSONSerialization.data(withJSONObject: [text], options: [.fragmentsAllowed])
                    signalEvent("result " + String(decoding: data, as: UTF8.self))
                }
            }
            signalEvent("tour complete")
            for delay in collections {
                DispatchQueue.main.asyncAfter(deadline: .now() + delay) {
                    let selector = NSSelectorFromString("_garbageCollectJavaScriptObjectsForTesting")
                    if pool.responds(to: selector) { _ = pool.perform(selector) }
                    signalEvent("gc complete")
                }
            }
        }
    }
    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) { fail("WebContent terminated") }
}
let delegate = Navigation()
view.navigationDelegate = delegate
view.load(URLRequest(url: url))

func pid(_ object: NSObject, _ name: String) -> Int {
    let sel = NSSelectorFromString(name)
    guard object.responds(to: sel) else { return 0 }
    typealias Getter = @convention(c) (AnyObject, Selector) -> Int32
    return Int(unsafeBitCast(object.method(for: sel), to: Getter.self)(object, sel))
}
if profilePID == nil {
    Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { timer in
        var ids = ["WebContent": pid(view, "_webProcessIdentifier"), "GPU": pid(pool, "_gpuProcessIdentifier"),
                   "Networking": pid(pool, "_networkProcessIdentifier")]
        if ids.values.contains(where: { $0 <= 0 }) {
            let candidates = webKitProcesses().filter { !existing.contains($0.key) }
            for role in roles where ids[role]! <= 0 {
                let matches = candidates.filter { $0.value == role }
                guard matches.count == 1 else { return }
                ids[role] = matches.first!.key
            }
        }
        signalEvent(String(decoding: try! JSONEncoder().encode(ids), as: UTF8.self))
        timer.invalidate()
    }
}
DispatchQueue.main.asyncAfter(deadline: .now() + seconds) { exit(0) }
withExtendedLifetime(activity) { app.run() }
