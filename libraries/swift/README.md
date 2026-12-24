# Knode for Swift

Read and write `.knode` spaces from Swift, on macOS 13 and iOS 16 or newer. A space is a folder with
notes in Markdown, the links between them, who wrote each one, every version, and a full-text search:
the [open format](https://github.com/knodemd/format) of [Knode](https://knode.md).

```swift
import Knode

let ada = Author(name: "Ada")
let space = try Space.create(path: "Garden.knode", name: "Garden")
let beds = try space.createNode(node: NewNode(title: "Beds", body: "Tomato, then basil."), by: ada)
_ = try space.createNode(node: NewNode(title: "Plan", body: "Dig the [[Beds]] in March."), by: ada)

try space.search(query: "tom", limit: 10)  // Beds, "**Tomato**, then basil."
try space.links(id: beds.id)               // mentioned in Plan
```

It is the Rust library of Knode with an interface made by
[UniFFI](https://github.com/mozilla/uniffi-rs). Calls are synchronous and safe from any thread; make
the long ones away from the main actor.

Only one program should write to a space at a time. To work with the space Knode has open, connect to
Knode with its [MCP server](https://knode.md/docs).

Not here yet: attachments, search by meaning, canvases, spaces' folders and permissions. They are
kept as they are in the spaces you write to.

## Install

Once it is published, from its own repository:

```swift
.package(url: "https://github.com/knodemd/knode-swift", from: "0.1.0")
```

## Build it

It is not published yet. In this repository, with Rust and Xcode:

```sh
libraries/swift/build.sh          # or --mac-only, which is faster
cd libraries/swift
swift run Example
swift test
```

Then add the folder to your project as a local package.

## Licence

[Apache 2.0](https://github.com/knodemd/knode/blob/main/LICENSE). Knode is a trademark: see the
[brand licence](https://github.com/knodemd/knode/blob/main/BRAND-LICENSE.md).
