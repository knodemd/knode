import AppKit
import SwiftUI

// How the app looks, as the person chose it in Settings > Appearance. Each is one value in the
// app's own preferences, read with `@AppStorage` by the views that depend on it.

/// Light, dark, or whatever the Mac is.
enum KAppearance: String, CaseIterable, Identifiable {
    case system, light, dark

    static let key = "KnodeAppearance"
    var id: Self { self }

    var title: String {
        switch self {
        case .system: String(localized: "appearance.system", defaultValue: "Match the Mac", comment: "Appearance: light or dark as the system")
        case .light: String(localized: "appearance.light", defaultValue: "Light", comment: "Appearance: light")
        case .dark: String(localized: "appearance.dark", defaultValue: "Dark", comment: "Appearance: dark")
        }
    }

    var scheme: ColorScheme? {
        switch self {
        case .system: nil
        case .light: .light
        case .dark: .dark
        }
    }

    static func current(in defaults: UserDefaults = .standard) -> KAppearance {
        defaults.string(forKey: key).flatMap(KAppearance.init(rawValue:)) ?? .system
    }

    /// Every window, panel and menu of the app follows it at once.
    @MainActor func apply() {
        NSApp?.appearance = switch self {
        case .system: nil
        case .light: NSAppearance(named: .aqua)
        case .dark: NSAppearance(named: .darkAqua)
        }
    }
}

/// The colours of the app.
enum KColors: String, CaseIterable, Identifiable {
    /// Violet, as knode.md.
    case knode
    /// Near black in the dark, paper in the light.
    case ink

    static let key = "KnodeColors"
    var id: Self { self }

    var title: String {
        switch self {
        case .knode: "Knode"
        case .ink: String(localized: "Ink and paper")
        }
    }

    var detail: String {
        switch self {
        case .knode: String(localized: "Violet, as knode.md.")
        case .ink: String(localized: "Near black and warm white.")
        }
    }

    func palette(dark: Bool) -> KPalette {
        switch self {
        case .knode: dark ? .dark : .light
        case .ink: dark ? .ink : .paper
        }
    }

    /// For AppKit colours, which are asked for outside the SwiftUI environment.
    static var current: KColors {
        UserDefaults.standard.string(forKey: key).flatMap(KColors.init(rawValue:)) ?? .knode
    }

    /// Draws again what AppKit drew with the colours of before.
    @MainActor static func redraw() {
        for window in NSApp?.windows ?? [] {
            if window.titlebarAppearsTransparent { window.backgroundColor = KColor.ns(\.bg) }
            window.contentView.map(redraw)
        }
    }

    @MainActor private static func redraw(_ view: NSView) {
        view.needsDisplay = true
        if let text = view as? NSTextView, let whole = text.textLayoutManager?.documentRange {
            text.textLayoutManager?.invalidateRenderingAttributes(for: whole)
            text.insertionPointColor = KColor.indigo
        }
        view.subviews.forEach(redraw)
    }
}

/// How wide the text of a note runs before it breaks.
enum NoteWidth: String, CaseIterable, Identifiable {
    case narrow, comfortable, full

    static let key = "KnodeNoteWidth"
    var id: Self { self }

    var title: String {
        switch self {
        case .narrow: String(localized: "note.width.narrow", defaultValue: "Narrow", comment: "Width of the text of a note")
        case .comfortable: String(localized: "note.width.comfortable", defaultValue: "Comfortable", comment: "Width of the text of a note")
        case .full: String(localized: "note.width.full", defaultValue: "Full", comment: "Width of the text of a note")
        }
    }

    var points: CGFloat {
        switch self {
        case .narrow: 620
        case .comfortable: 760
        case .full: .infinity
        }
    }
}

/// The size of the text of notes. The rest of the app keeps its own.
enum NoteText {
    static let sizeKey = "KnodeNoteTextSize"
    static let standard: Double = 15
    static let sizes: [Double] = [13, 14, 15, 16, 18, 20]

    static var current: Double {
        let stored = UserDefaults.standard.double(forKey: sizeKey)
        return stored == 0 ? standard : min(max(stored, sizes[0]), sizes[sizes.count - 1])
    }

    /// The next size up or down, staying within the list.
    static func step(from size: Double, by step: Int) -> Double {
        let index = sizes.firstIndex { $0 >= size } ?? sizes.count - 1
        return sizes[min(max(index + step, 0), sizes.count - 1)]
    }
}
