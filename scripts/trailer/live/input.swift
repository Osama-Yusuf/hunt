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
  app.activate(options: [])
  let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] ?? []
  let display = CGDisplayBounds(CGMainDisplayID())
  for window in windows where window[kCGWindowOwnerPID as String] as? Int32 == app.processIdentifier
      && window[kCGWindowLayer as String] as? Int == 0 {
    guard let bounds = window[kCGWindowBounds as String] as? NSDictionary,
          let rect = CGRect(dictionaryRepresentation: bounds),
          rect.size == CGSize(width: 1400, height: 850), display.contains(rect),
          NSScreen.screens.first?.backingScaleFactor == 2 else { continue }
    print("[\(Int(rect.minX)),\(Int(rect.minY))]")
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

var position = CGEvent(source: nil)?.location ?? .zero
while let line = readLine() {
  guard NSWorkspace.shared.frontmostApplication?.bundleIdentifier == bundleID else {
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
