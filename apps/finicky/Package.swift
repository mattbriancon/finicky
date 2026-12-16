// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "Finicky",
    platforms: [
        .macOS(.v14),
    ],
    products: [
        .executable(name: "Finicky", targets: ["Finicky"]),
        .library(name: "FinickyNative", targets: ["FinickyNative"]),
    ],
    targets: [
        .target(
            name: "FinickyNative",
            path: "Sources/FinickyNative"
        ),
        .executableTarget(
            name: "Finicky",
            dependencies: ["FinickyNative"],
            path: "Sources/Finicky",
            linkerSettings: [
                .linkedFramework("Security"),
                .linkedFramework("CoreFoundation"),
                .linkedLibrary("resolv"),
            ]
        ),
        .testTarget(
            name: "FinickyNativeTests",
            dependencies: ["FinickyNative"],
            path: "Tests/FinickyNativeTests"
        ),
    ]
)
