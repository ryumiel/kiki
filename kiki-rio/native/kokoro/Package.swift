// swift-tools-version:6.3

import PackageDescription

let package = Package(
    name: "KikiKokoro",
    platforms: [.macOS(.v14)],
    products: [.library(name: "KikiKokoro", type: .dynamic, targets: ["KikiKokoro"])],
    dependencies: [
        .package(url: "https://github.com/Blaizzy/mlx-audio-swift", exact: "0.2.1"),
        .package(url: "https://github.com/huggingface/swift-huggingface.git", exact: "1.0.1"),
    ],
    targets: [
        .target(name: "KikiKokoro", dependencies: [
            .product(name: "MLXAudioCore", package: "mlx-audio-swift"),
            .product(name: "MLXAudioTTS", package: "mlx-audio-swift"),
            .product(name: "HuggingFace", package: "swift-huggingface"),
        ], swiftSettings: [.swiftLanguageMode(.v5)]),
    ]
)
