import AVFoundation
import Foundation
import KnodeCore
import Testing
import UIKit
@testable import Knode

@MainActor
struct ModelTests {
    private func app(_ test: borrowing TestLibrary) async throws -> AppModel {
        test.library.settings.welcomed = true
        return try await AppModel.start(library: test.library)
    }

    @Test func aNewInstallHasAnEmptySpaceAndAWelcome() async throws {
        let test = try TestLibrary()
        let app = try await AppModel.start(library: test.library)
        #expect(app.sheet == .welcome)
        #expect(app.spaces.count == 1)
        #expect(try await app.store.recent().isEmpty)
        #expect(app.sync.status(of: app.space.id) == .localOnly)
        await app.welcome(person: " Grace ", space: "Ideas")
        #expect(app.space.name == "Ideas")
        #expect(app.spaces.count == 1)
        #expect(app.library.settings.welcomed)
        #expect(app.sheet == nil)
        #expect(app.store.author.actor == "Grace")
    }

    @Test func recentlyDeletedShowsTheTextAndBringsItBack() async throws {
        let test = try TestLibrary()
        let app = try await app(test)
        let node = try await app.store.create(title: "Plums", body: "ripe")
        _ = try await app.store.delete(node.id)
        let gone = try #require(try await app.store.deleted().first)
        #expect(gone.until == nil && gone.mayErase)
        #expect(try await app.store.history(of: gone.id).first { $0.seq == gone.version }?.body == "ripe")
        await app.bringBack(gone)
        #expect(app.error == nil)
        #expect(try await app.store.deleted().isEmpty)
        #expect(try await app.store.recent().map(\.node.title) == ["Plums"])

        // A list read before the note came back erases nothing.
        await app.erase(gone)
        #expect(app.error != nil)
        app.error = nil
        #expect(try await app.store.recent().count == 1)

        _ = try await app.store.delete(node.id)
        await app.erase(try #require(try await app.store.deleted().first))
        #expect(app.error == nil)
        #expect(try await app.store.deleted().isEmpty)
        #expect(try await app.store.recent().isEmpty)
    }

    @Test func aNoteMovesBetweenProjectsAndBack() async throws {
        let test = try TestLibrary()
        let app = try await app(test)
        let (garden, studio) = (try await app.store.createProject(named: "Garden"), try await app.store.createProject(named: "Studio"))
        let note = try await app.store.create(title: "Plums", body: "")
        let moved = NoteToMove(id: note.id, title: note.title)

        await app.move(moved, to: (garden.id, garden.title))
        #expect(app.error == nil)
        #expect(try await app.store.projects(of: note.id) == [garden.id])
        #expect(try await app.store.notes(ofProject: garden.id).map(\.id) == [note.id])

        // To another one: it leaves the first, and Undo puts it back there.
        await app.move(moved, to: (studio.id, studio.title))
        #expect(try await app.store.projects(of: note.id) == [studio.id])
        await app.toast?.undo?()
        #expect(try await app.store.projects(of: note.id) == [garden.id])

        await app.move(moved, to: nil)
        #expect(try await app.store.projects(of: note.id).isEmpty)
        await app.toast?.undo?()
        #expect(try await app.store.projects(of: note.id) == [garden.id])

        // Where it is already, nothing happens.
        app.toast = nil
        await app.move(moved, to: (garden.id, garden.title))
        #expect(app.toast == nil && app.error == nil)
    }

    @Test func aProjectIsRenamedAndDeletedAndItsNotesStay() async throws {
        let test = try TestLibrary()
        let app = try await app(test)
        let garden = try await app.store.createProject(named: "Garden")
        let note = try await app.store.create(title: "Plums", body: "")
        try await app.store.addToProject(note.id, project: garden.id)
        app.section = .project(id: garden.id, title: "Garden")

        await app.renameProject(try #require(try await app.store.projects().first), to: "  ")
        #expect(try await app.store.projects().map(\.node.title) == ["Garden"])
        await app.renameProject(try #require(try await app.store.projects().first), to: " Orchard ")
        #expect(app.error == nil)
        #expect(try await app.store.projects().map(\.node.title) == ["Orchard"])
        #expect(app.section == .project(id: garden.id, title: "Orchard"))

        await app.delete(garden.id, title: "Orchard")
        #expect(app.section == .recent)
        #expect(try await app.store.projects().isEmpty)
        #expect(try await app.store.recent().map(\.id) == [note.id])
        // Undo brings it back with its notes in it, and so does Recently Deleted.
        await app.toast?.undo?()
        #expect(app.error == nil)
        #expect(try await app.store.notes(ofProject: garden.id).map(\.id) == [note.id])
        await app.delete(garden.id, title: "Orchard")
        await app.bringBack(try #require(try await app.store.deleted().first))
        #expect(try await app.store.projects().map(\.notes) == [1])
        #expect(try await app.store.notes(ofProject: garden.id).map(\.id) == [note.id])
    }

    @Test func aNewStartGoesBackToWhereThePersonWas() async throws {
        let test = try TestLibrary()
        let first = try await app(test)
        let garden = try await first.store.createProject(named: "Garden")
        let (plums, pears) = (try await first.store.create(title: "Plums", body: ""), try await first.store.create(title: "Pears", body: ""))
        first.section = .project(id: garden.id, title: "Garden")
        first.route = .note(plums.id)
        first.path = [.note(pears.id)]
        first.enterBackground()
        // The spaces open again for what comes after, as in a new start.
        await first.becomeActive()
        try await first.store.update(garden.id, title: "Orchard")

        func again() async throws -> AppModel {
            let app = try await app(test)
            await app.restorePlace()
            return app
        }
        var next = try await again()
        #expect(next.section == .project(id: garden.id, title: "Orchard"))
        #expect(next.route == .note(plums.id) && next.path == [.note(pears.id)])

        // Something else was asked for already.
        let asked = try await app(test)
        asked.newNote()
        let draft = asked.route
        await asked.restorePlace()
        #expect(asked.route == draft && asked.section == .recent)

        // What is gone is left out.
        _ = try await next.store.delete(pears.id)
        next = try await again()
        #expect(next.route == .note(plums.id) && next.path.isEmpty)
        _ = try await next.store.delete(plums.id)
        _ = try await next.store.delete(garden.id)
        next = try await again()
        #expect(next.route == nil && next.section == .recent && next.error == nil)
    }

    @Test func aNoteJustStartedIsWhereTheAppOpensAgain() async throws {
        let test = try TestLibrary()
        let first = try await app(test)
        first.newNote()
        let note = NoteModel(route: try #require(first.route), app: first)
        first.saveOpenNote = { await note.finish() }
        note.body = "Plums"
        first.enterBackground()
        await eventually { first.library.settings.place.flatMap { try? JSONDecoder().decode(AppModel.Place.self, from: $0) }?.notes.isEmpty == false }
        await first.becomeActive()
        let next = try await app(test)
        await next.restorePlace()
        #expect(next.route == .note(try #require(note.node?.id)))
    }

    @Test func theQuickActionsOfTheIcon() async throws {
        let test = try TestLibrary()
        let app = try await app(test)
        // The names in the Info.plist are those the app knows.
        let items = try #require(Bundle.main.infoDictionary?["UIApplicationShortcutItems"] as? [[String: Any]])
        #expect(items.compactMap { ($0["UIApplicationShortcutItemType"] as? String).flatMap(QuickAction.init) } == [.newNote, .search, .voiceNote])
        for item in items { #expect(UIImage(named: try #require(item["UIApplicationShortcutItemIconFile"] as? String)) != nil) }

        app.sheet = .settings
        await app.run(.newNote)
        guard case .draft(_, "", .recent, false)? = app.route, app.sheet == nil else { Issue.record("no note was started"); return }

        app.query = "old"
        await app.run(.search)
        #expect(app.isSearching && app.query.isEmpty)

        // Without consent nothing records: its screen asks first.
        #expect(!app.library.settings.recordingConsent)
        await app.run(.voiceNote)
        #expect(app.sheet == .record && !app.recorder.isRecording && app.recorder.phase == .idle)

        // The first run comes first.
        app.sheet = .welcome
        app.route = nil
        await app.run(.newNote)
        #expect(app.sheet == .welcome && app.route == nil)
    }

    @Test func aSearchWithoutResultsStartsItsNote() async throws {
        let test = try TestLibrary()
        let app = try await app(test)
        app.newNote(title: "Quinces [2027]")
        let note = NoteModel(route: try #require(app.route), app: app)
        #expect(note.title == "Quinces [2027]" && note.isEditing)
        // They asked for it by name: it is there with nothing else written.
        await note.finish()
        #expect(app.error == nil)
        #expect(try await app.store.search("quinces").map(\.node.title) == ["Quinces (2027)"])
    }

    @Test func aProjectIsNotOfferedToItselfNorToWhatIsInsideIt() async throws {
        let test = try TestLibrary()
        let app = try await app(test)
        let (house, garden, trees) = (try await app.store.createProject(named: "House"), try await app.store.createProject(named: "Garden"), try await app.store.createProject(named: "Trees"))
        try await app.store.move(garden.id, to: [house.id])
        try await app.store.move(trees.id, to: [garden.id])
        let projects = try await app.store.projects()
        #expect(projects.tree.map(\.project.node.title) == ["House", "Garden", "Trees"] && projects.tree.map(\.depth) == [0, 1, 2])
        #expect(projects.holding(garden.id).map(\.id) == [house.id])
        #expect(projects.holding("a note").count == 3)
    }

    @Test func aFileIsTakenOutOfANoteAndPutBack() async throws {
        let test = try TestLibrary()
        let app = try await app(test)
        let made = try await app.store.create(title: "Plums", body: "one")
        let file = try await app.store.attach(try test.file("tree.txt", Data("leaves".utf8)), to: made.id)
        try await app.store.update(made.id, body: "one\n\n![[tree.txt]]\n\ntwo")
        let note = NoteModel(route: .note(made.id), app: app)
        await note.load()

        await note.remove(file)
        #expect(app.error == nil && note.attachments.isEmpty)
        #expect(try await app.store.node(made.id).body == "one\n\ntwo")
        #expect(try await app.store.attachments(of: made.id).isEmpty)

        // What is written before Undo stays.
        note.body = "one\n\ntwo\n\nthree"
        await note.save()
        let undo = try #require(app.toast?.undo)
        await undo()
        #expect(app.error == nil)
        #expect(try await app.store.node(made.id).body == "one\n\n![[tree.txt]]\n\ntwo\n\nthree")
        #expect(try await app.store.attachments(of: made.id).map(\.name) == ["tree.txt"])
        await note.load()
        #expect(note.attachments.count == 1 && note.body.contains("![[tree.txt]]"))
    }

    @Test(arguments: [
        ("![[a.png]]", ""), ("one\n![[a.png|300]]\ntwo", "one\ntwo"), ("see ![[a.png]] here", "see  here"),
        ("one\n\n![[a.png]]\n\ntwo", "one\n\ntwo"), ("![[a.png.pdf]]", "![[a.png.pdf]]"), ("```\n![[a.png]]\n```", "```\n![[a.png]]\n```"),
    ]) func aFileLeavesTheText(before: String, after: String) { #expect(Embeds.remove("a.png", from: before) == after) }

    /// "No results" is said only once a search has ended without any.
    @Test func aSearchSaysNothingFoundOnlyWhenItEnds() async throws {
        let search = NoteSearch()
        #expect(search.state(of: "p") == .searching)
        await search.run("p") { early in
            early(MeaningResults(hits: [], byMeaning: false, waiting: 0))
            #expect(search.state(of: "p") == .searching)
            return ([], 0)
        }
        #expect(search.state(of: "p") == .nothing)
        #expect(search.state(of: "pl") == .searching)
        await search.run("pl") { _ in throw StoreError.notFound }
        #expect(search.state(of: "pl") == .failed)
        // The next letter came: what the search before it says is of no use.
        let late = Task { await search.run("plu") { _ in throw StoreError.notFound } }
        late.cancel()
        await late.value
        #expect(search.state(of: "plu") == .searching)
        await search.run("") { _ in ([], 0) }
        #expect(search.state(of: "pl") == .searching)
    }

    @Test func whoChangedANoteReadsAsASentence() async throws {
        let test = try TestLibrary()
        let app = try await app(test)
        var node = try await app.store.create(title: "Plums", body: "")
        node.updatedBy = Provenance(kind: .agent, actor: "claude-code", session: nil, source: nil)
        let now = Date(unixMilliseconds: node.updatedAt)
        let folder = try #require(Bundle.main.path(forResource: "es", ofType: "lproj"))
        let spanish = try #require(Bundle(path: folder))
        #expect(spanish.localizedString(forKey: "Changed %@ by you", value: nil, table: nil) == "Cambiada por ti %@")
        guard Locale.current.language.languageCode == .english else { return }
        // The clock of another device may be ahead.
        #expect(LastChange.text(of: node, author: nil, now: now.addingTimeInterval(-900)) == "Changed just now by claude-code")
        #expect(LastChange.text(of: node, author: nil, now: now) == "Changed just now by claude-code")
        let grace = ChangeAuthor(change: 1, account: "g", name: "Grace", you: false)
        #expect(LastChange.text(of: node, author: grace, now: now) == "Changed just now by claude-code, of Grace")
        for (ago, words) in [(120.0, "2 minutes ago"), (7_200, "2 hours ago"), (86_400, "yesterday"), (86_400 * 7, "last week")] {
            node.updatedAt = Date.now.addingTimeInterval(-ago - 1).unixMilliseconds
            node.updatedBy = Provenance(kind: .person, actor: "Ada", session: nil, source: nil)
            let you = ChangeAuthor(change: 1, account: "a", name: "Ada", you: true)
            #expect(LastChange.text(of: node, author: you) == "Changed \(words) by you")
        }
    }

    @Test func aDraftIsWrittenOnlyWhenItSaysSomething() async throws {
        let test = try TestLibrary()
        let app = try await app(test)
        let note = NoteModel(route: .draft(UUID(), title: "", section: .recent), app: app)
        await note.finish()
        #expect(try await app.store.recent().isEmpty)
        note.body = "First thought\nand more"
        await note.save()
        #expect(note.node?.title == "First thought")
        note.title = "Thoughts"
        await note.finish()
        let rows = try await app.store.recent()
        #expect(rows.map(\.node.title) == ["Thoughts"])
        #expect(!note.isDirty)
    }

    @Test func aDraftInAProjectOrATagStaysThere() async throws {
        let test = try TestLibrary()
        let app = try await app(test)
        let project = try await app.store.createProject(named: "Engine")
        let first = NoteModel(route: .draft(UUID(), title: "In it", section: .project(id: project.id, title: "Engine")), app: app)
        first.body = "Gears"
        await first.save()
        #expect(try await app.store.notes(ofProject: project.id).map(\.node.title) == ["In it"])
        let second = NoteModel(route: .draft(UUID(), title: "Tagged", section: .tag("trip")), app: app)
        second.body = "Tickets"
        await second.save()
        #expect(second.node?.tags == ["trip"])
    }

    @Test func savesByItselfAfterAPause() async throws {
        let test = try TestLibrary()
        let app = try await app(test)
        let made = try await app.store.create(title: "Plan", body: "")
        let note = NoteModel(route: .note(made.id), app: app)
        await note.load()
        note.body = "typed"
        try await Task.sleep(for: NoteModel.pause + .seconds(1))
        #expect(try await app.store.node(made.id).body == "typed")
    }

    @Test func whatIsTypedIsNotLostToAReload() async throws {
        let test = try TestLibrary()
        let app = try await app(test)
        let made = try await app.store.create(title: "Plan", body: "old")
        let note = NoteModel(route: .note(made.id), app: app)
        await note.load()
        note.body = "mine"
        await note.load()
        #expect(note.body == "mine")
    }

    @Test func deletingOffersToTakeItBack() async throws {
        let test = try TestLibrary()
        let app = try await app(test)
        let made = try await app.store.create(title: "Plan", body: "")
        app.route = .note(made.id)
        await app.delete(made.id, title: "Plan")
        #expect(app.route == nil)
        #expect(try await app.store.recent().isEmpty)
        let undo = try #require(app.toast?.undo)
        await undo()
        #expect(try await app.store.recent().map(\.id) == [made.id])
    }

    @Test func followsALinkToANoteOrStartsIt() async throws {
        let test = try TestLibrary()
        let app = try await app(test)
        let made = try await app.store.create(title: "There", body: "")
        await app.follow(title: "there")
        #expect(app.route == .note(made.id))
        await app.follow(title: "Not yet")
        guard case .draft(_, "Not yet", _, false)? = app.path.last else { Issue.record("no draft was started"); return }
    }

    @Test func lookingAtANoteThatIsNotThereLeavesNone() async throws {
        let test = try TestLibrary()
        let app = try await app(test)
        let looked = NoteModel(route: .draft(UUID(), title: "Not yet", section: .recent), app: app)
        await looked.finish()
        #expect(try await app.store.recent().isEmpty)
        looked.body = "Now it is"
        await looked.finish()
        #expect(try await app.store.recent().map(\.node.title) == ["Not yet"])
        // A file put in it is something of the person's too.
        let filled = NoteModel(route: .draft(UUID(), title: "Bridge", section: .recent), app: app)
        #expect(await filled.attach([FileToAdd(try test.file("plan.txt", Data("a".utf8)))]) == "![[plan.txt]]")
    }

    @Test func typingWithoutAPauseIsSavedNowAndThen() async throws {
        let test = try TestLibrary()
        let app = try await app(test)
        let made = try await app.store.create(title: "Plan", body: "")
        let note = NoteModel(route: .note(made.id), app: app)
        await note.load()
        let start = ContinuousClock.now
        while start.duration(to: .now) < NoteModel.longest + .seconds(1.5) {
            note.body += "a"
            try await Task.sleep(for: .milliseconds(200))
        }
        #expect(try await app.store.node(made.id).body.isEmpty == false)
    }

    @Test func aSaveLeavesTheTitleBeingTypedAlone() async throws {
        let test = try TestLibrary()
        let app = try await app(test)
        let made = try await app.store.create(title: "Plan", body: "")
        let note = NoteModel(route: .note(made.id), app: app)
        await note.load()
        note.isEditing = true
        note.title = "My new "
        await note.save()
        await note.load()
        #expect(note.title == "My new ")
        #expect(!note.isDirty)
        note.title += "plan "
        await note.save()
        #expect(try await app.store.node(made.id).title == "My new plan")
        note.isEditing = false
        await note.finish()
        #expect(note.title == "My new plan")
    }

    @Test func onlyAFileTooLargeLeavesNoNote() async throws {
        let test = try TestLibrary()
        let app = try await app(test)
        let big = try test.file("big.bin", Data())
        let handle = try FileHandle(forWritingTo: big)
        try handle.truncate(atOffset: UInt64(Saver.maxFileSize) + 1)
        try handle.close()
        let note = NoteModel(route: .draft(UUID(), title: "", section: .recent), app: app)
        #expect(await note.attach([FileToAdd(big)]).isEmpty)
        #expect(try await app.store.recent().isEmpty)
    }

    @Test func filesOnTheirWayAreShownAndThoseThatFailAreNamed() async throws {
        let test = try TestLibrary()
        let app = try await app(test)
        let made = try await app.store.create(title: "Plums", body: "")
        let note = NoteModel(route: .note(made.id), app: app)
        await note.load()
        let good = try test.file("tree.txt", Data("leaves".utf8))
        var during: [Int] = []
        let lines = await note.attach([
            FileToAdd(name: "far.mov") { during.append(note.adding); throw FileProblem.unread },
            FileToAdd(name: nil) { during.append(note.adding); throw FileProblem.unread },
            FileToAdd(name: "gone.txt") { during.append(note.adding); return URL(filePath: "/nowhere/gone.txt") },
            FileToAdd(name: "tree.txt") { during.append(note.adding); return good },
        ])
        #expect(during == [4, 3, 2, 1] && note.adding == 0)
        // What could be read is in all the same.
        #expect(lines == "![[tree.txt]]")
        #expect(try await app.store.attachments(of: made.id).map(\.name) == ["tree.txt"])
        let error = try #require(app.error)
        #expect(error.contains("“far.mov”") && error.contains("“gone.txt”") && !error.contains("tree.txt"))
        #expect(error.components(separatedBy: FileProblem.unread.localizedDescription).count == 2)
    }

    @Test func aFileTooLargeToAttachSaysOnlyThat() async throws {
        let test = try TestLibrary()
        let app = try await app(test)
        let big = try test.file("big.bin", Data())
        let handle = try FileHandle(forWritingTo: big)
        try handle.truncate(atOffset: UInt64(Saver.maxFileSize) + 1)
        try handle.close()
        let report = await Saver(store: app.store).save([.file(big)])
        #expect(report.nodes.isEmpty)
        #expect(report.refused.count == 1)
        #expect(try await app.store.recent().isEmpty)
    }

    @Test func followsAReferenceToAnotherSpace() async throws {
        let test = try TestLibrary()
        let app = try await app(test)
        let first = app.space
        #expect(await app.createSpace(named: "Mine", icon: nil))
        let mine = app.space
        let take = try await app.store.create(title: "Take", body: "")
        await app.open(first)
        let made = try await app.store.create(title: "Pricing", body: "See [[Mine:Take|my take]].")
        let target = CrossReference.Target(space: mine.id, node: take.id)
        #expect(made.body == "See [[knode:\(mine.id)/\(take.id)|my take]].")

        let note = NoteModel(route: .note(made.id), app: app)
        await note.load()
        #expect(note.followed.keys.map { $0 } == [target])
        #expect(String(Inline.text(note.body, followed: [target]).characters) == "See my take\(CrossReference.sign).")
        #expect(String(Inline.text(note.body).characters) == "See my take.")

        await app.follow(target)
        #expect(app.space.id == mine.id)
        #expect(app.route == .note(take.id))

        // Gone: only the words, and nothing to open.
        _ = try await app.store.delete(take.id)
        await app.open(first)
        await note.load()
        #expect(note.followed.isEmpty)
        await app.follow(target)
        #expect(app.space.id == first.id)
    }

    @Test func switchingSpacesChangesWhatIsRead() async throws {
        let test = try TestLibrary()
        let app = try await app(test)
        _ = try await app.store.create(title: "Mine", body: "")
        let first = app.space
        #expect(await app.createSpace(named: "Work", icon: "💼"))
        #expect(app.space.name == "Work")
        #expect(app.space.icon == "💼")
        #expect(try await app.store.recent().isEmpty)
        #expect(test.library.settings.currentSpace == app.space.id)
        await app.open(first)
        #expect(try await app.store.recent().count == 1)
    }

    @Test func aRecordingCutShortIsSavedAndTranscribed() async throws {
        let test = try TestLibrary()
        let app = try await app(test)
        let folder = FileManager.default.temporaryDirectory.appending(path: "Cut-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let recorder = RecordingModel(settings: test.library.settings, folder: folder, transcriber: FakeTranscriber())
        recorder.app = app
        // What a crash leaves: the sound, whole up to there, and the slip beside it.
        try tone(at: folder.appending(path: "one.aac"))
        let slip = RecordingModel.Slip(kind: .voiceNote, space: app.space.id, project: nil, title: "Idea", startedAt: .now)
        try JSONEncoder().encode(slip).write(to: folder.appending(path: "one.json"))
        await recorder.recoverInterrupted()
        #expect(try FileManager.default.contentsOfDirectory(atPath: folder.path()).isEmpty)
        let row = try #require(try await app.store.recent().first { $0.node.kind == NodeKind.voiceMemo })
        #expect(row.node.title == "Idea")
        #expect(try await app.store.attachments(of: row.id).first?.name.hasSuffix(".m4a") == true)
        await recorder.processPending()
        #expect(try await app.store.search("weaves algebraic").isEmpty == false)
        #expect(try await app.store.run { try $0.pendingRecordings() }.isEmpty)
    }

    private func tone(at url: URL) throws {
        let format = try #require(AVAudioFormat(standardFormatWithSampleRate: 44_100, channels: 1))
        let buffer = try #require(AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 44_100))
        buffer.frameLength = 44_100
        for frame in 0..<44_100 { buffer.floatChannelData?[0][frame] = sin(Float(frame) * 0.06) * 0.4 }
        let file = try AVAudioFile(forWriting: url, settings: [AVFormatIDKey: kAudioFormatMPEG4AAC, AVSampleRateKey: 44_100, AVNumberOfChannelsKey: 1])
        try file.write(from: buffer)
        file.close()
    }
}

private struct FakeTranscriber: Transcriber {
    func transcribe(_ tracks: [RecordedTrack], locale: Locale?, progress: @escaping @Sendable (Double) -> Void) async throws -> Transcript {
        Transcript(locale: "en-GB", segments: [TranscriptSegment(startMs: 0, endMs: 900, speaker: nil, text: "It weaves algebraic patterns.")])
    }
}

struct MarkdownTests {
    @Test func ticksTheRightTask() {
        let text = "- [ ] one\n```\n- [ ] code\n```\n  * [x] two"
        #expect(TaskList.toggle(0, in: text) == "- [x] one\n```\n- [ ] code\n```\n  * [x] two")
        #expect(TaskList.toggle(1, in: text) == "- [ ] one\n```\n- [ ] code\n```\n  * [ ] two")
        #expect(TaskList.toggle(2, in: text) == nil)
    }

    @Test(arguments: [("- tea", "- "), ("  - [x] done", "  - [ ] "), ("3. third", "4. "), ("> said", "> "), ("- ", ""), ("- [ ] ", "")])
    func returnContinuesALine(line: String, next: String) {
        #expect(MarkdownLines.continuation(of: line) == next)
    }

    @Test func returnLeavesOrdinaryLinesAlone() {
        #expect(MarkdownLines.continuation(of: "text") == nil)
        #expect(MarkdownLines.continuation(of: "## Title") == nil)
    }

    @Test func findsTheLinkBeingTyped() {
        let text = "a [[Note G]] and [[Ber" as NSString
        #expect(MarkdownLines.openLink(in: text, at: text.length).map(text.substring(with:)) == "Ber")
        #expect(MarkdownLines.openLink(in: text, at: 12) == nil)
    }

    @Test func excerptsReadWithoutTheirBrackets() {
        #expect(String(Excerpt.attributed("See [[Note G|the note]] and [x](https://example.com)", query: "").characters) == "See the note and x")
        #expect(String(Excerpt.attributed("the **loom** weaves", query: "loom").characters) == "the loom weaves")
    }
}
