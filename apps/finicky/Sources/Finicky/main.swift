import FinickyNative
import Foundation

#if FINICKY_WITH_GO
import FinickyCore

private func withOptionalMutableCString<R>(
    _ value: String?,
    _ body: (UnsafeMutablePointer<CChar>?) -> R
) -> R {
    guard let value else {
        return body(nil)
    }
    return value.withCString { ptr in
        body(UnsafeMutablePointer(mutating: ptr))
    }
}

private func runWithGoCore() -> Never {
    var callbacks = FinickyHostCallbacks()
    callbacks.setStatus = { rawPath, rawMessage, rawLogPath, failed in
        let path = rawPath.map(String.init(cString:)) ?? ""
        let message = rawMessage.map(String.init(cString:)) ?? ""
        let logPath = rawLogPath.map(String.init(cString:)) ?? ""
        DispatchQueue.main.async {
            MainActor.assumeIsolated {
                FinickyRuntime.shared.menuModel.setStatus(
                    path: path,
                    message: message,
                    logPath: logPath,
                    failed: failed
                )
            }
        }
    }
    callbacks.getModifierKeys = {
        let state = SystemBridge.currentModifierKeys()
        return FinickyModifierKeys(
            shift: state.shift,
            option: state.option,
            command: state.command,
            control: state.control,
            capsLock: state.capsLock,
            fn: state.fn
        )
    }
    callbacks.getHomeDirectory = {
        strdup(SystemBridge.homeDirectory())
    }
    callbacks.getDefaultHandler = { rawScheme in
        guard let rawScheme else { return nil }
        let scheme = String(cString: rawScheme)
        guard let bundleID = SystemBridge.defaultHandlerBundleID(forScheme: scheme) else {
            return nil
        }
        return strdup(bundleID)
    }
    callbacks.setDefaultHandler = { rawBundleID, rawScheme in
        guard let rawBundleID, let rawScheme else { return false }
        return SystemBridge.setDefaultHandler(
            bundleID: String(cString: rawBundleID),
            forScheme: String(cString: rawScheme)
        )
    }

    let launch = FinickyStart(CommandLine.argc, CommandLine.unsafeArgv, callbacks)
    guard launch.shouldRunApp else {
        exit(launch.exitCode)
    }

    let bridge = FinickyBridge(
        handleURL: { url, opener, openInBackground in
            withOptionalMutableCString(url) { cURL in
                withOptionalMutableCString(opener.name) { cName in
                    withOptionalMutableCString(opener.bundleID) { cBundleID in
                        withOptionalMutableCString(opener.path) { cPath in
                            FinickyHandleURL(cURL, cName, cBundleID, cPath, openInBackground)
                        }
                    }
                }
            }
        },
        observeForeground: { bundleID in
            withOptionalMutableCString(bundleID) { cBundleID in
                FinickyObserveForeground(cBundleID)
            }
        },
        menuOpened: {
            FinickyMenuOpened()
        },
        reloadConfig: {
            FinickyReloadConfig()
        }
    )

    let options = LaunchOptions(
        openMenuOnLaunch: launch.openMenu,
        showStatusItem: launch.showStatusItem,
        keepRunning: launch.keepRunning
    )

    MainActor.assumeIsolated {
        FinickyRuntime.shared.configure(bridge: bridge, launchOptions: options)
        FinickyApp.main()
    }
    exit(0)
}

runWithGoCore()
#else
MainActor.assumeIsolated {
    FinickyRuntime.shared.configure(
        bridge: FinickyBridge(),
        launchOptions: LaunchOptions(openMenuOnLaunch: false, showStatusItem: true, keepRunning: true)
    )
}
FinickyApp.main()
#endif
