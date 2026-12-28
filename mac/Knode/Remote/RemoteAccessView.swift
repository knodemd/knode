import AppKit
import SwiftUI

/// Settings > Remote access.
struct RemoteAccessSettingsView: View {
    @Environment(AppModel.self) private var model
    @State private var remote = RemoteAccessModel()

    var body: some View {
        RemoteAccessPane(remote: remote, spaces: model.sidebarSpaces.filter { !$0.isExample && !$0.isMissing }.map {
            RemoteSpace(url: $0.url, name: $0.name, icon: $0.icon)
        })
        .task { await remote.watch() }
    }
}

/// A space the person may open to a remote agent.
struct RemoteSpace: Identifiable, Hashable {
    var url: URL
    var name: String
    var icon: String?

    var id: URL { url }
}

/// The pane itself, over any model.
struct RemoteAccessPane: View {
    @Bindable var remote: RemoteAccessModel
    var spaces: [RemoteSpace]

    var body: some View {
        KSettingsPane { RemoteAccessSections(remote: remote, spaces: spaces) }
    }
}

struct RemoteAccessSections: View {
    @Bindable var remote: RemoteAccessModel
    var spaces: [RemoteSpace]
    @Environment(\.kOverlays) private var overlays

    private var isOn: Bool { remote.status?.enabled == true }

    var body: some View {
        if remote.state == .serviceStopped {
            ServiceStoppedNotice()
        } else if let status = remote.status {
            RemoteSwitchSection(remote: remote, status: status)
            if let error = remote.errorMessage { KErrorText(error) }
            if isOn {
                RemoteRequestSection(remote: remote, spaces: spaces)
                RemoteInstructions()
            }
            if !remote.connections.isEmpty { connections }
        } else if let error = remote.errorMessage {
            KErrorText(error)
        } else {
            HStack(spacing: KSpace.x2) { KSpinner(); KExplanation(String(localized: "Loading remote access")) }
        }
    }

    private var connections: some View {
        KSettingsSection(String(localized: "Connected from elsewhere")) {
            KExplanation(String(localized: "Change what each may do in Agents and access."))
            ForEach(remote.connections) { connection in
                KHairline()
                KSettingRow(connection.agent, detail: String(localized: "\(connection.claim) \(connection.access). \(connection.lastUse). Signed in from \(connection.returnsTo).")) {
                    KButton(String(localized: "Revoke"), icon: .key, kind: .destructive, size: .small) { confirmRevoke(connection) }
                        .disabled(remote.isBusy)
                }
            }
        }
    }

    private func confirmRevoke(_ connection: RemoteConnection) {
        overlays?.confirmation = KConfirmation(
            title: String(localized: "Revoke \(connection.agent)?"),
            message: String(localized: "It loses access to every space at once. What it wrote stays. You can connect it again."),
            confirmTitle: String(localized: "Revoke"),
            isDestructive: true
        ) { [remote] in Task { await remote.revoke(connection) } }
    }
}

/// On or off, the address, and what turning it on means.
private struct RemoteSwitchSection: View {
    @Bindable var remote: RemoteAccessModel
    var status: RemoteStatus
    @State private var copied = false
    @State private var ownAddress = ""
    @State private var usesOwnProxy = false

    var body: some View {
        KSettingsSection(String(localized: "Remote access")) {
            KFlow([
                .init([.agent("claude"), .agent("chatgpt")], String(localized: "On your phone or the web")),
                .init(.private, String(localized: "With your approval")),
                .init(.knode, String(localized: "Your Knode, on this Mac"), isFilled: status.enabled && isWorking),
            ])
            KHairline()
            KSettingRow(title, detail: detail, symbol: .glyph(.web)) {
                if status.enabled {
                    KChip(isWorking ? String(localized: "On") : String(localized: "Not working"), icon: isWorking ? .done : .warning, kind: .accent)
                    KButton(String(localized: "Turn off"), icon: .stop, size: .small) { Task { await remote.turnOff() } }
                        .disabled(remote.isBusy)
                } else if remote.plan == nil {
                    if status.address != nil {
                        KButton(String(localized: "Set up again"), kind: .ghost, size: .small) { Task { await remote.preparePlan() } }
                            .disabled(remote.isBusy)
                        KButton(String(localized: "Turn on"), icon: .play, kind: .primary, size: .small) { Task { await remote.turnOn(.asBefore) } }
                            .disabled(remote.isBusy)
                    } else {
                        KButton(String(localized: "Set up"), icon: .web, kind: .primary, size: .small) { Task { await remote.preparePlan() } }
                            .disabled(remote.isBusy)
                    }
                }
            }
            if let problem = status.problem { KErrorText(problem) }
            if status.enabled, let address = status.address {
                KHairline()
                KSettingRow(String(localized: "Address for your agents"), detail: address) {
                    KButton(copied ? String(localized: "Copied") : String(localized: "Copy"), icon: copied ? .done : .copy, size: .small) {
                        NSPasteboard.general.clearContents()
                        NSPasteboard.general.setString(address, forType: .string)
                        copied = true
                    }
                }
            }
            if !status.enabled, let plan = remote.plan { setup(plan) }
        }
    }

