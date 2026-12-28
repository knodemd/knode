import KnodeCore
import SwiftUI

/// Connecting this device to the person's Mac, as a sheet of its own.
struct ConnectView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            ConnectScreen(app: model) { await model.openConnected($0) }
                .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Close") { dismiss() } } }
        }
    }
}

/// Scan the code of the Mac, compare a number and see the notes arrive.
struct ConnectScreen: View {
    /// To the notes, with the spaces that came.
    let done: @MainActor ([SpaceRef.ID]) async -> Void
    /// In the first run, the ways without a code.
    var otherWays: (() -> Void)?
    @State var flow: ConnectFlow
    @Environment(AppModel.self) private var model
    @Environment(\.scenePhase) private var phase
    @State private var isOtherCode = false
    private var keeps = false

    init(app: AppModel, otherWays: (() -> Void)? = nil, done: @escaping @MainActor ([SpaceRef.ID]) async -> Void) {
        self.done = done
        self.otherWays = otherWays
        _flow = State(initialValue: ConnectFlow(app: app))
    }

    /// With a flow that is on its way. `keeps`: it goes on when this screen goes away.
    init(flow: ConnectFlow, keeps: Bool = false) {
        done = { _ in }
        self.keeps = keeps
        _flow = State(initialValue: flow)
    }

    var body: some View {
        Group {
            switch flow.step {
            case .scan: scan
            case .confirm(let host): confirm(host)
            case .asking: working("Talking to your Mac…").bottomButton { cancel }
            case .compare(let number): compare(number)
            case .who(let name, let code): who(name, code: code)
            case .joining: working("Connecting…")
            case .joined: ConnectedView(flow: flow, done: done)
            case .failed(let problem): failed(problem)
            }
        }
        .animation(.easeOut(duration: 0.2), value: flow.step)
        .navigationBarTitleDisplayMode(.inline)
        .interactiveDismissDisabled(flow.step == .joining)
        .sensoryFeedback(.success, trigger: flow.step == .joined) { !$0 && $1 }
        .onChange(of: model.pairing, initial: true) { _, code in
            guard let code else { return }
            model.pairing = nil
            flow.read(code, asks: true)
        }
        .onChange(of: flow.step) { AccessibilityNotification.ScreenChanged().post() }
        .onChange(of: phase) { _, phase in if phase == .active { Task { await flow.comeBack() } } }
        .onDisappear { if !keeps { flow.close() } }
    }

    private var cancel: some View { Button("Cancel") { flow.cancel() }.frame(minHeight: 44).accessibilityIdentifier("cancel-connect") }

    // MARK: Scan

    private var scan: some View {
        page {
            title("Connect to your Mac")
            Text("On your Mac, open Settings > Devices > Connect a device. Then point the camera at the code.").foregroundStyle(Color.kMuted)
            CodeScanner { text in
                isOtherCode = !flow.isCode(text)
                if !isOtherCode { flow.read(text, asks: false) }
            }
            if isOtherCode { Text("That is not a code of Knode.").font(KFont.text(.subheadline)).foregroundStyle(Color.kMuted) }
            HStack {
                VStack(alignment: .leading, spacing: 3) {
                    Text("Paste the code").font(KFont.text(.body, .semibold))
                    Text("Copy it on your Mac first.").kMeta()
                }
                .accessibilityElement(children: .combine)
                Spacer(minLength: 12)
                PasteButton(payloadType: String.self) { found in
                    Task { @MainActor in if let code = found.first { flow.read(code, asks: true) } }
                }
                .buttonBorderShape(.capsule)
            }
            .padding(16)
            .background(Color.kPanel, in: .rect(cornerRadius: 16))
            .overlay { RoundedRectangle(cornerRadius: 16).stroke(Color.kLine) }
        }
        .bottomButton {
            if let otherWays {
                Button("Other ways to bring them", action: otherWays).font(KFont.text(.subheadline)).frame(minHeight: 44).accessibilityIdentifier("other-ways")
            }
        }
    }

    // MARK: Which computer it is

