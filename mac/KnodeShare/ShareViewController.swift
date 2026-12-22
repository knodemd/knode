import AppKit
import UniformTypeIdentifiers

/// Knode in the Share menu of other apps. It only hands the photos, videos and audio files to the
/// app, which asks for the space: nothing is read, kept or sent here.
final class ShareViewController: NSViewController {
    override func loadView() { view = NSView(frame: .zero) }

    override func beginRequest(with context: NSExtensionContext) {
        super.beginRequest(with: context)
        let providers = context.inputItems.compactMap { $0 as? NSExtensionItem }.flatMap { $0.attachments ?? [] }
        Task { @MainActor in
            SharedCopies.removeOld()
            var files: [URL] = []
            for provider in providers {
                if let file = await Self.file(from: provider) { files.append(file) }
            }
            do {
                guard !files.isEmpty else { throw CocoaError(.fileReadUnsupportedScheme) }
                try await NSWorkspace.shared.open(files, withApplicationAt: Self.app, configuration: NSWorkspace.OpenConfiguration())
                await context.completeRequest(returningItems: nil)
            } catch {
                context.cancelRequest(withError: error)
            }
        }
    }

    /// Knode.app, which holds this extension in `Contents/PlugIns`.
    private static var app: URL {
        Bundle.main.bundleURL.deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
    }

    /// The file a provider gives: the original when it can be read where it is, else a copy.
    private static func file(from provider: NSItemProvider) async -> URL? {
        let media: [UTType] = [.heic, .heif, .jpeg, .png, .movie, .audio]
        guard let type = provider.registeredTypeIdentifiers.first(where: { id in
            UTType(id).map { type in media.contains { type.conforms(to: $0) } } ?? false
        }) else { return nil }
        return await withCheckedContinuation { continuation in
            provider.loadInPlaceFileRepresentation(forTypeIdentifier: type) { url, inPlace, _ in
                // A file that is not in place is gone once this returns.
                continuation.resume(returning: url.flatMap { inPlace ? $0 : SharedCopies.copy($0) })
            }
        }
    }
}

/// Copies of what an app shares without a file of its own, kept until Knode has added them.
enum SharedCopies {
    private static var folder: URL { FileManager.default.temporaryDirectory.appending(path: "Shared", directoryHint: .isDirectory) }

    static func copy(_ url: URL) -> URL? {
        let place = folder.appending(path: UUID().uuidString, directoryHint: .isDirectory)
        let copy = place.appending(path: url.lastPathComponent)
        do {
            try FileManager.default.createDirectory(at: place, withIntermediateDirectories: true)
            try FileManager.default.copyItem(at: url, to: copy)
            return copy
        } catch {
            return nil
        }
    }

    /// Removes the copies of more than a day ago.
    static func removeOld() {
        let old = Date(timeIntervalSinceNow: -86_400)
        let places = (try? FileManager.default.contentsOfDirectory(at: folder, includingPropertiesForKeys: [.creationDateKey])) ?? []
        for place in places where ((try? place.resourceValues(forKeys: [.creationDateKey]).creationDate) ?? .now) < old {
            try? FileManager.default.removeItem(at: place)
        }
    }
}
