<img src="https://raw.githubusercontent.com/knodemd/brand/main/09%20Banners/README%20Headers/PNG/readme-knode.png" alt="Knode" width="100%">

# Knode

Your second brain for AI: one local memory that is yours, that every AI agent you use can read and
add to, and that you see and organise in a native app. [knode.md](https://knode.md)

Knode is built in public. There is no packaged release yet: we are working on the first one, and
you can follow it in the [roadmap](https://github.com/knodemd/handbook/blob/main/06-roadmap.md).
Until then you can build it from source and try it on a Mac: see [Try it from source](#try-it-from-source).

## What's here

| Path | What |
|---|---|
| `core/` | The Rust core, one crate per piece: format, Markdown, capture, service, MCP, sync, bindings, CLI |
| `libraries/` | What others can use to read and write `.knode` spaces: Rust, Swift and npm. Not published yet |
| `mac/` | Knode for Mac, with Knode Service in the menu bar |
| `apple/` | What the Mac and the iOS app share: sync through the iCloud of the person |
| `ios/` | Knode for iPhone and iPad |
| `web/` | The web app, app.knode.md |
| `android/`, `windows/` | After v1.0 |
| `docs/` | [Product](docs/PRD.md), [architecture](docs/ARCHITECTURE.md), [privacy](docs/PRIVACY.md) |
| `brand/` | The Knode brand, as a git submodule |

The `.knode` format is specified in [knodemd/format](https://github.com/knodemd/format).

## Build

```sh
git clone --recurse-submodules https://github.com/knodemd/knode.git
cd knode/core
cargo test
cargo run -p knode-cli
```

## Try it from source

Needs Rust 1.88 or newer. The CLI takes a couple of minutes to build.

```sh
git clone --recurse-submodules https://github.com/knodemd/knode.git
cd knode/core
cargo build --release -p knode-cli
sudo mkdir -p /usr/local/bin && sudo install target/release/knode /usr/local/bin/knode
knode init Demo               # creates ~/Knode/Demo.knode, your default space
knode connect claude-code     # adds Knode to Claude Code as an MCP server
```

Start a new Claude Code session and ask it to save something in Knode; another agent connected
with `knode connect <agent>` can find it. Or open the clone in Claude Code and ask it to build and
install Knode and connect itself. The Mac app builds from `mac/` with Xcode.

Only working on one app? Clone just the core and that app:

```sh
git clone --filter=blob:none --sparse https://github.com/knodemd/knode.git
cd knode && git sparse-checkout set core mac
```

## Contributing

Read the [contributing guide](https://github.com/knodemd/.github/blob/main/CONTRIBUTING.md) and the
[handbook](https://github.com/knodemd/handbook). Every change starts with an issue.

## Licence

Code under [Apache 2.0](LICENSE); keep the [NOTICE](NOTICE). The Knode name, logo, icons and typefaces
follow the [Knode Brand License](BRAND-LICENSE.md).