    private func confirm(_ host: String) -> some View {
        page {
            Glyph(.connect, points: 42).foregroundStyle(Color.kBrand).accessibilityHidden(true)
            title("Connect to this computer?")
            Text(verbatim: host).font(KFont.mono(.body)).textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading).padding(16)
                .background(Color.kPanel, in: .rect(cornerRadius: 12))
                .overlay { RoundedRectangle(cornerRadius: 12).stroke(Color.kLine) }
                .accessibilityIdentifier("connect-host")
            Text("Go on only if it is yours and the code is on its screen now. Your notes there come to this device.").foregroundStyle(Color.kMuted)
        }
        .bottomButton {
            VStack(spacing: 8) {
                Button("Continue") { flow.goOn() }.buttonStyle(KPrimaryButtonStyle()).accessibilityIdentifier("connect-continue")
                cancel
            }
        }
    }

    // MARK: Compare

    private func compare(_ number: String) -> some View {
        page {
            title("Is it the same number?")
            Text(verbatim: "\(number.prefix(3)) \(number.dropFirst(3))")
                .font(KFont.number)
                .lineLimit(1).minimumScaleFactor(0.4)
                .frame(maxWidth: .infinity).padding(.vertical, 28).padding(.horizontal, 16)
                .background(Color.kHighlight, in: .rect(cornerRadius: 24))
                // One digit at a time, as it is compared.
                .accessibilityLabel(number.map(String.init).joined(separator: " "))
                .accessibilityIdentifier("connect-number")
            Text("Check that your Mac shows the same number, and confirm it there.")
            HStack(spacing: 12) {
                ProgressView()
                Text("Waiting for your Mac…").foregroundStyle(Color.kMuted)
            }
            .accessibilityElement(children: .combine)
        }
        .bottomButton { cancel }
    }

    // MARK: Whose notes these are

    private func who(_ name: String, code: String) -> some View {
        page {
            Glyph(.profile, points: 42).foregroundStyle(Color.kBrand).accessibilityHidden(true)
            title("These are the notes of \(name). Is that you?")
            AccountCode(code: code).accessibilityIdentifier("connect-account")
            Text("Your Mac shows this same code in Settings > Sharing.")
            Text("If it is not, say no and nothing changes on this device.").foregroundStyle(Color.kMuted)
        }
        .bottomButton {
            VStack(spacing: 8) {
                Button("Yes, it's me") { flow.itIsMe() }.buttonStyle(KPrimaryButtonStyle()).accessibilityIdentifier("connect-yes")
                Button("No") { flow.cancel() }.frame(minHeight: 44).accessibilityIdentifier("connect-no")
            }
        }
    }

    // MARK: What went wrong

    private func failed(_ problem: SyncProblem) -> some View {
        page {
            Glyph(problem.isAway ? .cloud : .warning, points: 42).foregroundStyle(Color.kBrand).accessibilityHidden(true)
            title(problem.isAway ? "Your Mac doesn't answer" : "It didn't connect")
            Text(problem.localizedDescription).foregroundStyle(Color.kMuted).accessibilityIdentifier("connect-problem")
        }
        .bottomButton {
            VStack(spacing: 8) {
                Button(flow.canTryAgain ? "Try again" : "Scan another code") { flow.tryAgain() }.buttonStyle(KPrimaryButtonStyle()).accessibilityIdentifier("connect-again")
                if flow.canTryAgain, !flow.isIn { Button("Scan another code") { flow.cancel() }.frame(minHeight: 44) }
            }
        }
    }

    // MARK: Pieces

    private func working(_ text: LocalizedStringKey) -> some View {
        VStack(spacing: 16) {
            ProgressView().controlSize(.large)
            Text(text).foregroundStyle(Color.kMuted)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Color.kBackground)
        .accessibilityElement(children: .combine)
    }

    private func title(_ text: LocalizedStringKey) -> some View {
        Text(text).font(KFont.text(.title, .semibold)).tracking(-0.4).accessibilityAddTraits(.isHeader)
    }

    private func page(@ViewBuilder _ content: () -> some View) -> some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 20) { content() }
                .fixedSize(horizontal: false, vertical: true)
                .padding(28)
                .frame(maxWidth: 560)
                .frame(maxWidth: .infinity)
        }
        .scrollBounceBehavior(.basedOnSize)
        .background(Color.kBackground)
    }
}

/// Whose notes these are, and each space as it arrives.
private struct ConnectedView: View {
    let flow: ConnectFlow
    let done: @MainActor ([SpaceRef.ID]) async -> Void
    @Environment(AppModel.self) private var model

    var body: some View {
        KForm {
            Section {
                SyncHeading(glyph: .done, title: Text("Connected as \(flow.name)"), message: message)
            }
            if !flow.coming.isEmpty {
                Section {
                    ForEach(flow.coming) { space in row(space) }
                    if flow.isDone, flow.here.count < flow.coming.count {
                        Button("Try again") { Task { await flow.bring() } }.font(KFont.text(.body, .semibold))
                    }
                } header: { Text("Spaces") } footer: {
                    if !flow.isDone, model.keepsGoing { Text("You can lock your device or use other apps. They keep coming.").kMeta() }
                }
            }
        }
        .bottomButton {
            Button("Go to my notes") { Task { await done(flow.here) } }
                .buttonStyle(KPrimaryButtonStyle())
                .disabled(!flow.isDone && flow.here.isEmpty)
                .accessibilityIdentifier("go-to-notes")
        }
    }

    private var message: Text {
        if flow.coming.isEmpty { return Text("No space was chosen on your Mac. You can bring them later, in Settings > Devices.") }
        return flow.isDone ? Text("These are the notes of \(flow.name), and they stay the same on both.") : Text("The notes of \(flow.name) are on their way.")
    }

    private func row(_ space: ConnectFlow.Coming) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 12) {
            VStack(alignment: .leading, spacing: 3) {
                if let name = space.name { Text(verbatim: name) } else { Text("A space of your Mac") }
                Group {
                    switch space.state {
                    case .waiting: Text("Waiting for its turn")
                    case .coming: if model.sync.progress[space.id] == nil { Text("Coming…") }
                    case .here: Text("On this device")
                    case .failed(let problem): Text("It didn't come. \(problem.localizedDescription)")
                    }
                }
                .kMeta()
                if space.state == .coming, let progress = model.sync.progress[space.id] { SyncProgressBar(progress: progress) }
            }
            Spacer(minLength: 0)
            switch space.state {
            case .coming: if model.sync.progress[space.id] == nil { ProgressView().controlSize(.small) }
            case .here: Glyph(.done, points: 17.5).foregroundStyle(Color.kBrand).accessibilityHidden(true)
            case .failed: Glyph(.warning, points: 17.5).foregroundStyle(Color.kDanger).accessibilityHidden(true)
            case .waiting: EmptyView()
            }
        }
        .accessibilityElement(children: .combine)
    }
}
