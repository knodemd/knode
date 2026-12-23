# Sync (draft for the format spec)

How devices keep a space the same without trusting what carries it. This is a draft for
`knodemd/format`; the code in `knode-format` (`replica`) and `knode-sync` is the reference until
it is accepted.

## 1. State that merges

Schema version 6 adds tables whose names start with `sync_`. They hold the same content as the
rest of the space in a form that merges, and are empty until sync is set up for the space. A
program that does not sync ignores them: triggers note in `sync_dirty` every row it changes. An
older version of Knode refuses a space of schema version 6, as with every migration.

Every write has a **clock**: `milliseconds since 1970 << 16 | counter`, never lower than any clock
the device has seen, and at most the year 2200. Ties are broken by the id of the device, a ULID.

| Kind of data | Rule |
|---|---|
| Kind, title and properties of a node; dates; fields of links, link kinds, views, positions, groups and folders; settings; the name of the space | The last write wins, each value on its own. Properties merge key by key |
| Tags, attachments, links made by hand, positions and groups of a view | A set. An add survives a removal that had not seen it |
| Whether a node, view or folder exists | A set of one member that every edit adds again: a deletion never swallows an edit it had not seen |
| Body of a node | A Loro document: both edits stay. If two devices start one each for the same node, the one with the highest (clock, device) stays |
| Purge | A value that is never taken back: the node, its history, its text and its files go on every device |

`[[links]]` do not travel: every device makes them again from the text. When a title is used twice
the link goes to the oldest node, by creation date and then by id (without sync, by the order they
were made in).

An undo, a restore or moving a project is new writes, and travels like any other.

### What does not travel

| | Why |
|---|---|
| Embeddings, the full-text index, `mentions` and unresolved links | Every device makes them from the content |
| Agents, their keys and their access | They are of one device. Another one starts with none |
| `embedding.model`, `markdown.folder`, `storage.warn_at`, options and cursors of recordings, photos, calendar and other sources | About one device: two that read the same source would add everything twice |
| Folders under an absolute path, and folders of agents and notes | The path means nothing elsewhere. `project` folders under `~` travel |
| The part of a canvas that is in view | It would move under the person |
| `sync/nodes` | The editing documents of one device; bodies travel as in the table |

### History

Each entry of the change log that wrote something that travels goes with it, with its author, its
session, its date and its versions, and is recorded as such on the other devices. Applying it is
not a change of theirs: it is not sent again. Changes have a number on each device; the name
every device knows one by is `<device>:<number there>`. A new device that starts from a snapshot
(3.4) has the content but only the versions made after it.

## 2. Updates

