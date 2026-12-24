import CloudKit
import Foundation
import Testing

@testable import KnodeCloudMirror

/// What can be told without an iCloud account: nothing here reaches iCloud.
@Suite struct CloudKitTests {
    @Test func withoutAContainerThereIsNoStore() {
        let state = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        for id in [nil, "", " ", "$(KNODE_ICLOUD_CONTAINER)", "iCloud."] {
            #expect(CloudKitStore(container: id, state: state) == nil)
        }
        #expect(CloudKitStore.container(of: .main) == nil)
        #expect(CloudKitStore.usable("iCloud.com.example.knode") == "iCloud.com.example.knode")
    }

    @Test func bigFilesHaveTheirOwnZone() {
        #expect(CloudKitStore.contentID("spaces/a/space.json").zoneID.zoneName == "Knode")
        #expect(CloudKitStore.contentID("spaces/a/blobs/ab/abcd").zoneID.zoneName == "KnodeFiles")
    }

    @Test func theLongestNameFitsInARecord() {
        let id = String(repeating: "a", count: 64)
        for path in ["spaces/\(id)/blobs/aa/\(id)", "spaces/\(id)/updates/\(id)/\(String(repeating: "0", count: 20))-0011223344556677"] {
            #expect(MirrorPath(path) != nil)
            #expect(path.utf8.count <= 255)
        }
    }

    @Test func aTagBringsBackTheRecord() throws {
        let record = CKRecord(recordType: "KnodeFile", recordID: CloudKitStore.contentID("spaces/a/snapshots/b"))
        let again = try #require(CloudKitStore.record(from: CloudKitStore.tag(of: record)))
        #expect(again.recordID == record.recordID)
        #expect(CloudKitStore.record(from: Data("nothing".utf8)) == nil)
    }

    @Test func eachErrorMeansSomething() {
        let of = { (code: CKError.Code) in CloudKitStore.meaning(of: CKError(code)) }
        #expect(of(.networkUnavailable) == .automatic(.offline))
        #expect(of(.requestRateLimited) == .automatic(nil))
        #expect(of(.serverRecordChanged) == .taken)
        #expect(of(.userDeletedZone) == .noZone)
        #expect(of(.quotaExceeded) == .failure(.quota))
        #expect(of(.unknownItem) == .failure(.gone))
        let wait = CKError(.batchRequestFailed, userInfo: [CKErrorRetryAfterKey: 12.0])
        #expect(CloudKitStore.meaning(of: wait) == .failure(.later(12)))
        guard case .failure(.refused) = of(.permissionFailure) else {
            Issue.record("a refusal is said")
            return
        }
    }

    @Test func thePhraseTravelsWithICloudKeychain() {
        let item = PhraseKeychain(group: "com.example.shared").item
        #expect(item[kSecAttrSynchronizable] as? Bool == true)
        #expect(item[kSecAttrAccessGroup] as? String == "com.example.shared")
    }
}
