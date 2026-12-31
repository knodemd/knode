import Foundation

/// An attached file that a processor needs and is not on this Mac.
struct SyncedFile: Hashable, Sendable {
    var name: String
    var node: Node.ID
    var space: Space.ID
    var spaceURL: URL

    enum Arrival: Sendable {
        /// It is on this Mac now.
        case here
        /// The device that made it has not sent it yet, or the server cannot be reached.
        case notYet
        /// Its space does not sync, so nobody else has it.
        case neverHere
    }

    typealias Bring = @MainActor (SyncedFile) async -> Arrival
}
