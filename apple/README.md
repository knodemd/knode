# apple

What the Mac and the iOS app share in Swift.

## KnodeCloudMirror

Sync between the devices of one person through their own iCloud. The core syncs through a folder that
another program fills late, in any order or half written (`core/crates/knode-sync/src/folder.rs`).
This package is that program: it keeps the folder the same as the private CloudKit database of the
person. Everything in the folder is encrypted by the core first, so Apple sees sizes and times.

| Type | What it does |
|---|---|
| `CloudMirror` | Keeps a folder the same as a `RemoteStore`. Start, stop, sync now and a state for a screen |
| `CloudKitStore` | iCloud as a `RemoteStore`, over `CKSyncEngine` |
| `PhraseKeychain` | The recovery phrase in iCloud Keychain, so the next Apple device types nothing |
| `MemoryStore` | A `RemoteStore` in memory, for tests, that fails as iCloud does |

```swift
guard let store = CloudKitStore(container: CloudKitStore.container(), state: support.appending(path: "cloudkit.json"))
else { return }  // This build has no iCloud.
let mirror = CloudMirror(folder: folder, state: support.appending(path: "mirror"), store: store)
try await mirror.start()
for await state in await mirror.states() { … }
```

- On the Mac, Knode Service syncs through the folder and the app mirrors it. On iOS the app does both:
  `KnodeSync.throughFolder`, then `folderChanged()` after each round.
- `state` and the folder belong together: keep both out of backups, and never share either between two
  mirrors.
- The mark in the folder says which iCloud account it goes to. Another account, or one nobody can tell
  any more, stops the mirror with `needsAttention(.otherAccount)`. Nothing goes up while iCloud does not
  say who is signed in.
- `fetchFile` answers `false` while a big file is on its way. Call `folderChanged()`, and ask again when
  the state is idle.
- Tell the person before `PhraseKeychain.save`: whoever controls their Apple Account and one of their
  devices can read their notes.

### A build with iCloud

A build has no iCloud until it is given a container, and nothing here names one. It takes:

1. An iCloud container in the developer account, for the app ids of both apps.
2. `KNODE_ICLOUD_CONTAINER` with its id: in `ios/Config/Local.xcconfig`, or as a build setting on the
   Mac.
3. The entitlements: `com.apple.developer.icloud-container-identifiers`, `icloud-services` with
   `CloudKit`, and the one for notifications (`aps-environment`, or
   `com.apple.developer.aps-environment` on the Mac). For iOS they are in
   `ios/Config/iCloud.entitlements`. The Mac app also needs a provisioning profile.
   `com.apple.developer.icloud-container-environment` has to say `Production` in a release.
4. The record type `KnodeFile`, with `content` (Asset) and `big` (Int64), deployed to production in the
   CloudKit console.
5. For `PhraseKeychain`, one keychain access group in the entitlements of both apps. Each app reads
   its name from the build setting `KNODE_KEYCHAIN_GROUP`, next to the container.

### Test

```sh
cd apple/KnodeCloudMirror && swift test
```

No test reaches iCloud. `ios/KnodeTests/CloudMirrorTests.swift` syncs two devices with the real core
through a `MemoryStore`.
