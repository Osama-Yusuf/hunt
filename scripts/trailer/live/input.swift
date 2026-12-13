import Cocoa

let bundleID = "com.hunt.trailer"

func fail(_ message: String) -> Never {
  FileHandle.standardError.write(Data((message + "\n").utf8))
  exit(1)
}

func locateWindow() {
  guard let app = NSRunningApplication.runningApplications(withBundleIdentifier: bundleID).first else {
    fail("Launch the Hunt trailer app and unlock it first.")
  }
  // Check only the selected app. Never print the environment.
  let ps = Process(), pipe = Pipe()
  ps.executableURL = URL(fileURLWithPath: "/bin/ps")
  ps.arguments = ["eww", "-p", String(app.processIdentifier), "-o", "command="]
  ps.standardOutput = pipe
  do { try ps.run() } catch { fail("Cannot verify trailer process") }
  let command = String(decoding: pipe.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
  ps.waitUntilExit()
  guard ps.terminationStatus == 0, command.split(whereSeparator: { $0.isWhitespace }).contains("DEVDOCK_DEMO=1") else {
    fail("The trailer window must be launched with DEVDOCK_DEMO=1.")
  }
  guard AXIsProcessTrusted() else { fail("Grant the recording terminal Accessibility access.") }
  app.activate(options: [])
  let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] ?? []
  let display = CGDisplayBounds(CGMainDisplayID())
  for window in windows where window[kCGWindowOwnerPID as String] as? Int32 == app.processIdentifier
      && window[kCGWindowLayer as String] as? Int == 0 {
    guard let bounds = window[kCGWindowBounds as String] as? NSDictionary,
          let rect = CGRect(dictionaryRepresentation: bounds),
          rect.size == CGSize(width: 1400, height: 850), display.contains(rect),
          NSScreen.screens.first?.backingScaleFactor == 2 else { continue }
    print("[\(Int(rect.minX)),\(Int(rect.minY)),\(app.processIdentifier)]")
    return
  }
  fail("Place the 1400 × 850 point Hunt trailer window on the primary 2× display.")
}

func mouse(_ type: CGEventType, at point: CGPoint) {
  let event = CGEvent(mouseEventSource: nil, mouseType: type, mouseCursorPosition: point, mouseButton: .left)
  if type != .mouseMoved { event?.setIntegerValueField(.mouseEventClickState, value: 1) }
  event?.post(tap: .cghidEventTap)
}

func key(_ code: CGKeyCode, text: String = "") {
  let down = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: true)
  if !text.isEmpty {
    var units = Array(text.utf16)
    down?.keyboardSetUnicodeString(stringLength: units.count, unicodeString: &units)
  }
  down?.post(tap: .cghidEventTap)
  CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: false)?.post(tap: .cghidEventTap)
}

if CommandLine.arguments.dropFirst().first == "--locate" {
  locateWindow()
  exit(0)
}

// Read the visible WKWebView control or toast under a screen point.
func hasText(_ app: AXUIElement, _ x: Float, _ y: Float, _ wanted: String) -> Bool {
  var element: AXUIElement?
  guard AXUIElementCopyElementAtPosition(app, x, y, &element) == .success else { return false }
  for _ in 0..<4 {
    guard let current = element else { break }
    for attr in [kAXTitleAttribute, kAXDescriptionAttribute, kAXValueAttribute, kAXHelpAttribute] {
      var value: CFTypeRef?
      if AXUIElementCopyAttributeValue(current, attr as CFString, &value) == .success,
         let label = value as? String, label.localizedCaseInsensitiveContains(wanted) { return true }
    }
    var parent: CFTypeRef?
    guard AXUIElementCopyAttributeValue(current, kAXParentAttribute as CFString, &parent) == .success,
          let parent else { break }
    element = (parent as! AXUIElement)
  }
  return false
}

guard let pid = Int32(CommandLine.arguments.last ?? "") else { fail("Expected the verified Hunt PID") }
let target = AXUIElementCreateApplication(pid)
var position = CGEvent(source: nil)?.location ?? .zero
while let line = readLine() {
  guard NSWorkspace.shared.frontmostApplication?.processIdentifier == pid else {
    fail("Hunt lost focus. Stopping native input.")
  }
  let fields = line.split(separator: " ", maxSplits: 1)
  let argument = fields.dropFirst().first ?? ""
  switch fields.first {
  case "move":
    let numbers = argument.split(separator: " ").compactMap { Double($0) }
    guard numbers.count == 3 else { fail("Expected move x y ms") }
    let origin = position, steps = max(1, Int(numbers[2] / 8))
    for step in 1...steps {
      let t = Double(step) / Double(steps)
      let ease = t < 0.5 ? 4 * t * t * t : 1 - pow(-2 * t + 2, 3) / 2
      position = CGPoint(x: origin.x + (numbers[0] - origin.x) * ease,
                         y: origin.y + (numbers[1] - origin.y) * ease)
      mouse(.mouseMoved, at: position)
      usleep(8000)
    }
  case "expect":
    let args = argument.split(separator: " ", maxSplits: 2)
    guard args.count == 3, let x = Float(args[0]), let y = Float(args[1]) else { fail("Expected x y text") }
    let deadline = Date().addingTimeInterval(1.5)
    while !hasText(target, x, y, String(args[2])) {
      if Date() >= deadline { fail("Hunt did not show '\(args[2])' at the mirror position. Restart the demo before another take.") }
      usleep(40000)
    }
  case "scroll":
    guard let pixels = Int32(argument) else { fail("Expected scroll distance") }
    CGEvent(scrollWheelEvent2Source: nil, units: .pixel, wheelCount: 1, wheel1: -pixels, wheel2: 0, wheel3: 0)?.post(tap: .cghidEventTap)
  case "click":
    mouse(.leftMouseDown, at: position)
    usleep(70000)
    mouse(.leftMouseUp, at: position)
  case "type":
    for character in argument {
      key(0, text: String(character))
      usleep(110000)
    }
  case "key":
    guard let code = CGKeyCode(argument) else { fail("Expected a key code") }
    key(code)
  case "sleep":
    guard let milliseconds = UInt32(argument) else { fail("Expected milliseconds") }
    usleep(milliseconds * 1000)
  default:
    fail("Unknown input command")
  }
  print("ok")
  fflush(stdout)
}
