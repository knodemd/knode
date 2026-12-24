import KnodeCore
import SwiftUI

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

/// Anyone in a space can make a link that shows it, and its owners do not know. Said where people
/// share, are invited and get a role.
struct LinksOfOthersNote: View {
    var body: some View {
        Text("Anyone in a space, also who can only read, can make a link that shows all of it to anyone. Its owners don't see those links and can't stop them.").kMeta()
    }
}

/// A link that lets anyone read the notes of a space, or of one of its projects.
struct NewSpaceLinkView: View {
    /// What the link is to show.
    private struct Choice: Hashable {
        var project: String?
        var everything = false
        /// Goes up to look again.
        var look = 0
    }

    let space: SpaceRef
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var days: Int? = 7
    @State private var choice = Choice()
    @State private var projects: [Project] = []
    @State private var hasOthers = false
    /// What a choice shows, so that an answer to another is never taken for it.
    @State private var seen: (choice: Choice, contents: SpaceLinkContents)?
    @State private var link: String?
    @State private var problem: SyncProblem?

    /// What the link would show, once it is known for what is chosen now.
    private var contents: SpaceLinkContents? { seen.flatMap { $0.choice == choice ? $0.contents : nil } }

    var body: some View {
        NavigationStack {
            KForm {
                if let link { MadeLink(link: link) } else {
                    Section {
                        SyncHeading(glyph: .link, title: Text(verbatim: space.name), message: Text("Whoever has the link reads a copy of the notes as they are now, in a browser and without Knode. What you change later doesn't reach them."))
                        if !projects.isEmpty {
                            Picker("What to share", selection: $choice.project) {
                                Text("The whole space").tag(String?.none)
                                ForEach(projects, id: \.node.id) { Text(verbatim: $0.node.title).tag(Optional($0.node.id)) }
                            }
                        }
                        Toggle("What was imported or captured too", isOn: $choice.everything).tint(Color.kBrand)
                        LinkDays(days: $days)
                    } footer: {
                        VStack(alignment: .leading, spacing: 8) {
                            if let contents { Text(verbatim: Self.says(contents)).kMeta() }
                            if hasOthers { LinksOfOthersNote() }
                        }
                    }
                }
                if problem != nil {
                    Section {
                        ProblemRow(problem: problem)
                        if link == nil, contents == nil { Button("Try again") { choice.look += 1 }.font(KFont.text(.body, .semibold)) }
                    }
                }
            }
            .navigationTitle("Link for anyone")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button(link == nil ? "Cancel" : "Close") { dismiss() } } }
            .bottomButton {
                if link == nil {
                    AsyncButton(problem: $problem) { try await make() } label: { Text("Make the link") }
                        .buttonStyle(KPrimaryButtonStyle())
                        .disabled(contents.map { $0.tooLarge || $0.tooLong != nil || $0.notes == 0 } ?? true)
                }
            }
            .task(id: choice) { await look() }
            .task {
                projects = await model.sync.projects(of: space.id)
                hasOthers = ((try? await model.sync.people(in: space.id)) ?? []).contains { !$0.you }
            }
        }
    }

    private func look() async {
        let asked = choice
        do {
            let found = try await model.sync.previewLink(to: space.id, project: asked.project, everything: asked.everything)
            guard !Task.isCancelled else { return }
            seen = (asked, found)
            problem = nil
        } catch {
            if !Task.isCancelled { problem = SyncProblem(error) }
        }
    }

    private func make() async throws {
        guard let contents else { return }
        do {
            link = try await model.sync.share(space.id, project: choice.project, everything: choice.everything, contents: contents, days: days).link
        } catch {
            // What the person agreed to may not be what there is: nothing is made until it is seen again.
            if SyncProblem(error).code == "contents_changed" { seen = nil }
            throw error
        }
    }

    /// What it would show, so that nothing goes by accident.
    static func says(_ contents: SpaceLinkContents) -> String {
        if contents.tooLarge { return String(localized: "That is too much for a link. Share one project instead.") }
        if let note = contents.tooLong { return String(localized: "“\(note)” is too long for a link. Split it, or share a project without it.") }
        let written = contents.notes - contents.documents - contents.others
        var parts = [String(localized: "It shows the title and the text of \(Int(written)) notes, without the attached files.")]
        if contents.documents > 0 {
            let more = Int(contents.documents) - contents.documentTitles.count
            let titles = contents.documentTitles.map { "“\($0)”" } + (more > 0 ? [String(localized: "\(more) more")] : [])
            parts.append(String(localized: "Also of \(Int(contents.documents)) imported documents: \(titles.formatted())."))
        }
        if contents.others > 0 { parts.append(String(localized: "Also of \(Int(contents.others)) conversations, messages and other things.")) }
        if contents.leftOut > 0 { parts.append(String(localized: "\(Int(contents.leftOut)) imported documents, conversations, messages and other things stay out.")) }
        return parts.joined(separator: " ")
    }
}

