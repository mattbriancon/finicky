import AppKit
import Foundation

public struct ModifierKeyState: Sendable, Equatable {
    public let shift: Bool
    public let option: Bool
    public let command: Bool
    public let control: Bool
    public let capsLock: Bool
    public let fn: Bool

    public init(
        shift: Bool,
        option: Bool,
        command: Bool,
        control: Bool,
        capsLock: Bool,
        fn: Bool
    ) {
        self.shift = shift
        self.option = option
        self.command = command
        self.control = control
        self.capsLock = capsLock
        self.fn = fn
    }
}

public enum SystemBridge {
    public static func currentModifierKeys() -> ModifierKeyState {
        let flags = NSEvent.modifierFlags
        return ModifierKeyState(
            shift: flags.contains(.shift),
            option: flags.contains(.option),
            command: flags.contains(.command),
            control: flags.contains(.control),
            capsLock: flags.contains(.capsLock),
            fn: flags.contains(.function)
        )
    }

    public static func homeDirectory() -> String {
        NSHomeDirectory()
    }

    public static func defaultHandlerBundleID(forScheme scheme: String) -> String? {
        guard let url = URL(string: "\(scheme)://"),
              let appURL = NSWorkspace.shared.urlForApplication(toOpen: url) else {
            return nil
        }
        return Bundle(url: appURL)?.bundleIdentifier
    }

    public static func setDefaultHandler(bundleID: String, forScheme scheme: String) -> Bool {
        let appURL = Bundle.main.bundleURL
        NSWorkspace.shared.setDefaultApplication(at: appURL, toOpenURLsWithScheme: scheme) { error in
            if let error {
                NSLog("Error setting default handler for %@ (%@): %@", scheme, bundleID, error.localizedDescription)
            }
        }
        return true
    }
}
