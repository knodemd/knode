import Foundation
import KnodeCore

/// A space on this device, as the lists name it.
struct SpaceRef: Identifiable, Hashable, Sendable {
    /// The space id from its `manifest.json`.
    var id: String
    var name: String
    var url: URL
    /// One emoji, or nil for the Knode mark.
    var icon: String?

    /// Its icon and its name, for menus.
    var label: String { icon.map { "\($0) \(name)" } ?? name }
}

/// The spaces on this device. They live in the folder the app shares with its share extension, so
/// both write to the same ones and saving works with the app closed.
struct SpaceLibrary: Sendable {
    let folder: URL
    let settings: SharedSettings
    /// Every store of this library goes through it.
    let gate = SpaceGate()

    /// Where text that could not be saved waits, beside the spaces.
    var unsaved: URL { folder.deletingLastPathComponent().appending(path: "Unsaved", directoryHint: .isDirectory) }

    /// The library in the app group container.
    static func shared() throws -> SpaceLibrary {
        guard let group = Bundle.main.object(forInfoDictionaryKey: "KnodeAppGroup") as? String,
              let container = FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: group)
        else { throw StoreError.noContainer }
        return try SpaceLibrary(folder: container.appending(path: "Spaces", directoryHint: .isDirectory), settings: SharedSettings(suite: group))
    }

    init(folder: URL, settings: SharedSettings) throws {
        self.folder = folder
        self.settings = settings
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
    }

    private struct Manifest: Decodable {
        var id: String
        var name: String
    }

    /// Every space, by name.
    func spaces() -> [SpaceRef] {
        let entries = (try? FileManager.default.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil)) ?? []
        return entries
            .filter { $0.pathExtension == "knode" }
            .compactMap { url in
                guard let data = try? Data(contentsOf: url.appending(path: "manifest.json")),
                      let manifest = try? JSONDecoder().decode(Manifest.self, from: data)
                else { return nil }
                return SpaceRef(id: manifest.id, name: manifest.name, url: url, icon: settings.icons[manifest.id])
            }
            .sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
    }

    /// The space the app opens and the share sheet offers first.
    func defaultSpace() -> SpaceRef? {
        let spaces = spaces()
        return spaces.first { $0.id == settings.currentSpace } ?? spaces.first
    }

    func store(for space: SpaceRef) -> SpaceStore {
        SpaceStore(url: space.url, person: settings.person, gate: gate)
    }

    func create(named name: String) async throws -> SpaceRef {
        let name = name.trimmingCharacters(in: .whitespacesAndNewlines)
        let url = freeURL(for: name)
        let info = try await gate.withFiles {
            do {
                return try KnodeSpace.create(path: url.path(percentEncoded: false), name: name).info()
            } catch let error as KnodeError {
                throw StoreError(error)
            }
        }
        return SpaceRef(id: info.id, name: info.name, url: url, icon: nil)
    }

    /// Removes a space and everything in it from this device.
    func remove(_ space: SpaceRef) throws {
        try FileManager.default.removeItem(at: space.url)
        settings.icons[space.id] = nil
    }

    private func freeURL(for name: String) -> URL {
        let safe = name.components(separatedBy: CharacterSet(charactersIn: "/:\\").union(.controlCharacters)).joined(separator: "-")
        let stem = safe.isEmpty || safe.hasPrefix(".") ? "Space" : String(safe.prefix(80))
        var url = folder.appending(path: "\(stem).knode", directoryHint: .isDirectory)
        var number = 2
        while FileManager.default.fileExists(atPath: url.path(percentEncoded: false)) {
            url = folder.appending(path: "\(stem) \(number).knode", directoryHint: .isDirectory)
            number += 1
        }
        return url
    }
}

/// The few settings the app and its share extension both read.
struct SharedSettings: @unchecked Sendable {
    /// What a person who gave no name writes as.
    static let nobody = "Me"

    // `UserDefaults` is documented as safe to use from any thread.
    private let defaults: UserDefaults

    init(suite: String) { defaults = UserDefaults(suiteName: suite) ?? .standard }

    init(defaults: UserDefaults) { self.defaults = defaults }

    /// Who the app writes as.
    var person: String {
        get {
            let name = defaults.string(forKey: "person")?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            return name.isEmpty ? Self.nobody : name
        }
        nonmutating set { defaults.set(newValue, forKey: "person") }
    }

    var hasPerson: Bool { !(defaults.string(forKey: "person") ?? "").isEmpty }

    var currentSpace: String? {
        get { defaults.string(forKey: "currentSpace") }
        nonmutating set { defaults.set(newValue, forKey: "currentSpace") }
    }

    /// The icons of the spaces, to show them without opening each. The space holds the real one.
    var icons: [String: String] {
        get { defaults.dictionary(forKey: "icons") as? [String: String] ?? [:] }
        nonmutating set { defaults.set(newValue, forKey: "icons") }
    }

    var welcomed: Bool {
        get { defaults.bool(forKey: "welcomed") }
        nonmutating set { defaults.set(newValue, forKey: "welcomed") }
    }

    /// Whether the person read that recording people may need their consent.
    var recordingConsent: Bool {
        get { defaults.bool(forKey: "recordingConsent") }
        nonmutating set { defaults.set(newValue, forKey: "recordingConsent") }
    }

    /// Counts the saves of the share extension: when it moved, the app reads its lists again.
    var outsideChanges: Int {
        get { defaults.integer(forKey: "outsideChanges") }
        nonmutating set { defaults.set(newValue, forKey: "outsideChanges") }
    }
}

extension Provenance {
    /// Written on this app or another by someone who gave no name.
    var isUnnamed: Bool { kind == .person && actor == SharedSettings.nobody }
}