/// The links of this device that still show a note that was just deleted.
struct LinksLeft {
    let title: String
    let links: [OpenLink]

    /// `nil` when no link shows it.
    init?(title: String, links: [OpenLink]) {
        if links.isEmpty { return nil }
        (self.title, self.links) = (title, links)
    }
}

extension View {
    /// Offers to end the links that still show a note that was just deleted.
    func offersToEndLinks(_ model: AppModel) -> some View {
        alert(
            Text("\(model.linksLeft?.links.count ?? 0) links still show “\(model.linksLeft?.title ?? "")”"),
            isPresented: Binding(get: { model.linksLeft != nil }, set: { if !$0 { model.linksLeft = nil } }), presenting: model.linksLeft
        ) { left in
            Button("End the links", role: .destructive) {
                Task { do { try await model.sync.stopSharing(left.links) } catch { model.show(error) } }
            }
            Button("Keep them", role: .cancel) {}
        } message: { left in
            Text("It is deleted here, but whoever has the link can still read it: \(left.links.map { $0.title ?? "" }.formatted()). Ending a link ends all it shows. Links made on other devices can't be known here.")
        }
    }
}

/// The links that work on a server.
struct NoteLinksScreen: View {
    let carrier: SyncCarrierInfo
    @Environment(AppModel.self) private var model
    @State private var links: [OpenLink]?
    @State private var problem: SyncProblem?

    var body: some View {
        KForm {
            if let links, !links.isEmpty {
                Section {
                    ForEach(links) { item in
                        HStack {
                            VStack(alignment: .leading, spacing: 3) {
                                item.title.map { Text(verbatim: $0) } ?? Text("A link made on another device")
                                switch item.over {
                                case .ended: Text("It ended: a note it showed was erased for good.").kMeta()
                                case .ending: Text("A note it shows was erased for good. The link ends when the server answers.").kMeta()
                                case nil:
                                    if let ends = item.expiresAt {
                                        Text("Ends \(Date(timeIntervalSince1970: Double(ends)).formatted(.relative(presentation: .named)))").kMeta()
                                    } else { Text("Works until you stop it").kMeta() }
                                    if item.isGone { Text("Something it shows is not here any more, and the link still shows it.").kMeta() }
                                }
                            }
                            .accessibilityElement(children: .combine)
                            Spacer()
                            AsyncButton(problem: $problem) { try await model.sync.stopSharing(item.id, on: carrier); await load() } label: { Text(item.hasEnded ? "Remove" : "Stop").font(KFont.text(.subheadline, .semibold)) }
                                .buttonStyle(.bordered)
                        }
                    }
                } footer: { Group { Text("A link that is stopped shows nothing any more. Whoever opened it before may have kept the text. When you erase a note for good, the links made on this device that show it end. Your other devices end theirs when they know, and links that other people made can't be known here.") }.kMeta() }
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
        do { links = try await model.sync.sharedNotes(on: carrier) } catch {
            problem = SyncProblem(error)
            // What this device knows, with the problem below.
            let known = model.sync.knownLinks(on: carrier)
            links = known.isEmpty ? nil : known
        }
    }
}
