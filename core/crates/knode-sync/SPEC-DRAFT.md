# Sync (draft for the format spec)

How devices keep a space the same without trusting what carries it. This is a draft for
`knodemd/format`; the code in `knode-format` (`replica`) and `knode-sync` is the reference until
it is accepted.

## 1. State that merges

Schema version 6 adds tables whose names start with `sync_`. They hold the same content as the
rest of the space in a form that merges, and are empty until sync is set up for the space. A
program that does not sync ignores them: triggers, there only while the space syncs, note in
`sync_dirty` every row it changes. An older version of Knode refuses a space of schema version 6, as with every migration.

Every write has a **clock**: `milliseconds since 1970 << 16 | counter`, never lower than any clock
the device has seen. A device whose time is past the year 2200 does not sync, so only counting on from
a clock someone else wrote goes past `2200`. Past it, an update waits while any of its clocks is more than
2^24 above every clock the device knows: no honest one is. So whoever writes the highest clock they can
leaves room above it for ever. A snapshot (3.4) says nothing of what its author had seen, so one of an editor
is refused with a clock more than 2^40 past the year 2200, and one of an owner or an admin, more than 2^62.
Ties are broken by the name of the device (1.1), and then by the value.

| Kind of data | Rule |
|---|---|
| Kind, title and properties of a node; dates; fields of links, link kinds, views, positions, groups and folders; settings; the name of the space | The last write wins, each value on its own. Properties merge key by key |
| Tags, links made by hand, positions and groups of a view | A set. An add survives a removal that had not seen it |
| Attachments | A set of (name, SHA-256). Two files of one name are both kept: the first added has the name, and the other gets ` (<8 digits of its hash>)` before the extension |
| Whether a node, view or folder exists | A set of one member that every edit adds again: a deletion never swallows an edit it had not seen |
| Body of a node | A Loro document: both edits stay. If two devices start one each for the same node, both are kept in the state and the one with the newest edit is shown; the text of the other stays in the history of whoever had it |
| Whether conversations are captured, and what a folder of a project takes (`capture`, `path`, `exclude`) | A choice of each person: the fields `v:<account>` of `capture.enabled` and `capture:<account>` of a folder. The devices of one person agree. In an update of any other account these fields are ignored (below) |
| Purge | The field `purged` with the value `true`, never taken back: the node is over on every device (1.3). A purge with any other value is not one. Only owners and admins purge once a space has other people; one in an update or a snapshot of anyone else is ignored. An export that has the node brings it back under another id, the same on every device |

`[[links]]` do not travel: every device makes them again from the text. When a title is used twice
the link goes to the oldest node, by creation date and then by id (without sync, by the order they
were made in).

An undo, a restore or moving a project is new writes, and travels like any other.

A value no table would take is left out by every device: an id that is not one, a name that is empty, too
long or has a NUL, settings or rules that are not a JSON object, a date outside the years 0 to 9999. If a
table refuses something all the same, only that thing stays out of the tables, and the rest goes on. The
details of a change that are not a JSON object count as empty.

### 1.1 Devices

A device id belongs to one living copy of a package, not to its bytes. Its name in the state is
`<account>.<ULID>`: nobody can write as a device of another account.

- The package and a note outside it, in the Knode home, hold the same random mark, and both change
  it whenever the device numbers an update. The note also says which file of its disk it is. A
  package whose mark the note does not have was copied or put back: it goes on under a new id, and
  numbers again what it had not sent.
- Where no note can tell, as with a cloned computer, the carrier does. A device that finds, under
  its own id, an update or a snapshot past the last one it sent, a different update with a number
  of its own, or an `after` it never sent, takes a new id and sends its whole state again. What
  someone else says in a snapshot or an `after` counts only if the server has that update too: else
  anyone could make it start again as often as they like.

### 1.2 What a space had before sync

It is merged as what another device wrote, at the time it was really written: the history says when
a title or a text got its value. What has no date is older than anything with one. So the copy that
joins last never wins by being last. A device takes in first what the carrier has.

### 1.3 When a node is erased for good

A purge erases on the device where the person does it, and only there. It says nothing but which node is
over, so nobody has to work out what its author had seen.

