# ios

Knode for iPhone and iPad, in SwiftUI, on the same Rust core as the Mac app. Read, search and write
your spaces, save into them from any app with Share, and record voice notes and meetings that become
text on the device. There are no agents, capture or Knode Service on iOS.

iOS 26 or later, Swift 6. English and Spanish.

Status: works on its own, and syncs each space you choose through your iCloud or through a Knode
server, which also shares it with other people. iCloud needs a build with a container: see
[`apple/README.md`](../apple/README.md). An invitation is pasted. A `knode://pair` link,
which the Camera reads from the code of the Mac, opens the app and asks before it connects.

## Build

You need Xcode 27, [XcodeGen](https://github.com/yonaskolb/XcodeGen) (only after changing
`project.yml`) and Rust. The first build compiles the core and takes a few minutes.

```sh
git submodule update --init          # the brand: fonts, icons, colours
cd ios
open Knode.xcodeproj                 # and run the Knode scheme on a simulator
```

To run on a real device, copy `Config/Local.example.xcconfig` to `Config/Local.xcconfig`, which git
ignores, and set your team there. Never commit a team id.

## Test

```sh
xcodebuild -project Knode.xcodeproj -scheme Knode \
  -destination 'platform=iOS Simulator,name=iPhone 18 Pro' test
```

The app carries the Apple Watch app, so Xcode also needs its watchOS platform:
`xcodebuild -downloadPlatform watchOS`. The `KnodeWatch` scheme runs the tests of the watch, on a
simulator of one. To follow a recording from one to the other, pair both simulators with
`xcrun simctl pair <watch> <iphone>`.

`KnodeTests` runs the stores over the real core, in folders of its own. `KnodeUITests` follows the
main path: write a note, find it, change it, delete it, take that back; and shares a photo
from Photos with the app closed. `PlacesTests` moves notes between projects and starts the app again;
`TEST_RUNNER_KNODE_PICTURES=<folder>` keeps its pictures and adds the quick actions of the icon. `FailureTests` is about what goes wrong on a phone: suspended apps,
saves that fail, calls, spaces deleted meanwhile. One of them records, so allow the microphone first:
`xcrun simctl privacy <device> grant microphone md.knode.Knode`. Debug builds take launch
arguments for a library of their own and example notes: see `Knode/App/DebugLibrary.swift`.

`scripts/test-devices.py` connects the app to a real `knode` and `knode-cloud` with the code, from
the first run to a note of each side on the other, with both in a folder of their own.

Five suites run only when asked. `LiveTests` uses the buttons of the Lock Screen and puts a picture
of every state of the Live Activity in the folder of `TEST_RUNNER_KNODE_LIVE`. `ServerTests` takes two people and a second device through a real
Knode server, with `TEST_RUNNER_KNODE_SERVER=http://127.0.0.1:4747` before `xcodebuild`. `ShotTests`
puts a picture of every screen of sync and of search by meaning in the folder of
`TEST_RUNNER_KNODE_SHOTS`. `RealMeaningTests` indexes 200 notes with the real search model, in the
folder of `TEST_RUNNER_KNODE_MODEL`, and finds notes in English from Spanish. `RealDownloadTests`
downloads that model from `TEST_RUNNER_KNODE_MODEL_SERVER`, a server that knows `Range`. The other
tests use a model of a few words, in `KnodeTests/Fixtures`, made by `write_tiny_model` of the core.

## How it is made

| Folder | What is in it |
|---|---|
| `Theme/` | How it looks: `Theme.swift` has every colour and typeface, `Theme.xcassets` the two colours iOS reads before any code runs. A rebrand is here and in the lines of `project.yml` that name the icon and the fonts |
| `Shared/` | What the app and the share extension have in common: `SpaceStore` over the core, `SpaceLibrary` (the spaces in the app group), `Saver` (what comes from outside), the components |
| `Knode/` | The app: `App/AppModel.swift` holds its state, `Views/` the screens, `Editor/` the Markdown editor, `Recordings/` recording and transcription, `Meaning/` search by meaning, `Sync/` sync with other devices and people |
| `KnodeWatch/` | The Apple Watch app. It only records: `WatchRecorder` makes the sound and `WatchOutbox` keeps it until the iPhone answers that it has it |
| `KnodeWatchWidgets/` | Knode on the watch face and in Control Center of the watch |
| `WatchShared/` | What the iPhone and the watch say to each other. On the iPhone, `Knode/Watch/` listens |
| `KnodeWidgets/` | The Live Activity of a recording (Lock Screen, Dynamic Island, StandBy) and the control that starts a voice note. It only draws: the app writes what it shows and runs its buttons |
| `LiveShared/` | What the app and `KnodeWidgets` have in common: the states of the activity and the intents of its buttons |
| `KnodeShare/` | The share extension. It writes into the space itself, with the app closed |
| `scripts/build-xcframework.sh` | Builds the core for devices and the simulator, without its `desktop` feature |

