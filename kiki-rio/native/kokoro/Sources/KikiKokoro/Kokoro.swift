import CryptoKit
import Foundation
import HuggingFace
import Metal
import MLXAudioCore
import MLXAudioTTS

// The Rio worker serializes all three ABI calls, across session boundaries.
// Each blocking call joins its Swift task before releasing any borrowed buffer.
private var model: KokoroModel?
private var activeVoice: String?

private func blocking(_ operation: @escaping () async throws -> Int32) -> Int32 {
    let done = DispatchSemaphore(value: 0)
    var result: Int32 = -1
    Task.detached {
        defer { done.signal() }
        do {
            result = try await operation()
        } catch AudioGenerationError.invalidInput(let reason) where reason.hasPrefix("Input too long:") {
            // v0.2.1 rejects >510 phoneme tokens before running the vocoder.
            result = -2
        } catch {
            FileHandle.standardError.write(Data("Training Kokoro: \(error.localizedDescription)\n".utf8))
        }
    }
    done.wait()
    return result
}

private func requireFile(_ url: URL, bytes: Int) throws {
    let values = try url.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey])
    guard values.isRegularFile == true, values.fileSize == bytes else {
        throw CocoaError(.fileReadCorruptFile, userInfo: [NSFilePathErrorKey: url.path])
    }
}

// Misaki.prepare() uses HubCache's local snapshot when its manifest is complete.
// Verify that snapshot first so missing files fail locally before the resolver.
private func englishProcessor(cacheDirectory: URL) async throws -> MisakiTextProcessor {
    let snapshot = cacheDirectory.appending(path: "mlx-audio/beshkenadze_kitten-tts-g2p")
    struct Manifest: Decodable {
        let revision: String
        let files: [Model.SiblingInfo]
    }
    let manifestURL = snapshot.appending(path: ".mlx-audio-snapshot.json")
    let manifest = try JSONDecoder().decode(Manifest.self, from: Data(contentsOf: manifestURL))
    let required = Set(["us_bart.safetensors", "us_bart_config.json", "us_gold.json", "us_silver.json"])
    guard manifest.revision == "9c692b92682d959d9013a9cfe6a49541997add18",
          Set(manifest.files.map(\.relativeFilename)) == required else {
        throw CocoaError(.fileReadCorruptFile, userInfo: [NSFilePathErrorKey: manifestURL.path])
    }
    for file in manifest.files {
        guard let bytes = file.size, bytes > 0 else {
            throw CocoaError(.fileReadCorruptFile, userInfo: [NSFilePathErrorKey: manifestURL.path])
        }
        try requireFile(snapshot.appending(path: file.relativeFilename), bytes: bytes)
    }
    let processor = MisakiTextProcessor(cache: HubCache(cacheDirectory: cacheDirectory))
    try await processor.prepare()
    return processor
}

@_cdecl("kiki_kokoro_open_v1")
public func openModel(_ modelPath: UnsafePointer<CChar>, _ englishPath: UnsafePointer<CChar>) -> Int32 {
    openVoice(modelPath, englishPath, voice: "am_adam")
}

@_cdecl("kiki_kokoro_open_instructor_v1")
public func openInstructor(_ modelPath: UnsafePointer<CChar>, _ englishPath: UnsafePointer<CChar>) -> Int32 {
    openVoice(modelPath, englishPath, voice: "af_heart")
}

private func openVoice(_ modelPath: UnsafePointer<CChar>, _ englishPath: UnsafePointer<CChar>, voice: String) -> Int32 {
    let directory = URL(fileURLWithPath: String(cString: modelPath), isDirectory: true)
    let english = URL(fileURLWithPath: String(cString: englishPath), isDirectory: true)
    return blocking {
        guard model == nil else { return -1 }
        guard let device = MTLCreateSystemDefaultDevice() else {
            throw NSError(domain: "KikiKokoro", code: 1, userInfo: [
                NSLocalizedDescriptionKey: "Training requires an accessible Metal GPU on this Mac."
            ])
        }
        // MLX may abort on an invalid Metal library. Ask Metal to validate the
        // packaged file before initializing any MLX objects.
        let root = directory.deletingLastPathComponent().deletingLastPathComponent()
        _ = try device.makeLibrary(URL: root.appending(path: "mlx.metallib"))
        try requireFile(directory.appending(path: "config.json"), bytes: 2351)
        try requireFile(directory.appending(path: "kokoro-v1_0.safetensors"), bytes: 327115152)
        let asset = directory.appending(path: "voices/\(voice).safetensors")
        try requireFile(asset, bytes: 522320)
        let expected = voice == "af_heart"
            ? "2c1c733b0e6576c810e268d3e440c21dea4e0f0131a3ba4cfc98d7fe6136d094"
            : "a4f60a3b9c20353c2604a17485ba53260502a758681a84d41e8af53cc559d929"
        let digest = SHA256.hash(data: try Data(contentsOf: asset))
        guard digest.map({ String(format: "%02x", $0) }).joined() == expected else { return -1 }
        let processor = try await englishProcessor(cacheDirectory: english)
        let loaded = try await KokoroModel.fromModelDirectory(directory, textProcessor: processor)
        guard loaded.sampleRate == 24000 else { return -1 }
        activeVoice = voice
        model = loaded
        return 0
    }
}

@_cdecl("kiki_kokoro_synthesize_v1")
public func synthesize(
    _ text: UnsafePointer<CChar>, _ speed: Float,
    _ output: UnsafeMutablePointer<Int16>, _ capacity: Int32
) -> Int32 {
    let phrase = String(cString: text)
    return blocking {
        guard let model, let activeVoice, speed.isFinite, speed > 0, capacity > 0 else { return -1 }
        // The pinned English BART fallback has 64 positions, including BOS/EOS.
        // Reject an oversized word before upstream can index past its embedding.
        let folded = phrase.folding(options: .diacriticInsensitive, locale: nil)
        guard folded.split(whereSeparator: { $0.isWhitespace }).allSatisfy({ $0.count <= 62 }) else {
            return -1
        }
        model.speed = speed
        let audio = try await model.generate(
            text: phrase, voice: activeVoice, refAudio: nil, refText: nil,
            language: "en-us", generationParameters: model.defaultGenerationParameters
        )
        guard audio.size > 0, audio.size <= Int(capacity) else { return -1 }
        for (index, value) in audio.asArray(Float.self).enumerated() {
            guard value.isFinite else { return -1 }
            let clipped = max(-1, min(1, value))
            output[index] = Int16(clamping: Int((clipped * 32768).rounded()))
        }
        return Int32(audio.size)
    }
}

@_cdecl("kiki_kokoro_close_v1")
public func closeModel() {
    model = nil
    activeVoice = nil
}
