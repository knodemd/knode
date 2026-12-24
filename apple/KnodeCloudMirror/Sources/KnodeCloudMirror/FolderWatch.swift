#if os(macOS)
import CoreServices
import Foundation

/// Tells when something changes in a folder or below, a second after at most.
final class FolderWatch: Sendable {
    private let tell: Teller
    // Made in init and released in deinit, and used by nothing else.
    nonisolated(unsafe) private let stream: FSEventStreamRef?

    private final class Teller: Sendable {
        let changed: @Sendable () -> Void
        init(_ changed: @escaping @Sendable () -> Void) { self.changed = changed }
    }

    init(_ folder: URL, changed: @escaping @Sendable () -> Void) {
        tell = Teller(changed)
        var context = FSEventStreamContext()
        context.info = Unmanaged.passUnretained(tell).toOpaque()
        context.retain = { info in
            _ = Unmanaged<Teller>.fromOpaque(info!).retain()
            return info
        }
        context.release = { info in Unmanaged<Teller>.fromOpaque(info!).release() }
        let flags = FSEventStreamCreateFlags(kFSEventStreamCreateFlagNone)
        stream = FSEventStreamCreate(
            nil, { _, info, _, _, _, _ in Unmanaged<Teller>.fromOpaque(info!).takeUnretainedValue().changed() },
            &context, [folder.path] as CFArray, FSEventStreamEventId(kFSEventStreamEventIdSinceNow), 1, flags
        )
        if let stream {
            FSEventStreamSetDispatchQueue(stream, .global(qos: .utility))
            FSEventStreamStart(stream)
        }
    }

    deinit {
        guard let stream else { return }
        FSEventStreamStop(stream)
        FSEventStreamInvalidate(stream)
        FSEventStreamRelease(stream)
    }
}
#endif