    private var isWorking: Bool { status.listening && status.problem == nil }

    private var title: String { status.enabled ? String(localized: "Agents elsewhere can ask to connect") : String(localized: "Use Knode away from this Mac") }

    private var detail: String {
        status.enabled
            ? String(localized: "While this Mac is on, awake and connected.")
            : String(localized: "It is off. Nothing reaches Knode from the internet.")
    }

    @ViewBuilder private func setup(_ plan: RemotePlan) -> some View {
        KHairline()
        VStack(alignment: .leading, spacing: KSpace.x2) {
            KPoints([
                .init(.key, String(localized: "You approve each AI with a code")),
                .init(.knode, String(localized: "You choose its spaces")),
                .init(.private, String(localized: "Encrypted up to this Mac")),
                .init(.stop, String(localized: "You can take it back")),
            ])
            KExplanation(String(localized: "What an AI you approve reads goes to its company, such as Anthropic or OpenAI."))
            KMore(String(localized: "What others can see")) {
                KExplanation(String(localized: "Your Mac gets an address on the internet. It shows a sign-in page and nothing about your notes."))
            }
        }
        KHairline()
        if usesOwnProxy {
            KSettingRow(String(localized: "Your own https address"), detail: String(localized: "It must lead to http://127.0.0.1:\(String(status.port)), keep the Host header and set X-Forwarded-For to the caller. Stop it when you turn remote access off.")) {
                KTextField("https://knode.example.com", text: $ownAddress, size: .small) { turnOnWithProxy() }
                    .frame(width: 230)
            }
        } else if plan.isReady, let url = plan.publicUrl, let command = plan.command {
            KSettingRow(String(localized: "Through Tailscale"), detail: url, symbol: .glyph(.done)) { EmptyView() }
            KMore(String(localized: "What Knode runs")) {
                KExplanation(String(localized: "Only this, and nothing else changes in Tailscale:"))
                Text(command).font(KFont.mono(11)).textSelection(.enabled)
            }
        } else {
            KWarningText(plan.adviceText ?? String(localized: "Tailscale cannot be used now."))
        }
        HStack(spacing: KSpace.x2) {
            KButton(usesOwnProxy ? String(localized: "Use Tailscale") : String(localized: "Use my own proxy"), kind: .ghost, size: .small) { usesOwnProxy.toggle() }
            Spacer()
            KButton(String(localized: "Cancel"), size: .small) { remote.cancelPlan() }
            if usesOwnProxy {
                KButton(String(localized: "Turn on"), icon: .play, kind: .primary, size: .small) { turnOnWithProxy() }
                    .disabled(remote.isBusy || ownAddress.isEmpty)
            } else if plan.isReady, let url = plan.publicUrl {
                KButton(String(localized: "Turn on"), icon: .play, kind: .primary, size: .small) { Task { await remote.turnOn(.tailscale(address: url)) } }
                    .disabled(remote.isBusy)
            } else {
                KButton(String(localized: "Check again"), icon: .refresh, kind: .primary, size: .small) { Task { await remote.preparePlan() } }
                    .disabled(remote.isBusy)
            }
        }
    }

    private func turnOnWithProxy() {
        guard !ownAddress.isEmpty else { return }
        Task { await remote.turnOn(.proxy(address: ownAddress)) }
    }
}

/// The code the person types, who asks, and the spaces they choose for it.
private struct RemoteRequestSection: View {
    @Bindable var remote: RemoteAccessModel
    var spaces: [RemoteSpace]

