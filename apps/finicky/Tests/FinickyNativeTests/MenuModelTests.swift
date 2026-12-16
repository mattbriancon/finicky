import AppKit
import FinickyNative
import Foundation
import Testing

@Suite("MenuModel")
@MainActor
struct MenuModelTests {
    enum CreationOrder: String, Sendable, CaseIterable {
        case beforeStatus = "early"
        case afterStatus = "late"
    }

    @Test("Preserves status, actions, and zero windows regardless of creation order", arguments: CreationOrder.allCases)
    func statusBeforeAndAfterCreation(order: CreationOrder) {
        let model = MenuModel()
        var reloads = 0
        var openings = 0

        if order == .beforeStatus {
            model.configure(
                configuredVisible: false,
                onReload: { reloads += 1 },
                onMenuOpened: { openings += 1 }
            )
        }

        model.setStatus(
            path: "/test/finicky.toml",
            message: "Loaded configuration\n4 rules\nwork → Google Chrome\nBuild: test",
            logPath: "/test/Finicky.log",
            failed: false
        )

        if order == .afterStatus {
            model.configure(
                configuredVisible: false,
                onReload: { reloads += 1 },
                onMenuOpened: { openings += 1 }
            )
        }

        let titles = model.displayLines.map(\.title)
        #expect(titles.contains("Loaded configuration"))
        #expect(titles.contains("4 rules"))
        #expect(titles.contains("work → Google Chrome"))
        #expect(titles.contains("Build: test"))
        #expect(titles.contains("Configuration"))
        #expect(titles.contains("/test/finicky.toml"))

        #expect(model.details.contains("/test/finicky.toml"))
        #expect(model.details.contains("work → Google Chrome"))
        #expect(model.tooltip == "Finicky: Loaded configuration")

        #expect(model.canOpenConfig)
        #expect(model.canReloadConfig)
        #expect(model.canCopyDetails)
        #expect(model.canViewLogs)
        #expect(!model.isFailed)
        #expect(!model.isStatusItemVisible)
        #expect(NSApplication.shared.windows.isEmpty)

        model.reload()
        model.notifyMenuOpened()
        #expect(reloads == 1)
        #expect(openings == 1)
    }

    @Test("Exposes configuration errors, overrides icon visibility, and clears on recovery")
    func errorExposureAndRecovery() {
        let model = MenuModel(configuredVisible: false)

        model.setStatus(
            path: "/test/finicky.toml",
            message: "Finicky needs attention\nRule gov: invalid expression\nStill using last valid configuration",
            logPath: "/test/Finicky.log",
            failed: true
        )

        #expect(model.isFailed)
        #expect(model.isStatusItemVisible)
        #expect(model.displayLines.first?.title == "Finicky needs attention")
        #expect(model.details.contains("Still using last valid configuration"))
        #expect(model.tooltip == "Finicky: Finicky needs attention")

        model.setStatus(
            path: "/test/finicky.toml",
            message: "Loaded configuration\n5 rules",
            logPath: "/test/Finicky.log",
            failed: false
        )

        #expect(!model.isFailed)
        #expect(!model.isStatusItemVisible)
        #expect(model.displayLines.map(\.title).contains("5 rules"))
        #expect(!model.details.contains("invalid expression"))
        #expect(NSApplication.shared.windows.isEmpty)
    }

    @Test("Surfaces action errors inline without creating windows and clears them on next status")
    func actionErrorInlineWithoutWindows() {
        let model = MenuModel(configuredVisible: false)
        model.setStatus(
            path: "/test/finicky.toml",
            message: "Loaded configuration\n5 rules",
            logPath: "/test/Finicky.log",
            failed: false
        )

        let error = NSError(
            domain: NSCocoaErrorDomain,
            code: NSFileReadNoPermissionError,
            userInfo: [NSLocalizedDescriptionKey: "Cannot open the log file"]
        )
        model.showError(error)

        #expect(model.isFailed)
        #expect(model.isStatusItemVisible)
        #expect(model.displayLines.first?.title == "Finicky needs attention")
        #expect(model.details.contains("Cannot open the log file"))
        #expect(NSApplication.shared.windows.isEmpty)

        model.setStatus(
            path: "/test/finicky.toml",
            message: "Loaded configuration\n5 rules",
            logPath: "/test/Finicky.log",
            failed: false
        )
        #expect(!model.isFailed)
        #expect(!model.details.contains("Cannot open the log file"))
    }

