# Libraries

Read and write `.knode` spaces from your own program, without Knode. Nothing here is published yet.

| Library | Where | What it has |
|---|---|---|
| [knode-format](../core/crates/knode-format) | Rust | The whole format |
| [knode-sync](../core/crates/knode-sync) | Rust | Editing a note together, with Loro |
| [knode-md](../core/crates/knode-md) | Rust | The Markdown of notes: plain text and `[[links]]` |
| [`npm/`](npm) | Node.js, `@knodemd/knode` | Notes, links, properties, history and search by words |
| [`swift/`](swift) | macOS and iOS, `Knode` | The same as npm |

The npm and Swift packages are the Rust library behind a small interface,
[knode-bindings](../core/crates/knode-bindings). A new call goes there once and reaches both: the
typed method in `lib.rs`, its line in `json.rs`, and in npm's `index.js` and `index.d.ts`.

The other crates of `core/` are parts of the Knode apps and are not published.

## Versions

- All the libraries have the version of the workspace, in `core/Cargo.toml`, also Knode's. One number
  says which ones go together.
- They follow [semantic versioning](https://semver.org). Before 1.0, a new minor version (0.x) may
  change the interface, and a patch only corrects.
- The version of a library says nothing about the format, which has
  [numbers of its own](https://github.com/knodemd/format/blob/main/spec/knode-0.md#13-versions-and-migrations).
  A library that brings a new schema version upgrades the spaces it opens, and older libraries refuse
  them, so that is at least a minor version, and its notes say so.

## Release

1. Set the version in `core/Cargo.toml`, and in the `=` requirements between crates, and merge it.
2. Start the *release libraries* workflow by hand with that version. It builds and tests everything,
   and publishes nothing.
3. Start it again with *publish* on. It needs, once:
   - an environment `libraries` in this repository, better with a required reviewer;
   - the secrets `CARGO_REGISTRY_TOKEN`, `NPM_TOKEN` and `SWIFT_PACKAGE_TOKEN` in it;
   - the npm organisation `knodemd`;
   - the repository `knodemd/knode-swift`, with one commit. Swift packages are installed from the
     root of a repository.

A version of a crate or of npm cannot be published twice. If one of the three fails, run that job
again.
