import Foundation
@testable import Knode
import Testing

/// A String Catalog, read from its source.
private struct Catalog: Decodable {
    struct Entry: Decodable {
        struct Localization: Decodable {
            struct Unit: Decodable { var state: String; var value: String }
            struct Variations: Decodable { var plural: [String: Localization]? }
            var stringUnit: Unit?
            var variations: Variations?

            /// Every text it can show.
            var units: [Unit] {
                (stringUnit.map { [$0] } ?? []) + (variations?.plural ?? [:]).values.flatMap(\.units)
            }
        }

        var extractionState: String?
        var shouldTranslate: Bool?
        var localizations: [String: Localization]?
    }

    var strings: [String: Entry]

    static let repository = URL(filePath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()

    static func read(_ path: String) throws -> Catalog {
        try JSONDecoder().decode(Catalog.self, from: Data(contentsOf: repository.appending(path: path)))
    }

    /// The placeholders of a text by the argument they show: `%2$@ of %1$lld` is `[1: "lld", 2: "@"]`.
    static func placeholders(_ text: String) -> [Int: String] {
        var found: [Int: String] = [:]
        var next = 1
        for match in text.replacing("%%", with: "").matches(of: /%(?:(\d+)\$)?(@|lld|llu|ld|lf|d|f)/) {
            let place = match.1.flatMap { Int($0) } ?? next
            if match.1 == nil { next += 1 }
            found[place] = String(match.2)
        }
        return found
    }
}

struct LocalizationTests {
    private static let catalogs = [
        "mac/Knode/Resources/Localizable.xcstrings", "mac/Knode/Resources/InfoPlist.xcstrings", "mac/Knode/Resources/Core.xcstrings",
    ]

    @Test(arguments: catalogs) func everyTextHasItsSpanish(_ path: String) throws {
        let catalog = try Catalog.read(path)
        #expect(!catalog.strings.isEmpty)
        for (key, entry) in catalog.strings where entry.shouldTranslate != false {
            #expect(entry.extractionState != "stale", "\(key) is not in the code any more")
            let units = entry.localizations?["es"]?.units ?? []
            #expect(!units.isEmpty, "\(key) has no Spanish")
            for unit in units {
                #expect(unit.state == "translated" && !unit.value.isEmpty, "\(key) is not translated")
            }
        }
    }

    @Test(arguments: catalogs.filter { !$0.contains("Core") }) func theSpanishHasThePlaceholdersOfTheEnglish(_ path: String) throws {
        for (key, entry) in try Catalog.read(path).strings where entry.shouldTranslate != false {
            let english = entry.localizations?["en"]?.units.map(\.value) ?? [key]
            for text in english + (entry.localizations?["es"]?.units.map(\.value) ?? []) where !path.contains("InfoPlist") {
                #expect(Catalog.placeholders(text) == Catalog.placeholders(key), "\(key): \(text)")
            }
        }
    }

    @Test func placeholdersAreReadInAnyOrder() {
        #expect(Catalog.placeholders("%lld of %@, 100%%") == [1: "lld", 2: "@"])
        #expect(Catalog.placeholders("%2$@: %1$lld") == [1: "lld", 2: "@"])
        #expect(Catalog.placeholders("nothing") == [:])
    }

    /// The keys the core writes, read from its source: a new one without Spanish fails here.
    @Test func everyKeyOfTheCoreHasItsSpanish() throws {
        let known = try Set(Catalog.read("mac/Knode/Resources/Core.xcstrings").strings.keys)
        let sources = ["knode-vault/src/onboarding.rs", "knode-format/src/moving.rs", "knode-service/src/spaces.rs", "knode-service/src/search.rs", "knode-service/src/index.rs", "knode-cli/src/connect/check.rs"]
        var keys: Set<String> = []
        for source in sources {
            let text = try String(contentsOf: Catalog.repository.appending(path: "core/crates/\(source)"), encoding: .utf8)
            keys.formUnion(text.matches(of: /"((?:onboarding|move|folders|search|check)\.[a-z0-9_.]*[a-z0-9_])"/).map { String($0.1) })
            if let reasons = text.firstMatch(of: /(?s)fn reason_key.*?\n}/) {
                keys.formUnion(reasons.0.matches(of: /=> "([a-z0-9_]+)"/).map { "onboarding.excluded.\($0.1)" })
            }
        }
        // `reason_key` never answers `other` for the reasons there are, and `listed` adds `.more`.
        keys.remove("onboarding.excluded.other")
        // The file and the property of an import, not sentences.
        keys.subtract(["onboarding.json", "onboarding.generated"])
        for key in keys where key.hasPrefix("onboarding.excluded.") || ["onboarding.tracked", "onboarding.missing_attachments"].contains(key) {
            keys.insert(key + ".more")
        }
        #expect(keys.count > 40)
        #expect(keys.subtracting(known).isEmpty)
    }

    // MARK: What the core says

    private static var spanish: Bundle {
        get throws { try #require(Bundle.main.path(forResource: "es", ofType: "lproj").flatMap(Bundle.init(path:))) }
    }

    @Test func aKeyTheAppKnowsIsSaidInItsLanguage() throws {
        let said = try CoreText.text("move.stays.folder", ["Work"], fallback: "Work already has this folder", bundle: Self.spanish)
        #expect(said.contains("Work") && said.contains("conversaciones"))
    }

    @Test func englishAndUnknownKeysShowTheCoresOwnWords() throws {
        #expect(CoreText.text("move.same_space", fallback: "it is already in that space") == "it is already in that space")
        #expect(try CoreText.text("move.from_the_future", fallback: "New words", bundle: Self.spanish) == "New words")
        // An argument the core does not send: its own words rather than a hole.
        #expect(try CoreText.text("move.stays.folder", fallback: "Its words", bundle: Self.spanish) == "Its words")
    }

    @Test func argumentsAreNeverReadAsPlaceholders() {
        #expect(CoreText.filled("%2$@ in %1$@", with: ["%2$@", "50%@"]) == "50%@ in %2$@")
        #expect(CoreText.filled("No more", with: ["spare"]) == "No more")
    }

    @Test func aPlanFromAnOlderCoreShowsItsWarnings() throws {
        let old = #"{"version":1,"mode":"vault","source":"/tmp/x","groups":[],"documents":[],"files":[],"warnings":["Old words."]}"#
        #expect(try JSONDecoder().decode(ImportPlan.self, from: Data(old.utf8)).warningTexts == ["Old words."])
        let new = #"{"version":1,"mode":"vault","source":"/tmp/x","groups":[],"documents":[],"files":[],"warnings":["New words."],"notices":[{"key":"a.key","message":"New words."}]}"#
        #expect(try JSONDecoder().decode(ImportPlan.self, from: Data(new.utf8)).warningTexts == ["New words."])
    }

    @Test func countsReadWellInBothLanguages() throws {
        #expect(String(localized: "\(1) files") == "1 file")
        #expect(String(localized: "\(2) files") == "2 files")
        #expect(try String(localized: "\(1) files", bundle: Self.spanish) == "1 archivo")
        #expect(try String(localized: "\(2) files", bundle: Self.spanish) == "2 archivos")
    }
}
