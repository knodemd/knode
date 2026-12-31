import SwiftUI
import UIKit
import UniformTypeIdentifiers

/// Knode in the share sheet. It shows a small form of its own and writes into the space with the
/// same core as the app, which does not have to be open.
final class ShareViewController: UIViewController {
    private let waiting = UIActivityIndicatorView(style: .large)
    private var hasForm = false

    /// The first time, iOS takes seconds to have the form ready: its colour and a wheel show at once.
    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = UIColor(Color.kBackground)
        waiting.color = UIColor(Color.kMuted)
        waiting.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(waiting)
        NSLayoutConstraint.activate([
            waiting.centerXAnchor.constraint(equalTo: view.centerXAnchor),
            waiting.centerYAnchor.constraint(equalTo: view.centerYAnchor),
        ])
        waiting.startAnimating()
    }

    override func viewIsAppearing(_ animated: Bool) {
        super.viewIsAppearing(animated)
        guard !hasForm else { return }
        hasForm = true
        Task {
            // On screen before the form, which keeps the main thread while it is made.
            CATransaction.flush()
            showForm()
        }
    }

    private func showForm() {
        let items = (extensionContext?.inputItems as? [NSExtensionItem]) ?? []
        let form = UIHostingController(rootView: ShareForm(
            loader: SharedItems(items),
            finish: { [weak self] in self?.extensionContext?.completeRequest(returningItems: nil) },
            cancel: { [weak self] in self?.extensionContext?.cancelRequest(withError: CocoaError(.userCancelled)) }
        ).knodeStyle())
        addChild(form)
        form.view.frame = view.bounds
        form.view.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        view.addSubview(form.view)
        form.didMove(toParent: self)
        waiting.removeFromSuperview()
    }
}

/// What another app shares, read into texts, links and copies of files.
@MainActor
final class SharedItems {
    private let items: [NSExtensionItem]
    /// The title the app gave, such as the one of a page in Safari.
    let title: String?
    private let folder = FileManager.default.temporaryDirectory.appending(path: "Shared/\(UUID().uuidString)", directoryHint: .isDirectory)

    init(_ items: [NSExtensionItem]) {
        self.items = items
        title = items.compactMap { ($0.attributedTitle?.string ?? $0.attributedContentText?.string)?.trimmingCharacters(in: .whitespacesAndNewlines) }.first { !$0.isEmpty }
    }

    var count: Int { items.reduce(0) { $0 + ($1.attachments?.count ?? 0) } }

    /// Reads everything, one after another: an extension has little memory. Says how many of them
    /// could not be read.
    func load() async -> (items: [IncomingItem], unread: Int) {
        // Copies of a time the extension was ended in the middle.
        let old = (try? FileManager.default.contentsOfDirectory(at: folder.deletingLastPathComponent(), includingPropertiesForKeys: [.creationDateKey])) ?? []
        for copy in old where ((try? copy.resourceValues(forKeys: [.creationDateKey]))?.creationDate ?? .distantPast).timeIntervalSinceNow < -3_600 {
            try? FileManager.default.removeItem(at: copy)
        }
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        var out: [IncomingItem] = []
        for provider in items.flatMap({ $0.attachments ?? [] }) {
            if let item = await read(provider) { out.append(item) }
        }
        if out.isEmpty, let title { out.append(.text(title)) }
        return (out, max(0, count - out.count))
    }

    func removeCopies() { try? FileManager.default.removeItem(at: folder) }

    private func read(_ provider: NSItemProvider) async -> IncomingItem? {
        // The most telling type first: a file before the text or the address that names it.
        let types = provider.registeredTypeIdentifiers.compactMap { UTType($0) }
        let file = types.first { type in
            [UTType.image, .movie, .audio, .pdf].contains(where: type.conforms(to:))
                || (type.conforms(to: .data) && !type.conforms(to: .text) && !type.conforms(to: .url) && type != .propertyList)
        }
        if let file, let copy = await copyFile(provider, as: file) { return .file(copy) }
        if provider.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier),
           let type = types.first(where: { $0 != .fileURL }) ?? Optional(.data), let copy = await copyFile(provider, as: type) { return .file(copy) }
        if provider.canLoadObject(ofClass: URL.self), let url = await load(URL.self, provider) {
            if url.isFileURL { return keep(url, name: nil).map(IncomingItem.file) }
            return .link(url, title: title == url.absoluteString ? nil : title)
        }
        if provider.canLoadObject(ofClass: String.self), let text = await load(String.self, provider) { return .text(text) }
        if let type = types.first(where: { $0.conforms(to: .text) }), let copy = await copyFile(provider, as: type) { return .file(copy) }
        return nil
    }

    private func load<T: _ObjectiveCBridgeable & Sendable>(_ type: T.Type, _ provider: NSItemProvider) async -> T? where T._ObjectiveCType: NSItemProviderReading {
        await withCheckedContinuation { continuation in
            _ = provider.loadObject(ofClass: type) { value, _ in continuation.resume(returning: value) }
        }
    }

    private func copyFile(_ provider: NSItemProvider, as type: UTType) async -> URL? {
        let name = provider.suggestedName
        let folder = folder
        return await withCheckedContinuation { continuation in
            _ = provider.loadFileRepresentation(for: type) { url, _, _ in
                // The file is gone when this returns, so it is copied here.
                continuation.resume(returning: url.flatMap { Self.copy($0, name: name, type: type, into: folder) })
            }
        }
    }

    private func keep(_ url: URL, name: String?) -> URL? { Self.copy(url, name: name, type: nil, into: folder) }

    nonisolated private static func copy(_ url: URL, name: String?, type: UTType?, into folder: URL) -> URL? {
        var file = name.map { $0.replacing("/", with: "-") } ?? url.lastPathComponent
        if (file as NSString).pathExtension.isEmpty {
            let ending = url.pathExtension.isEmpty ? type?.preferredFilenameExtension ?? "" : url.pathExtension
            if !ending.isEmpty { file += ".\(ending)" }
        }
        let own = folder.appending(path: UUID().uuidString, directoryHint: .isDirectory)
        let copy = own.appending(path: file)
        do {
            try FileManager.default.createDirectory(at: own, withIntermediateDirectories: true)
            try FileManager.default.copyItem(at: url, to: copy)
            return copy
        } catch { return nil }
    }
}