1. On that device the node goes at once: its text, its history, its files, its canvas and its words in the
   search index. What stays is its id, that it was erased, when and by whom. `knode.db` is written with
   `secure_delete` on, and its journal is emptied after a purge, or when the last program that reads the space
   closes it. A backup, a snapshot of the disk or the free blocks of the disk may still have it. The first
   purge in a space from before `secure_delete` writes the whole database again.
2. Every other device moves its own copy, whole, to Recently Deleted: the text as it was on screen, edits
   not sent yet, the history, the files and the canvas. The text of each other document of the node that
   differs goes there too, in a node of its own.
3. A copy has a new id and is of that device alone. It is never sent, compared or counted in a snapshot.
   It goes 30 days after the purge arrived there, or when the person erases it, also one who may only read
   the space. The days are counted while Knode runs, one at most each time it looks, as those of a discarded
   file: a clock that jumps or an old backup only makes it last longer.
4. Restoring a copy makes a node, with the id of the copy, that syncs like any new one. The node that
   was erased never comes back.
5. If the person of the device wrote any version of the node, they are told once.
6. Who may purge is read where the update was in the log (3.3). An admin becomes an editor in two entries,
   the first of which makes them a reader and says how far each of their devices got. So every device
   takes the same purges, also one that comes years later. What an admin erased and could not send before that
   nobody takes: their device takes the purge back and reads the carrier again, and the note is there too.
7. It is the same however the purge arrives: in an update, in a snapshot, after a backup was put back, after
   one of two branches of the log won, or when sync starts again.

A device that joins never gets the text of a node that was erased by then: before it takes any content it
looks for purges in the snapshots and in all the updates after them, and what others wrote in those nodes is
left out, not set aside. This is only for nodes it has nothing of. What it had itself goes to its Recently
Deleted as above, with what others wrote.

In what arrives together, the updates with a purge are applied last, after everything else that can be: what
others wrote in the node before they knew may be nowhere but in the carrier.

What an update that waits says of a node that was erased is taken out of it, on each device, and so is what one that
arrives later says. The update keeps its number, so what follows it goes on.

A project that moves to a space where some of its nodes were erased for good gets new ids for those, made
from the old ones as for an import, and the bodies that name them by id name the new ones. The `project.move`
change says which in `renamed`, by the id each had in the space it left.

A move stays on the device that made it, which can undo it in both spaces. The others may not have the other
space, nor should they learn its name: in the space the project left they get a `node.delete` with the detail
`{"moved": true}`, whose nodes are in Recently Deleted and can be restored, and in the space it went to a
`node.create`. With `moved`, a device that has both spaces lets the project come back.

A device writes the purge down in the same step that erases the node, also while sync stops only to start
again, and says it again whenever it starts.

A deletion says which edits it had seen: for each device, the clock of its last one. Said again by a device
that started again, it says the same, so an edit that is not there wins.

When sync stops, a device keeps the documents of its nodes. When it starts again, what is on screen is an
edit of the document it had, so what others wrote meanwhile and what this person wrote both stay.

A Loro peer writes in one document, in one line: a document that does not end where the peer left it gets
another peer. So no two operations have one name.

The first 24 bits of a peer are those of SHA-256 of `"knode-peer-v1\0"` and the account that writes with it, the
next 28 are random and the last 12 are 0. So whose an operation is can be told from its name, also in a snapshot. If
two accounts of a space have the same 24 bits, they are of the one that came first. A peer with other last bits is of
nobody. An update of someone who was never an owner or
an admin waits while it has operations of another member that are not here: those come from their author. If anyone
could bring them, they could take the names the author is about to use, and what the author wrote would be taken for
known, on some devices and not on others. An owner or an admin may bring them, to give back what a server lost.
The peer of a text of before sync (1.2) and those of older versions are of nobody: nothing honest goes on with them.

### What does not travel

