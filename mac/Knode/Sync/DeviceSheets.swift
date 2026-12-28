import SwiftUI

/// Connecting a device: which spaces go, the QR, the number and the device in.
struct ConnectDeviceSheet: View {
    @Bindable var connect: ConnectDeviceModel
    let close: () -> Void
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        step
            .transition(.opacity)
            .animation(KMotion.animation(reduceMotion: reduceMotion), value: connect.step)
            .task { await connect.start() }
            .task { await connect.watch() }
            // Also with Escape, or when the window closes.
            .onDisappear { Task { await connect.close() } }
    }

    @ViewBuilder private var step: some View {
        switch connect.step {
        case .checking: DeviceWait(title: String(localized: "Connect a device"), message: String(localized: "One moment."), close: close)
        case .blocked(let host): blocked(host)
        case .choosing: choosing
        case .preparing:
            DeviceWait(title: String(localized: "Getting ready"),
                       message: connect.asksName ? String(localized: "The first time it can take a couple of minutes. You can close this: it goes on by itself.")
                           : String(localized: "One moment."), close: close)
        case .phraseNeeded: PhraseAgain(connect: connect, close: close)
        case .startingAgain: startingAgain
        case .code(let link, let until): code(link, until: until)
        case .asking(let name, let number): asking(name, number)
        case .entering(let name): DeviceWait(title: String(localized: "Letting \(name) in"), message: String(localized: "One moment."), close: close)
        case .connected(let name): connected(name)
        case .phrase(let phrase):
            KeepPhrase(phrase: phrase) {
                connect.keptPhrase()
                close()
            }
        case .ended(let how): DeviceEnd(how: how, again: String(localized: "New code"), start: { Task { await connect.newCode() } }, close: close)
        }
    }

    private func blocked(_ host: DevicesHost) -> some View {
        VStack(alignment: .leading, spacing: KSpace.x5) {
            KSheetHeader(title: String(localized: "One thing first"), message: String(localized: "Your devices need a private way to reach this Mac."))
            HostAdvice(devices: connect.devices, host: host) { await connect.check() }
            SyncSheetActions { KButton(String(localized: "Close"), action: close) }
        }
    }

    private var choosing: some View {
        VStack(alignment: .leading, spacing: KSpace.x5) {
            KSheetHeader(title: String(localized: "What goes to your device?"), message: String(localized: "You can change it later. It all travels locked, and only your devices can read it."))
            if connect.asksName {
                SyncField(String(localized: "Your name"), detail: String(localized: "If you share a space one day, people see it.")) {
                    KTextField("Ada", text: $connect.name)
                }
            }
            if !connect.spaces.isEmpty {
                SyncField(String(localized: "Spaces"), detail: chosenDetail) {
                    KSheetScroll {
                        VStack(spacing: KSpace.x3) {
                            ForEach(Array(connect.spaces.enumerated()), id: \.element.id) { index, space in
                                if index > 0 { KHairline() }
                                KSettingToggle(space.title, detail: note(on: space), isOn: Binding(get: { connect.chosen.contains(space.url) }, set: { connect.choose(space, $0) }))
                                    .disabled(!connect.canChoose(space))
                            }
                        }
                    }
                }
            }
            if let error = connect.errorMessage { KErrorText(error) }
            SyncSheetActions(isBusy: connect.isBusy) {
                KButton(String(localized: "Cancel"), action: close)
                KButton(String(localized: "Continue"), kind: .primary) { Task { await connect.makeCode() } }
                    .keyboardShortcut(.defaultAction)
                    .disabled(!connect.canContinue)
            }
        }
    }

    private var chosenDetail: String {
        connect.chosen.isEmpty ? String(localized: "None chosen: the device connects, and you choose later.")
            : String(localized: "\(connect.chosen.count) of \(connect.spaces.count) chosen.")
    }

    private func note(on space: DeviceSpace) -> String? {
        switch connect.notes[space.url] {
        case .isPrivate: String(localized: "No agent reads it, so it stays here unless you turn it on.")
        case .shared: String(localized: "Someone shares it with you.")
        case .elsewhere(let place): String(localized: "It already goes to your devices through \(place).")
        case .unknown: String(localized: "Knode could not check whether your agents read it, so it stays here unless you turn it on.")
        case nil: nil
        }
    }

    private var startingAgain: some View {
        VStack(alignment: .leading, spacing: KSpace.x5) {
            KSheetHeader(title: String(localized: "Start again without the phrase?"),
                         message: String(localized: "No notes on this Mac are lost. The locked copy that your devices use to follow each other is deleted, and you get a new phrase."))
            KWarningText(String(localized: "You will have to connect your other devices again. Before that, stop syncing on each one. If you share a space with other people, invite them again."))
            if let error = connect.errorMessage { KErrorText(error) }
            SyncSheetActions(isBusy: connect.isBusy) {
                KButton(String(localized: "Back"), action: connect.findsPhrase).disabled(connect.isBusy)
            } trailing: {
                KButton(String(localized: "Cancel"), action: close)
                KButton(String(localized: "Start again"), kind: .destructive) { Task { await connect.startAgain() } }.disabled(connect.isBusy)
            }
        }
    }

    private func code(_ link: String, until: Date) -> some View {
        VStack(alignment: .leading, spacing: KSpace.x5) {
            KSheetHeader(title: String(localized: "Scan this code with your device"),
                         message: String(localized: "On your iPhone, open Knode, then Settings, under Devices. On another computer, copy the code and paste it there."))
            QRCodeView(text: link).frame(maxWidth: .infinity)
            TimelineView(.periodic(from: .now, by: 1)) { now in
                Text("Works once, for \(DevicesText.left(until: until, now: now.date)) more")
                    .font(KFont.ui(12)).monospacedDigit()
                    .frame(maxWidth: .infinity)
            }
            .foregroundStyle(.secondary)
            SyncSheetActions {
                KButton(String(localized: "Cancel"), action: close)
            } trailing: {
                CopyButton(title: String(localized: "Copy the code"), text: link, isSecret: true, size: .regular)
            }
        }
    }

    private func asking(_ name: String, _ number: String) -> some View {
        VStack(alignment: .leading, spacing: KSpace.x5) {
            KSheetHeader(title: String(localized: "“\(name)” wants to connect"), message: String(localized: "Does it show this same number? If not, someone else is asking."))
            DeviceNumber(number: number)
            if let error = connect.errorMessage { KErrorText(error) }
            SyncSheetActions(isBusy: connect.isBusy) {
                KButton(String(localized: "It is not"), size: .large) { Task { await connect.refuse() } }.disabled(connect.isBusy)
            } trailing: {
                KButton(String(localized: "It is the same"), icon: .done, kind: .primary, size: .large) { Task { await connect.approve() } }.disabled(connect.isBusy)
            }
        }
    }

    private func connected(_ name: String) -> some View {
        let sync = connect.devices.sync
        return VStack(alignment: .leading, spacing: KSpace.x5) {
            DeviceDone(title: String(localized: "\(name) is connected"), glyph: DevicesText.glyph(of: name),
                       message: connect.chosen.isEmpty ? String(localized: "Turn on a space in Devices when you want it there.")
                           : String(localized: "Your spaces are on their way. Leave this Mac on until they are there."))
            if !connect.chosenSpaces.isEmpty {
                KSheetScroll {
                    VStack(spacing: KSpace.x3) {
                        ForEach(connect.chosenSpaces) { space in
                            KSettingRow(space.title) {
                                if let sign = sync.sign(for: space.url) { SyncChip(sign: sign) }
                            }
                        }
                    }
                }
            }
            SyncSheetActions {
                KButton(sync.newPhrase == nil ? String(localized: "Done") : String(localized: "Continue"), kind: .primary) { if !connect.goOn() { close() } }
                    .keyboardShortcut(.defaultAction)
            }
        }
    }
}