- **The core** is `core/crates/knode-ffi` with `--no-default-features`: no agents, capture or
  folders. Its records are the models of the app (`Shared/Core/CoreTypes.swift`).
- **Search** is by words until the person turns on search by meaning; then it is by both, ranked as on
  the Mac. The model is the Mac's, from the same place with the same hashes, and each device makes its
  own vectors: sync does not carry them. `MeaningCenter` (`Knode/Meaning/`) has the state.
  - The system downloads the model in pieces of 16 MB, so stopping loses little, and the core joins
    and checks them. It is kept out of backups and out of the app group: only the app loads it, never
    the share extension. The core then writes its 32-bit weights in 16 bits, which changes none of
    them: 488 MB to download, 252 MB on the device, about 80 MB of memory.
  - Notes are read four at a time, one chunk after another, with no space open meanwhile. When the app
    leaves the screen, when the battery is low, the device is hot, memory is short or something is
    being recorded, it stops after the chunk it is on and goes on from there later.
  - It runs on the CPU: iOS stops an app that uses the GPU from the background.
- **A few files come from the Mac app** as they are (`FromMac` in the project): the Markdown reader,
  the icons, the photo reader and the transcriber. Change them there, for both.
- **Spaces** live in the app group `group.md.knode`, so the share sheet can write to them. iOS ends
  an app that is suspended while it holds a lock on such a file, and an open connection is one. So
  every store goes through the `SpaceGate` of its library: when the app leaves the screen the gate
  closes the spaces, and calls wait until it opens again. The share extension does the same.
- **What a person writes** goes to a file (`UnsavedNotes`) before each save, and leaves it when the
  space has it: a save that fails is said, kept and tried again, after a new start too. A save says
  what text it started from, and the core merges it with what was written to the note meanwhile
  (`update_node_from`), such as the link to a transcript.
- **Sync** is `SyncCenter` (`Knode/Sync/`): one `KnodeSync` of the core for each way out (iCloud and
  each server), all with the same recovery phrase. It opens a space for one round and closes it, so
  nothing is open when the app is suspended. What it needs from outside is in `SyncServices`, which the
  tests replace. iCloud itself is `apple/KnodeCloudMirror`, for this app and the Mac's.
- **Connecting to the Mac** is `ConnectFlow` (`Knode/Sync/`): read the code, compare the number, say
  whose notes they are, bring the spaces. Nothing is kept before the person says that they are theirs,
  and a link never goes further than the screen that says which computer it is. The code is not
  written down or logged. A space that was here before syncs again and is merged, not made twice.
- **The recovery phrase** is in the iCloud Keychain when iCloud is used, and in the keychain of this
  device when it is not. It is never in a log, and neither is an invitation link.
- **Recordings** start only when the person says so, after an explanation about consent, with a red
  bar over every screen. The sound file can be read up to its last second, so a crash loses nothing.
  Whether it records is read from the file growing, not from the clock of the recorder. One that
  cannot go into a space is listed under Record, to share, try again or delete.
  What this device cannot transcribe stays pending for the Mac.
- **Outside the app** a recording is a Live Activity, `RecordingLive`: recording, paused, paused by a
  call or another app, saving, turning into text, saved. Its buttons are `LiveActivityIntent`s that
  run in the app without opening it, and none of them throws a recording away. The app tells the
  system again now and then that it still records; if it stops doing so, the activity says that the
  recording stopped. `reconcile` puts right at launch what an app that was ended left behind.
  `RecordingNotices` has the few notices: a pause by something else where there is no Live Activity, a
  recording that stopped by itself, and what became of the text, only with the app away.
- **Text** is in `Resources/Localizable.xcstrings`. After adding some, build and run
  `scripts/strings.sh`: it adds the new keys and lists what has no Spanish yet.
- **Privacy** for the App Store is in `Shared/PrivacyInfo.xcprivacy`, copied into both targets.