    @Test("Caps displayed diagnostic lines at 40 plus overflow notice while preserving complete details for Copy")
    func longDiagnosticsCappedInMenuButPreservedInDetails() {
        var copiedText: String?
        let model = MenuModel(
            configuredVisible: false,
            copyToPasteboardHandler: { copiedText = $0 }
        )

        var lines = ["Finicky needs attention"]
        for i in 0..<100 {
            lines.append("Diagnostic line \(i)")
        }

        model.setStatus(
            path: "/test/finicky.toml",
            message: lines.joined(separator: "\n"),
            logPath: "/test/Finicky.log",
            failed: true
        )

        // 40 status lines + 1 overflow notice (with separator + 3 actions = 45 submenu items total)
        #expect(model.displayLines.count == 41)
        #expect(model.displayLines.last?.title == "More details available with Copy")
        #expect(model.details.contains("Diagnostic line 99"))
        #expect(NSApplication.shared.windows.isEmpty)

        model.copyDetails()
        #expect(copiedText == model.details)
        #expect(copiedText?.contains("Diagnostic line 99") == true)
    }

    struct TruncationCase: Sendable {
        let label: String
        let inputLength: Int
        let expectedTitleLength: Int
        let expectEllipsis: Bool
    }

    @Test(
        "Truncates lines longer than 110 characters to 107 characters plus ellipsis",
        arguments: [
            TruncationCase(label: "short line", inputLength: 20, expectedTitleLength: 20, expectEllipsis: false),
            TruncationCase(label: "109 chars", inputLength: 109, expectedTitleLength: 109, expectEllipsis: false),
            TruncationCase(label: "exactly 110 chars", inputLength: 110, expectedTitleLength: 110, expectEllipsis: false),
            TruncationCase(label: "111 chars", inputLength: 111, expectedTitleLength: 108, expectEllipsis: true),
            TruncationCase(label: "150 chars", inputLength: 150, expectedTitleLength: 108, expectEllipsis: true),
        ]
    )
    func lineTruncation(testCase: TruncationCase) {
        let line = String(repeating: "a", count: testCase.inputLength)
        let model = MenuModel()
        model.setStatus(path: "/test/finicky.toml", message: line, logPath: "", failed: false)

        let display = model.displayLines.first
        #expect(display?.fullText == line)
        #expect(display?.title.count == testCase.expectedTitleLength)
        #expect(display?.title.hasSuffix("…") == testCase.expectEllipsis)
        if testCase.expectEllipsis {
            #expect(display?.title == String(repeating: "a", count: 107) + "…")
        } else {
            #expect(display?.title == line)
        }
    }

    struct StateCase: Sendable {
        let label: String
        let configPath: String
        let logPath: String
        let configuredVisible: Bool
        let statusFailed: Bool
        let actionError: String?
        let requestShow: Bool
        let expectOpenEnabled: Bool
        let expectLogsEnabled: Bool
        let expectFailed: Bool
        let expectVisible: Bool
    }

