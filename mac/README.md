# Knode for Mac

Knode for Mac, in SwiftUI: keep several spaces and switch between them, browse a space's notes
newest first, read and edit a note in Markdown with a live preview, search, and see the history of a
note: who changed it, when, and what. A menu bar item shows Knode Service, and the app carries the
`knode` command inside.

## Spaces

The sidebar lists every space you created or opened, like libraries in Apple Music, until you
remove it from the list (which never touches its files). The list is kept in the app's settings;
the first time, it holds the default space, the recent spaces and the spaces in `~/Knode`.

- **New Space…** (Shift-Command-N) asks for a name and a folder, `~/Knode` by default, and can make
  the new space the default one.
- Command-1 to Command-9 switch to the first nine spaces; a click on a space opens it and slides its
  notes in. Up and Down move through the list without opening; Return opens.
- **Sources** at the bottom of the sidebar opens Connect your things (see [Sources](#sources)); the
  gear opens Settings.
- The **Space** menu and the context menu of a space rename it (its name in `manifest.json`; the
  package keeps its file name), choose its icon (one emoji, the `space.icon` setting of the space),
  make it the default space for agents and capture, show it in the Finder, or remove it from the
  list.
- The default space is `default_space` in `$KNODE_HOME/config.toml`, the one the `knode` command,
  the MCP server and capture use. The sidebar marks it with a sparkle, and **Space for Agents** in
  the menu bar menu switches it without restarting Knode Service.

## History

**Show History** (Command-Y) opens the history of the open note beside it: every version, newest
first, with the person or agent who made it (and the agent's session), when, and how many lines it
added and removed. Choosing a version compares it with the note as it is now, line by line or side
by side, and offers:

- **Restore This Version**: the whole note goes back to that version, written as a new version, so
  nothing is lost.
- **Undo This Change**: only what that change did is undone. When later changes touched the same
  note the core refuses, and the app says so and asks before undoing it anyway.

Unsaved edits are saved before a restore or an undo.

**Undo Last Change to Note** (Option-Command-Z, in the Edit menu) undoes the newest edit or restore
of the open note made by the person using the app, through the history, even one made before the
note was opened. **Redo Last Change to Note** (Shift-Option-Command-Z) undoes that undo, until the
person edits the note again. Changes made by agents are never picked; they are undone from the
history panel. When someone else changed the note after the picked change, the app asks first; the
person's own undone edits and undos in between do not count. Command-Z and Shift-Command-Z stay
the text's own undo and redo while typing.

## Deleting a note

**Delete…** in the context menu of a note in the list, Command-Delete or Edit > Delete while the list
has the keys, **Edit > Delete Note…** or the trash button above the open note asks first, then
deletes the note with its tags and links. Unsaved edits are saved before. The delete is a change in
the history of the space: **Edit > Undo Delete Note** undoes it and opens the note again, with its
links and properties, and `knode undo` or `knode restore` do the same from the terminal. Delete or
Forward Delete alone, while the list has the keys, asks too (Edit > Delete). In the note's text,
Command-Delete stays the text's own. The example space has no delete.

## Map: graph, canvases and links

**Show Graph** (Shift-Command-M, or the graph button in the toolbar) shows the space as a graph:
every note and the links between them, laid out by force. Kinds of note are told apart by glyph in
the brand inks; `mentions` links are faint and typed links dashed. Drag the background or scroll to
pan, pinch or scroll with Command to zoom, drag a note to move it and click one to open it. Pointing
at a note or a link shows how each link reads, such as *part of*. The bar above the graph filters by
kind, link kind, tag, person or agent and date, finds a note by title and centres it, and saves what
is shown as a **named graph view**: its filter, its viewport and where every note is, so it opens
the same way next time, on any machine.

**New Canvas** (Option-Command-N) makes a canvas: a node of kind `canvas` that opens as a board.
Drag notes from the list onto it or use **Add Notes**, then move, resize, collapse, group, link and
remove them, and zoom and pan around. A group moves the notes in it; a note dropped inside a group
joins it. Positions, sizes, groups and the viewport are saved at once and add no change to the
history; Edit > Undo undoes and redoes moves, adds and removals made on the board in this session.

**Show Links** (Shift-Command-L) shows the links of the open note beside it: links going out and
backlinks, each with the label it reads with from this note (*has part*, *mentioned in*). **Add
Link** links the note to another with a kind, or defines a new kind first: its label, the inverse
label read from the other note, whether it reads the same both ways, and what it means.

Knode Service has no methods yet for link kinds, labelled links, views, positions or canvases. The
app reads and writes them through the core in the app even while the service holds the space, as it
does for renaming; making and removing a link goes through the service when it runs, so its other
clients see it.

## Settings

Settings (Command-Comma, or the sliders at the bottom of the sidebar) has a sidebar of sections in
groups: **General**, **Appearance** and **Shortcuts**; your memory (**Spaces**, **Sources**, **Recordings**,
**Search**); your AIs (**Agents and access**, **Remote access**); devices and people (**Devices**, **Sharing**); and
**About Knode**. Up and Down move between them. Command-F searches every setting, also by words that are
not on screen (`SettingsSearch.entries`), and choosing one scrolls to its group and lights up its row. A
new setting goes in that list. Each source and agent shows with its logo drawn
the Knode way, the same as on knode.md (`KLogo`), an app with none with its first letter. **Connect…** at the top of Sources opens Connect your things in the
main window.

**Appearance** keeps its choices in the app's preferences (`Knode/Store/AppearanceSettings.swift`). The
palette **Knode** has the colours of knode.md, and **Ink and paper** those the app had before.
`PaletteTests` checks the contrast of every text in each palette, in light and in dark.

## How screens explain themselves

One line says what something does and a picture says how; the rest waits folded in `KMore`. The pieces are in
`Knode/DesignSystem/KGuides.swift`: `KFlow` (a drawing of tiles and arrows), `KChoiceCard` (one of a few ways
to go), `KStep` and `KStepsBar` (steps), `KPoints` (short things worth knowing), `KCopyBox`, `KStat` and
`KDropZone`. A setting has a tile with what it is about (`symbol:`), and a line of explanation only when its
title is not enough. What someone needs to know before they agree, such as what is deleted or who can read
something, is never folded.

## Command palette and shortcuts

**Search Everything…** (Command-K) finds notes in the open spaces, projects, other spaces and settings, and
runs commands; `>` lists only commands. `CommandPaletteModel` ranks what it finds and
`CommandPaletteHost` lists the commands there are: a new command goes there too.

Every command with keys is a case of `KShortcut`. The menus, the hints and tooltips, and Settings >
Shortcuts read the keys from `ShortcutStore`, which keeps only what the person changed and refuses keys
that something else has.

With no note open, `SpaceHome` shows the home of the space (Shift-Command-H).

## Devices, sync and people

Settings > Devices connects another device with a QR: **Connect a device** asks which spaces go, gets the
place where the devices meet ready (Knode Cloud on this Mac, inside the person's Tailscale network, or the
server sync uses already), shows the QR and, when a device asks, the number to compare. Spaces of the person
start on, except those their agents are kept out of; when the agents cannot be read, only the default one does.
After **Stop syncing on this Mac** the place still has the person's account, so connecting asks for the 24 words, or starts
again for who lost them, which empties the place if Knode runs it. `DevicesModel` holds the place and the list for the
whole app, and `ConnectDeviceModel` one sheet: closing it ends its QR. The first recovery phrase comes after
the device is in, and stays as a notice until it is kept. **This Mac joins another** takes the code of
another computer, and asks whose notes they are before anything changes here. **Connect a device** is also in Command-K.

**Your spaces** turns each space on through what is in use already: iCloud, which only moves while the app
is open, else a server or a folder, which Knode Service carries by itself. **Advanced** has the recovery phrase, iCloud, folders and
servers, and stopping everything, which also stops the place on this Mac. A build has iCloud only when it
is given a container: see [`apple/README.md`](../apple/README.md#a-build-with-icloud).

Settings > Sharing has the people of the spaces, the invitations and the links anyone can open.

A space on a server can be shared: **Sync and People…** in the menu of a space invites, lets in and
takes out people. An invitation opens from File > Open Invitation… or a `knode:` address, which is the
link with `knode:` before it. Its part after `#` is a secret and is never logged. In a shared space
capture is off until someone turns it on, and a reader's Knode hides what would change it.

`SyncEndToEndTests` runs all of it against real services and a real server, when told where they are.

## Sources

**Connect your things** shows every connector of this Mac as a big tile: the logo of its app, its
name, a line of what it brings and its state (**Connect**, **Connected**, **Needs access** or
**Coming soon**). It opens by itself once, after the first run's Get started, Connect your AIs
or New Space sheet closes and there is a space; and from the welcome screen, the sidebar's
**Sources** button, **Knode > Connect Your Things…** and **Connect…** in Settings > Sources. The
space things come into is chosen once at the top (the default space first). A click opens that
source's Connect sheet (access, sign-in, history, what it reads, Start); closing it comes back to
the tiles. **Your meetings**, above the tiles, gives the two ways to have them: **Record with Knode**,
which opens the recording window, or **Keep using Granola**, which connects it. The tiles come from `sources.list`, so connectors on other branches or in later versions
show up as they are added.

The tiles use `readiness`, which Knode Service reports in `sources.list` when a connector can tell
cheaply (see the [protocol](../core/crates/knode-service/PROTOCOL.md#sources)):

- **Full Disk Access.** The access step opens System Settings on Privacy & Security > Full Disk
  Access, shows a small picture of Knode's switch, and asks every second whether the service can
  read the source; once it can, the sheet goes on by itself. macOS gives the access to a process
  when it starts, so when the app can read a protected folder (`~/Library/Safari`, `Mail`,
  `Messages`) but the service still cannot, the app restarts Knode Service once
  (`knode service stop`, then `start`). Without `readiness` (an older service, or a connector
  that cannot check, such as WhatsApp) it trusts the app's own check.
- **Gmail.** When the build has a Google client, the tile signs in with Google in the browser.
  When it has none (`readiness` `unsupported`), the tile offers, in this order, **Use Apple Mail**
  (connect Apple Mail, or open Mail to add the Gmail account first when Mail has none) and **Use an
  app password**: the IMAP sheet filled in with `imap.gmail.com`, three steps and a button to
  Google's App passwords page.
- **Other connectors this build cannot use** (Slack, Telegram without their app ids) show
  **Coming soon** and cannot be clicked.

When the app of a source is not installed, its icon comes from a web app or an app named after the
service in `~/Applications`, its Chrome Apps folder or `/Applications` (a Safari web app
`com.apple.Safari.WebApp.*`, a Chrome app shim `com.google.Chrome.app.*`, or an app called Gmail,
Slack, Telegram, WhatsApp or Google Calendar), else a Knode icon.

## Agents and access

**Settings > Agents** lists the agents of this machine: their kind, when they were added and
whether their key is active (by fingerprint; keys stay in the Keychain). For each space it sets
**No Access**, **Read** or **Read and Write**, and **Revoke** stops every key of an agent and takes
away its access everywhere. **Agent Access** in the Space menu, and in a space's context menu,
does the same for one space. **Connect an Agent** runs `knode connect <agent>`, or first only shows
what it would do, and shows what the command printed.

All of it goes through Knode Service, as the person (`agents.list`, `grants.set`,
`agents.revoke`); when the service is not running, the screen offers to start it. Grants are not a
sandbox, and the screen says so.

The app talks to a space through the `SpaceStore` protocol (`Knode/Store/SpaceStore.swift`):

- `ServiceSpaceStore` talks to Knode Service over its Unix socket
  ([protocol](../core/crates/knode-service/PROTOCOL.md)), so the app and the agents write to the
  same space and the app shows their changes as they happen.
- `CoreSpaceStore` opens the space with the Rust core inside the app, for when the service is not
  running.
- `RoutingSpaceStore`, the one the app uses, picks between the two: the service when it runs, the
  core when it does not, and it moves open spaces between them when the service starts or stops.
- `PreviewSpaceStore` keeps example notes in memory, for SwiftUI previews, tests and the example
  space.

Every change the app makes is recorded as made by the macOS user.

History, the changes of a note, restore and undo go through the service when it runs, and through
the core when it does not. Knode Service has no methods yet to rename a space or change its
settings. For those, `RoutingSpaceStore` opens the space with the core in the app for the call, even
while the service holds it (SQLite allows both), and the app reloads what it shows.

## Meetings

**Record Meeting…** (Shift-Command-R) records the sound of the Mac (everyone on the call, through
a Core Audio process tap) and the microphone (you), as two AAC tracks; **Record In Person…** records
only the microphone, for people in a room (Option-Shift-Command-R). Both are in the **Record** menu,
in **Record** at the top right of the Knode window and in the menu bar menu; macOS hides the menu bar
item when the menu bar is full, so nothing depends on it. The first time, the app explains that some places
require every participant's consent; after that, each recording starts only by hand, for that
meeting, after choosing its space and project, with a notice to copy into the meeting chat. The
same sheet has **Write minutes**, the space setting `recordings.summaries` (on unless it says
`off`), written at once; the transcript is always kept. While it records, a red bar across the top of
the Knode window shows the time, where it goes, **Pause** and **Stop** (Command-Period), the Dock icon
carries a **REC** badge (**Paused** while paused), and the menu bar item shows a red dot and the time.
In the Record menu, Shift-Command-R becomes **Stop Recording**, and **Pause Recording** (Option-Command-P)
pauses and resumes.

Both tracks are resampled to 48 kHz mono before they are encoded (AAC, a constant 64 kbps: about
29 MB an hour), so a Bluetooth headset at 8 or 16 kHz or an interface at 96 or 192 kHz records like
the built-in microphone. When the microphone changes mid-meeting (AirPods connect, a USB microphone
is unplugged), the engine starts again with the new input and the same `Me` track goes on; the
window and the menu say so briefly. The system audio comes from a process tap read through a private
aggregate device that holds the tap alone, so a headset's microphone never ends up on the `Others`
track; only when such a device cannot be made is the default output added as its clock, and then
only the tap's own buffers (the last ones of the list) are read.

When it stops, the files are closed and moved, with a `manifest.json` (space, project, mode, start,
duration, tracks and the key that keeps a second save from storing it twice), to
`~/Library/Application Support/Knode/Unsaved Recordings/<id>` (under `$KNODE_HOME` when it is set).
Then they are stored in the chosen space with `recordings.create`, as a node of kind `meeting`
titled like `Meeting, 22 November 2026 10:30` (or `In-person meeting, …`), linked to its project,
and removed only once the stored recording lists every track. Saving cannot be cancelled. A
recording that could not be saved (a file larger than the 100 MB a space keeps in one attachment,
a space that cannot be written, a track the space did not keep) stays there: the menu bar lists it
as **Unsaved recording**, with **Save Again**, **Show in Finder** and **Delete** (which asks first,
in the row), and the app tries to save it again at launch and whenever Knode Service starts.

A track grows by 8 kB a second, so a recording warns from three hours on and stops by itself at
95 % of what a space keeps in one file (about 3 h 27 min); it is saved, and **Record Again** goes
on with the meeting, to the same space and project, while the first part is transcribed. Quitting
the app while a meeting records stops it, closes its files and waits up to 20 seconds for it to be
saved; what is not saved by then is saved at the next launch.

Transcribing and summarising are one pipeline, `RecordingsProcessor`, for every recording a space
says is still to do (`recordings.pending`): the meetings recorded here and recordings the app did
not make, such as voice memos a connector brings in with one `mixed` track. It looks for work at
launch, when Knode Service starts again, when the open spaces change and when a space announces a
change to a node, in the open spaces and the default space, one recording at a time. Each audio
file is read from the space (`attachment.path`) and transcribed on the Mac with `SpeechAnalyzer`
(sentences with their times; `Me` and `Others` from the two tracks of an online meeting, `Speaker`
for one microphone), then stored with `recordings.transcript`. The minutes are written by Apple's
on-device model (Foundation Models): an overview, the key points, every decision, action item and
open question, by map-reduce over the transcript so a long meeting fits the model, and stored with
`recordings.summary`. A transcription error marks the transcript `failed`; minutes the Mac cannot
write mark the summary `unavailable`, with why. The transcript is always kept. Nothing leaves the
Mac. Audio the speech analyzer cannot open as it is, such as a QuickTime `.qta` voice memo, is
decoded through `AVAssetReader` into a temporary file first. The minutes cut the transcript to
what the model counts as fitting (from macOS 26.4; before, at one character a token for Chinese,
Japanese or Korean and 2.5 for plain ASCII), and a chunk or a set of key points that still does
not fit, or whose answer is cut off, is halved and tried again. Because what is left to do is kept in the space, work interrupted by quitting the app goes on
at the next launch.

A recording or a photo made on another device comes by sync before its file, which stays on the
server until something needs it. The Mac asks for it (`sync.fetch`); while the other device has not
sent it, the work stays pending and it asks again every 30 seconds.

The recording is the person's; transcripts, minutes and failures are written by Knode itself:
`{ "kind": "system", "actor": "recordings", "source": "apple-speech" }` (or
`apple-foundation-models`). The menu bar shows the recording being worked on and, for a stage
that failed, **Retry** (`recordings.retry`). The failures come from the spaces
(`recordings.failed`), read with the pending ones, so they can be retried after a restart too.

**Moments.** A meeting note has a player, and the times of its transcript play the audio from there.
`[[Title#HH:MM:SS]]` opens the note at a moment; the player copies that link.

**Pause.** The menu bar pauses transcribing between and during recordings. A recording stopped half
way goes on where it was, with the models below. **Transcribe Again In** does one again in another language, which is
kept in memory only: after quitting midway, the language is listened for.

**Words.** Settings > Recordings keeps the names and terms of the person, up to 100, on this Mac.
Apple's `SpeechTranscriber` ignores contextual strings (measured on macOS 27.0), while
`DictationTranscriber` honours them but is worse otherwise. So `DeviceTranscriber` runs both when
there are words, and takes from the second only the words of the list (`Vocabulary`).

**What is downloaded.** Nothing by default: Apple's recogniser writes recordings. Word error rate on
300 clips in Spanish (100 each of FLEURS, MLS and VoxPopuli, on an M5, 31 December 2026), with the
code of the app:

| | Download | Word errors |
|---|---|---|
| Telegram's TinyASR | 34 MB | 8.1% |
| Apple's `SpeechTranscriber` | none | 6.8% |
| Whisper `large-v3-turbo-q5_0` | 575 MB | 5.3% |
| Cohere Transcribe 2 Nano, INT8 (FluidAudio) | 451 MB | 4.8% |

The models that tell voices apart (`SpeechModel.voices`, 21 MB) work with either recogniser, and the
first meeting offers them. The large ones are off until the person chooses them.

**The language.** With no language given, `detectLocale` writes 90 seconds of each track in each of the
person's languages, and in the one of the region of the Mac, and keeps the one that reads best. When
none reads like its own language it also tries those the text looks like. A language the person did not
list needs 1.5 times the words of one of theirs that reads well, or half those of one that does not:
Romanian recognition writes a few good words of a meeting in Spanish. macOS may bring its own model of a
language the first time it is tried.

**Whisper.** Once its models are here, `WhisperTranscriber` writes every recording. Settings >
Recordings has them (`SpeechModel.transcription`): `large-v3-turbo-q5_0` (574 MB) and Silero VAD. Every
file of both sets comes from a pinned revision, is refused unless its SHA-256 matches, and is kept in
`$KNODE_HOME/models`. It runs with whisper.cpp (MIT), the official XCFramework pinned by checksum in
`Packages/Whisper`, about 15 MB in the app (two architectures). The first build downloads it.

What made real meetings readable, in order of how much it mattered:

- The language is voted by several parts of every track. A quiet microphone used to decide it alone.
- Whisper only hears speech. Silero VAD finds it, `SpeechPieces` joins it into pieces of up to 28
  seconds, and each piece is written on its own, without the text before it. Given silence, or its own
  last words, Whisper invents sentences and skips others.
- What the microphone heard of the speakers is left out: `Echo` drops a sentence of the microphone that
  the other track says at the same time.
- The tracks share one clock (`RecordingTimeline`). A microphone that goes away while headphones connect
  leaves silence in its track, not a track that is some seconds short.

The words of each piece are kept in `SpeechDraft` until the transcript is done, so quitting halfway
loses nothing.

**Who speaks.** The microphone is `Me`. The voices of any other track are told apart by the offline
diarizer of FluidAudio (Apache 2.0, `Packages/Speakers`) as `Speaker 1`, `Speaker 2`, in the order they
talk (`Voices`); with one voice the track keeps its name. Short or similar voices may be joined.

The pieces are in `Knode/Recordings`, behind protocols (`MeetingRecording`, `Transcriber`,
`Summarizer`, `RecordingSink`), and the store calls in `RecordingStore`: through Knode Service when
it runs, through the core in the app when it does not.

To check transcription against the real model, run the manual test with a Spanish file:

```sh
say -v Mónica -o /tmp/x.aiff "Hemos decidido lanzar la versión el viernes catorce."
TEST_RUNNER_KNODE_MANUAL_AUDIO=/tmp/x.aiff xcodebuild -scheme Knode -destination 'platform=macOS' \
  test -only-testing:KnodeTests/RecordingsManualTests
```

`TEST_RUNNER_KNODE_MANUAL_WORDS` (a file that says names from the test), and
`TEST_RUNNER_KNODE_MANUAL_WHISPER` (the folder of the models) with `TEST_RUNNER_KNODE_MANUAL_BULGARIAN` (a file)
try the words and Whisper. `TEST_RUNNER_KNODE_SCREENS=<folder>` keeps the images the tests render.

## Calendar

The Calendar source brings the events of the calendars on this Mac into a space. EventKit is
only available to the app, so the app runs it while Knode Service lists it in Settings > Sources,
keeps its settings in the space and decides what is written (`PROTOCOL.md`, "Calendar").

- **Connect** asks for full calendar access (`NSCalendarsFullAccessUsageDescription`, and the
  hardened runtime's `com.apple.security.personal-information.calendars`), never before. Once
  allowed, the calendars of the Mac are reported to the service, so the sheet lists them to leave
  some out; an excluded calendar is never read. If access is denied, the step says to allow it in
  System Settings > Privacy & Security > Calendars, and the source shows **Needs your attention**.
- The calendar's card adds **Days back** and **Days ahead** (30 and 14 unless changed; with the
  history From today, never before the day it was connected) and **Attendees' addresses** (off:
  attendees are named only).
- `CalendarSyncer` looks every 30 seconds at the spaces the source is connected to
  (`sources.status`). It reads a space's calendars again when Knode Service asks (`next_run`,
  every 15 minutes, at once after **Run now** or a change of days), when a calendar of the Mac
  changed (`EKEventStoreChanged`) or when the calendars excluded changed, and hands the events to
  `calendar.sync` only when they differ from what it handed over last, or when the service asked.
- Recurring events are read one occurrence at a time, each found again by its external id and
  when it was planned to start.

**Record Meeting…** asks the chosen space for the event happening now (`calendar.current`): an
event with a call link comes first. The sheet offers **Link to <event>**, on by default: the
meeting takes the event's title and, once stored, is linked to it (`calendar.link`), and the event
becomes part of the chosen project when it has none. The event is kept with an unsaved recording.

The pieces are in `Knode/Calendar`: the event store behind a protocol (`CalendarEventStore`,
`EventKitCalendarStore`), the service calls (`CalendarClient`), the syncer and the access step of
the Connect sheet (`CalendarAccessSignIn`), and the views. Tests use a fake store and never ask
for access.

## Photos, recordings and videos

**File > Add Photos…** and **Add Recording or Video…**, or dropping files on the note list, add
photos (HEIC, JPEG, PNG), audio files and videos to the open space, in its selected project. Each
file becomes one node with the original attached unchanged, and the same file added again (by its
SHA-256, `photo.key` or `recording.key`) is found, not copied twice. `MediaImporter` does it:

- A photo is stored with `photos.create`, with the date, place (coordinates), camera and size its
  file says, read with ImageIO. `PhotosProcessor` then reads every photo a space says is still to
  read (`photos.pending`), on this Mac, with Vision: the text in it (`VNRecognizeTextRequest`,
  accurate, the language found by itself) and up to eight labels above 30% confidence
  (`VNClassifyImageRequest`), stored with `photos.reading` between `<!-- knode:photo-reading -->`
  markers, so search finds "the whiteboard photo". The place is never named: that needs the
  network, so photos keep only coordinates. The space setting `photos.location` (`off`, with
  `knode spaces photo-location <space> off`) keeps coordinates out. Readings are written as
  `{ "kind": "system", "actor": "photos", "source": "apple-vision" }`; a photo that cannot be
  read is `failed`, with **Retry** in the menu bar.
- An audio file or a video is a recording (`recordings.create`, kind `recording`, source `file`),
  titled after the file, from its creation date and for its length, with the file as its `mixed`
  track, so `RecordingsProcessor` transcribes it and writes minutes like a meeting. A video is
  always decoded through `AVAssetReader`, which reads its audio track.
- A file larger than the 100 MB a space keeps in one attachment is never changed. For audio or
  video, its audio is extracted on this Mac as mono AAC at 64 kbit/s (about 30 MB an hour) and
  attached instead, and the recording says the original stays where it was (`recording.original`);
  audio still over 100 MB, or a photo over 100 MB, is refused with why.
- Files that would take the space past its size limit (`storage.check`) are added only after
  **Add Anyway**.

`knode import <file>` (or `--from media <folder>`) adds the same nodes without the app; the app
reads and transcribes them once it opens the space.

### Photos library

The **Photos library** source (Settings > Sources, `photos-library`) brings in the photos and
videos of the albums the person picks, and only those: none until they pick one. PhotoKit is
reached only by the app, so the connector is app-driven (`PROTOCOL.md`, "Photos library"):
`PhotosLibrarySyncer` reads it and Knode Service writes.

- Connecting it asks for Photos access in the Connect sheet (`PhotosLibraryAccessSignIn`), never
  before; the albums step then lists the albums of the Mac to switch on (`picks`: switching one
  on is `sources.include`, off is `sources.exclude`). `NSPhotoLibraryUsageDescription` and the
  `com.apple.security.personal-information.photos-library` entitlement allow it.
- Albums are picked per Mac: Knode Service gives each Knode home a library id and names the
  albums `<library id>/<album id>`, so another Mac's picks are not this Mac's, and the source's
  options say "No albums picked on this Mac" when only other Macs picked some. Every node the
  library adds keeps that id (`photos_library.library`), and only this library's nodes are marked.
- A run, for each space: `photos_library.plan` (this Mac's picks), the assets of the albums picked,
  which the space has or does not want (`photos_library.known`: held, deleted by the person, or
  failed for good), then each new one exported with `PHAssetResourceManager`, written and hashed
  (SHA-256) as it comes, and handed to `photos_library.add` with its hash: a photo's original
  HEIC or JPEG unchanged; a video, or for a video over 100 MB only its audio as AAC (the video is
  deleted as soon as its audio is out). The export is deleted after the call. Assets that can
  never be added (audio still over 100 MB, no original) are reported with `photos_library.sync`
  and not exported again. `photos_library.sync` ends the run with every identifier still in the
  albums, so the assets that left them are marked (`photos_library.state`, never in the body),
  never deleted, and the library's change token; when an album picked is not found, nothing is
  marked.
- Nothing is duplicated: each node keeps the asset's `localIdentifier` and its library, a photo is
  found again by its file's hash and a video by its original's, so a rebuilt library adds nothing
  twice. A photo the person added themselves is never taken over. A node the person deletes is
  never brought back. Photos are then read by `PhotosProcessor` and videos transcribed by
  `RecordingsProcessor`, like any other.
- It runs every minute, at once when the library changes (`PHPhotoLibraryChangeObserver`), when
  the albums picked change or when the service asks (Run now). With the same change token as the
  last run and no request, nothing is read. Once a space was read in full since the app started,
  later runs read only what changed since the saved token (`fetchPersistentChanges(since:)`); an
  expired token reads everything again. Listing never reads an asset's resources. The scratch
  folder is emptied when the syncer starts.
- An original kept only in iCloud waits until the Mac has it, unless **Download from iCloud** is
  on for the space (`photos_library.configure`). History From today leaves out what was taken
  before the day it was connected. Once the space is past its size limit nothing new is added;
  the source says how many wait.

### Storage

Settings > Spaces shows **Storage** for the space chosen: its total size; by kind (notes, photos,
videos, audio, other files, and files of deleted nodes that a purge frees); who added how much;
the largest files with **Show** (opens the node) and **Remove** (after a confirmation; the node
keeps its text and the history can undo it); the size past which imports ask first and the
Photos library holds back (10 GB unless changed, or Never). Every size is computed by the core (`storage.summary`, `storage.check`,
`storage.configure`, or `KnodeSpace.storageSummary` and friends when the app holds the space);
`SpaceStorageModel` only shows them.

**Choose…** says what to keep of a file, or of everything a source has brought so far: the original,
a smaller copy (made by the app: `SpaceMedia`) or only the text. The original goes to a holding
state for 30 days, under **Can be put back**, where it can be restored or freed at once; until then it
still takes space. No copy is made of pictures that are animated, have several pages or have
transparent parts. A choice covers the files there now, not those a source adds later: that needs a
setting per source, which does not exist yet. Files outside the space are never touched. The core keeps and restores
(`storage.keep`, `storage.restore`, `storage.discarded`, `storage.free`).

## Menu bar and the knode command

The menu bar item shows whether Knode Service is running, the spaces it has open and how many
clients are connected, kept up to date over the socket. Its menu opens the app, starts or stops the
service (`knode service start` and `knode service stop`) and turns on running it at login
(`knode service install` and `knode service uninstall`). The icon is dimmed while the service is
stopped. The app keeps working without the service.

The socket is `$KNODE_HOME/service.sock`; the Knode home is `KNODE_HOME` when it is set, else
`~/Library/Application Support/Knode`.

The `knode` command is at `Knode.app/Contents/Helpers/knode`. On the first run, and from
**Knode > Install Command Line Tool…**, the app offers to link it as `/usr/local/bin/knode` (or
`/opt/homebrew/bin/knode` when only that folder is writable, else with an administrator's
password). When a `knode` is already installed, for example with Homebrew, the app uses that one
and says so. **Uninstall Command Line Tool…** removes only the link the app made.

On the first run Get started opens, on **Let your agent do it**, which starts with **Connect your
agents**; if Get started is not open when the command is installed on the first run (or found
already installed), the app shows the step on its own. It is also in **Knode > Connect Your
Agents…**, which is disabled while another sheet is open so it never replaces one. It lists what
`knode connect --list --json` reports: the agents on this Mac and the ones already connected,
Claude Code first, then Codex, then the others. **Connect** runs `knode connect <agent>` (with
`--space` only when the chosen space is not the space for agents) with the login shell's `PATH`
and agent settings variables (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`, `COPILOT_HOME`, `CLINE_DIR`,
`CLINE_MCP_SETTINGS_PATH`, `XDG_CONFIG_HOME`), read once from an interactive login shell, so the
agent's own command is found and the folder its sessions read is configured. Then it reads the
list again: the core says whether the agent is connected. Once it is, the app says to open a new
session of the agent, which sets the memory up. When the `knode` it would run is the one inside
the app and the app runs from its disk image, a translocated copy, Downloads or a temporary
folder, connecting is refused and the step offers to move Knode to Applications: agents' settings
would point at a copy that goes away. A `knode` too old for `--json` is told to update.

While there is no space, the step creates the first one, in the folder for spaces and as the space
for agents. Get started offers the vaults in Obsidian's own list, and Connect your things the memory
of Claude Code, both from `knode onboard found --json`.

**Settings > Spaces** and the Folders and Capture sheet, which follows creating a space, show each
project with its agents, from `knode folders check --json`: `ProjectChecksModel` runs the step the
core offers for a problem (`fix.args`) only after the person confirms it. Views run `knode` through
the `runKnode` environment value, which tests replace.

## Requirements

- macOS 26 or later
- Xcode 26 or later
- Rust, from [rustup.rs](https://rustup.rs). The build adds the `aarch64-apple-darwin` and
  `x86_64-apple-darwin` targets with `rustup` if they are missing.
- The brand kit, a git submodule of this repository:

  ```sh
  git submodule update --init
  ```

## Build and run

From this folder:

```sh
xcodebuild -scheme Knode -destination 'platform=macOS' build test
```

The tests run inside the app, with an empty Knode home and no spaces: never yours. To give them another home,
set `TEST_RUNNER_KNODE_HOME`.

or open `Knode.xcodeproj` in Xcode and run the `Knode` scheme. Local builds are signed ad hoc, so no
Apple developer team is needed.

### Check release packaging locally

Build a universal Release app with the workspace version (currently `0.0.0` before the first
release), then package it without installing or launching it:

```sh
xcodebuild -project Knode.xcodeproj -scheme Knode -configuration Release \
  -destination 'generic/platform=macOS' -derivedDataPath build/ReleaseData \
  MARKETING_VERSION=0.0.0 ARCHS='arm64 x86_64' ONLY_ACTIVE_ARCH=NO CODE_SIGN_IDENTITY=- build
scripts/package-app.sh build/ReleaseData/Build/Products/Release/Knode.app \
  0.0.0 /tmp/knode-package-check --allow-adhoc
```

The script checks both executable architectures, the app and embedded CLI versions, and the app
signature. It writes `Knode-<version>.dmg` and its checksum, with the app, an Applications link,
LICENSE and NOTICE inside. It refuses to overwrite an existing image. `--allow-adhoc` is for local
checks only: without it, packaging also requires Developer ID signing and a stapled notarisation
ticket. The release workflow signs, notarises and staples the final DMG, then computes its final
checksum. Never distribute the ad-hoc check as a signed release.

To open a space at launch, pass `-KnodeOpenSpace <path to the .knode package>` as a launch argument;
`-KnodeOpenExample YES` opens the example space instead.

## How the core is built

The `KnodeCore` target runs `scripts/build-xcframework.sh` before it compiles. The script:

1. builds `knode-ffi` (`core/crates/knode-ffi`) as a static library in release mode for Apple
   silicon and Intel, and joins the two with `lipo`;
2. generates the Swift bindings with UniFFI, using the `uniffi-bindgen` binary of `knode-ffi`, so
   the generator always matches the library;
3. packages `build/KnodeCore/KnodeCore.xcframework` (the library and the `KnodeCoreFFI` C module)
   and `build/KnodeCore/KnodeCore.swift`, which the `KnodeCore` target compiles.

`build/` is ignored: the framework and the bindings are made by the build and never committed.
Xcode reruns the script only when a file in `scripts/knode-core-inputs.xcfilelist` changes; the
script fails if a source file of `knode-ffi`, `knode-config`, `knode-format` or `knode-md` is missing from that
list. Cargo builds into `build/cargo`, apart from `core/target`. The script also runs on its own:

```sh
scripts/build-xcframework.sh
```

## How the knode command is built

The `KnodeCLI` target runs `scripts/build-knode-cli.sh`, which builds `knode-cli`
(`core/crates/knode-cli`) in release mode for Apple silicon and Intel and joins the two with
`lipo` into `build/KnodeCLI/knode`. The `Knode` target copies it to `Contents/Helpers` and signs it
with the identity of the app and the hardened runtime (`scripts/embed-knode-cli.sh`): ad hoc for
local builds. Like the core, it is
rebuilt only when a file in `scripts/knode-cli-inputs.xcfilelist` changes, and the script fails if a
source file of `knode-cli` or of a crate it uses is missing from that list.

## How knode-cloud is built

`knode-cloud`, where the devices meet when that is this Mac, is in another repository that is not public yet.
The `KnodeCloudProgram` target runs `scripts/build-knode-cloud.sh`, which builds it universal from `KNODE_CLOUD_DIR`,
or from `cloud` next to this repository, into `build/KnodeCloud`. The `Knode` target copies it to
`Contents/Helpers/knode-cloud` and signs it as it signs `knode` (`scripts/embed-knode-cloud.sh`). Without that source, as in CI, the
build warns and goes on, and Settings > Devices says that this version cannot do it. `KNODE_CLOUD_DIR=none` leaves it out
on purpose, and `KNODE_CLOUD_REQUIRED=1` makes its absence an error.

## Service clients in local builds

The Gmail, Telegram and Slack connectors sign in with Knode's own client ids, which cargo embeds
when it builds the core and the knode command. Both build scripts load them from the environment
or, for developer builds, from `core/.env.services`: copy `core/.env.services.example` there and
fill in what you have. The file is ignored by git and never committed. Without it the connectors
still build and ask for a client id at run time (`KNODE_GOOGLE_CLIENT_ID` and the others, read
when Knode Service starts, which also override the built-in ones). Xcode does not rerun the build
scripts when that file changes, so clean the build folder after editing it. Release builds take
the values from GitHub Actions secrets; see the handbook, chapter 7.

## Layout

| Path | What it holds |
|---|---|
| `Knode/Store` | `SpaceStore`, `MapStore` (links, views and canvases), the models, `CoreSpaceStore`, `RoutingSpaceStore`, `PreviewSpaceStore`, the list of spaces (`SpaceLibrary`), the recent spaces and the default space (`KnodeSettings`) |
| `Knode/Service` | The socket client, `ServiceSpaceStore`, the agents and grants (`AgentDirectory`), the menu bar status and the `knode` runner |
| `Knode/CommandLineTool` | Where the `knode` command is, and installing and uninstalling its link |
| `Knode/Models` | `AppModel` (spaces, list, search), `NoteEditorModel` (one open note) `NoteHistoryModel` (its history, and undoing the last change), `AgentsModel` (agents and their access), `GraphLayout` (the force-directed layout and its Barnes-Hut quadtree), `GraphModel`, `CanvasModel` and `NoteLinksModel` (the map) |
| `Knode/Markdown` | The block parser behind the preview and `[[links]]` |
| `Knode/Calendar` | The calendar source: EventKit behind a protocol, the syncer that hands events to Knode Service, calendar access, and the recorder's event suggestion |
| `Knode/Recordings` | Meeting recording (microphone and process tap), on-device transcription and minutes, the recording controller, its menus, window, Dock badge and the commands they share |
| `Knode/Media` | Adding photos, audio and video to a space (`MediaImporter`, audio extraction), reading photos with Vision (`PhotosProcessor`, `VisionPhotoReader`), the `photos.*` store calls (`PhotoStore`) and the menu items and drop target |
| `Knode/Remote` | Settings > Remote access: `RemoteAccessModel` over `remote.*` of Knode Service (a fake in tests), the code, the spaces and the connections |
| `Knode/Sync` | Devices, sync and people: `DevicesClient` over `devices.*` and `SyncClient` over `sync.*`, `team.*` and `share.*` of Knode Service (a fake in tests), `CloudSync` (iCloud, through `KnodeCloudMirror`), their models, Settings > Devices, Settings > Sharing and the sheets |
| `Knode/PhotosLibrary` | The Photos library source: `PhotoLibrary` over PhotoKit (a fake in tests), `PhotosLibrarySyncer`, its access step and its Knode Service client |
| `Knode/Storage` | The storage of a space: `SpaceStorage` (service, core and routing), `SpaceStorageModel` and its section in Settings > Spaces |
| `Knode/Views` | The window, the note editor, the graph, the canvas, the links panel, the history, the agents settings, the space sheets, the menu bar menu and the open panels |
| `KnodeTests` | Tests for the stores (against a fake Knode Service), the view models, the command installer and the Markdown preview |
| `scripts` | The build of the core, of the `knode` command and of the document icon |
| `project.yml` | The [XcodeGen](https://github.com/yonaskolb/XcodeGen) source of `Knode.xcodeproj` |

`Knode.xcodeproj` is generated: after adding or moving files, run `xcodegen` here and commit both.

## Text and languages

English is the source, and Spanish is complete. A literal in `Text` or `Button` is picked up on its
own; any other text for people is written `String(localized:)`. Text for logs and prompts for
agents stay in English.

- `Knode/Resources/Localizable.xcstrings` has the app's own text. After changing some, build and run
  `scripts/strings.sh <DerivedData>`: it adds the new keys and lists what has no Spanish yet.
- `Knode/Resources/Core.xcstrings` has what the core says, by its stable key (`CoreText.swift`). A
  key the app does not know shows the core's English.

`LocalizationTests` fails when a text has no Spanish or its placeholders differ. To look at the main
screens in Spanish:

```sh
TEST_RUNNER_KNODE_SCREENS=/tmp/shots xcodebuild test -project Knode.xcodeproj -scheme Knode \
  -testLanguage es -only-testing:KnodeTests/ScreensTests
```

## Brand

Colours, Knode Block and Knode Line come from the `KnodeBrand` Swift package in the brand kit; the
app icon and the `.knode` document icon come from `brand/07 App Icon`, and the menu bar icon from
`KnodeMenuBarIcon`. The app declares the
`md.knode.space` type for `.knode` packages.