An update is version byte `1` and a [postcard](https://postcard.jamesmunns.com) value:

- `devices`: the ids that the rest names by their index.
- `after`: `(device, seq)` its author had applied. It waits until they are here.
- `covers`: `(device, seq)` whose content it has whole, in snapshots.
- `groups`: a change of the log (its name, action, subject, author, date) with its operations:
  a value, a member of a set, or Loro changes of a body.

Updates of a device are numbered from 1 without holes. Applying one twice, or several in any order
their `after` allows, gives the same state. An update has 1 MiB at most unless one text is larger.

## 3. Keys and bytes

`lp(x)` is the length of `x` as a big-endian u32, and `x`. All numbers are big-endian.

### 3.1 The person

32 random bytes, written as 24 words of BIP39. Two seeds come from them with HKDF-SHA256, no salt:
`knode-sign-key-v1` for Ed25519 and `knode-box-key-v1` for X25519. The id of the account is the
first 16 bytes of SHA-256 of the public signing key, in lower-case base32 without padding.

### 3.2 The space key

32 random bytes for each **epoch**, sealed to each member with a libsodium sealed box. Encryption is
XChaCha20-Poly1305 with a random nonce, which goes before the ciphertext.

| | Bytes | Bound to |
|---|---|---|
| Update | `nonce, ct` | `"knode-update-v1", lp(space), lp(device), seq u64, epoch u32` |
| File | `epoch u32, nonce, ct` | `"knode-blob-v1", lp(space), lp(id), epoch u32` |
| Name | `epoch u32, nonce, ct` | `"knode-name-v1", lp(space), epoch u32` |
| Snapshot | `signature 64, epoch u32, nonce, ct` | `"knode-snapshot-v1", lp(space), epoch u32` |

An update is signed over what it is bound to and SHA-256 of `nonce, ct`. So is a snapshot. The id of
a file is HMAC-SHA256 of its SHA-256 with the key of epoch 1, in hex: a carrier cannot tell whether
it is a file it knows.

What is inside an update is `n u64, hash 32, update`, where `n` and `hash` are the end of the log
(3.3) as its author knew it. Inside a snapshot it is `n u64, hash 32, lp(cursor), update`.

### 3.3 The log of the space

The only source of who is in a space and which keys are good. An entry is

```text
"knode-log-v1" | lp(space) | n u64 | previous 32 | lp(actor) | kind u8 | body | signature 64
```

`n` starts at 1; `previous` is SHA-256 of the whole entry before, zeros for the first; the actor
signs everything before the signature.

| Kind | Body | Who |
|---|---|---|
| 1 create | `sign key 32, box key 32, commit 32` | Its actor is the owner. Only the first entry |
| 2 join | `sign key 32, box key 32, root 32` | Whoever accepts an invitation. It gives nothing by itself |
| 3 member | `lp(account), role u8, sign key 32, box key 32` | Owners and admins |
| 4 remove | `lp(account)` | Owners and admins, or whoever leaves |
| 5 epoch | `epoch u32, commit 32` | Owners and admins. The one before plus one |

- Roles are 1 reader, 2 editor, 3 admin, 4 owner. An admin may give any role but owner, and does
  not touch owners or other admins. The last owner stays. Nobody's keys change.
- `commit` is SHA-256 of `"knode-key-commit-v1", lp(space), epoch u32, key`. A key that does not
  match it is not used.
- `root` is the hash of entry 1. It comes in the invitation, out of sight of the carrier.
- A device believes a log whose first entry its person signed, or that has a `join` its person
  signed. It keeps the log it last saw. One that is shorter gets its end back; one that differs, or
  an entry that breaks a rule, stops the space and says so.
- An update or a snapshot is taken if, where its author was in the log, they could write and its
  epoch was the one in use. A position past the end of the log means entries are being kept back:
  the update waits, and the device says so.
- Taking someone out adds `remove` and `epoch` in one step.

Test vectors: `tests/vectors.txt` and `tests/log-vectors.txt`.

### 3.4 Snapshots

The whole state as one update, made after every 500. Merging it is the same as applying all it
covers. A new device starts from the snapshots there are and goes on from their cursor; one whose
updates were dropped does too. Only the cursor inside the signed bytes is believed.

## 4. A shared folder as carrier

For the devices of one person. Every file is written whole under another name first; readers skip
names that start with a dot.

```text
spaces/<space id>/space.json            account, name, sealed key and entry 1, made once
spaces/<space id>/log/<n>               entry n, 20 digits, made once
spaces/<space id>/keys/<epoch>-<ulid>   sealed keys of later epochs; the log says which is good
spaces/<space id>/updates/<device>/<seq>   account, a line feed, epoch, signature and bytes
spaces/<space id>/snapshots/<device>    account, line feed, cursor, line feed and bytes
spaces/<space id>/blobs/<ab>/<id>       files
```

Updates are removed 30 days after a snapshot covers them.

## 5. What a carrier can still do

Keep anything back or lose it, from everyone or from one device; see sizes, times, device ids, who
is in the space, and when. It cannot read content, change it, put a person in or choose a key.

## Open questions

- The history inside a Loro document is never trimmed: it would need to know that every device,
  also one that has been away for a year, has seen it.
- Text that was purged stays, encrypted, in the updates of the carrier until they are dropped.
- A title changed on one device while another writes a new `[[old title]]` leaves that link
  unresolved.
- Someone who could write and now cannot might sign an update with an older position. Only the
  carrier refusing their updates prevents it.