    @Test(
        "Computes action enablement and visibility across state combinations",
        arguments: [
            StateCase(
                label: "hidden healthy without paths",
                configPath: "",
                logPath: "",
                configuredVisible: false,
                statusFailed: false,
                actionError: nil,
                requestShow: false,
                expectOpenEnabled: false,
                expectLogsEnabled: false,
                expectFailed: false,
                expectVisible: false
            ),
            StateCase(
                label: "visible healthy with paths",
                configPath: "/tmp/finicky.toml",
                logPath: "/tmp/Finicky.log",
                configuredVisible: true,
                statusFailed: false,
                actionError: nil,
                requestShow: false,
                expectOpenEnabled: true,
                expectLogsEnabled: true,
                expectFailed: false,
                expectVisible: true
            ),
            StateCase(
                label: "hidden becomes visible on status error",
                configPath: "/tmp/finicky.toml",
                logPath: "",
                configuredVisible: false,
                statusFailed: true,
                actionError: nil,
                requestShow: false,
                expectOpenEnabled: true,
                expectLogsEnabled: false,
                expectFailed: true,
                expectVisible: true
            ),
            StateCase(
                label: "hidden becomes visible on action error",
                configPath: "/tmp/finicky.toml",
                logPath: "/tmp/Finicky.log",
                configuredVisible: false,
                statusFailed: false,
                actionError: "Could not find com.apple.TextEdit",
                requestShow: false,
                expectOpenEnabled: true,
                expectLogsEnabled: true,
                expectFailed: true,
                expectVisible: true
            ),
            StateCase(
                label: "hidden becomes visible when programmatic open requested",
                configPath: "/tmp/finicky.toml",
                logPath: "/tmp/Finicky.log",
                configuredVisible: false,
                statusFailed: false,
                actionError: nil,
                requestShow: true,
                expectOpenEnabled: true,
                expectLogsEnabled: true,
                expectFailed: false,
                expectVisible: true
            ),
        ]
    )
    func stateCombinations(testCase: StateCase) {
        var showMenuInvocations = 0
        let model = MenuModel(
            configuredVisible: testCase.configuredVisible,
            requestShowMenuHandler: { showMenuInvocations += 1 }
        )
        model.setStatus(
            path: testCase.configPath,
            message: "Status",
            logPath: testCase.logPath,
            failed: testCase.statusFailed
        )
        if let actionError = testCase.actionError {
            model.showErrorMessage(actionError)
        }
        if testCase.requestShow {
            model.requestShowMenu()
            #expect(showMenuInvocations == 1)
        }

        #expect(model.canOpenConfig == testCase.expectOpenEnabled)
        #expect(model.canViewLogs == testCase.expectLogsEnabled)
        #expect(model.isFailed == testCase.expectFailed)
        #expect(model.isStatusItemVisible == testCase.expectVisible)
    }

    @Test("Creates starter TOML and opens in TextEdit when config file does not exist")
    func openConfigCreatesStarterAndOpensInTextEdit() throws {
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("finicky-test-\(UUID().uuidString)", isDirectory: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let configURL = tempDir.appendingPathComponent("nested/finicky.toml")
        var openedPath: String?
        var openedBundleID: String?

        let model = MenuModel(
            openFileHandler: { path, bundleID, _ in
                openedPath = path
                openedBundleID = bundleID
            }
        )
        model.setStatus(
            path: configURL.path,
            message: "Loaded configuration",
            logPath: "/test/Finicky.log",
            failed: false
        )

        model.openConfig()

        let written = try String(contentsOf: configURL, encoding: .utf8)
        #expect(written == MenuModel.starterConfig)
        #expect(openedPath == configURL.path)
        #expect(openedBundleID == "com.apple.TextEdit")
        #expect(!model.isFailed)
    }

    @Test("Opens diagnostic log in Console and surfaces open errors inline")
    func viewLogsOpensInConsoleAndSurfacesErrors() {
        var openedPath: String?
        var openedBundleID: String?

        let model = MenuModel(
            openFileHandler: { path, bundleID, onError in
                openedPath = path
                openedBundleID = bundleID
                let err = NSError(
                    domain: NSCocoaErrorDomain,
                    code: NSFileNoSuchFileError,
                    userInfo: [NSLocalizedDescriptionKey: "Could not find \(bundleID)"]
                )
                onError(err)
            }
        )
        model.setStatus(
            path: "/test/finicky.toml",
            message: "Loaded configuration",
            logPath: "/test/Finicky.log",
            failed: false
        )

        model.viewLogs()

        #expect(openedPath == "/test/Finicky.log")
        #expect(openedBundleID == "com.apple.Console")
        #expect(model.isFailed)
        #expect(model.details.contains("Could not find com.apple.Console"))
    }
}
