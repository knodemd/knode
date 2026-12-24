import CryptoKit
import Foundation

/// A file of the folder of sync, by its path from the root: see the head of
/// `core/crates/knode-sync/src/folder.rs`. Anything else, such as a temporary name, a mark or a
/// path that leaves the folder, is not one, whether it comes from the disk or from iCloud.
struct MirrorPath: Hashable, Sendable {
    enum Kind: Hashable, Sendable {
        /// `space.json`, the first entry of the log, or a later one. Made once by one device.
        case log(UInt64)
        case key
        case update(device: String, number: UInt64, mark: String)
        case snapshot
        case blob
    }

    let text: String
    let space: String
    let kind: Kind

    init?(_ text: String) {
        let parts = text.split(separator: "/", omittingEmptySubsequences: false).map(String.init)
        guard parts.count >= 3, parts[0] == "spaces", Self.isID(parts[1]) else { return nil }
        self.text = text
        space = parts[1]
        switch (parts[2], parts.count) {
        case ("space.json", 3):
            kind = .log(1)
        case ("log", 4):
            guard let number = Self.number(parts[3]), number > 1 else { return nil }
            kind = .log(number)
        case ("keys", 4):
            let name = parts[3].split(separator: "-", omittingEmptySubsequences: false)
            guard name.count == 2, UInt32(name[0]) != nil, Self.isID(String(name[1])) else { return nil }
            kind = .key
        case ("updates", 5):
            let name = parts[4].split(separator: "-", omittingEmptySubsequences: false)
            guard Self.isID(parts[3]), name.count == 2, let number = Self.number(String(name[0])),
                name[1].count == 16, name[1].allSatisfy({ $0.isASCII && $0.isHexDigit })
            else { return nil }
            kind = .update(device: parts[3], number: number, mark: String(name[1]))
        case ("snapshots", 4):
            guard Self.isID(parts[3]) else { return nil }
            kind = .snapshot
        case ("blobs", 5):
            guard Self.isID(parts[4]), parts[3] == parts[4].prefix(2) else { return nil }
            kind = .blob
        default:
            return nil
        }
    }

    static func log(_ space: String, _ number: UInt64) -> String {
        number == 1
            ? "spaces/\(space)/space.json"
            : "spaces/\(space)/log/" + String(repeating: "0", count: 20 - String(number).count) + "\(number)"
    }

    var logNumber: UInt64? {
        if case .log(let number) = kind { number } else { nil }
    }

    var isBlob: Bool { kind == .blob }

    /// Whether these bytes are all of the file. Only the name of an update tells.
    func isWhole(_ hash: Data) -> Bool {
        guard case .update(_, _, let mark) = kind else { return true }
        return hash.prefix(8).map { String(format: "%02x", $0) }.joined() == mark
    }

    private static func isID(_ text: String) -> Bool {
        (1...64).contains(text.utf8.count)
            && text.utf8.allSatisfy { (48...57).contains($0) || (65...90).contains($0) || (97...122).contains($0) }
    }

    private static func number(_ text: String) -> UInt64? {
        text.utf8.count == 20 && text.utf8.allSatisfy { (48...57).contains($0) } ? UInt64(text) : nil
    }
}

/// What a snapshot says it covers: the last number of each device.
struct Cursor: Equatable, Sendable {
    var last: [String: UInt64] = [:]

    init(_ text: String) {
        for part in text.split(separator: ",") {
            let pair = part.split(separator: ":")
            if pair.count == 2, let number = UInt64(pair[1]) { last[String(pair[0])] = number }
        }
    }

    func covers(_ device: String, _ number: UInt64) -> Bool { (last[device] ?? 0) >= number }

    func covers(_ other: Cursor) -> Bool {
        !other.last.isEmpty && other.last.allSatisfy { covers($0.key, $0.value) }
    }

    /// The second line of the file of a snapshot.
    static func text(of file: URL) -> String? {
        guard let handle = try? FileHandle(forReadingFrom: file) else { return nil }
        defer { try? handle.close() }
        var head = Data()
        while let more = try? handle.read(upToCount: 4096), !more.isEmpty, head.count < 1 << 20 {
            head.append(more)
            let lines = head.split(separator: 10, maxSplits: 2, omittingEmptySubsequences: false)
            if lines.count == 3 { return String(data: lines[1], encoding: .utf8) }
        }
        return nil
    }
}

func sha256(of file: URL) throws -> Data {
    let handle = try FileHandle(forReadingFrom: file)
    defer { try? handle.close() }
    var hash = SHA256()
    while let part = try handle.read(upToCount: 1 << 20), !part.isEmpty { hash.update(data: part) }
    return Data(hash.finalize())
}
