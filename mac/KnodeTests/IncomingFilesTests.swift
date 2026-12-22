import Foundation
import Testing
@testable import Knode

@MainActor
struct IncomingFilesTests {
    @Test func mediaWaitsForASpaceAndSpacesOpen() {
        let incoming = IncomingFiles()
        #expect(incoming.take(URL(filePath: "/tmp/Whiteboard.HEIC")))
        #expect(incoming.summary == "Whiteboard.HEIC")
        #expect(incoming.take(URL(filePath: "/tmp/talk.mov")))
        #expect(incoming.take(URL(filePath: "/tmp/../tmp/talk.mov")))
        #expect(incoming.files.count == 2 && incoming.summary == "2 files")

        #expect(!incoming.take(URL(filePath: "/tmp/Home.knode", directoryHint: .isDirectory)))
        #expect(!incoming.take(URL(filePath: "/tmp/notes.pdf")))
        #expect(!incoming.take(URL(string: "https://example.com/photo.png")!))
        incoming.clear()
        #expect(incoming.files.isEmpty)
    }
}
