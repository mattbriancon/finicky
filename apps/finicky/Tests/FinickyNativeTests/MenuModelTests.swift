import AppKit
import FinickyNative
import Foundation
import Observation
import os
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

    struct MenuStructureCase: Sendable {
        let label: String
        let configPath: String
        let logPath: String
        let expectOpenEnabled: Bool
        let expectLogsEnabled: Bool
    }

    @Test(
        "Builds top-level [Config, View Logs, Quit] order with non-actionable status lines above separator and Open/Reload/Copy",
        arguments: [
            MenuStructureCase(
                label: "both paths present",
                configPath: "/test/finicky.toml",
                logPath: "/test/Finicky.log",
                expectOpenEnabled: true,
                expectLogsEnabled: true
            ),
            MenuStructureCase(
                label: "missing config path disables Open only",
                configPath: "",
                logPath: "/test/Finicky.log",
                expectOpenEnabled: false,
                expectLogsEnabled: true
            ),
            MenuStructureCase(
                label: "missing log path disables View Logs only",
                configPath: "/test/finicky.toml",
                logPath: "",
                expectOpenEnabled: true,
                expectLogsEnabled: false
            ),
            MenuStructureCase(
                label: "both paths missing disables Open and View Logs",
                configPath: "",
                logPath: "",
                expectOpenEnabled: false,
                expectLogsEnabled: false
            ),
        ]
    )
    func menuStructureAndActionEnablement(testCase: MenuStructureCase) {
        let model = MenuModel()
        model.setStatus(
            path: testCase.configPath,
            message: "Loaded configuration\n4 rules",
            logPath: testCase.logPath,
            failed: false
        )

        let topLevel = model.menuItems
        #expect(topLevel.count == 3)

        guard case let .submenu(configTitle, configItems) = topLevel[0] else {
            Issue.record("Expected Config submenu at index 0")
            return
        }
        #expect(configTitle == "Config")
        #expect(topLevel[1] == .action(title: "View Logs", action: .viewLogs, enabled: testCase.expectLogsEnabled))
        #expect(topLevel[2] == .action(title: "Quit", action: .quit, enabled: true))

        #expect(configItems.count >= 4)
        let statusPrefix = configItems.dropLast(4)
        #expect(statusPrefix.count == model.displayLines.count)
        for (entry, expectedLine) in zip(statusPrefix, model.displayLines) {
            #expect(entry == .statusLine(expectedLine))
        }

        let bottomFour = Array(configItems.suffix(4))
        #expect(bottomFour == [
            .separator,
            .action(title: "Open", action: .openConfig, enabled: testCase.expectOpenEnabled),
            .action(title: "Reload", action: .reloadConfig, enabled: true),
            .action(title: "Copy", action: .copyDetails, enabled: true),
        ])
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

    @Test("Notifies Observation observers when hide_icon visibility toggles on error and recovery")
    func observationTracksVisibilityTransitions() {
        let model = MenuModel(configuredVisible: false)
        let changes = OSAllocatedUnfairLock(initialState: 0)

        withObservationTracking {
            _ = model.isStatusItemVisible
        } onChange: {
            changes.withLock { $0 += 1 }
        }
        #expect(!model.isStatusItemVisible)

        model.setStatus(path: "/test/finicky.toml", message: "Invalid config", logPath: "/test/Finicky.log", failed: true)
        #expect(changes.withLock { $0 } == 1)
        #expect(model.isStatusItemVisible)

        withObservationTracking {
            _ = model.isStatusItemVisible
        } onChange: {
            changes.withLock { $0 += 1 }
        }

        model.setStatus(path: "/test/finicky.toml", message: "Loaded configuration", logPath: "/test/Finicky.log", failed: false)
        #expect(changes.withLock { $0 } == 2)
        #expect(!model.isStatusItemVisible)
    }

    @Test("Clears forced visibility after menu opens so hide_icon re-hides on later updates")
    func forcedVisibilityClearsAfterMenuOpens() {
        var triggerOpened: (@MainActor () -> Void)?
        let model = MenuModel(
            configuredVisible: false,
            requestShowMenuHandler: { onOpened in
                triggerOpened = onOpened
            }
        )
        model.setStatus(path: "/test/finicky.toml", message: "Loaded configuration", logPath: "/test/Finicky.log", failed: false)
        #expect(!model.isStatusItemVisible)

        model.requestShowMenu()
        #expect(model.forcedVisible)
        #expect(model.isStatusItemVisible)

        // Simulates performClick(nil) completing on the status bar button
        triggerOpened?()
        #expect(!model.forcedVisible)
        #expect(!model.isStatusItemVisible)

        // Also verifies didEndTracking path when icon was shown and opened manually
        model.requestShowMenu()
        #expect(model.isStatusItemVisible)
        model.notifyMenuClosed()
        #expect(!model.forcedVisible)
        #expect(!model.isStatusItemVisible)

        model.setStatus(path: "/test/finicky.toml", message: "Loaded configuration\n6 rules", logPath: "/test/Finicky.log", failed: false)
        #expect(!model.isStatusItemVisible)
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

    struct DiagnosticCapCase: Sendable {
        let label: String
        let messageLineCount: Int
        let expectedDisplayCount: Int
        let expectOverflowNotice: Bool
        let expectedPreservedSubstring: String
    }

    @Test(
        "Caps displayed diagnostic lines at 40 plus overflow notice while preserving complete details for Copy",
        arguments: [
            // 38 message lines + "Configuration" + path = 40 non-empty lines (exact limit, no notice)
            DiagnosticCapCase(
                label: "40 total lines has no overflow notice",
                messageLineCount: 38,
                expectedDisplayCount: 40,
                expectOverflowNotice: false,
                expectedPreservedSubstring: "Diagnostic line 37"
            ),
            // 39 message lines + "Configuration" + path = 41 non-empty lines (1 over limit, notice shown)
            DiagnosticCapCase(
                label: "41 total lines appends overflow notice",
                messageLineCount: 39,
                expectedDisplayCount: 41,
                expectOverflowNotice: true,
                expectedPreservedSubstring: "Diagnostic line 38"
            ),
            // 101 message lines ("Finicky needs attention" + 100 lines) + 2 config lines = 103 lines
            DiagnosticCapCase(
                label: "101 message lines caps at 41 displayed and preserves line 99",
                messageLineCount: 101,
                expectedDisplayCount: 41,
                expectOverflowNotice: true,
                expectedPreservedSubstring: "Diagnostic line 99"
            ),
        ]
    )
    func diagnosticLineCap(testCase: DiagnosticCapCase) {
        var copiedText: String?
        let model = MenuModel(
            configuredVisible: false,
            copyToPasteboardHandler: { copiedText = $0 }
        )

        var lines = ["Finicky needs attention"]
        for i in 1..<testCase.messageLineCount {
            lines.append("Diagnostic line \(i)")
        }

        model.setStatus(
            path: "/test/finicky.toml",
            message: lines.joined(separator: "\n"),
            logPath: "/test/Finicky.log",
            failed: true
        )

        #expect(model.displayLines.count == testCase.expectedDisplayCount)
        #expect((model.displayLines.last?.title == MenuModel.overflowNotice) == testCase.expectOverflowNotice)
        #expect(model.configMenuItems.count == testCase.expectedDisplayCount + 4)
        #expect(model.details.contains(testCase.expectedPreservedSubstring))
        #expect(model.details.contains("/test/finicky.toml"))
        #expect(NSApplication.shared.windows.isEmpty)

        model.copyDetails()
        #expect(copiedText == model.details)
        #expect(copiedText?.contains(testCase.expectedPreservedSubstring) == true)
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

    @Test("Applies untruncated per-line tooltips onto tracked NSMenu items including colliding prefixes")
    func applyTooltipsToNSMenu() {
        let prefix = String(repeating: "x", count: 107)
        let firstFull = prefix + "-first-suffix"
        let secondFull = prefix + "-second-suffix"

        let model = MenuModel()
        model.setStatus(
            path: "/test/finicky.toml",
            message: "\(firstFull)\n\(secondFull)",
            logPath: "/test/Finicky.log",
            failed: false
        )

        let configSubmenu = NSMenu(title: "Config")
        for line in model.displayLines {
            configSubmenu.addItem(NSMenuItem(title: line.title, action: nil, keyEquivalent: ""))
        }
        configSubmenu.addItem(.separator())
        configSubmenu.addItem(NSMenuItem(title: "Open", action: nil, keyEquivalent: ""))

        let rootMenu = NSMenu(title: "Finicky")
        let configItem = NSMenuItem(title: "Config", action: nil, keyEquivalent: "")
        configItem.submenu = configSubmenu
        rootMenu.addItem(configItem)

        model.applyTooltips(to: rootMenu)

        #expect(configSubmenu.items[0].title == prefix + "…")
        #expect(configSubmenu.items[0].toolTip == firstFull)
        #expect(configSubmenu.items[1].title == prefix + "…")
        #expect(configSubmenu.items[1].toolTip == secondFull)
        #expect(configSubmenu.items[2].toolTip == "Configuration")
        #expect(configSubmenu.items[3].toolTip == "/test/finicky.toml")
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
            requestShowMenuHandler: { _ in showMenuInvocations += 1 }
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

    struct OpenConfigCase: Sendable {
        let label: String
        let existingContents: String?
        let expectedContentsAfterOpen: String
    }

    @Test(
        "Creates starter TOML when missing, preserves existing config untouched, and opens in TextEdit",
        arguments: [
            OpenConfigCase(
                label: "missing file creates starter TOML",
                existingContents: nil,
                expectedContentsAfterOpen: MenuModel.starterConfig
            ),
            OpenConfigCase(
                label: "existing file is not overwritten",
                existingContents: "default_browser = \"safari\"\n\n[browsers.safari]\napp = \"Safari\"\n",
                expectedContentsAfterOpen: "default_browser = \"safari\"\n\n[browsers.safari]\napp = \"Safari\"\n"
            ),
        ]
    )
    func openConfigCreatesOrPreservesFile(testCase: OpenConfigCase) throws {
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("finicky-test-\(UUID().uuidString)", isDirectory: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let configURL = tempDir.appendingPathComponent("nested/finicky.toml")
        if let existing = testCase.existingContents {
            try FileManager.default.createDirectory(at: configURL.deletingLastPathComponent(), withIntermediateDirectories: true)
            try existing.write(to: configURL, atomically: true, encoding: .utf8)
        }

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

        let contents = try String(contentsOf: configURL, encoding: .utf8)
        #expect(contents == testCase.expectedContentsAfterOpen)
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