| | Why |
|---|---|
| Embeddings, the full-text index, `mentions` and unresolved links | Every device makes them from the content |
| `capture.others`, `capture.folder.<id>`, `capture.since` | What the person of this device agreed to capture into a space with other people, and since when |
| Agents, their keys and their access | They are of one device. Another one starts with none |
| `embedding.model`, `markdown.folder`, `storage.warn_at`, options and cursors of recordings, photos, calendar and other sources | About one device: two that read the same source would add everything twice |
| Folders under an absolute path, and folders of agents and notes | The path means nothing elsewhere. `project` folders under `~` travel |
| The part of a canvas that is in view | It would move under the person |
| `sync/nodes` | The editing documents of one device; bodies travel as in the table |

### Capture in a space with other people

What arrives by sync never turns capture on. Once it is turned off, on any device of the person, each of
their devices asks again: only its person turns it on there, and then it takes what comes after that. When a space has other people, by bringing it or
because the first one is invited or comes in, capture is off on each device until its person turns
it on there, for the space and for each folder. A folder that is changed anywhere else so that it would
take more is asked for again. Connectors and other sources belong to one device, and are paused there
when the first person comes in.

### History

Each entry of the change log that wrote something that travels goes with it, with its author, its
session, its date and its versions, and is recorded as such on the other devices. Applying it is
not a change of theirs: it is not sent again. Changes have a number on each device; the name
every device knows one by is `<device>:<number there>`. In an update that device is one of the account that
signed it; a change that names another gets a name of its signer. The name of the person in a change is only what
its author says. A snapshot has no changes, but it does say who wrote each thing last, and nothing proves
that: ask the person whose account signed the snapshot. A new device that starts from a snapshot
(3.4) has the content but only the versions made after it.

## 2. Updates