/// The place on this Mac has the person's account, and this Mac forgot its phrase.
private struct PhraseAgain: View {
    let connect: ConnectDeviceModel
    let close: () -> Void
    @State private var typed = ""

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x5) {
            KSheetHeader(title: String(localized: "Type your recovery phrase"),
                         message: String(localized: "Your devices met on this Mac before, and it forgot your phrase when you stopped syncing. With its 24 words they go on where they were."))
            PhraseEditor(text: $typed)
            if !connect.canStartAgain {
                KExplanation(String(localized: "If you lost it, delete what Knode Cloud keeps where you set it up, because you run it yourself."))
            }
            if let error = connect.errorMessage { KErrorText(error) }
            SyncSheetActions {
                if connect.canStartAgain { KButton(String(localized: "I do not have it"), kind: .ghost, action: connect.lostPhrase) }
            } trailing: {
                KButton(String(localized: "Cancel"), action: close)
                KButton(String(localized: "Continue"), kind: .primary) { Task { await connect.enter(phrase: typed) } }
                    .keyboardShortcut(.defaultAction)
                    .disabled(SyncModel.trimmed(typed) == nil)
            }
        }
    }
}

/// This Mac comes in with the code another computer shows.
struct JoinDeviceSheet: View {
    @Bindable var join: JoinDeviceModel
    let close: () -> Void
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        step
            .transition(.opacity)
            .animation(KMotion.animation(reduceMotion: reduceMotion), value: join.step)
            .task { await join.watch() }
            .onDisappear { Task { await join.close() } }
    }

    @ViewBuilder private var step: some View {
        switch join.step {
        case .paste: paste
        case .asking(_, let number): asking(number)
        case .confirming(let person, let code): confirming(person, code: code)
        case .entering: DeviceWait(title: String(localized: "Connecting this Mac"), message: String(localized: "Your spaces are coming. This can take a minute."), close: close)
        case .connected(let spaces, let missing): connected(spaces, missing: missing)
        case .ended(let how): DeviceEnd(how: how, isJoining: true, again: String(localized: "Paste another"), start: { join.again() }, close: close)
        }
    }

    private var paste: some View {
        VStack(alignment: .leading, spacing: KSpace.x5) {
            KSheetHeader(title: String(localized: "This Mac joins another"),
                         message: String(localized: "On the other computer, open Settings, under Devices, choose Connect a device and copy the code. Use only a code of your own."))
            KTextField("knode://pair#…", text: $join.link, icon: .link, mono: true) { Task { await join.join() } }
            if let error = join.errorMessage { KErrorText(error) }
            SyncSheetActions(isBusy: join.isBusy) {
                KButton(String(localized: "Cancel"), action: close)
                KButton(String(localized: "Continue"), kind: .primary) { Task { await join.join() } }
                    .keyboardShortcut(.defaultAction)
                    .disabled(join.isBusy || SyncModel.trimmed(join.link) == nil)
            }
        }
    }

    private func asking(_ number: String) -> some View {
        VStack(alignment: .leading, spacing: KSpace.x5) {
            KSheetHeader(title: String(localized: "Say yes on the other computer"), message: String(localized: "It has to show this same number."))
            DeviceNumber(number: number)
            SyncSheetActions(isBusy: true) { KButton(String(localized: "Cancel"), action: close) }
        }
    }

    private func confirming(_ person: String, code: String?) -> some View {
        VStack(alignment: .leading, spacing: KSpace.x5) {
            KSheetHeader(title: person.isEmpty ? String(localized: "Are these your notes?") : String(localized: "These are the notes of \(person). Is that you?"),
                         message: String(localized: "This Mac will show them and send there what you put in those spaces. If someone else gave you the code, say no."))
            if let code {
                KSettingRow(String(localized: "Their code"), detail: String(localized: "On your other computer it is in Settings, under Sharing.")) { CompareCode(code: code, size: 13) }
            }
            if let error = join.errorMessage { KErrorText(error) }
            SyncSheetActions(isBusy: join.isBusy) {
                KButton(String(localized: "It is not me"), size: .large) { Task { await join.refuse() } }.disabled(join.isBusy)
            } trailing: {
                KButton(String(localized: "Yes, they are mine"), icon: .done, kind: .primary, size: .large) { Task { await join.accept() } }.disabled(join.isBusy)
            }
        }
    }

    private func connected(_ spaces: [URL], missing: Int) -> some View {
        let sync = join.devices.sync
        return VStack(alignment: .leading, spacing: KSpace.x5) {
            DeviceDone(title: String(localized: "This Mac is connected"), glyph: .desktop,
                       message: spaces.isEmpty ? String(localized: "No space came with it. Choose them on the other computer.")
                           : String(localized: "Your notes keep arriving while you use Knode."))
            ForEach(spaces, id: \.self) { space in
                KSettingRow(SpaceManifest.name(at: space) ?? space.deletingPathExtension().lastPathComponent) {
                    if let sign = sync.sign(for: space) { SyncChip(sign: sign) }
                }
            }
            if missing > 0 { KWarningText(String(localized: "\(missing) spaces did not come. Bring them from Settings, under Devices.")) }
            SyncSheetActions { KButton(String(localized: "Done"), kind: .primary, action: close).keyboardShortcut(.defaultAction) }
        }
    }
}

