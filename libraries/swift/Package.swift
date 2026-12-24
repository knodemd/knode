// swift-tools-version: 6.0

import PackageDescription

let package = Package(
    name: "Knode",
    platforms: [.macOS(.v13), .iOS(.v16)],
    products: [
        .library(name: "Knode", targets: ["Knode"]),
    ],
    targets: [
        // Both are made by build.sh. A release names the framework by its address and checksum.
        .binaryTarget(name: "KnodeFFI", path: "KnodeFFI.xcframework"),
        .target(name: "Knode", dependencies: ["KnodeFFI"]),
        .executableTarget(name: "Example", dependencies: ["Knode"]),
        .testTarget(name: "KnodeTests", dependencies: ["Knode"]),
    ],
    swiftLanguageModes: [.v5]
)
