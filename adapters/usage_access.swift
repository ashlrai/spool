// Permission checks are independent of the usage readers. This process never
// opens Chrome or sends it a command. Only ask on an explicit setup action.
import AppKit
import ApplicationServices
import Carbon
import Foundation

enum ChromeAccess: String, Encodable {
    case allowed, prompt, denied, closed, ambiguous, unavailable
}

struct Access: Encodable {
    let accessibility: Bool
    let chrome: ChromeAccess
}

func chromeAccess(ask: Bool) -> ChromeAccess {
    let apps = NSRunningApplication.runningApplications(withBundleIdentifier: "com.google.Chrome")
    guard let chrome = apps.first, !chrome.isTerminated else { return .closed }
    guard apps.count == 1 else { return .ambiguous }
    let target = NSAppleEventDescriptor(processIdentifier: chrome.processIdentifier)
    let status = AEDeterminePermissionToAutomateTarget(target.aeDesc, typeWildCard, typeWildCard, ask)
    guard !chrome.isTerminated else { return .closed }
    switch status {
    case noErr: return .allowed
    case OSStatus(errAEEventWouldRequireUserConsent): return .prompt
    case OSStatus(errAEEventNotPermitted): return .denied
    default: return .unavailable
    }
}

let args = Array(CommandLine.arguments.dropFirst())
guard args == [] || args == ["accessibility"] || args == ["automation"] else { exit(2) }
let enabled: Bool
if args == ["accessibility"] && !AXIsProcessTrusted() {
    let key = kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String
    // The OS presents this asynchronously. A later check confirms consent.
    enabled = AXIsProcessTrustedWithOptions([key: true] as CFDictionary)
} else {
    enabled = AXIsProcessTrusted()
}
let result = Access(accessibility: enabled, chrome: chromeAccess(ask: enabled && args == ["automation"]))
FileHandle.standardOutput.write(try JSONEncoder().encode(result))
