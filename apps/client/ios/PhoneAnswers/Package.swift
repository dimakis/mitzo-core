// swift-tools-version: 5.9
import PackageDescription

// What the phone app and its two notification extensions share: the two
// secrets, fetching a waiting approval, and answering it. No Capacitor and no
// interface here, so `swift test` runs it on a Mac or on Linux.
let package = Package(
    name: "PhoneAnswers",
    platforms: [.iOS(.v15), .watchOS(.v10), .macOS(.v12)],
    products: [
        .library(name: "PhoneAnswers", targets: ["PhoneAnswers"])
    ],
    targets: [
        .target(name: "PhoneAnswers"),
        .testTarget(name: "PhoneAnswersTests", dependencies: ["PhoneAnswers"]),
    ]
)
