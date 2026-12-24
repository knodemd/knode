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
            if sync.links(of: space).contains(where: { $0.unchecked != nil }) { UncheckedLinksNote() }
            if !sync.links(of: space).isEmpty { ErasedEndsLinksNote() }
        }
        .task(id: space) { await sync.loadSharedNotes() }
    }
}

/// Said beside the links when their server could not be asked.
struct UncheckedLinksNote: View {
    var body: some View {
        KErrorText(String(localized: "The server did not answer. This is what this Mac knows: a link may have ended since."))
    }
}

/// Before a server goes: the links that nothing on this Mac can end after.
enum LinksThatStay {
    static func warning(_ count: Int) -> String {
        String(localized: "\(count) links anyone can open were made on this Mac. They go on working, and after this they can't be ended from here.")
    }
}

/// What erasing a note does to its links.
struct ErasedEndsLinksNote: View {
    var body: some View {
        KExplanation(String(localized: "When you erase a note for good, the links made on this Mac that show it end. Your other devices end theirs when they know, and links that other people made can't be known here."))
    }
}

/// Anyone in a space can make a link that shows it, and its owners do not know. Said where people share, are invited and
/// get a role.
struct LinksOfOthersNote: View {
    var body: some View {
        KExplanation(String(localized: "Anyone in a space, also who can only read, can make a link that shows all of it to anyone. Its owners don't see those links and can't stop them."))
    }
}

/// A link anyone can open to read the notes of a space, or of one of its projects.
struct ShareSpaceSheet: View {
    /// What the link is to show.
    struct Choice: Hashable {
        var project: Node.ID?
        var everything = false
        /// Goes up to look again.
        var look = 0
    }

    /// What a choice shows, so that an answer to another is never taken for it.
    struct Seen {
        var choice = Choice()
        var contents: SpaceLinkContents
    }

    let sync: SyncModel
    let space: URL
    let name: String
    let projects: [ProjectSummary]
    let close: () -> Void
    @State private var choice = Choice()
    @State private var hasOthers = false
    @State private var days: Int? = 7
    @State private var carrier: String?
    @State var seen: Seen?
    @State var made: NewNoteLink?

    private var places: [SyncCarrier] { sync.servers.filter { sync.sharesNotes.contains($0.id) } }

    /// What the link would show, once it is known for what is chosen now.
    private var contents: SpaceLinkContents? { seen.flatMap { $0.choice == choice ? $0.contents : nil } }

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
                        KDropdown(selection: $choice.project, options: [KOption(nil, String(localized: "The whole space"))] + projects.map { KOption(Optional($0.id), $0.title) })
                    }
                }
                KSettingToggle(String(localized: "What was imported or captured too"),
                               detail: String(localized: "The text of documents, web pages and books you imported, conversations with agents, messages, events, people, photos and recordings."), isOn: $choice.everything)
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
                    if let note = contents.tooLong { KErrorText(String(localized: "“\(note)” is too long for a link. Split it, or share a project without it.")) }
                } else if sync.errorMessage != nil {
                    KButton(String(localized: "Try again"), size: .small) { choice.look += 1 }.disabled(sync.isBusy)
                }
                if hasOthers { LinksOfOthersNote() }
            }
            if let error = sync.errorMessage { KErrorText(error) }
            SyncSheetActions(isBusy: sync.isBusy) {
                KButton(made == nil ? String(localized: "Cancel") : String(localized: "Done"), action: close)
                if made == nil {
                    KButton(String(localized: "Make the link"), icon: .link, kind: .primary) {
                        guard let place = carrier ?? places.first?.id, let contents else { return }
                        Task {
                            made = await sync.share(space, project: choice.project, everything: choice.everything, contents: contents, days: days, through: place)
                            // What the person agreed to may not be what there is: it is seen again first.
                            if made == nil { seen = nil }
                        }
                    }
                    .keyboardShortcut(.defaultAction)
                    .disabled(sync.isBusy || places.isEmpty || contents.map { $0.tooLarge || $0.tooLong != nil || $0.notes == 0 } ?? true)
                }
            }
        }
        .task(id: choice) {
            let asked = choice
            guard let found = await sync.previewLink(to: space, project: asked.project, everything: asked.everything), !Task.isCancelled else { return }
            seen = Seen(choice: asked, contents: found)
        }
        .task { hasOthers = await sync.hasOthers(in: space) }
        .task {
            await sync.loadSharedNotes()
            if carrier == nil { carrier = places.first { $0.id == sync.server(for: space)?.id }?.id ?? places.first?.id }
        }
    }

    /// What it would show, so that nothing goes by accident.
    static func says(_ contents: SpaceLinkContents) -> String {
        let written = contents.notes - contents.documents - contents.others
        var parts = [String(localized: "It shows the title and the text of \(written) notes, without the attached files.")]
        if contents.documents > 0 {
            let more = contents.documents - contents.documentTitles.count
            let titles = contents.documentTitles.map { "“\($0)”" } + (more > 0 ? [String(localized: "\(more) more")] : [])
            parts.append(String(localized: "Also of \(contents.documents) imported documents: \(titles.formatted())."))
        }
        if contents.others > 0 { parts.append(String(localized: "Also of \(contents.others) conversations, messages and other things.")) }
        if contents.leftOut > 0 { parts.append(String(localized: "\(contents.leftOut) imported documents, conversations, messages and other things stay out.")) }
        return parts.joined(separator: " ")
    }
}
