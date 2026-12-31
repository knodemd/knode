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
    /// What sync keeps on this device, outside every space and every backup.
    let sync: URL
    /// The model of search by meaning, outside the app group: only the app loads it.
    let models: URL
    /// Every store of this library goes through it.
    let gate = SpaceGate()

    /// Where text that could not be saved waits, beside the spaces.
    var unsaved: URL { folder.deletingLastPathComponent().appending(path: "Unsaved", directoryHint: .isDirectory) }

    /// The library in the app group container.
    static func shared() throws -> SpaceLibrary {
        guard let group = Bundle.main.object(forInfoDictionaryKey: "KnodeAppGroup") as? String,
              let container = FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: group)
        else { throw StoreError.noContainer }
        return try SpaceLibrary(
            folder: container.appending(path: "Spaces", directoryHint: .isDirectory), settings: SharedSettings(suite: group),
            sync: .applicationSupportDirectory.appending(path: "Sync", directoryHint: .isDirectory),
            models: .applicationSupportDirectory.appending(path: "Models", directoryHint: .isDirectory)
        )
    }

    init(folder: URL, settings: SharedSettings, sync: URL? = nil, models: URL? = nil) throws {
        self.folder = folder
        self.settings = settings
        self.sync = sync ?? folder.deletingLastPathComponent().appending(path: "Sync", directoryHint: .isDirectory)
        self.models = models ?? folder.deletingLastPathComponent().appending(path: "Models", directoryHint: .isDirectory)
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

    /// The spaces the person may write in.
    func writableSpaces() -> [SpaceRef] {
        let readOnly = settings.readOnlySpaces
        return spaces().filter { !readOnly.contains($0.id) }
    }

    /// The space the app opens and the share sheet offers first.
    func defaultSpace(of spaces: [SpaceRef]? = nil) -> SpaceRef? {
        let spaces = spaces ?? self.spaces()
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

    /// Where a new space goes. Other people write the names of shared spaces, so the core makes the
    /// name of the package.
    func freeURL(for name: String) -> URL {
        let made = packageName(name: name)
        let stem = made.hasSuffix(".knode") ? String(made.dropLast(6)) : made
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

    /// Where the person was when the app last left the screen, as `AppModel.Place` writes it.
    var place: Data? {
        get { defaults.data(forKey: "place") }
        nonmutating set { defaults.set(newValue, forKey: "place") }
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

    /// The space the recordings of the Apple Watch go to, once chosen.
    var watchSpace: String? {
        get { defaults.string(forKey: "watchSpace") }
        nonmutating set { defaults.set(newValue, forKey: "watchSpace") }
    }

    /// The spaces the person may only read, for the share sheet to leave them out.
    var readOnlySpaces: Set<String> {
        get { Set(defaults.stringArray(forKey: "readOnlySpaces") ?? []) }
        nonmutating set { defaults.set(newValue.sorted(), forKey: "readOnlySpaces") }
    }

    /// Whether the person turned on search by meaning, which needs a download.
    var meaning: Bool {
        get { defaults.bool(forKey: "meaning") }
        nonmutating set { defaults.set(newValue, forKey: "meaning") }
    }

    /// Whether they stopped its download.
    var meaningStopped: Bool {
        get { defaults.bool(forKey: "meaningStopped") }
        nonmutating set { defaults.set(newValue, forKey: "meaningStopped") }
    }

    /// Whether it may be downloaded without Wi-Fi.
    var meaningMobileData: Bool {
        get { defaults.bool(forKey: "meaningMobileData") }
        nonmutating set { defaults.set(newValue, forKey: "meaningMobileData") }
    }

    /// Whether the person turned on better transcripts, which need a download.
    var speechModels: Bool {
        get { defaults.bool(forKey: "speechModels") }
        nonmutating set { defaults.set(newValue, forKey: "speechModels") }
    }

    /// Whether the person asked for the small models that tell voices apart.
    var voiceModels: Bool {
        get { defaults.bool(forKey: "voiceModels") }
        nonmutating set { defaults.set(newValue, forKey: "voiceModels") }
    }

    /// Whether their models may be downloaded without Wi-Fi.
    var speechMobileData: Bool {
        get { defaults.bool(forKey: "speechMobileData") }
        nonmutating set { defaults.set(newValue, forKey: "speechMobileData") }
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
