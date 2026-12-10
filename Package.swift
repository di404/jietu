// swift-tools-version:5.10
import PackageDescription

let package = Package(
    name: "Jietu",
    platforms: [.macOS(.v14)],
    targets: [
        .executableTarget(
            name: "Jietu",
            path: "Sources/Jietu",
            swiftSettings: [.unsafeFlags(["-Osize"])],
            linkerSettings: [.unsafeFlags(["-Xlinker", "-dead_strip"])]
        )
    ]
)
