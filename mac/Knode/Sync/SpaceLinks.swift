import SwiftUI

/// The read-only links this Mac made to a space, its projects and its notes.
struct SpaceLinksSection: View {
    let sync: SyncModel
    let space: URL
    let name: String
    @Environment(AppModel.self) private var model: AppModel?
    @Environment(\.kOverlays) private var overlays

    var body: some View {
        KSettingsSection(String(localized: "Links anyone can open")) {
            KSettingRow(String(localized: "Let anyone read it"), detail: String(localized: "A link to a copy of its notes as they are now. It opens in a browser, without an account.")) {
                KButton(String(localized: "Make a link…"), icon: .link, size: .small) {
                    Task {
                        let projects = await model?.projects(inSpaceAt: space) ?? []
                        overlays?.show(.shareSpace(space, name: name, projects: projects), of: sync)
                    }
                }
            }
            ForEach(sync.links(of: space)) { link in
                KHairline()
                SharedNoteRow(sync: sync, note: link)
            }
        }
        .task(id: space) { await sync.loadSharedNotes() }
    }
}

/// A link anyone can open to read the notes of a space, or of one of its projects.
struct ShareSpaceSheet: View {
    let sync: SyncModel
    let space: URL
    let name: String
    let projects: [ProjectSummary]
    let close: () -> Void
    @State private var project: Node.ID?
    @State private var everything = false
    @State private var days: Int? = 7
    @State private var carrier: String?
    @State var contents: SpaceLinkContents?
    @State var made: NewNoteLink?

    private var places: [SyncCarrier] { sync.servers.filter { sync.sharesNotes.contains($0.id) } }

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x5) {
            KSheetTitle(title: String(localized: "A link to “\(name)”"),
                        message: String(localized: "Whoever has the link can read a copy of the notes as they are now, in a browser and without an account. Later changes do not show."), close: close)
            if let made {
                HStack(spacing: KSpace.x2) {
                    Text(made.link).font(KFont.mono(12)).lineLimit(1).truncationMode(.middle).textSelection(.enabled)
                    Spacer(minLength: KSpace.x2)
                    if let url = URL(string: made.link) {
                        ShareLink(item: url) { HStack(spacing: KSpace.x2) { KIcon(.export, size: .sm); Text("Share") } }
                            .buttonStyle(KButtonStyle(size: .small))
                    }
                    CopyButton(text: made.link, isSecret: true, kind: .primary)
                }
                KExplanation(String(localized: "It is not shown again. You can stop it in Settings, under Spaces, but whoever opened it may have kept the text."))
            } else {
                if !projects.isEmpty {
                    SyncField(String(localized: "What to share")) {
                        KDropdown(selection: $project, options: [KOption(nil, String(localized: "The whole space"))] + projects.map { KOption(Optional($0.id), $0.title) })
                    }
                }
                KSettingToggle(String(localized: "Conversations, messages and the rest too"),
                               detail: String(localized: "The text of conversations with agents, messages, events, people, photos and recordings."), isOn: $everything)
                if places.count > 1 {
                    SyncField(String(localized: "Server")) {
                        KDropdown(selection: $carrier, options: places.map { KOption(Optional($0.id), sync.placeName(of: $0)) })
                    }
                }
                SyncField(String(localized: "The link works for")) {
                    KSegmented(selection: $days, options: [KOption(1, String(localized: "\(1) days")), KOption(7, String(localized: "\(7) days")),
                                                          KOption(30, String(localized: "\(30) days")), KOption(nil, String(localized: "Until I stop it"))])
                }
                if let contents {
                    SyncPoint(.note, Self.says(contents))
                    if contents.tooLarge { KErrorText(String(localized: "That is too much for a link. Share one project instead.")) }
                }
            }
            if let error = sync.errorMessage { KErrorText(error) }
            SyncSheetActions(isBusy: sync.isBusy) {
                KButton(made == nil ? String(localized: "Cancel") : String(localized: "Done"), action: close)
                if made == nil {
                    KButton(String(localized: "Make the link"), icon: .link, kind: .primary) {
                        guard let place = carrier ?? places.first?.id else { return }
                        Task { made = await sync.share(space, project: project, everything: everything, days: days, through: place) }
                    }
                    .keyboardShortcut(.defaultAction)
                    .disabled(sync.isBusy || places.isEmpty || contents.map { $0.tooLarge || $0.notes == 0 } ?? true)
                }
            }
        }
        .task(id: "\(project ?? "") \(everything)") {
            let found = await sync.previewLink(to: space, project: project, everything: everything)
            if !Task.isCancelled { contents = found }
        }
        .task {
            await sync.loadSharedNotes()
            if carrier == nil { carrier = places.first { $0.id == sync.server(for: space)?.id }?.id ?? places.first?.id }
        }
    }

    /// What it would show, so that nothing goes by accident.
    static func says(_ contents: SpaceLinkContents) -> String {
        let shows = String(localized: "It shows the title and the text of \(contents.notes) notes, without the attached files.")
        guard contents.leftOut > 0 else { return shows }
        return shows + " " + String(localized: "\(contents.leftOut) conversations, messages and other things stay out.")
    }
}
