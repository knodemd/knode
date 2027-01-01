<img src="https://raw.githubusercontent.com/knodemd/brand/main/09%20Banners/README%20Headers/PNG/readme-knode.png" alt="Knode" width="100%">

# Knode

One shared memory for all your AI agents. Claude Code, Codex, Cursor, Gemini CLI and any other agent with
MCP read and write the same notes, in a file on your computer, and you see and correct them in a native
Mac app. Free, open source and with no account. [knode.md](https://knode.md)

To set it up, tell an agent that can run commands on your computer, such as Claude Code or Codex:

```text
I want to use Knode. Read https://knode.md/agents.md and set it up for me.
```

> **The command is in beta**, for macOS and Linux. Without an agent:
> `curl -fsSL https://knode.md/install.sh | sh`. The Mac app and Homebrew come with the first stable version,
> in the [roadmap](https://github.com/knodemd/handbook/blob/main/06-roadmap.md); until then, the app
> [builds from source](#try-it-from-source).

| | |
|---|---|
| **What it is** | A local MCP memory server, a `knode` command and an app for Mac, iPhone and iPad |
| **Agents** | `knode connect` sets up Claude Code, Claude Desktop, Codex, Cursor, Gemini CLI, VS Code, GitHub Copilot CLI, Windsurf, Cline, Roo Code, OpenCode, Amp and Zed |
| **ChatGPT and claude.ai** | Through [remote access](https://knode.md/docs/remote-access), while your computer is on |
| **Where the memory is** | One `.knode` file on your computer: SQLite, with every note in Markdown |
| **What goes in** | What agents save, your Claude Code and Codex chats, and the notes, mail, messages and meetings you connect |
| **Search** | By words and by meaning, on your computer |
| **Permissions** | Each agent has its own key, with none, read or write in each space |
| **History** | Every change keeps who made it, and can be undone |
| **Systems** | The command: macOS and Linux. The Mac app: macOS 26 or later |
| **Licence and cost** | Apache 2.0, free |

Questions people ask: [one memory for several agents](https://github.com/knodemd/docs/blob/main/14-shared-memory.md),
[Knode compared with Basic Memory, claude-mem, Mem0 and Supermemory](https://github.com/knodemd/docs/blob/main/15-compare.md),
[searching past AI chats](https://github.com/knodemd/docs/blob/main/18-search-past-ai-chats.md),
[moving from ChatGPT to Claude](https://github.com/knodemd/docs/blob/main/19-move-from-chatgpt-to-claude.md),
[searching mail and messages](https://github.com/knodemd/docs/blob/main/16-search-mail-and-messages.md) and
[what each agent can read](https://github.com/knodemd/docs/blob/main/17-what-each-agent-can-read.md).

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

Needs Rust 1.88 or newer. The CLI takes about 5 minutes and 2 GB to build. Choose about your
conversations before you save anything: in a new space where nobody has, the first note turns that on, and earlier
conversations come in too.

```sh
git clone --depth 1 https://github.com/knodemd/knode.git
cd knode/core
cargo build --release --locked -p knode-cli
mkdir -p ~/.local/bin && install target/release/knode ~/.local/bin/knode   # a folder of your PATH
knode init Memory                  # creates ~/Knode/Memory.knode, your default space
knode spaces capture Memory off    # or on, to keep your conversations with your agents from now on
knode index off                    # leave it out to search by meaning too: a model of about 490 MB
knode connect claude-code          # adds Knode to Claude Code as an MCP server
```

Start a new Claude Code session and ask it to save something in Knode; another agent connected
with `knode connect <agent>` can find it. Or open the clone in Claude Code and ask it to build and
install Knode and connect itself. The Mac app builds from `mac/` with Xcode.

Only working on one part? Clone just the folders it is built from:

```sh
git clone --filter=blob:none --sparse https://github.com/knodemd/knode.git
cd knode
git sparse-checkout set core                       # the core, the command and the service
git sparse-checkout set core mac apple scripts     # or the Mac app
git sparse-checkout set core ios mac apple         # or the app for iPhone, iPad and Apple Watch
git submodule update --init                        # the brand, which the apps need
```

## Contributing

Read the [contributing guide](https://github.com/knodemd/.github/blob/main/CONTRIBUTING.md) and the
[handbook](https://github.com/knodemd/handbook). Every change starts with an issue.

## Licence

Code under [Apache 2.0](LICENSE); keep the [NOTICE](NOTICE). The Knode name, logo, icons and typefaces
follow the [Knode Brand License](BRAND-LICENSE.md).
