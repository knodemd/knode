# Changelog

Changes people notice in Knode: the app, the `knode` command, the MCP server and the `.knode`
format. Every version follows [semantic versioning](https://semver.org), and the format of this file
follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

No stable version is released yet. Everything below is on `main`, so the first one carries all of it. The
beta of the command, at the end of this page, already has what the command does.
It is grouped by the version of the [roadmap](https://knode.md/handbook/roadmap) each change
belongs to, newest first.

### v0.5 - Sync and iPhone (in progress)

#### Added

- **A conversation with Claude Code keeps all you say in it**: also your answers to its questions, with the options
  there were, what you send while it works, why you turned an action down, and the plans it showed you. Sessions
  already captured are read again once to add what they missed; one you edited stays as you left it.
- **`knode import <session file>` keeps a conversation as capture does**: with its secrets replaced, in its project,
  and once, however many times it comes in.
- **A memory with only an MCP server**: `knode mcp --standalone`, for people who want nothing else. The first call
  makes the space Memory and gives the agent access to it, and other agents started this way join it. It never
  gives access to a space you made yourself, and once you take access away from an agent, you decide who comes in.
  Search is by words until you run `knode index run`, and conversations are not captured.
- **Move a note to another project on the iPhone**, or out of all, from its menu, with Undo. Hold a project to rename
  or delete it: its notes stay.
- **An agent is told when it leaves two notes about the same thing**: a new note whose title is close to that of
  another names it, so the agent updates that one.
- **Search over several spaces puts first what is closest**, whatever its space. The best note of a small space about
  something else used to come as high as the best of a large one.
- **Hold the Knode icon on the iPhone** to start a note, a search or a voice note. A search that finds nothing offers to
  create the note.
- **See that the iPhone is recording, also when it is locked.** The Lock Screen and the Dynamic Island show for how
  long and in what state, with buttons to pause, go on, and stop and save without opening Knode. A control starts a
  voice note, and a notice says when a recording stopped by itself or its text is ready.
- **Connect a device with a QR**, in the core and the terminal: `knode devices connect` shows it, both devices
  show the same six digits, you say yes, and the spaces you chose come by themselves. No address, code or 24 words to
  type. The first time it runs Knode Cloud on this computer, only for your Tailscale network. `knode devices`
  lists them all, and `join`, `rename`, `remove` and `stop` do the rest. After you stop sync, connecting
  again asks for your 24 words, or starts again if you lost them.
- **T3 Code**: `knode connect t3` gives your memory to every agent you run in T3 Code, with one command and
  without closing it. They all use Knode as `t3`, also those that have their own Knode outside T3 Code.
- **Your agents get to the right place of a long conversation.** `read_excerpt` takes `find`: words, or the
  snippet of a search. It opens the note a little before them, and says how many other places match and where the
  next one is.
- **A new device has your notes much sooner.** It asked its server for everything twice, and nothing was
  compressed. With 880 notes over a slow line (4 Mbit/s) it takes 13 seconds instead of 54, for a sixth of the data.
  Update Knode on all your devices: an older one cannot read what a new one sends.
- **See your notes arrive on the iPhone, and lock it meanwhile.** A bar says how much of each space is here. Bringing
  your notes goes on with the device locked or another app in front, with its progress on the lock screen, and
  a download that is cut goes on where it was.
- **`knode setup`** says everything there is to set up, what is done, what is missing, how to go on and what
  only you can do. Your agent reads it too, and `knode setup guide` (or the `setup_guide` tool) now has a guide for
  each part: your notes, your mail, chats and meetings, your devices, Claude and ChatGPT elsewhere, and how to
  keep the memory in order. It also says when the conversations with your agents are not being kept, and how soon
  Claude Code deletes its own.
- **Connect a device from the Mac app**: Settings > Devices shows the QR, asks you to compare the number and
  lists your devices, to rename or remove. You choose which spaces go; those your agents cannot read start
  off, and so do all but your default one when Knode cannot tell. Your recovery phrase comes once the device is in. **Sharing** has its own section for people,
  invitations and links, and what was in Sync before is under Advanced.
- **Screens that show instead of telling**: Get started, sources, agents, spaces, recordings, search and
  remote access explain themselves with drawings, steps and cards to choose from, in a third of the words.
  The details are one click away. Folders can be dropped where they are asked for.
- **The logo of every app and AI**, drawn the Knode way, as on knode.md.
- **Search everything with Command-K**: one field in the Mac app finds notes in every open space,
  projects, spaces and settings, and runs any command. `>` lists only commands.
- **A home for each space**: with no note open, the Mac app shows what to do next, the notes to pick
  up again and the projects with the most notes. An empty space shows its first three steps.
- **Settings you can search**, in groups, with three new sections: **Appearance** (light or dark, two
  palettes, and the size, width and layout of notes), **Shortcuts** (every command's keys, and a click
  changes them) and **About Knode**.
- **Undo right after deleting a note**, from a message at the bottom of the window.
- **Mail and chats can go to a private space**: Connect your things says which agents read the space
  you chose, and takes you to one that no agent reads, made with one click when you have none.
- **What your agents save goes in its project**: `write_node` takes the project, and without it a new
  note goes in the project of the folder the agent works in. When a note ends in no project the agent
  is told, with the projects there are. A git worktree counts as the project of its checkout. `knode
  projects unfiled`, and agents with `projects`, list the notes in none, and setting Knode up now
  registers your project folders and checks that nothing is left out.
- **Much better transcripts, on the Mac and the iPhone, with little or nothing to download.** Apple's
  recognition on the device writes them. A download of about 21 MB, offered with the first meeting,
  tells the voices apart as Speaker 1, Speaker 2 and so on. For who records often, larger models (about
  575 MB) make fewer mistakes and know about 100 languages; nobody gets them without asking. What the
  microphone hears of the speakers is no longer written as yours, a call in Spanish is no longer written
  as English, also on a Mac that is only in English, and both sides stay in step when you put in your
  AirPods halfway. A transcription with the larger models that is cut short goes on where it was.
- **Your spaces on all your devices, through a folder you choose** (an external disk, a NAS, a folder
  another program syncs): `knode sync setup --folder <path>` gives you 24 recovery words, `knode sync
  add <space>` starts a space, and `knode sync join` and `knode sync get` bring it to another device.
  Knode Service keeps them the same, also after days offline: edits of the same note on two devices
  are both kept, and the history says who made each one, everywhere.
- **What carries your spaces can read nothing**: everything is encrypted and signed on your device,
  and a signed log says who is in a space and with which keys, so a carrier cannot add anyone or
  choose a key. Agents cannot set sync up, stop it or see the recovery phrase.
- **A copy is never taken for the original**: a space put back from a backup, a package copied to
  another computer, or a folder that is still downloading neither brings old text back nor loses new
  one. `knode sync status` says up to date only when everything the other devices made is here.
- **Recently Deleted on the Mac and in the command**: Space > Recently Deleted lists the notes you
  deleted, with their text, and brings one back or erases it for good. `knode deleted` lists them
  and `knode restore <note>` brings one back. When someone erases for good a note you had changed on
  this device, Knode tells you and your copy is there for 30 days.
- **Erase a note for good on the iPhone**, from Recently Deleted, after asking. On every device,
  nothing is erased if the note came back while the list was open.
- **Links come back when both notes were deleted**, whichever is brought back first.
- **A first run on the iPhone for people new to Knode**: start a space with the name you want, bring
  the one of your Mac, or open an invitation.
- **A link that shows a space, or one project, to anyone**: `knode share space`, Settings > Spaces on the
  Mac, or the sync of a space on the iPhone. It opens in a browser without an account and shows a copy of the
  titles and the text of that moment, never the attached files. Only notes, decisions, ideas and projects go
  in. The text of imported documents, web pages and books stays out, like projects imported from claude.ai
  (they have the text of their files), conversations, messages, events, people, photos and recordings, unless
  you include them; then Knode counts them and names the first documents. The link is made only of what you
  saw: if a word of it changed meanwhile, you look again. A note too long for a link is named, never cut. The
  key is only in the link. Anyone in a space, also a reader, can make such a link, and its owners do not see it: Knode
  says so where you share, invite and give a role.
- **Links do not outlive what you erase**: deleting a note says which links made on that device still show it
  and offers to end them. Erasing a note for good ends them, as soon as the server answers, also when you erase
  it on another device or after moving it to another space. A link counts as ended only when its server says
  so. With the server away, the list still shows the links made on that device. Before you stop sync or
  remove a server, Knode says how many links go on working, which that device can't end after, and
  offers to end them first (`--end-links`). Links made on other devices are not known when you delete, and those of other
  people never.
- **How much room your spaces take on their server**, and how much is left, in `knode spaces storage`, Settings
  > Spaces on the Mac and the sync of a space on the iPhone. `knode import` and adding files on the Mac ask first
  when they would not fit there.
- **Your spaces through a server**, Knode Cloud or your own: `knode sync setup --server <address>`.
  Changes arrive within seconds. If the server is put back from an old backup, your devices give it
  what it lost. `knode sync devices` lists your devices and `knode sync sign-out` ends one you lost.
- **Several carriers at once**: your own spaces through a folder and those of a team through its server, on the
  same device and with one recovery phrase. Each space goes through one, and a carrier that does not
  answer delays no other. An invitation to a server you do not use yet adds it.
- **Ways out**: `knode team refuse` says no to someone who waits, `knode sync delete-space` deletes a space from
  its server for everyone, and `knode sync delete-account` deletes your account there. Copies stay on the
  devices, and what was deleted says so and stops trying.
- **Nobody comes into a space with the name of another**: each account has a short code, and Knode asks you to
  compare it before you let someone in, make them an admin or pass the space on. An invitation lets in one
  person, with the role you chose, whatever the server says.
- **No single admin and no server can lock you out of a space**: a missing key holds back only what is locked
  with it, `knode sync status` says who made it, and `knode team new-key` puts a new one.
- **A text that is not one stops nobody**: what others send is checked before it is merged. Bytes made to end
  Knode, or to take its memory, are left out once and the rest goes on syncing. If Knode gives up on a text for
  another reason, it says so.
- **No editor can silence a colleague**: someone who can write in a space, with a changed program, cannot make
  what others write stop reaching the rest, write under their name, or make their devices send everything again. This
  also holds after a server is put back from a backup, when what only an editor still has reaches everyone.
- **A server put back from a backup repeats no text**: what it lost comes back once, whoever of the space has
  it, in whatever order they come back and however late.
- **Erasing a note for good also clears it from changes that were still waiting** on your devices.
- **A space with other people**: `knode team invite <space>` gives a link for one person, who opens it
  with `knode team accept`. Owners, admins, editors and readers; change what someone may do, take them
  out, leave, or pass the space on. Whoever is taken out gets nothing that comes next, which has a new
  key. A reader's copy cannot be changed by the person or their agents. The history says who made each
  change.
- **A link to one note**: `knode share note <note>` makes a link that shows it in a browser to whoever
  has it, with nothing to install. `knode share list` and `knode share stop` end it.
- **Nothing of yours goes to others by accident**: in a space with other people, conversations are
  captured only after each person says so on their own device, folder by folder. Inviting the first
  person stops capture and connectors there, and says it, until you turn them on again.
- **No work is lost when someone erases a note for good**: what they had not seen of your edits stays
  with you as a new note. With other people in a space, only its owner and admins can erase for good.
- Notes of any size sync, and one that a server does not take is named and does not stop the rest.
- Someone who can only read a space goes on getting what others write in the live Markdown folder.
- Agents go on writing during the first sync of a large space.
- Attached files come when they are asked for: `knode sync fetch`. Two files with one name are both
  kept.
- `sync.*` in the protocol of Knode Service, and `KnodeSync` in the library of the apps, with a
  carrier the app gives, such as iCloud.
- **Knode for iPhone and iPad**: read, search and write your spaces with a native app on the same
  core as the Mac. Notes read with their links, backlinks, photos, audio, video and PDFs; tasks are
  ticked with a tap; writing saves itself. Tags, projects, the history of every note and Recently
  Deleted, with Undo. A sidebar and keyboard shortcuts on iPad. In English and Spanish.
- **Save into Knode from any iPhone or iPad app** with Share: text, links, photos, audio, video and
  files, into the space and project you choose, with the app closed.
- **Record voice notes and meetings on the iPhone**, turned into text on the device. It asks you to
  tell everyone first, shows a red bar while it records, and goes on with the screen locked.
- **Nothing you write on the iPhone is lost**: when a note can't be saved, Knode says so, keeps the
  text and tries again. What reaches a note while you type in it, such as a transcript, stays too.
- **Knode on the Apple Watch**: record a voice note or a conversation from your wrist, for the project
  you choose. It goes to your iPhone by itself, which turns it into text, and stays on the watch until
  the iPhone has it. (#461)

#### Changed

- **You are asked to set Knode up once.** If you chose to start empty and said whether to keep your conversations with
  your agents, new sessions no longer offer the setup again. You can still bring your notes at any time.
- **The iPhone app opens where you left it**, on the same note. It shows that a file is being added and says which one
  could not be, and pulling a list waits for sync.
- **Writing on the iPhone has more room.** The title scrolls with the text, so a long one no longer takes half the
  screen, nor the whole of it with the iPhone on its side.
- **Take a file out of a note on the iPhone**: hold it and choose Remove. Undo puts it back.
- On the iPhone, a search says when it is still looking and when it failed, a deleted note reads as it looked, a note
  says who changed it in a sentence, and the largest text sizes no longer cut words or cover them.
- **The Mac and iPhone apps have the colours of knode.md**: violet, in light and in dark. On the Mac,
  Settings > Appearance > Palette goes back to ink and paper.
- The text of a note reads in full ink in the preview, not in grey, and the sidebar names what were
  icons alone: Home, Graph and Sources. *Connect your agents* is now *Connect your AIs*.
- **An accent is the same however it was typed.** A link to `Café` finds the note although one of the two came from a
  file system that writes `é` as two characters. Links that were waiting for that find their note when the space is
  opened, which moves it to schema version 7. Older versions of Knode cannot open it after that.
- The database of another space is refused before anything in it changes.
- A link to an attachment works inside a table (`[[beds.png\|the beds]]`), and `[[ ]]` is not a link.
- Spaces move to schema version 6 when they are opened. Older versions of Knode cannot open them
  after that. Several programs can do it at the same moment: one moves the space and the rest wait.

#### Fixed

- **Renaming a note no longer breaks links to another whose title starts the same and has a `#`**: renaming `Issue`
  leaves `[[Issue #4]]` as it is when there is a note `Issue #4`. `[[Issue#Plan]]` still follows.
- **An agent that renames a note and rewrites another that links to it no longer mixes both texts.** The link ended
  up pointing at a title that did not exist. Now the agent's words stay as written, and the link follows the new title.
- **What you record on the iPhone gets its text on the Mac too.** The note comes by sync before its audio, and the
  Mac marked it as failed at once and never brought the audio. Now it brings the audio, or waits until the iPhone
  has sent it. The same goes for photos. For one that failed before, choose Retry in the menu bar.

### v0.4 - Capture life (in progress)

#### Fixed

- An event of your calendar, a recording or a photo with `[`, `]` or `|` in its name no longer stops the rest from
  coming in: the name keeps them as `(`, `)` and `/`.
- **Several programs can write to a space at once**: a write no longer fails at times with "database
  is locked" when another program writes at the same moment, and a space made by an older version can
  be opened by several programs at once. When two of them write over the same note, what each wrote
  stays.
- **Gemini exports in other languages**: a Google Takeout in Spanish or another language is found,
  and its dates are read. The words Google puts before each prompt stay in it when Knode does not
  know them, so that nothing you wrote is taken for one of them.
- `knode mcp --space` takes the name of a space, as its help says, and not only a path. A folder
  with the name of a space no longer hides it from `--space`.
- `knode history` names the graph views it lists instead of calling them deleted.
- Knode Service no longer stops answering when a project folder changes while a new conversation is
  being captured.
- **`KNODE_HOME` keeps everything apart**: with it set, spaces are created in and listed from
  `$KNODE_HOME/spaces`, not `~/Knode`. `KNODE_SPACES_DIR` names another folder. Both are kept by
  `knode service install`, so the service started at login uses them too.
- **Taking an agent's access to a space away counts also while its disk is not connected**: it stays
  taken away when the disk is back.
- **An agent forgets a space that is gone**: `knode agents list` and the app say it is missing, and
  `knode agents grant <agent> <space> none`, or Forget in the app, removes it. A space created where
  another was, while Knode Service runs, no longer answers with the old one and its access.
- **Calendar events you delete, or that leave with their project, do not come back** on the next
  sync.
- **The Full Disk Access message for Apple Notes and Bear names the right program** when Knode
  Service ran the import: Knode.app when the program is inside it, for Apple Mail too.
- **Knode says which program needs Full Disk Access** for Apple Mail, Messages, WhatsApp and Voice Memos: macOS
  looks at the one that started Knode Service, which may be your terminal or an app with agents. When
  Knode already has the access, Settings > Sources restarts the service with it.
- **A Slack export is imported one conversation at a time**, so memory does not grow with it.
- **Moving a project no longer tells the space it goes to the titles of the notes that stay.** A
  move, or its undo, that a crash stopped half way is finished by running it again, and undoing a
  move never picks one made to another space.
- **`undo` over MCP says which space**: `history` names the space of its changes, and an agent that
  reads several spaces passes it back, because each space numbers its own changes.
- **An agent follows a project folder that moves to another space during a session**, and saves
  nothing when Knode cannot tell which space its folder belongs to.
- **Connecting an agent again keeps the space it is fixed to.** `knode connect <agent> --space
  <default space>` removes it.
- **A link to a title that a project and other notes share goes to the project**, not to the oldest
  note. `write_node` also tells the agent when a title it linked has several nodes, which one the
  link went to, and how to name another by its id.
- **A new space says that capture waits until it is set up**, in the app and in `knode service
  status`, instead of showing capture as on.

#### Added

- **The meetings of Granola**: connect it with an API key (Granola Business or Enterprise) and each
  meeting comes in with its summary and transcript, like one Knode records, also those recorded on an
  iPhone or an Apple Watch. A Granola folder named like a project files its meetings there.
  Connect your things, which opens after the first run, gives both ways side by side: record your
  meetings with Knode, or keep using Granola. (#460)
- **Use Knode from claude.ai, Claude on your phone and ChatGPT**: `knode remote setup`, or
  **Settings > Remote access** in the Mac app, gives your Knode an address on the internet with
  Tailscale Funnel or a proxy of yours. It is off until you turn it on, and the connection is
  encrypted up to your computer, with no server of Knode in the middle. You approve each agent by
  typing the code its page shows, choose its spaces and whether it may write, and revoke it at any
  time. Its name in Knode starts with `remote-`, so it is never taken for an agent of your computer.
  The public address exists only while Knode is running. It works while your computer is on.
- **Go to the moment in the audio**: a click on a time in a transcript plays the recording from
  there, and a link such as `[[Title#00:12:30]]` opens the note at that moment. (#229)
- **Pause, retry and choose the language of a transcription**, and give Knode the names and terms
  it should know in Settings > Recordings. (#229)
- **Choose what a space keeps of its media**: the original, a smaller copy or only the text, for one
  file or for everything from a source. What goes can be restored for 30 days, also
  after its project moves to another space. Pictures that are animated, have several pages or have
  transparent parts keep their original. (#241)
- **`knode spaces storage`** lists the sizes of a space and its largest files, and `knode import`
  asks before an import that would take the space past its size limit (`--yes` skips it). (#241)
- **Bring several unrelated folders into one space**, in the app or by repeating `--source` in
  `knode onboard`. The review says which spaces already have each folder. (#219)
- **See what a project folder overlaps before adding it**, in the app and with `knode folders
  overlaps --adding <path>` (`--no-capture` for one whose conversations are not captured). (#187)
- **Read the text Knode adds to an agent's file before installing it**, for Codex or Claude Code, in
  the app and with `knode instructions --json`; after connecting Codex in Get started the app checks
  that it reaches the new space. (#189)
- **A project lists the conversations held in its folder**: each captured conversation is part of
  the project of the nearest project folder, those captured before included. One you take out of a
  project stays out.
- **Warnings about overlapping folders name the project of each folder.**
- **Move a project to another space from the Mac app**: right-click it and choose **Move to space…**
  to see what goes with it, what stays and which links are lost before moving it. **Undo** is in the
  same sheet and, later, in the project's history. **Change parent…** puts a project inside another
  and **Change project…** does it for a note.
- **The Mac app asks and warns in its own windows** instead of the system's alerts.
- **Add photos, videos and audio from other apps**: choose Knode in the Share menu of Finder,
  Photos and others, use **Open With > Knode**, or drop files on Knode's Dock icon. Knode asks which
  space they go into.
- **Cursor CLI chats are captured**: what you talk about with `cursor-agent` in the terminal
  becomes one conversation per chat, with its title, project, model and date, read from
  `~/.cursor/chats` (or `KNODE_CURSOR_CLI_ROOT`). They are apart from the Cursor editor's
  conversations, so nothing is captured twice. Thinking and tool results are left out.
- **Sources**: one list of everything that brings things into a space, the importers you run once
  and the connectors that keep bringing in what is new. A connector is off until you connect it
  to a space, choosing to bring in what happens from today on (the default) or everything it
  has; you can pause it, exclude chats, channels or folders it will never read again, or
  disconnect it, and what it brought in stays. Knode Service runs the connected ones when their
  files change or every few minutes, picks up where it stopped after a restart without writing
  anything twice, waits longer after each error, and stops and says so when another app's
  database changed instead of writing wrong data. `knode sources` lists the sources of a space
  with when each last ran, how much it brought in and its last error, and connects, pauses,
  resumes, excludes, includes and disconnects them. Secrets connectors need stay in the system
  keychain. `sources = false` in `config.toml`, or `capture = false`, stops every connector.
- **Settings > Sources** in the Mac app: every source of a space, with what it reads, the
  permission it needs, whether it is on, when it last ran, how many items it brought in and its
  last error, and a clear **Needs an update** when another app's database changed. **Connect**
  goes step by step: Full Disk Access with a button to its pane of System Settings, the
  sign-in (Telegram's phone number, code and password; Gmail and Slack in the browser, waiting
  until it comes back; an IMAP address, server and app password), the history (**From today**
  or **Everything**) and every chat, channel or folder with a switch to leave it out: it is
  connected paused and reads nothing until you start it. A switch pauses and resumes it, **Run
  now** runs it at once, **Sign out** ends its session, and **Disconnect** asks first and keeps
  what it brought in.
- **Apple Mail connector**: new mail of every account you added to Apple Mail on your Mac
  (Gmail, iCloud, Outlook, Exchange, any IMAP account, and the mailboxes On My Mac) comes into
  your space within a minute, through the same mail import, so threads, people and your edits
  are kept, and mail you imported before from an Apple Mail export or a Gmail Takeout file is
  not added twice. Every mailbox comes in, new ones too, except spam, trash and the mailboxes you
  exclude. It reads Mail's files without changing them, needs Full Disk Access and says how to
  give it, and stops with a clear message if a new version of Mail changes its index.
  `knode sources connect apple-mail` turns it on.
- **Messages (iMessage) connector**, on macOS: `knode sources connect imessage` brings every
  iMessage and SMS conversation of the Mac into one `chat` node each, the same shape as the chat
  imports, messages grouped by day with their sender and time, and the photos and files sent
  attached when the Mac has them. It reads a copy of the Messages database, never the database
  itself, and needs Full Disk Access, which it asks for by name when it is missing. Text that
  newer versions of Messages keep only in their archived form is read too; reactions are left
  out, edited messages are marked edited and unsent ones unsent; a message edited or unsent
  after it was brought in keeps the text it had then. If Messages numbers its messages again (a
  rebuilt database, or one moved to a new Mac), the connector notices and brings in only what
  each conversation is missing. People show as their phone number or email address.
- **WhatsApp connector**, on macOS: `knode sources connect whatsapp` brings the chats WhatsApp for
  Mac keeps into the same `chat` nodes a chat export makes, so an export and the connector never
  write a message twice, with the photos, voice notes and files sent attached when the Mac has
  them. It reads a copy of WhatsApp's database, never the database itself, and needs Full Disk
  Access, which it asks for by name when it is missing. Every chat comes in, except those you
  exclude, which are never read. Only what your phone synced to the Mac is there, and disappearing
  messages are gone. If a new version of WhatsApp changes its database, the connector writes
  nothing and says it needs an update.
- **Voice Memos connector**, on macOS: `knode sources connect voice-memos` brings every memo of
  Voice Memos on the Mac, and those of your iPhone synced through iCloud, into one `voice-memo`
  recording each, with its title (or its date when it has none), when it was recorded and for
  how long, and its audio attached, ready for the app to transcribe and summarise on the device.
  It reads a copy of the Voice Memos database and needs Full Disk Access, which it asks for by
  name when it is missing. Memos in Recently Deleted are left out and come in if restored, a memo
  whose audio is still in iCloud comes in once the Mac downloads it, a memo still being recorded
  or written comes in once its file stops changing, folders of Voice Memos can be excluded, and a
  memo read twice is stored once.
- **Telegram connector**: brings your Telegram chats in as they arrive, through Telegram's
  official API, as Knode's own client. `knode sources connect telegram` signs in once with your
  phone number, the code Telegram sends and your password if you set one; the session stays in
  the system keychain, and `knode sources sign-out telegram` (or disconnecting it from the last
  space) ends it. While Knode Service runs new messages come in as they happen, and after a
  restart it catches up from the last message it brought in of each chat. Messages land in the
  same `chat` nodes a Telegram Desktop export makes, so an export and the connector never write a
  message twice. Photos and files up to 20 MB are attached; `knode sources media telegram <MB>`
  (or `sources.media`) sets another limit for a space, `0` for none, and the ones left out are
  named in the text as *not downloaded*, saying why. Secret chats are not read. It needs a build
  of Knode with its Telegram app id.
- **New mail over IMAP comes in at once**: Knode Service keeps a connection open to the inbox and
  the server says when mail arrives, instead of only looking every minute. Other mailboxes, and
  servers without `IDLE`, are still looked at every minute.
- **Gmail and mail over IMAP, live**: two connectors bring new mail into a space as it arrives,
  as threads with their people, like a mail import. **Gmail** signs in with Google in your
  browser and only asks to read mail; mail goes from Google straight to your machine. **Mail
  (IMAP)** reads any account with an app password (Gmail, iCloud, Fastmail, Yahoo, Outlook or
  your own server), over TLS only. Every label or mailbox comes in, new ones too, except spam,
  trash and the ones you exclude. A message already in the space from a Google Takeout export,
  Apple Mail or the other connector is never added twice. `knode sources sign-in gmail` or
  `knode sources sign-in imap` signs in from the terminal, and disconnecting signs out and
  removes the secrets from the keychain.
- **Slack connector**: brings in the channels, private channels, group messages and direct
  messages you are in on Slack, with their threads and people, into the same nodes a Slack export
  makes, so an export and the connector never write a message twice. `knode sources sign-in
  slack` signs in once in the browser (OAuth with PKCE: Knode asks only to read, and keeps no
  client secret); the sign-in stays in the system keychain, and signing out or disconnecting
  the last space revokes it and removes it. The browser comes back to Knode by itself, to the app or, without it, to
  the command, in any workspace. Every conversation comes in except the channels you exclude. It reads within
  Slack's rate limits, spreading what does not fit over the next runs.
- **Delete a note**: from its context menu in the Mac app's list, Command-Delete in the list, Edit >
  Delete Note or the trash button above the note, after a confirmation; Edit > Undo Delete Note
  brings it back. `knode delete <node>` does the same from the terminal (it asks first unless
  `--yes`), and the MCP tool `delete_node` lets an agent that may write delete a node when you ask.
  A delete is a change in the history, so `knode undo` or `knode restore` brings the note back
  as it was, with its tags, properties (frontmatter, its Markdown path, a project's folder),
  attachments and links.

#### Fixed

- Undoing a delete, or restoring a deleted note, brings its properties back too: the change that
  deletes a node keeps them in its `detail`. Before, a note came back without its frontmatter,
  its Markdown path (so path links to it stayed broken and importing the folder again made a
  duplicate), a project without its folder, and a conversation without its agent and session.

### v0.3 - Map and import (in progress)

#### Added

- **From nothing to a working space in Get started**: on the Mac, Connect your agents creates your
  first space, Get started offers the vaults Obsidian has on your Mac, and Connect your things can
  import the memory of Claude Code. In the terminal, `knode connect --detected` connects every
  agent found on the machine in one step, and `knode onboard found` lists the notes you can bring in.
- **Each project with its agents**: Settings > Spaces shows, for every project folder, where its
  conversations go, what each connected agent may do there and where it saves, with a button for the
  step that solves what is wrong. It says first which access it gives, if any, and nothing changes
  until you confirm it. It also adds, updates and
  removes Knode's instructions in the project. `knode folders check` prints the same.
- **Connect your agents** in the Mac app: once the `knode` command is installed on the first run,
  in Get started and from **Knode > Connect Your Agents…**, the app lists the agents on your Mac,
  Claude Code first, with a Connect button each and **Connect all detected**. After connecting it
  says to open a new session of the agent, which sets your memory up. `knode connect --list
  --json` prints the same list, with whether each agent is already connected.
- **Let your agent bring your notes in**: Get started offers a prompt to paste into Claude Code, Codex or
  any agent that runs commands. The agent follows the guide Knode ships (`knode onboard guide`),
  asks you only what needs your judgment, imports a copy, connects itself and moves your
  instruction files to Knode. `knode onboard prompt` prints the prompt.
- **Your agent offers to set Knode up**: when the space an agent connects to is not set up yet
  (no import, no project and almost no notes of yours), the MCP server asks an agent that runs
  commands (Claude Code, Codex) to offer to set Knode up for you in that space, with the new
  `setup_guide` tool, which returns the same guide. Other agents, such as Claude Desktop, are
  asked to point you to Get started in the Knode app. Knode Service answers `space.set_up`.
- **Set up the space your agent is already connected to**: `knode onboard apply --into <space>`
  brings a reviewed plan into an existing space that is not set up yet, such as the new default
  space the app connected your agent to, with the same checks, project nodes and receipt as a new
  space, and keeps the conversations it already captured. No reconnection or new agent session is
  needed. A space that is already set up is refused. Knode Service answers
  `onboarding.apply_into`.
- **Map**: typed links with their own labels (`part of` and `has part`, `answers`, `contradicts`,
  or kinds you define), backlinks grouped by label, and in the Mac app a graph of the space with
  filters and saved views, and canvases where notes are placed, grouped and linked by hand.
  `knode links`, `knode link --kind` and `knode kinds` do the same from the command line, and the
  MCP tools `link_kinds` and `read_canvas` let agents use them.
- **Search by meaning**: a small multilingual model, downloaded once and checked, runs on your own
  machine; Knode Service indexes every space in the background and pauses on battery.
  `knode search` ranks by words and meaning together, with `--words` or `--meaning` for one of
  them, and `knode index` shows how far a space is indexed. The MCP `search` tool takes the same
  modes and says when it fell back to words and why. In the Mac app, the search field chooses
  words and meaning, words or meaning, and each result shows how it was found; Settings > Search
  and the menu bar show the model, how many notes are indexed and Index Now. It works on Linux
  too, arm64 included. `embeddings = "off"` in `config.toml`, or the switch in the app, turns it
  off.
- **Editing together**: you and your agents can edit the same note at once. Edits are merged
  instead of one overwriting the other, an agent's edit appears live in the open editor, and the
  history keeps who wrote what.
- **Attachments**: images, PDFs and other files kept inside the space. In the Mac app, drop or
  paste them into a note, open them from an Attachments inspector, and see images and PDFs in the
  preview. `knode attach` and `knode attachments` from the command line, and `attach_file` and
  `read_attachment` for agents. Markdown export writes them next to each note and import brings
  them back.
- **`knode import` for everything you bring in**: besides Markdown and agent sessions, it reads
  Claude and ChatGPT data exports (the `.zip` or its folder, one node per conversation, Claude
  projects as notes), PDFs, saved web pages and `http(s)` URLs (fetched only when you give one),
  Kindle clippings and notebooks, Readwise CSV and Markdown exports, and the notes of Apple Notes
  (its database, with Full Disk Access, or an export), Bear (backups, TextBundles or its
  database), Notion (the zipped export) and Evernote (`.enex`). Knode tells which from the path,
  `--from <kind>` says it, and `--json` prints the report. Importing again updates the same nodes
  instead of copying them. Gemini exports from Google Takeout are read too, but have not been
  checked against a real export yet; Perplexity has no export of all threads, so it is not
  supported; Readwise is read from its exports, not its API. The Mac app has no import screen
  yet.
- **Mail import**: `knode import --from mbox` reads Gmail through a Google Takeout `.mbox` (or any
  other `mbox` file), and `knode import --from apple-mail` reads the Apple Mail store on the Mac,
  which needs Full Disk Access (Knode says how to allow it when it is missing). Each thread
  becomes one node with its messages in order, sender, recipients and date, the text part
  preferred and HTML turned into Markdown; the people in a thread become person nodes, one per
  address, linked from it. Mailing lists and bulk mail add no new people, nor do the recipients
  of a message to more than 20 addresses or the Bcc of mail you received; such a thread still
  links to those who are people already or whom you wrote to. `--label`/`--mailbox` and
  `--since`/`--until` import only some folders and dates, spam and trash are left out, and
  `--attachments` attaches the files (off by default). Importing again, or another date range, adds only the new messages, and never
  overwrites what you changed or added to a thread in Knode. Knode never signs
  in to a mail account: it reads only the files you point it at. Knode Service does the same with
  `import.run`.
- **Chat exports in `knode import`**: WhatsApp chat exports (the `.zip`, its folder or the
  chat's `.txt`, from iOS or Android, in the date formats WhatsApp writes in each language)
  become one `chat` node per
  chat, with the messages grouped by day, the sender and time of each, and the photos, voice
  notes and documents of the export attached. Media the export left out or does not have are
  marked in the text. Importing the same chat again, or a newer export of it, adds only the new
  messages. When a chat's dates could be day or month first, the summary says how they were
  read, and later imports of the chat read them the same way. Telegram Desktop exports in JSON
  (one chat, or the whole account with every chat in it) are read the same way, with bold,
  italic, code, links and quotes kept as Markdown and replies naming the message they answer.
  Slack workspace exports become one node per channel and direct message, each thread its own
  node linked to its channel, and the members who wrote or were mentioned `person` nodes that
  mentions link to; files are kept as links, or attached when the export includes them.
  Credentials in the messages are replaced with `[redacted]`: known key formats, a value of 8 or
  more characters after `password` or `pwd`, and after `secret` or `token` a value of 16 or more
  characters with letters and digits; the summary counts those in the messages written. A folder
  holding notes is imported as notes even with a chat export in it, and the summary says how to
  import the export; a folder holding only exports says how to import each. When a Telegram
  `result.json` is cut off partway, the chats written before it stopped are kept and named.
  `--from whatsapp`, `--from telegram` or `--from slack` says what it is; Knode Service imports
  them through `import.run`.
- **The live Markdown folder works both ways**: edits made in the `.md` files come back into the
  space as edits of the folder's owner, new files become notes, renamed or moved files rename or
  move their note, and edits made while Knode was not running come in at start. A deleted file
  never deletes its note: the note is marked and kept, and the Mac app does not ask about it yet.
- **A project folder adds its project**: adding a project folder, in the Mac app or with
  `knode folders add`, adds the project of the same name to the space, or uses the one of that
  name it already has (upper and lower case and accent encoding aside). `[`, `]` and `|` in the
  folder's name become `(`, `)` and `-`. Two different folders of the same name are kept apart:
  when another folder already holds the project of that name, the new folder gets its own, named
  after its parent folder too, such as `api (b)`, and Knode says so. The folder's row and
  `knode folders list` name it, and removing the folder keeps the project and its notes. A folder
  added before this gets its project when it is added again.
- **Overlapping project folders**: `knode folders overlaps` lists project folders that are in two
  spaces (their conversations are captured into both) or inside another folder (their
  conversations go to the inner folder's space only), with the space of each. `knode folders add`
  and `knode folders list` warn about them, and Knode Service answers `folders.overlaps` for the
  apps.
- **Does the agent reach the right space?** `knode connect <agent> --check [--project <folder>]`
  reads the agent's MCP settings and says which space it uses (`--space`, `KNODE_SPACE` or the
  default space), whether that is the space the project's conversations go to (or `--space`), and
  whether the agent may read there. A project folder does not switch an agent's space, and the
  check never changes settings or gives access; it says what to run. `--json` prints the report.
- **The Mac app shows both**: in Settings > Spaces each project folder says which space its
  conversations go to and warns, with the core's sentence, when it overlaps a project folder of
  this or another space. Settings > Agents and access and the Connect your agents step check each
  connected agent and show OK, or each problem with the command that fixes it, to copy into
  Terminal (**Check a project** checks against a project folder's space). Nothing is granted or
  changed.
- **Claude Code's memory comes in with `knode import --from claude-code-memory`**: the notes
  Claude Code keeps for each folder you work in (`~/.claude/projects`, or `CLAUDE_CONFIG_DIR`)
  become notes of the space, each part of the project that folder belongs to: a project folder of
  the space, a project made by guided import from that folder, or a project named as the folder.
  No project is made up: notes whose folder matches none are imported on their own and listed.
  Importing again updates the same notes, skips memory that did not change, and keeps a note
  edited in Knode as it is.

- **Migration report for a vault import**: `knode import <folder> --report report.json` writes
  where every file of a Markdown folder or Obsidian vault went (the node of each note), what was
  created, updated, unchanged, attached, skipped or failed and why, and the links that name no
  note or several, embedded files that were not attached and typed links that could not be made.
  Without `--report`, the summary lists those when there are any. `--json` and Knode Service's
  `import.run` carry the same report.
- **Compare an export with the vault**: `knode export <dir> --compare <vault>` lists the notes
  whose text changed, moved or is missing, the frontmatter keys Knode added, files only in the
  export and what import never reads (such as `.obsidian/`); `--json` for all of it.

#### Changed

- **Importing a Markdown folder again keeps your edits in Knode**: a note edited in Knode since
  it was imported is left as it is; when its file changed too, the import says so (`edited`) for
  you to merge by hand, instead of overwriting the note with the file. Notes imported before this
  version take the file once, as before, and keep Knode's version in their history. A note you
  deleted in Knode stays deleted: the import and its report say it was not imported again, and
  `knode import <folder> --include-deleted` brings such notes back.
- **`knode instructions --apply`** also says when the agent reads the file and what it reads with
  it (Claude Code: `~/.claude/CLAUDE.md` and the folders above, `/memory` to list them; Codex:
  `~/.codex/AGENTS.md`, the folders from the project root, `AGENTS.override.md`), and that your
  request and the project's rules come before memory.
- **The agent's onboarding guide** asks all its questions in one batch, covers a person who already
  has a space (merging into a new one or replacing it, then reconnecting the agents), and ends by
  saying how many tokens the onboarding used.
- **Guided import report**: links to documents you left out in review are counted apart as
  expected, instead of listed with the links that found nothing.
- **Guided import names the new space after its source folder** (`Proyectos.knode`) instead of
  "Imported memory" for every import; the name stays editable.
- **The `.knode` format, schema version 4**: link kinds, graph and canvas views, attachments,
  embeddings and the documents used for editing together. Spaces are upgraded when they are
  opened.
- **Markdown export** keeps the kind of each link and the attached files.
- **Installing the Mac app**: opened from its disk image, Downloads or any other folder, Knode offers
  to move itself to Applications. When the `knode` command points to another copy of Knode, the app
  names it and offers to point the command to itself, so agents do not keep running an old copy.
- **Guided import of a vault that holds its repositories**: documents tracked by git in those
  repositories (`README`, `CHANGELOG`, `AGENTS.md` and the like) are proposed unchecked, since they
  live with their code and a copy would not follow their changes. Your own notes, including
  untracked ones inside a repository, stay checked, and you can check any document again.

#### Fixed

- **Large ChatGPT exports come in.** ChatGPT now splits them into numbered files
  (`conversations-000.json` and on), and Knode said it did not know the file.
- **Importing a Markdown folder or Obsidian vault also attaches a file next to the note that the
  note names by a path**: one relative to the note that comes back to its folder
  (`![p](../notes/p.png)`), or one from the top of the vault, as Obsidian writes with "Absolute
  path in vault" (`![[notes/p.png]]`). Files in another folder, such as a shared `attachments/`
  folder, are still not attached, and the migration report says they are elsewhere.
- **Importing a Markdown folder or Obsidian vault attaches the files a note embeds with standard
  Markdown**, `![alt](pic.png)`, `![alt](<my pic.png>)` or `my%20pic.png`, or links to with
  `[text](file.pdf)`, when they are next to the note, as it already did for `![[pic.png]]`. Web
  addresses and `data:` images are never attached, and an export writes the link back as it was.
  The migration report no longer sends you to the failed files when none failed: a file next to
  the note that the note names by another path says so in both places.
- **A new space no longer fills with every earlier agent conversation** as soon as `knode
  connect` starts Knode Service. Capture into a space nobody has set up yet (no capture choice,
  no onboarding, no folders, no notes) waits until the person turns capture on, onboarding sets
  it up, a folder is added or something is written into it. Capture stays on by default, and
  spaces it already writes to are not affected. `knode spaces capture <space> on` is now kept as
  your choice instead of being stored as the default, and turning capture on for a space where
  it was off or waiting keeps conversations from then on, not earlier ones.
- **Long conversations no longer bury short notes in search**: agent conversations, imported chats
  and imported mail threads are long transcripts that match a query's words and meaning in passing,
  and could come before the short note that answers it. Hybrid search now counts a transcript half,
  so it comes first only when it matches clearly better; `--words` and `--meaning` rank as before.
- **Archived copies** (`knode onboard archive`) are listed as archived and last by `knode spaces`,
  skipped when a space is named, and no longer appear in the Mac sidebar, also when archived from
  the command line.
- **Spaces made outside the Mac app** (with `knode init`, `knode onboard apply` or by an agent),
  including the default space, now appear in the sidebar the next time the app opens, unless you
  took them off the list.
- **Obsidian links with a relative path**: `[[../Research/Insights]]` and `[[./Glossary]]`, as Obsidian
  writes them with "relative path to file", now link to the file they name, even when it is
  imported after the note.
- **Obsidian links inside tables**: `[[Projects/web/README\|web]]`, where Obsidian escapes the
  label's `|` in a table cell, now links to its note instead of staying unresolved, and an embed
  written that way finds its attachment on import.
- **Importing one Markdown file** reads its frontmatter as properties instead of text, takes its
  `title` when it has one, and updates the same note when imported again instead of adding a copy
  (a note an earlier version imported from it included). Files with the same name in other
  folders stay notes of their own.
- **Search imported notes by file name**: words and hybrid search also index `markdown.path`,
  so `DEPLOY.md` finds a note imported from `Projects/DEPLOY.md` even when its title and text
  use other words. Existing spaces rebuild their search index on opening (schema version 5).
- **Obsidian links written as paths**: `[[Work/Projects/Plan]]`, `[[Projects/Plan.md]]` and other
  endings of a file's path now link to the note imported from that file, as in Obsidian, so
  vaults with several notes of the same name, such as a `README` in each folder, keep their
  links. Titles are tried first, as before.
- **Search by meaning on large spaces**: a search by meaning or hybrid search took minutes in a
  space of a few thousand notes (170 s on 2,700 notes and 20,000 chunks); it takes about 40 ms.
- **`knode --space <name> connect <agent>`** wrote the name as a folder relative to where it ran,
  so the agent pointed at a space that does not exist. It now pins the path of the space of that
  name.
- **A deep `KNODE_HOME`**: when the Knode Service socket would be longer than a Unix socket path
  may be, commands and `knode service run` say so, with the length and the limit, and ask for a
  shorter folder, instead of only "could not start".

### v0.2 - Spaces and permissions

#### Added

- **Connected clients and spaces**: Knode Service tracks the last space successfully used by
  each authenticated connection and removes it on disconnect. `knode service status` shows
  those connections to the person; agents never receive the connection inventory.
- **Several spaces**: the Mac app lists every space like Apple Music libraries, with an icon, and
  switches with Command-1 to 9 or from the menu bar without restarting Knode Service. Rename a
  space, give it an emoji icon or make it the default from the app or with `knode spaces rename`,
  `icon` and `default`.
- **Folders that feed each space**: `knode folders` and a Folders and Capture screen in the Mac app
  choose which projects, notes folders and agent folders feed a space. Each conversation is
  captured into the space whose project folder matches it best, and capture can be turned off
  per folder or per space.
- **Permissions in the Mac app**: Settings > Agents lists every agent and sets No Access, Read or
  Read and Write for each space, and revokes keys.
- **History and undo**: every change is kept with who made it. `knode history`, `knode undo` and
  `knode restore` show changes, undo one or bring back an earlier version or a deleted note; an
  agent may only undo its own changes. In the Mac app, Command-Y shows the history of a note with a
  comparison, Restore This Version and Undo This Change.
- **Markdown out and back**: `knode export` writes a space as Markdown files with YAML front
  matter; `knode import` brings a folder back, keeping ids, dates and who wrote each note, and
  reads Obsidian vaults with their links, embeds and tags. Notes from a vault come back unchanged
  except for an added `id:` line.
- **Live Markdown folder**: `knode markdown folder <dir>` keeps a folder of `.md` files current
  with every note, for Obsidian, git or anything else (in v0.3 it also reads edits back).
- **More agents**: `knode connect` adds Knode to Cursor, Windsurf, Cline, Roo Code, Copilot CLI,
  OpenCode, Amp, VS Code and Zed (`knode connect --list` shows them); Aider has no MCP support, so
  it gets instructions instead. Capture also reads Cursor conversations (chats and agent
  sessions, in the layouts of current and older Cursor versions), Cline tasks (from the VS Code
  family extension, and the sessions of the Cline CLI and of Cline's SDK in `~/.cline/data`) and
  Roo Code tasks. Windsurf's Cascade conversations are not captured: Windsurf keeps them
  encrypted, with no export to read them from.

#### Changed

- `knode spaces` shows each space's icon, which one is the default and where capture is off.
- **The install script** takes `--prefix <dir>` to put `knode` in `<dir>/bin` instead of
  `~/.local/bin` (`curl -fsSL https://knode.md/install.sh | sh -s -- --prefix /opt/knode`), on
  a Mac it says that Homebrew and the Mac app also install `knode`, and it says plainly when no
  release is published yet.

### v0.1 - You use it

The first release, v0.1: one memory that Claude Code and Codex share, a `knode` command, Knode
Service and a first Mac app.

#### Added

- **The `.knode` format, version 0** ([specification](https://github.com/knodemd/format)): a space is a
  package with `manifest.json`, `knode.db` (SQLite), `blobs/` and `sync/`. Every node is Markdown;
  `[[links]]` are stored by id, so renaming a node never breaks a link. Every change is recorded
  with who made it and when, and can be undone or restored.
- **Full-text search** in every space, safe for anything typed into it.
- **The `knode` command**:
  - `knode init <name>` creates a space in `~/Knode` and makes it the default.
  - `knode search`, and `knode import` for folders of Markdown and Claude Code or Codex sessions.
  - `knode connect claude-code` (also `codex`, `gemini` and `claude-desktop`) gives an agent this
    memory through MCP, editing its settings safely and only once.
  - `knode spaces` lists your spaces.
  - `knode service run`, `start`, `stop`, `status`, `install` and `uninstall` run Knode Service
    and start it at login, with a launch agent on macOS or a systemd user unit on Linux.
- **The MCP server** (`knode mcp`) with the tools `search`, `read_node`, `write_node`,
  `link_nodes` and `recent`. Writes are recorded as the agent that made them.
- **Agent keys and grants**: `knode connect` gives each agent its own key, kept in the Keychain
  (the Secret Service on Linux, or a file only you can read), and the first time write access to
  the default space only. `knode agents list`, `knode agents grant <agent> <space>
  none|read|write` and `knode agents revoke <agent>` change that. A space an agent may not see is
  invisible to it, and its changes carry the name of its key. Agents connected before keys stop
  until `knode connect` is run for them again.
- **Knode Service**: the one process that opens spaces. The app, the CLI and every agent write
  through it at once and see each other's changes live. `knode mcp`, `knode search`, `knode import`
  and `knode init` start it in the background when it is not running.
- **Capture**: every Claude Code and Codex conversation becomes a node in the default space and
  stays current while the agent writes. Gemini CLI, Copilot CLI, OpenCode, Amp and Aider sessions
  are read too. `capture = false` in `config.toml` turns it off, and
  `capture_exclude = ["/path/to/project"]` leaves projects out.
- **The Mac app** (macOS 26 or later): open, create and switch between spaces, a list of notes
  newest first, a Markdown editor with live preview where `[[links]]` open the note they name,
  search, and recent spaces. A menu bar item shows Knode Service and starts or stops it, and the app
  offers to install the `knode` command.
- **Builds for macOS and Linux**: Apple silicon, Intel and a universal binary, and Linux x86_64
  and arm64, with checksums. On Linux, `curl -fsSL https://knode.md/install.sh | sh` installs it.

## [0.1.0-beta.1] - 2027-01-01

The first version you can download: the `knode` command, for macOS and Linux. With it, all your AI agents
share one memory, in a file on your computer. It is a beta: things may change, and we want to know what fails.

To install it, paste this in Claude Code, Codex, Cursor or any agent that can run commands on your computer:

> I want to use Knode. Read https://knode.md/agents.md and set it up for me.

Or run the installer yourself: `curl -fsSL https://knode.md/install.sh | sh`

### What it has

- One memory for your agents, which they search and write through MCP. Each agent has a key of its own, and you
  choose what each one may read.
- Search by words, and by meaning if you turn it on: that downloads a model of about 490 MB, which runs on
  your computer.
- Your notes from Markdown, Obsidian and other apps, and your past conversations with your agents, if you ask for them.
- The history of each note: who changed it, and undo.

### What it does not have yet

- **The Mac app and Homebrew.** They come with the first stable version.
- **Apple's signature on the Mac command.** It installs from the terminal as above. If you download it with a
  browser, macOS blocks it. After an update, macOS may ask again for permissions you had already given.
- **Connecting Gmail, Telegram and Slack** with Knode's own registration.
- **Knode on Windows**, other than through WSL.
