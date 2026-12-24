import AVFoundation
import Foundation
import Testing
import UIKit
@testable import Knode

struct SaverTests {
    private func png() -> Data {
        UIGraphicsImageRenderer(size: CGSize(width: 40, height: 20)).pngData { $0.cgContext.setFillColor(UIColor.blue.cgColor); $0.fill(CGRect(x: 0, y: 0, width: 40, height: 20)) }
    }

    /// Half a second of a tone.
    private func sound(at url: URL) throws {
        let format = try #require(AVAudioFormat(standardFormatWithSampleRate: 44_100, channels: 1))
        let buffer = try #require(AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 22_050))
        buffer.frameLength = 22_050
        for frame in 0..<22_050 { buffer.floatChannelData?[0][frame] = sin(Float(frame) * 0.06) * 0.4 }
        try AVAudioFile(forWriting: url, settings: format.settings).write(from: buffer)
    }

    @Test func aPageBecomesANoteThatSaysWhereItCameFrom() async throws {
        let test = try TestLibrary()
        let store = try await test.store()
        let page = try #require(URL(string: "https://example.com/looms"))
        let report = await Saver(store: store).save([.link(page, title: "On looms [1804]"), .text(page.absoluteString)], comment: "For Note G")
        #expect(report.refused.isEmpty)
        let note = try await store.node(try #require(report.nodes.first))
        #expect(note.title == "On looms (1804)")
        #expect(note.body == "For Note G\n\n[On looms (1804)](https://example.com/looms)")
        #expect(note.createdBy.source == page.absoluteString)
    }

    @Test func textIsTitledByItsFirstLine() async throws {
        let test = try TestLibrary()
        let store = try await test.store()
        let report = await Saver(store: store).save([.text("# Shopping\n- [ ] tea")])
        let note = try await store.node(try #require(report.nodes.first))
        #expect(note.title == "Shopping")
        #expect(note.body == "# Shopping\n- [ ] tea")
    }

    @Test func photosBecomeTheirOwnNodesInAProject() async throws {
        let test = try TestLibrary()
        let store = try await test.store()
        let project = try await store.createProject(named: "Trip")
        let photo = try test.file("bridge.png", png())
        let report = await Saver(store: store).save([.file(photo)], comment: "The old bridge", project: project.id)
        #expect(report.refused.isEmpty)
        let node = try await store.node(try #require(report.nodes.first))
        #expect(node.kind == NodeKind.photo)
        #expect(node.body.hasPrefix("The old bridge"))
        #expect(node.body.contains("![[bridge.png]]"))
        #expect(try await store.notes(ofProject: project.id).map(\.id) == [node.id])
        // The same photo again is the same node.
        #expect(await Saver(store: store).save([.file(photo)]).nodes == [node.id])
    }

    @Test func soundWaitsForItsTranscript() async throws {
        let test = try TestLibrary()
        let store = try await test.store()
        let file = FileManager.default.temporaryDirectory.appending(path: "tone-\(UUID().uuidString).caf")
        defer { try? FileManager.default.removeItem(at: file) }
        try sound(at: file)
        let report = await Saver(store: store).save([.file(file)])
        #expect(report.refused.isEmpty)
        let pending = try await store.run { try $0.pendingRecordings() }
        #expect(pending.map(\.id) == report.nodes)
        #expect(try #require(pending.first).durationMs == 500)
    }

    @Test func otherFilesAreAttachedToOneNote() async throws {
        let test = try TestLibrary()
        let store = try await test.store()
        let files = [try test.file("a.pdf", Data("%PDF-1.4".utf8)), try test.file("b.csv", Data("x,y".utf8))]
        let report = await Saver(store: store).save(files.map(IncomingItem.file))
        #expect(report.nodes.count == 1)
        let note = try await store.node(report.nodes[0])
        #expect(note.title == "a")
        #expect(note.body == "![[a.pdf]]\n\n![[b.csv]]")
        #expect(try await store.attachments(of: note.id).count == 2)
    }
}