// MARK: Parts

/// Something goes on, and the person may leave.
private struct DeviceWait: View {
    let title: String
    let message: String
    let close: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x5) {
            KSheetHeader(title: title, message: message)
            HStack { Spacer(); KSpinner(); Spacer() }.frame(minHeight: 80).accessibilityLabel(String(localized: "Working"))
            SyncSheetActions { KButton(String(localized: "Close"), action: close) }
        }
    }
}

/// The device is in.
private struct DeviceDone: View {
    let title: String
    let glyph: KGlyph
    let message: String
    @Environment(\.kTheme) private var theme

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x4) {
            KIcon(glyph, size: .xl, color: theme.mark).accessibilityHidden(true)
            KSheetHeader(title: title, message: message)
        }
        .onAppear { AccessibilityNotification.Announcement(title).post() }
    }
}

/// It ended without the device, and how to try again.
private struct DeviceEnd: View {
    let how: ConnectDeviceModel.Ending
    var isJoining = false
    let again: String
    let start: () -> Void
    let close: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x5) {
            KSheetHeader(title: title, message: message)
            SyncSheetActions {
                KButton(String(localized: "Close"), action: close)
                KButton(again, icon: isJoining ? .paste : .refresh, kind: .primary, action: start).keyboardShortcut(.defaultAction)
            }
        }
    }

    private var title: String {
        switch how {
        case .expired: String(localized: "The code expired")
        case .refused: isJoining ? String(localized: "The other computer said no") : String(localized: "It did not connect")
        case .notMine: String(localized: "This Mac did not connect")
        case .failed: String(localized: "It could not connect")
        }
    }

    private var message: String {
        switch how {
        case .expired: isJoining ? String(localized: "Each code works for ten minutes. Make a new one on the other computer.") : String(localized: "Each code works for ten minutes.")
        case .refused: isJoining ? String(localized: "If it was a mistake, make a new code there.") : String(localized: "Nothing was shared, and that code does not work any more.")
        case .notMine: String(localized: "Nothing changed here, and that code does not work any more.")
        case .failed(let why): why
        }
    }
}

