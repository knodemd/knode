// swift-tools-version: 6.2
import PackageDescription

// Telling the voices of a recording apart, with FluidAudio (Apache 2.0) and the models of pyannote
// and WeSpeaker it converts for Apple devices (CC BY 4.0). Only its speaker part is built. The models
// are not part of it: the app downloads them with the speech model.
let package = Package(
    name: "Speakers",
    platforms: [.macOS(.v26), .iOS(.v26)],
    products: [.library(name: "Speakers", targets: ["Speakers"])],
    dependencies: [
        .package(url: "https://github.com/FluidInference/FluidAudio", exact: "0.18.8", traits: ["Diarizer"])
    ],
    targets: [
        .target(name: "Speakers", dependencies: [.product(name: "FluidAudio", package: "FluidAudio")])
    ]
)
