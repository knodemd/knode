import AppKit
import KnodeBrand
import SwiftUI

/// Settings > About Knode: the version, where to get help, and the code.
struct AboutSettingsView: View {
    @Environment(\.kTheme) private var theme
    @State private var copied = false

    var body: some View {
        KSettingsPane {
            HStack(spacing: KSpace.x5) {
                KnodeMark().foregroundStyle(theme.mark).frame(height: 40)
                VStack(alignment: .leading, spacing: KSpace.x1) {
                    Text("Knode").kBlockStyle(24).foregroundStyle(theme.fg)
                    Text("Everything you know, in one file.").font(KFont.ui(13)).foregroundStyle(theme.muted)
                }
                Spacer(minLength: 0)
            }
            .padding(.vertical, KSpace.x2)

            KSettingsSection(String(localized: "Version")) {
                KSettingRow(GeneralSettingsView.version, detail: String(localized: "Send it along when you report a problem."), symbol: .glyph(.tag)) {
                    KButton(copied ? String(localized: "Copied") : String(localized: "Copy"), icon: copied ? .done : .copy, size: .small) { copy() }
                }
                KHairline()
                link(.history, String(localized: "What is new"), String(localized: "What changed in each version."), "https://knode.md/changelog/")
            }
            KSettingsSection(String(localized: "Help")) {
                link(.help, String(localized: "Learn Knode"), String(localized: "Connect your AIs, decide what each one may read, and the rest."), "https://knode.md/docs/")
                KHairline()
                link(.chat, String(localized: "Report a problem"), String(localized: "On GitHub. Never paste your notes there: anyone can read it."), "https://github.com/knodemd/knode/issues")
            }
            KSettingsSection(String(localized: "Free and open")) {
                link(.code, String(localized: "The code"), String(localized: "Read it, build it, change it."), "https://github.com/knodemd/knode")
                KHairline()
                link(.file, String(localized: "The .knode format"), String(localized: "What is inside your file. It is public, so your notes never depend on this app."), "https://github.com/knodemd/format")
            }
        }
    }

    private func link(_ glyph: KGlyph, _ title: String, _ detail: String, _ address: String) -> some View {
        KSettingRow(title, detail: detail, symbol: .glyph(glyph)) {
            KButton(String(localized: "Open"), icon: .web, size: .small) {
                if let url = URL(string: address) { NSWorkspace.shared.open(url) }
            }
            .accessibilityLabel("Open \(title)")
        }
    }

    private func copy() {
        let system = ProcessInfo.processInfo.operatingSystemVersionString
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString("Knode \(GeneralSettingsView.version), macOS \(system)", forType: .string)
        copied = true
        Task {
            try? await Task.sleep(for: .seconds(2))
            copied = false
        }
    }
}
