// swift-tools-version: 6.2
import PackageDescription

let package = Package(
    name: "KnodeCloudMirror",
    platforms: [.macOS("26.0"), .iOS("26.0")],
    products: [
        .library(name: "KnodeCloudMirror", targets: ["KnodeCloudMirror"]),
        // A carrier in memory, for tests of the package and of the apps.
        .library(name: "KnodeCloudMirrorTesting", targets: ["KnodeCloudMirrorTesting"]),
    ],
    targets: [
        .target(name: "KnodeCloudMirror"),
        .target(name: "KnodeCloudMirrorTesting", dependencies: ["KnodeCloudMirror"]),
        .testTarget(
            name: "KnodeCloudMirrorTests",
            dependencies: ["KnodeCloudMirror", "KnodeCloudMirrorTesting"]
        ),
    ],
    swiftLanguageModes: [.v6]
)
