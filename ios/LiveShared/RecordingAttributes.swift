import ActivityKit
import Foundation

/// What the Live Activity of a recording shows. The app writes it and `KnodeWidgets` draws it.
struct RecordingAttributes: ActivityAttributes {
    enum Kind: String, Codable, Hashable { case voiceNote, meeting }

    struct ContentState: Codable, Hashable {
        enum Step: String, Codable, Hashable, CaseIterable {
            case recording, paused
            /// A call or another app has the microphone.
            case interrupted
            case saving
            /// In its space, and being turned into text.
            case writing
            case saved
            /// Safe on this device, but not in a space.
            case kept
            /// The app was closed while it recorded: what there is, is saved when it opens.
            case cut
        }

        var step: Step
        /// Recorded so far, pauses left out.
        var seconds: TimeInterval
        /// When it would have started without pauses, for the clock of the system. Only while it records.
        var clock: Date?
        /// How much of it is text, from 0 to 1.
        var progress: Double?
        /// Its text is ready, when it is saved.
        var hasText = false
        /// The note it became.
        var note: Note?
    }

    struct Note: Codable, Hashable {
        var space: String
        var id: String
    }

    /// The name of its file, which says after a new start whose activity this was.
    var recording: String
    var kind: Kind
    var title: String
}

/// The links to a recording and to a note, from outside the app.
enum KnodeLink {
    static let recording = URL(string: "knode://record")!

    static func note(_ note: RecordingAttributes.Note) -> URL {
        var link = URLComponents()
        link.scheme = "knode"
        link.host = "open"
        link.queryItems = [URLQueryItem(name: "space", value: note.space), URLQueryItem(name: "note", value: note.id)]
        return link.url ?? recording
    }

    static func note(from url: URL) -> RecordingAttributes.Note? {
        guard url.scheme == "knode", url.host() == "open",
              let items = URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems,
              let space = items.first(where: { $0.name == "space" })?.value,
              let id = items.first(where: { $0.name == "note" })?.value else { return nil }
        return RecordingAttributes.Note(space: space, id: id)
    }
}