    var body: some View {
        KSettingsSection(String(localized: "Approve an agent"), highlighted: !remote.requests.isEmpty) {
            if let request = remote.found {
                choose(for: request)
            } else {
                KSettingRow(String(localized: "Code in your browser"), detail: String(localized: "Only from a page you opened yourself."), symbol: .glyph(.key)) {
                    KTextField(String(localized: "K7F-3QX"), text: $remote.code, mono: true, size: .small) { Task { await remote.find() } }
                        .frame(width: 110)
                    KButton(String(localized: "Continue"), kind: .primary, size: .small) { Task { await remote.find() } }
                        .disabled(remote.isBusy || remote.code.trimmingCharacters(in: .whitespaces).isEmpty)
                }
                if let approved = remote.approved {
                    KExplanation(String(localized: "Approved as \(approved). Go back to the browser to finish."))
                }
                ForEach(remote.requests.prefix(3)) { request in
                    KHairline()
                    KSettingRow(String(localized: "An agent is waiting"), detail: String(localized: "\(request.who) Asked \(Date(unixMilliseconds: request.createdAt).formatted(.relative(presentation: .named))).")) {
                        KButton(String(localized: "Deny"), kind: .ghost, size: .small) { Task { await remote.deny(request) } }
                            .disabled(remote.isBusy)
                    }
                }
                if remote.requests.count > 1 {
                    KHairline()
                    HStack {
                        Spacer()
                        KButton(String(localized: "Deny all \(remote.requests.count)"), kind: .ghost, size: .small) { Task { await remote.denyAll() } }
                            .disabled(remote.isBusy)
                    }
                }
                if remote.requests.count > 3 {
                    KExplanation(String(localized: "And \(remote.requests.count - 3) more. Requests you did not start go away by themselves after ten minutes."))
                }
            }
        }
    }

    @ViewBuilder private func choose(for request: RemoteRequest) -> some View {
        KSettingRow(String(localized: "An agent from elsewhere asks to use your Knode"), detail: request.who) { EmptyView() }
        if request.returnsToThisComputer {
            KWarningText(String(localized: "It returns to a program on that computer. Go on only if you just started it."))
        }
        ForEach(spaces) { space in
            KHairline()
            KSettingRow(space.name, icon: space.icon) {
                KDropdown(selection: Binding(
                    get: { remote.levels[space.url] ?? .none },
                    set: { remote.levels[space.url] = $0 }
                ), options: GrantLevel.allCases.map { KOption($0, $0.title, icon: $0.glyph) }, size: .small)
                    .frame(width: 170)
            }
        }
        KHairline()
        HStack(spacing: KSpace.x2) {
            KButton(String(localized: "Deny"), kind: .destructive, size: .small) { Task { await remote.deny(request) } }
                .disabled(remote.isBusy)
            Spacer()
            KButton(String(localized: "Cancel"), size: .small) { remote.forget() }
            KButton(String(localized: "Approve"), icon: .done, kind: .primary, size: .small) { Task { await remote.approve() } }
                .disabled(!remote.canApprove)
        }
    }
}

/// How to add the address to the agents people ask about.
private struct RemoteInstructions: View {
    var body: some View {
        KSettingsSection(String(localized: "Connect claude.ai or ChatGPT")) {
            HStack(alignment: .top, spacing: KSpace.x5) {
                guide("claude", "Claude", "https://claude.ai/settings/connectors", [
                    String(localized: "Open Settings > Connectors"), String(localized: "Choose Add custom connector"), String(localized: "Paste the address and connect"),
                ], note: String(localized: "It works on your phone too."))
                guide("chatgpt", "ChatGPT", "https://chatgpt.com", [
                    String(localized: "Turn on Developer mode in Settings"), String(localized: "Create an app"), String(localized: "Paste the address, with OAuth"),
                ], note: String(localized: "OpenAI decides which plans have it."))
            }
        }
    }

    private func guide(_ agent: String, _ name: String, _ address: String, _ steps: [String], note: String) -> some View {
        VStack(alignment: .leading, spacing: KSpace.x3) {
            HStack(spacing: KSpace.x3) {
                KTile(.agent(agent), size: 32)
                Text(name).font(KFont.ui(14, .semibold))
                Spacer(minLength: 0)
                KIconButton(.web, title: String(localized: "Open \(name)"), size: .small) {
                    if let url = URL(string: address) { NSWorkspace.shared.open(url) }
                }
            }
            ForEach(Array(steps.enumerated()), id: \.offset) { index, step in
                HStack(spacing: KSpace.x2) {
                    KStepNumber(number: index + 1, size: 20)
                    Text(step).font(KFont.ui(12.5)).fixedSize(horizontal: false, vertical: true)
                }
            }
            KExplanation(note)
        }
        .frame(maxWidth: .infinity, alignment: .topLeading)
    }
}