/// The number two devices show, large enough to compare at a glance.
private struct DeviceNumber: View {
    let number: String
    @Environment(\.kTheme) private var theme

    var body: some View {
        Text(DevicesText.spaced(number))
            .font(KFont.mono(44, .medium))
            .foregroundStyle(theme.fg)
            .lineLimit(1)
            .frame(maxWidth: .infinity)
            .padding(.vertical, KSpace.x5)
            .background(RoundedRectangle(cornerRadius: KRadius.control, style: .continuous).fill(theme.bg))
            .accessibilityLabel(String(localized: "Number"))
            .accessibilityValue(number.map(String.init).joined(separator: " "))
            .onAppear { AccessibilityNotification.Announcement(String(localized: "Compare the number") + ": " + number.map(String.init).joined(separator: " ")).post() }
    }
}

/// A QR, dark on white in every theme so any camera reads it.
struct QRCodeView: View {
    let text: String
    @State private var image: CGImage?

    var body: some View {
        Group {
            if let image {
                Image(decorative: image, scale: 2).interpolation(.none)
            } else {
                Color.white
            }
        }
        .frame(minWidth: 200, minHeight: 200)
        .fixedSize()
        .padding(KSpace.x4)
        .background(RoundedRectangle(cornerRadius: KRadius.control, style: .continuous).fill(.white))
        .overlay(RoundedRectangle(cornerRadius: KRadius.control, style: .continuous).strokeBorder(.black.opacity(0.1)))
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(String(localized: "Code to scan with your device"))
        .accessibilityAddTraits(.isImage)
        .onChange(of: text, initial: true) { image = QRCode.image(text, side: 240) }
    }
}