An update is version byte `1` and a [postcard](https://postcard.jamesmunns.com) value:

- `devices`: the ids that the rest names by their index.
- `after`: `(device, seq)` its author had applied. It waits until they are here, and also while a
  text in it builds on edits that are not.
- `covers`: `(device, seq)` whose content it has whole, in snapshots. Ignored in an update. Nothing
  proves it, so an update it names that arrives after all is applied, not dropped.
- `groups`: a change of the log (its name, action, subject, author, date) with its operations:
  a value, a member of a set, or Loro changes of a body.

Updates of a device are numbered from 1 without holes. Applying one twice, or several in any order
their `after` allows, gives the same state. An update has 1 MiB and 250 things at most, unless one
text is larger.

A space is up to date only when, for every device, all the updates the carrier knows of (the highest
number of a file, or of what a snapshot covers) are applied. Anything else is told as waiting or
missing.

What one person writes in a body can be larger than an update. It goes as several Loro changes of the
same body, of 2 MiB at most, in an order in which each builds only on earlier ones. What cannot be cut,
such as a title or one property, goes whole; if the carrier does not take it, the note is named to the
person and is tried again.

An update that was refused is asked for again at once, and after an hour, 6 hours and a day, and then no more
until something new is refused or who is in the space changes.

## 3. Keys and bytes

`lp(x)` is the length of `x` as a big-endian u32, and `x`. All numbers are big-endian.

### 3.1 The person

32 random bytes, written as 24 words of BIP39. Two seeds come from them with HKDF-SHA256, no salt:
`knode-sign-key-v1` for Ed25519 and `knode-box-key-v1` for X25519. The id of the account is the
first 16 bytes of SHA-256 of the public signing key, in lower-case base32 without padding.

A person has one phrase for all their carriers, so the same id on each. Two servers that compare
their lists can tell that it is the same person. Whoever does not want that needs another phrase, on
another device or Knode home.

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
| 2 join | `sign key 32, box key 32, root 32, invitation id 32, proof 32` | Whoever accepts an invitation. It gives nothing by itself |
| 3 member | `lp(account), role u8, sign key 32, box key 32, last` | Owners and admins. Only owners make or change an admin |
| 4 remove | `lp(account), last` | Owners and admins, or whoever leaves. Also tells no to someone who only has a `join` |
| 5 epoch | `epoch u32, commit 32` | Owners and admins. The one before plus one |

- Roles are 1 reader, 2 editor, 3 admin, 4 owner. Only an owner makes, changes or removes an
  admin or an owner; an admin does the rest. The last owner stays. Nobody's keys change.
- `last` is `count u16`, and for each device `lp(device), seq u64`: the last update each device of that person
  has in the space, by the signatures of the updates and not by what the carrier says. Only an entry that
  ends someone's right to write has any. Later updates of theirs are refused, whatever position they carry,
  and so are the snapshots of whoever may not write any more. Up to 1000 devices, in order, each once.
- `commit` is SHA-256 of `"knode-key-commit-v1", lp(space), epoch u32, key`. A key that does not
  match it is not used. The log is checked and kept without its keys: one that is missing or wrong holds
  back only what is locked with it, and the device says which it is and who made it. What is written
  meanwhile waits on the device. Any change an owner or an admin makes then brings a new key too.
- An entry has 40,000 bytes at most, an account is the 26 characters of an account id, and a box key
  of small order, with which every secret would be the same, is refused.
- `root` is the hash of entry 1. It comes in the invitation, out of sight of the carrier.
- A device believes a log whose first entry its person signed, or that has a `join` its person
  signed. It keeps the log it last saw. One that is shorter gets its end back; one that differs,
  an entry that breaks a rule, or one of a newer kind, stops the space and says so.
- An update or a snapshot is taken if, where its author was in the log, they could write and its
  epoch was the one in use. A position past the end of the log means entries are being kept back:
  the update waits, and the device says so.
- An owner or an admin becomes an editor in one step of two entries: a reader, with `last`, and then an
  editor. A device that finds an entry that does it alone takes no purge they say is from before.
- Taking someone out adds `remove` and `epoch` in one step. If someone left by themselves, the next
  device of an owner or an admin adds the `epoch`.
- A `remove` of someone who waits, with only a `join`, tells them no. They had no key and wrote nothing, so
  `last` is empty and no `epoch` follows. They can `join` again with another invitation, and cannot
  sign a `remove` themselves.
- Whoever reads and does not write keeps a copy that refuses changes, for its person and its agents.
  What they wrote before and had not sent stays on their device.

Test vectors: `tests/vectors.txt` and `tests/log-vectors.txt`. The server checks the same rules with
code of its own, so both read one file, `tests/space-log-v1.json`: logs, and for each role and each
change whether it is good. Its source is `vectors/space-log-v1.json` in the repository of the server.
A rule changes there first, and the file is copied here.

### 3.4 Snapshots

The whole state as one update, made after every 500. `covers` says exactly, for each device, what it
contains, and merging it is the same as applying that. A device that is behind in any of them
applies it, also when nothing later of that device is left. A new device starts from the snapshots
there are and goes on from their cursor. Only what is inside the signed bytes is believed. An editor makes no
snapshot of a state with purges, which nobody would take from them: an owner or an admin does.

A server keeps every update, and what it loses comes back as updates (4.1). So there a device does not read a
snapshot of an editor at all, unless it is of the person's own account, also after the server was put back from a
backup. One could have something no update has, and be replaced by one without it: whatever a colleague wrote
on top would wait for ever everywhere else. A snapshot of an owner or an admin is believed.

In a shared folder updates go away under a snapshot, so one of an editor is read there. What it covers of a
device goes no further than the last update of it in the folder.

An update that waits does not stop snapshots. While there is one, or one that was refused, the cursor of a snapshot is
the last one up to which everything was applied, so whoever starts from it reads the rest and has the same waiting.
Once all of it has waited for two days it is the newest cursor: every honest update had what it builds on long before. Not while the
device lacks a key or cannot read some update of a newer version.

A carrier may keep only the newest one, so a device merges the snapshot there is before it makes
another: a new one never covers less. If the carrier does not take a snapshot, the updates go on and it
is tried again after an hour.

### 3.5 Invitations

A link is `https://<server>/i/<code>#<root>.<secret>`. What follows the `#` never goes to the server.

`code` is 20 random bytes, `secret` 32, both made by the device that invites. The server gets only the hash
of the code.

```text
invitation id = SHA-256(code)
proof         = HMAC-SHA256(secret, "knode-invite-proof-v1" | lp(account) | box key 32)
record key    = HKDF-SHA256(secret of the account, "knode-record-key-v1")
```

Whoever invites keeps a record: the secret, the role, when the invitation was made and ends, and the last
entry of the log then. Its device keeps it, and the server too, sealed with the record key and bound to
`"knode-invite-record-v1" | lp(space) | invitation id`, for the other devices of the same person.

The guest checks that entry 1 of the log has the hash `root` and adds a `join` with the invitation id and the
proof. A device lets the guest in by itself, with the role in the record, only if:

- it has a record of its own person for that invitation, and the proof is good for the secret in it;
- by its own clock, the invitation was made and is not over, and it does not know that it was cancelled;
- its person could make such an invitation then, and in every entry since;
- no other join, of any time, has a good proof for the same invitation.

In any other case a person decides, after comparing the code of the account: the first 16 letters of its id,
in groups of four. The names come from the server, so the code is also shown before making an admin and
passing the space on, and a device says when an account it knew has another name.

### 3.6 Links to one note

AES-256-GCM, because a browser has it: `iv 12 | ciphertext` of
`{ "v": 1, "nodes": [{ "title", "body" }] }`, with a key of its own that goes after the `#` of
`https://<server>/s/<id>#<key>`.

## 4. A shared folder as carrier

For the devices of one person. Every file is written whole under another name first; readers skip
names that start with a dot.

```text
spaces/<space id>/space.json            account, name, sealed key and entry 1, made once
spaces/<space id>/log/<n>               entry n, 20 digits, made once
spaces/<space id>/cut/<n>-<mark>        entry n of a branch that lost, taken out of the log
spaces/<space id>/keys/<epoch>-<ulid>   sealed keys of later epochs; the log says which is good
spaces/<space id>/updates/<device>/<seq>-<mark>   account, a line feed, epoch, signature and bytes
spaces/<space id>/snapshots/<device>    account, cursor and mark, each with a line feed, and bytes
spaces/<space id>/blobs/<ab>/<id>       files
```

`<seq>` has 20 digits and `<mark>` is the first 8 bytes of the SHA-256 of the file, in hexadecimal. A
file that does not match it has not arrived yet, and what follows it waits. So two copies of a
package never write the same file. What another program adds to a name, such as
`(conflicted copy)`, is ignored.

When one number has two different updates, every device applies all there are of that device, and
none of them is removed. Otherwise an update is removed 30 days after a snapshot that covers it was
written and read back, but the last one of each device always stays.

Something may empty the folder, damage it or put it back as it was. Each round a device looks for its own
updates: the names of all, and the content of those written since the last look, or of all once a day. A
damaged one is removed. The mark of a snapshot is of all the rest of its file: a damaged one of the device is
removed at once, and one of another device after a day, since it may still be arriving. When one it sent is neither there nor under a snapshot, it goes on as a new device
and sends its whole state again, and makes a snapshot. So does a device that has an update of any other id which is
neither there nor under a snapshot, without a new id.

Another program may fill the folder, and keep one of two entries of the log two devices of the person made
at once. An entry is of the branch that lost only when the one it follows is: one this device had there, or
gave up before, or one that follows those. Only in a log nobody else was ever in, such an entry is moved to
`cut`, never deleted. That program takes an entry out of where it keeps its copy only when it is in `cut` with
the same content; one that is missing for any other reason comes back, and one another device took out goes
to `cut` here too. An entry its person signed that follows one that is not known waits, and the device goes on with the log
before it. A device whose branch lost goes on under a new id, sends all it has, and then makes a snapshot that
covers the old id: nobody else may have the key of what it sent there. One of a kind the version does not know stops the space until Knode is updated. A device
gives back every entry of its own log, whatever is in `cut`.

That program leaves a file `.mirror` in the root: when its first line changes, every
file is offered again.

## 4.1 A server as carrier

Its protocol is `PROTOCOL.md` in the repository of the server. Each space of each device is a device
there, signed in by the key of the person. When the server was put back from a backup, which a new
`restored_at` or a last update older than the one sent shows, every device gives back the entries of
the log, the updates and the files that the server lost. It reads every update there is and compares. If the server lacks one
this device had applied, of any device, it goes on under a new id and sends its whole state as updates: a snapshot
would last only until somebody puts another in its place. From then on it does not say that it had the updates that were
lost, so nothing it writes waits for them. A reader sends nothing.
Before it compares, it applies what it had read and not applied yet, if the server does not have it any more: maybe
nobody else has it. What it still cannot apply it forgets, also a change it kept apart (see below) from an update the
server lost, since whoever wrote it says it again.

Nobody takes from an editor what other people wrote. So in a space of several people everyone writes what the server
lost of a text again under new Loro peers, before merging anything else. This is for the operations of a peer of someone
(3.1) that the server does not have, from the counter `k` on, and for those of any peer that build on some of those. The
**losses** of an operation are the pairs `peer, k` of every lost one it is or builds on. The operations of a peer in a
row that have the same losses become those of another peer, from 0 on, and whatever names them names the new ones. It is
the same peer with other last 12 bits: 1 plus the remainder of dividing by 4094 the first 2 bytes of
`SHA-256("knode-lost-v1" 0 node 0 clock 0 device 0 peer 0 losses)`, where the losses are in the order of their peers with
a 0 between numbers, all in decimal. If an earlier part of the same peer has that one, it is the next that is free, and 1
after 4094. `node`, `clock` and `device` name the document.

Loro orders what was written in one place at the same time by peer, so the new one has to be before and after the same
ones as the old one: later changes count positions from there. That peer is of nobody, so any member may bring it. And
two operations with one name are the same and build on the same, or a device would leave out one of them: that is why the
name has all the losses. So whoever comes back, in any order and however late, the text is there once. A reader does it
too, for themselves. A round that ends in the middle merges nothing until one has done this. A device that starts sync
again in a space it has texts of does it too: the server may have been put back while it was off.

Each device keeps the text as it was before it got those names. If the server is put back again and has all of it as
it was, from a newer backup, the names go away, unless something builds on them. A reader gives nothing back, so a
line only they had stays on their device alone.

The log comes back first, so the server may lack for a while the entry that ended what someone could write, and take
updates they sent after it. `POST …/log` with `again` gives such an entry back although its `last` lacks them, and nobody
applies them: they are **late**. An update that names a late one in its `after` is applied without its changes of texts,
and what it names does not hold it back. Any device that applied a late update before it had the entry gives back what
it has, as after a loss: what a late update wrote in a text, and what others wrote on it, is then under names of
nobody. For this, an update that names a late one does not count as having its texts either. No device starts from a
snapshot that covers a late update and whose author had not seen the entry.

When a device gets such an entry it checks again what it had read and not applied yet, also in the middle of a round.

A server that lost a space whole gets it from whoever made it. `POST /v1/spaces` with `again` lets everybody see that it
was lost, also who had sent nothing. A device that finds no space where it synced one does not make it with another log,
which would leave the others out, unless its person was the only one left in it and did not make it.

Keys come back from an owner or an admin, who looks at who lacks one after every `restored_at`. A device that stops
syncing keeps the log and its sealed keys, and goes on from them when the log of the server is the start of
that one: it may be the only one that has them.

A server can say at any time that it was put back: a device believes it once an hour at most, and all it
gets is the same content again. Sooner than that, a device neither merges nor sends anything of the space, and says that
it is not up to date, until the hour is over. Whoever made a space brings it
back when the server has nothing.

On a server, a change of a text that builds on operations that are not here, or that has some of another person its signer
may not bring, does not hold back its update. It is kept apart, with who signed it, and the rest is applied. It is tried
again when the document changes or who is in the space does, as from that signer, and forgotten after 30 days or when the note is erased for good. Meanwhile it
counts as an update that waits: a snapshot ends before it for two days, so a new device reads that update itself. In a space
of one person, and in a folder, where a snapshot takes the place of the updates, the whole update waits.

When someone is let in, an admin's device makes a snapshot: what was written before they were in the space may build on
operations under their mark, which only an owner or an admin can bring.

An owner can delete a space from a server for good. The server answers `space_deleted` to whoever was
in it, and refuses its id from then on. That is not a loss, so no device gives it back: each keeps its
copy and stops.

A copy of a space remembers the address of its server and does not sync through another. Moving a
space under the same id is left out on purpose. A device that is off would go on through the old
carrier with nothing to tell it, and one that comes to the new one later, without the state it had,
would bring back what was deleted meanwhile. A safe move needs an entry of the log, signed by an
owner, that says where the space went and is the last one every device takes from the old carrier.

## 4.2 A carrier of an app

It moves the same bytes. With its last page it says the last update it knows of each device, also of
one whose content has not downloaded. What has not come by then counts as missing, and the space is
not up to date.

## 5. What a carrier can still do

Keep anything back or lose it, from everyone or from one device; see sizes, times, device ids, who
is in the space, and when. A server also chooses the names it shows for people, and can hide from the
other devices of whoever made an invitation that it was cancelled, until it ends. It can keep a key back, so
that its maker seems to blame. With someone who was taken out it can give a new device another text for the
updates that person had made. It cannot read content, change it, put in a person without a link, choose a key
or a role, or keep the owners from taking someone out. `SECURITY.md` of the server has the whole list.

## 6. What can still go wrong

- Two unrelated copies of a note, both edited before sync, show the text edited last. The other one
  is in the history of its device only, and in Recently Deleted there if the note is erased elsewhere.
- A title changed on two devices at once keeps the last one.
- A note erased while the space does not sync says nothing to the others, and comes back when it does.
- A folder that brings the text of a node before the purge that ended it, in separate rounds, puts that node
  in Recently Deleted of a new device of its person.
- What others wrote in a node, and arrives after the purge or waits for an update that does not come, is not
  in the copies of the devices that did not have it.
- A device that was away applies the updates of a node before the purge that ends it, and so may put in Recently
  Deleted a node its person never saw.
- A computer cloned whole, disk and file numbers included, as with a copy of a virtual machine,
  writes as its twin until the carrier shows it. If their updates take more than 30 days to reach
  each other, so those of one are gone when those of the other come, or if one leaves sync before
  it knows, the devices may stay different and miss what one of the two sent. Each still has its
  own. A copied package, a backup put back and a computer set up from another are always told apart.
- A snapshot of an owner or an admin with a changed program can leave out content and say that it covers it. A
  new device then lacks it and does not know. They can also write under the Loro peer of someone else (1.3).
- A member can send updates that wait for something that never comes. They stop no other update and no
  snapshot, but the devices say that something is waiting.
- A member with a changed program can write two different texts under one of their own Loro peers, from two
  devices. Which one a device keeps depends on which came first, and what others write on top in that note may wait
  on some. The rest of what they write does not.
- A server put back from one backup and later from another loses the end of a text at two different places, so what was
  written between the two may be there twice. Once in 4094 the two have one name: then that note may differ between
  devices, and later changes of it may wait, until someone writes it again in a new note. `OPERATING.md` of the server says to choose the backup first.
- The names of what a server would lose can be worked out before. A member with a changed program can write under them
  first: what an author wrote then may not come back from anyone but an owner or an admin.
- A text that ended the program each of the three times it was merged is left out on that device. The round says so.
- If two devices add the same space at the same moment to a folder that lags, one of the two
  `space.json` stays and the other device stops with an error. Nothing is overwritten.

## Open questions

- The history inside a Loro document is never trimmed: it would need to know that every device,
  also one that has been away for a year, has seen it.
- What was purged stays, encrypted, in the updates, the snapshot and the files of the carrier, and whoever comes
  into a space gets every key of it. A server never drops them by itself. Knode never shows that text, but a
  changed client of someone who came in after the purge, or of anyone who has the key and the bytes, can read
  it for as long as the carrier has it. Hiding it from them takes a carrier that drops the updates a snapshot
  covers, or keys of before that newcomers do not get.
- A title changed on one device while another writes a new `[[old title]]` leaves that link
  unresolved.
- Whoever leaves by themselves says their own last numbers.
- A name or a file is not signed: with the help of the carrier, anyone with the key can make one. A file that
  is not the one a note names is not used, and is not replaced by itself.
