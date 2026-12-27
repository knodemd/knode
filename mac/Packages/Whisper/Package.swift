// swift-tools-version: 6.2
import PackageDescription

// whisper.cpp (MIT), as its project publishes it for Apple platforms. SwiftPM downloads the pinned
// build once and refuses it when the checksum differs. The recognition model is not part of it:
// the app downloads one only when the person asks.
let package = Package(
    name: "Whisper",
    platforms: [.macOS(.v26), .iOS(.v26)],
    products: [.library(name: "Whisper", targets: ["whisper"])],
    targets: [
        .binaryTarget(
            name: "whisper",
            url: "https://github.com/ggml-org/whisper.cpp/releases/download/b5907/whisper-b5907-xcframework.zip",
            checksum: "2482ad38f3c8f25a0521d284c9ad3e5838aaa812f57c936f32624b9b7b1bc36c"
        )
    ]
)
