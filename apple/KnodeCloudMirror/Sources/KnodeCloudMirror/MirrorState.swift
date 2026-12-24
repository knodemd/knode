import Foundation

/// How the mirror stands, for a screen.
public enum MirrorState: Sendable, Equatable {
    case off
    /// Everything here is in iCloud and the other way round, as far as this device knows.
    case idle(since: Date?)
    /// Files on their way, in each direction.
    case syncing(sending: Int, bringing: Int)
    /// No connection: this many files wait.
    case offline(waiting: Int)
    /// Nobody is signed in to iCloud, or iCloud is off for this app.
    case noAccount
    /// The iCloud storage of the person is full: this many files wait.
    case quotaFull(waiting: Int)
    /// Stopped until the person decides: see `CloudMirror.startAgain()`.
    case needsAttention(Attention)

    public enum Attention: Sendable, Equatable {
        /// This device is signed in to another iCloud account now. Starting again copies the
        /// folder to that account.
        case otherAccount
        /// What was in iCloud was deleted, in Settings or by another device. Starting again
        /// copies the folder there again.
        case erased
        /// The folder cannot be read or written, such as with a full disk.
        case folder(String)
        /// iCloud does not take this many files.
        case refused(Int, String)
    }
}
