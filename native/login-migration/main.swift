// A signed application with the previous main-app identity can ask Service
// Management about its own registration. Only retire it once Hunt is enabled.
import Foundation
import ServiceManagement

let service = SMAppService.mainApp
switch CommandLine.arguments.dropFirst().first {
case "status":
  switch service.status {
  case .enabled: print("enabled")
  case .notRegistered: print("unregistered")
  case .requiresApproval: print("requires approval")
  default: print("unavailable")
  }
case "unregister":
  if service.status == .enabled {
    do { try service.unregister() }
    catch { FileHandle.standardError.write(Data(error.localizedDescription.utf8)); exit(1) }
  }
default:
  // If macOS launched the old identity during the handoff, open the containing app.
  let app = Bundle.main.bundleURL.deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
  if app.pathExtension == "app" {
    let open = Process()
    open.executableURL = URL(fileURLWithPath: "/usr/bin/open")
    open.arguments = [app.path]
    do { try open.run(); open.waitUntilExit() } catch { exit(1) }
  }
}
