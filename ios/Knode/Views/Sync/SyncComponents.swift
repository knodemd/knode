import KnodeCore
import SwiftUI

extension SyncStatus {
    var glyph: KGlyph {
        switch self {
        case .localOnly: .`private`
        case .needsAttention, .over: .warning
        default: .cloud
        }
    }

    var title: LocalizedStringResource {
        switch self {
        case .localOnly: "On this device only"
        case .waiting: "Waiting for its turn"
        case .syncing: "Syncing"
        case .upToDate: "Up to date"
        case .incomplete: "Something is still to arrive"
        case .offline: "Offline"
        case .needsAttention: "Sync needs you"
        case .over: "Not synced any more"
        }
    }

    /// The sign in a list. A space that is up to date, or that does not sync, needs none.
    var sign: KGlyph? {
        switch self {
        case .localOnly, .upToDate: nil
        case .waiting, .syncing, .incomplete: .history
        case .offline: .cloud
        case .needsAttention, .over: .warning
        }
    }
}

/// How a space stands, as one quiet sign.
struct SyncSign: View {
    var status: SyncStatus

    var body: some View {
        if let sign = status.sign {
            Glyph(sign, points: 14, beside: .subheadline)
                .foregroundStyle(status.needsPerson ? Color.kDanger : Color.kMuted)
                .accessibilityLabel(Text(status.title))
        }
    }
}

extension SyncProgress {
    /// Of the download. What comes is still to be put in place when it ends.
    var fraction: Double { expected == 0 ? 0 : min(Double(received) / Double(expected), 1) }
    var isHere: Bool { expected > 0 && received >= expected }
    /// Changes while the round advances. Nothing says how far putting the notes in place is.
    var mark: UInt64 { isHere ? UInt64(Date.now.timeIntervalSinceReferenceDate) : received }
}

/// How far the notes that come are.
struct SyncProgressBar: View {
    var progress: SyncProgress

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            ProgressView(value: progress.fraction).tint(Color.kBrand)
            Group {
                if progress.isHere { Text("Putting your notes in place…") } else {
                    Text("\(size(progress.received)) of \(size(progress.expected)) · \(progress.fraction.formatted(.percent.precision(.fractionLength(0))))")
                }
            }
            .kMeta().monospacedDigit()
        }
        .animation(.linear(duration: 0.25), value: progress.fraction)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("sync-progress")
    }

    private func size(_ bytes: UInt64) -> String { Int64(bytes).formatted(.byteCount(style: .file)) }
}

/// The head of a screen: an icon, a few words and what they mean.
struct SyncHeading: View {
    var glyph: KGlyph
    var title: Text
    var message: Text
    var isUrgent = false

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Glyph(glyph, points: 35).foregroundStyle(isUrgent ? Color.kDanger : Color.kBrand).accessibilityHidden(true)
            title.font(KFont.text(.title3, .semibold)).accessibilityAddTraits(.isHeader)
            message.font(KFont.text(.subheadline)).foregroundStyle(Color.kMuted)
        }
        .fixedSize(horizontal: false, vertical: true)
        .padding(.vertical, 8)
        .accessibilityElement(children: .combine)
    }
}

/// A problem inside a form, beside what it is about.
struct ProblemRow: View {
    var problem: SyncProblem?
    /// Off for one that lasts, which is there when the screen opens.
    var comesIntoView = true
    @Environment(\.showInForm) private var show

    var body: some View {
        if let problem {
            HStack(alignment: .firstTextBaseline, spacing: 10) {
                // No connection mends itself: it is no alarm.
                Glyph(problem.isAway ? .cloud : .warning, points: 14, beside: .subheadline).foregroundStyle(problem.isAway ? Color.kMuted : Color.kDanger).accessibilityHidden(true)
                Text(problem.localizedDescription).font(KFont.text(.subheadline))
            }
            .fixedSize(horizontal: false, vertical: true)
            .accessibilityElement(children: .combine)
            .id(comesIntoView ? KForm<EmptyView>.problem : problem.localizedDescription)
            // Where it is seen: over the keyboard and the button at the bottom.
            .task(id: problem) {
                guard comesIntoView else { return }
                UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
                try? await Task.sleep(for: .milliseconds(350))
                if !Task.isCancelled { show?(KForm<EmptyView>.problem) }
            }
        }
    }
}

/// A button for something that asks a server: it shows that it is working, and what went wrong
/// stays on screen, in `problem`.
struct AsyncButton<Label: View>: View {
    var role: ButtonRole?
    @Binding var problem: SyncProblem?
    var action: @MainActor () async throws -> Void
    @ViewBuilder var label: Label
    @State private var isWorking = false

    init(role: ButtonRole? = nil, problem: Binding<SyncProblem?>, action: @escaping @MainActor () async throws -> Void, @ViewBuilder label: () -> Label) {
        self.role = role
        _problem = problem
        self.action = action
        self.label = label()
    }

    var body: some View {
        Button(role: role) {
            guard !isWorking else { return }
            isWorking = true
            problem = nil
            Task {
                do { try await action() } catch {
                    problem = SyncProblem(error)
                    AccessibilityNotification.Announcement(SyncProblem(error).localizedDescription).post()
                }
                isWorking = false
            }
        } label: {
            HStack(spacing: 10) {
                label
                if isWorking { ProgressView().controlSize(.small) }
            }
        }
        .disabled(isWorking)
    }
}

/// The code of an account, large enough to read over the phone.
struct AccountCode: View {
    var code: String

    var body: some View {
        Text(verbatim: code)
            .font(KFont.mono(.title2))
            .textSelection(.enabled)
            .minimumScaleFactor(0.5)
            .lineLimit(1)
            .frame(maxWidth: .infinity)
            .padding(.vertical, 14)
            .background(Color.kHighlight, in: .rect(cornerRadius: 12))
            // One letter at a time, as it is compared.
            .accessibilityLabel(code.map(String.init).joined(separator: " "))
    }
}

extension View {
    /// The bottom button of a sheet, over its form. One that `givesWay` hides while the person
    /// types, so that it never covers what the form itself asks for.
    func bottomButton(givesWay: Bool = false, @ViewBuilder _ button: () -> some View) -> some View {
        modifier(BottomButton(givesWay: givesWay, button: button()))
    }
}

private struct BottomButton<Button: View>: ViewModifier {
    let givesWay: Bool
    let button: Button
    @State private var types = false

    func body(content: Content) -> some View {
        content
            .safeAreaInset(edge: .bottom) {
                if !(givesWay && types) { button.padding(.horizontal, 28).padding(.vertical, 16).frame(maxWidth: 560) }
            }
            .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillShowNotification)) { _ in types = true }
            .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillHideNotification)) { _ in types = false }
    }
}
