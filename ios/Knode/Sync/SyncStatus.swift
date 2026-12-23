import Foundation

/// How a space stands with the person's other devices.
enum SyncStatus: Hashable, Sendable {
    /// Nothing leaves this device.
    case localOnly
    case syncing(progress: Double?)
    case upToDate(since: Date)
    /// No connection: changes wait on this device.
    case offline(waiting: Int)
    /// Something only the person can put right, said for them.
    case needsAttention(String)
}

/// The seam sync plugs into. A carrier (iCloud, Knode Cloud) implements it over the engine of the
/// core and is handed to `AppModel`; the screens only read the status and never know which one it
/// is.
///
/// An implementation applies remote changes to the space and then calls `didChange`, so the lists
/// on screen are read again.
@MainActor
protocol SyncProvider: AnyObject {
    /// The name of the carrier, for people, or nil when there is none.
    var name: String? { get }
    func status(of space: SpaceRef.ID) -> SyncStatus
    /// The status of any space changed, or changes from another device reached one.
    var didChange: (@MainActor (SpaceRef.ID) -> Void)? { get set }
    /// The app came to the front, or the person asked.
    func syncNow(_ space: SpaceRef.ID) async
    /// The app wrote to the space.
    func localChange(in space: SpaceRef.ID)
}

/// Knode without sync: every space stays on this device.
@MainActor
final class LocalOnlySync: SyncProvider {
    let name: String? = nil
    var didChange: (@MainActor (SpaceRef.ID) -> Void)?
    func status(of space: SpaceRef.ID) -> SyncStatus { .localOnly }
    func syncNow(_ space: SpaceRef.ID) async {}
    func localChange(in space: SpaceRef.ID) {}
}
