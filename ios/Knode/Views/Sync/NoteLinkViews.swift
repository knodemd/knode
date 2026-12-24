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
    @State private var copied = false
    @State private var problem: SyncProblem?

    var body: some View {
        NavigationStack {
            KForm {
                if let link {
                    Section {
                        SyncHeading(glyph: .link, title: Text("Anyone with this link can read it"), message: Text("It is not shown again, so copy it or send it now. You can stop it in Links to notes."))
                        Text(verbatim: link).font(KFont.mono(.footnote)).lineLimit(4).textSelection(.enabled).privacySensitive()
                        Button { UIPasteboard.general.string = link; copied = true } label: { KLabel(copied ? "Copied" : "Copy the link", glyph: copied ? .done : .copy) }
                        ShareLink(item: link) { KLabel("Share…", glyph: .export) }
                    }
                } else {
                    Section {
                        SyncHeading(glyph: .link, title: Text(verbatim: note.title), message: Text("Whoever has the link reads the title and the text as they are now, without its files and without Knode. What you change later doesn't reach them."))
                        Picker("The link works for", selection: $days) {
                            ForEach([1, 7, 30], id: \.self) { Text("\($0) days").tag(Int?.some($0)) }
                            Text("Until I stop it").tag(Int?.none)
                        }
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
                                item.title.map { Text(verbatim: $0) } ?? Text("A note shared from another device")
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
                } footer: { Group { Text("A link that is stopped shows nothing any more.") }.kMeta() }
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
                EmptyState(glyph: .link, title: "No links", message: "Make one from the menu of a note in a shared space, and anyone with it can read that note.")
            } else if links == nil, problem == nil { ProgressView() }
        }
        .navigationTitle("Links to notes")
        .navigationBarTitleDisplayMode(.inline)
        .task { await load() }
        .refreshable { await load() }
    }

    private func load() async {
        problem = nil
        do { links = try await model.sync.sharedNotes(on: carrier) } catch { problem = SyncProblem(error) }
    }
}
