import KnodeCore
import SwiftUI

extension NoteLink: @retroactive Identifiable {}

/// A link that lets anyone read one note.
struct NewLinkView: View {
    let note: Node
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var days: Int? = 7
    @State private var link: String?
    @State private var problem: SyncProblem?

    var body: some View {
        NavigationStack {
            KForm {
                if let link { MadeLink(link: link) } else {
                    Section {
                        SyncHeading(glyph: .link, title: Text(verbatim: note.title), message: Text("Whoever has the link reads the title and the text as they are now, without its files and without Knode. What you change later doesn't reach them."))
                        LinkDays(days: $days)
                    }
                }
                if problem != nil { Section { ProblemRow(problem: problem) } }
            }
            .navigationTitle("Link for anyone")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button(link == nil ? "Cancel" : "Close") { dismiss() } } }
            .bottomButton {
                if link == nil {
                    AsyncButton(problem: $problem) {
                        // What was just typed goes too.
                        await model.saveOpenNote?()
                        link = try await model.sync.share(note.id, title: model.openNote?.title ?? note.title, of: model.space.id, days: days).link
                    } label: { Text("Make the link") }
                        .buttonStyle(KPrimaryButtonStyle())
                }
            }
        }
    }
}

/// How long a link works.
private struct LinkDays: View {
    @Binding var days: Int?

    var body: some View {
        Picker("The link works for", selection: $days) {
            ForEach([1, 7, 30], id: \.self) { Text("\($0) days").tag(Int?.some($0)) }
            Text("Until I stop it").tag(Int?.none)
        }
    }
}

/// A link just made, to copy or send.
private struct MadeLink: View {
    let link: String
    @State private var copied = false

    var body: some View {
        Section {
            SyncHeading(glyph: .link, title: Text("Anyone with this link can read it"), message: Text("It is not shown again, so copy it or send it now. You can stop it in the links of its server."))
            Text(verbatim: link).font(KFont.mono(.footnote)).lineLimit(4).textSelection(.enabled).privacySensitive()
            Button { UIPasteboard.general.string = link; copied = true } label: { KLabel(copied ? "Copied" : "Copy the link", glyph: copied ? .done : .copy) }
            ShareLink(item: link) { KLabel("Share…", glyph: .export) }
        }
    }
}

/// A link that lets anyone read the notes of a space.
struct NewSpaceLinkView: View {
    let space: SpaceRef
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var days: Int? = 7
    @State private var everything = false
    @State private var contents: SpaceLinkContents?
    @State private var link: String?
    @State private var problem: SyncProblem?

    var body: some View {
        NavigationStack {
            KForm {
                if let link { MadeLink(link: link) } else {
                    Section {
                        SyncHeading(glyph: .link, title: Text(verbatim: space.name), message: Text("Whoever has the link reads a copy of the notes as they are now, in a browser and without Knode. What you change later doesn't reach them."))
                        Toggle("Conversations, messages and the rest too", isOn: $everything).tint(Color.kBrand)
                        LinkDays(days: $days)
                    } footer: { if let contents { Self.says(contents).kMeta() } }
                }
                if problem != nil { Section { ProblemRow(problem: problem) } }
            }
            .navigationTitle("Link for anyone")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button(link == nil ? "Cancel" : "Close") { dismiss() } } }
            .bottomButton {
                if link == nil {
                    AsyncButton(problem: $problem) {
                        link = try await model.sync.share(space.id, name: space.name, everything: everything, days: days).link
                    } label: { Text("Make the link") }
                        .buttonStyle(KPrimaryButtonStyle())
                        .disabled(contents.map { $0.tooLarge || $0.notes == 0 } ?? true)
                }
            }
            .task(id: everything) {
                do {
                    let found = try await model.sync.previewLink(to: space.id, everything: everything)
                    if !Task.isCancelled { contents = found }
                } catch { problem = SyncProblem(error) }
            }
        }
    }

    /// What it would show, so that nothing goes by accident.
    private static func says(_ contents: SpaceLinkContents) -> Text {
        if contents.tooLarge { return Text("That is too much for a link. On the Mac you can share one project.") }
        let shows = String(localized: "It shows the title and the text of \(Int(contents.notes)) notes, without the attached files.")
        guard contents.leftOut > 0 else { return Text(verbatim: shows) }
        return Text(verbatim: shows + " " + String(localized: "\(Int(contents.leftOut)) conversations, messages and other things stay out."))
    }
}

/// The links that work on a server.
struct NoteLinksScreen: View {
    let carrier: SyncCarrierInfo
    @Environment(AppModel.self) private var model
    @State private var links: [(link: NoteLink, title: String?)]?
    @State private var problem: SyncProblem?

    var body: some View {
        KForm {
            if let links, !links.isEmpty {
                Section {
                    ForEach(links, id: \.link.id) { item in
                        HStack {
                            VStack(alignment: .leading, spacing: 3) {
                                item.title.map { Text(verbatim: $0) } ?? Text("A link made on another device")
                                if let ends = item.link.expiresAt {
                                    Text("Ends \(Date(timeIntervalSince1970: Double(ends)).formatted(.relative(presentation: .named)))").kMeta()
                                } else { Text("Works until you stop it").kMeta() }
                            }
                            .accessibilityElement(children: .combine)
                            Spacer()
                            AsyncButton(problem: $problem) { try await model.sync.stopSharing(item.link.id, on: carrier); await load() } label: { Text("Stop").font(KFont.text(.subheadline, .semibold)) }
                                .buttonStyle(.bordered)
                        }
                    }
                } footer: { Group { Text("A link that is stopped shows nothing any more. Whoever opened it before may have kept the text.") }.kMeta() }
            }
            if problem != nil {
                Section {
                    ProblemRow(problem: problem)
                    if links == nil { Button("Try again") { Task { await load() } }.font(KFont.text(.body, .semibold)) }
                }
            }
        }
        .overlay {
            if links?.isEmpty == true {
                EmptyState(glyph: .link, title: "No links", message: "Make one from the menu of a note, or from the sync of a space on this server, and anyone with it can read that.")
            } else if links == nil, problem == nil { ProgressView() }
        }
        .navigationTitle("Links anyone can open")
        .navigationBarTitleDisplayMode(.inline)
        .task { await load() }
        .refreshable { await load() }
    }

    private func load() async {
        problem = nil
        do { links = try await model.sync.sharedNotes(on: carrier) } catch { problem = SyncProblem(error) }
    }
}
