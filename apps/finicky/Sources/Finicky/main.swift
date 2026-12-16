import FinickyNative
import Foundation

#if FINICKY_WITH_RUST
  import FinickyCore

  private final class SwiftHostBridge: HostBridge, Sendable {
    func setStatus(path: String, message: String, logPath: String, failed: Bool) {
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

    func getModifierKeys() -> ModifierKeys {
      let state = SystemBridge.currentModifierKeys()
      return ModifierKeys(
        shift: state.shift,
        option: state.option,
        command: state.command,
        control: state.control,
        capsLock: state.capsLock,
        fnKey: state.fn
      )
    }

    func getHomeDirectory() -> String? {
      SystemBridge.homeDirectory()
    }

    func getDefaultHandler(scheme: String) -> String? {
      SystemBridge.defaultHandlerBundleID(forScheme: scheme)
    }

    func setDefaultHandler(bundleId: String, scheme: String) -> Bool {
      SystemBridge.setDefaultHandler(bundleID: bundleId, forScheme: scheme)
    }
  }

  private func runWithRustCore() -> Never {
    let host = SwiftHostBridge()
    let launch = startFinicky(args: CommandLine.arguments, host: host)
    guard launch.shouldRunApp else {
      exit(launch.exitCode)
    }

    let bridge = FinickyBridge(
      handleURL: { url, opener, openInBackground in
        let rustOpener = UrlOpener(
          name: opener.name,
          bundleId: opener.bundleID,
          path: opener.path
        )
        handleUrl(rawUrl: url, opener: rustOpener, openInBackground: openInBackground)
      },
      observeForeground: { bundleID in
        observeForeground(bundleId: bundleID)
      },
      menuOpened: {
        menuOpened()
      },
      reloadConfig: {
        reloadConfig()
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

  runWithRustCore()
#else
  MainActor.assumeIsolated {
    FinickyRuntime.shared.configure(
      bridge: FinickyBridge(),
      launchOptions: LaunchOptions(openMenuOnLaunch: false, showStatusItem: true, keepRunning: true)
    )
  }
  FinickyApp.main()
#endif
