import KnodeCore
import SwiftUI

/// The three columns of the app: where to look, the notes there, and the note. On an iPhone they
/// are three screens one after another, opening on the recent notes.
struct RootView: View {
    var body: some View {
        GeometryReader { ColumnsView(isWide: $0.size.width > 1_100) }
    }
}

private struct ColumnsView: View {
    /// Wide enough for the three columns, and not only the notes and the one being read.
    let isWide: Bool
    @Environment(AppModel.self) private var model
    @State private var visibility: NavigationSplitViewVisibility = .automatic
    @State private var hasSettled = false
    @State private var compact: NavigationSplitViewColumn = .content

    var body: some View {
        @Bindable var model = model
        NavigationSplitView(columnVisibility: $visibility, preferredCompactColumn: $compact) {
            SidebarView()
                .navigationSplitViewColumnWidth(min: 240, ideal: 280, max: 340)
        } content: {
            NoteListView(showsSpaces: !isWide)
                .navigationSplitViewColumnWidth(min: 300, ideal: 350, max: 440)
        } detail: {
            NavigationStack(path: $model.path) {
                Group {
                    if let route = model.route {
                        NoteScreen(route: route, model: model).id(route)
                    } else {
                        NothingOpen()
                    }
                }
                .navigationDestination(for: NoteRoute.self) { route in
                    NoteScreen(route: route, model: model).id(route)
                }
            }
        }
        .navigationSplitViewStyle(.balanced)
        .task(id: isWide) {
            visibility = isWide ? .all : .doubleColumn
            hasSettled = false
            try? await Task.sleep(for: .seconds(1))
            if !Task.isCancelled { hasSettled = true }
        }
        // While the window appears or turns, the split view closes the sidebar by itself.
        .onChange(of: visibility) {
            if isWide, !hasSettled, visibility != .all { visibility = .all }
        }
        .background(Color.kBackground)
        .overlay(alignment: .bottom) { ToastView() }
        .safeAreaInset(edge: .top, spacing: 0) { RecordingBar() }
        .onChange(of: model.route) { _, route in
            if route != nil { compact = .detail } else if compact == .detail { compact = .content }
        }
        .onChange(of: compact) { _, column in
            // Going back on an iPhone closes the note, so the same row opens it again.
            if column != .detail, model.route != nil { model.route = nil }
        }
        .onChange(of: model.section) { _, section in
            if section != nil, compact == .sidebar { compact = .content }
        }
        .sheet(item: $model.sheet) { sheet in
            Group {
                switch sheet {
                case .welcome: WelcomeView()
                case .settings: SettingsView()
                case .newSpace: NewSpaceView()
                case .record: RecordView()
                }
            }
            .environment(model)
            .knodeStyle()
        }
        .alert("Something went wrong", isPresented: Binding { model.error != nil } set: { if !$0 { model.error = nil } }) {
            Button("OK") {}
        } message: { Text(model.error ?? "") }
    }
}

private struct NothingOpen: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        VStack(spacing: 14) {
            KIcon(.knode, points: 42, color: .kIndigo)
            Text("Pick a note, or start one").foregroundStyle(Color.kMuted)
            Button { model.newNote() } label: { KLabel("New Note", glyph: .edit) }.buttonStyle(.glass)
        }
        .accessibilityElement(children: .contain)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Color.kBackground)
    }
}

/// What just happened, with Undo while it can still be taken back in one tap.
struct ToastView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver

    var body: some View {
        ZStack {
            if let toast = model.toast {
                HStack(spacing: 14) {
                    Text(toast.message).font(KFont.text(.subheadline, .medium)).lineLimit(2)
                    if let undo = toast.undo {
                        Button("Undo") {
                            model.toast = nil
                            Task { await undo() }
                        }
                        .font(KFont.text(.subheadline, .bold))
                        .foregroundStyle(Color.kAccent)
                        .accessibilityIdentifier("toast-undo")
                    }
                }
                .padding(.horizontal, 20)
                .frame(minHeight: 48)
                .glassEffect(.regular.interactive(), in: .capsule)
                .padding(.horizontal, 20)
                .padding(.bottom, 64)
                .transition(reduceMotion ? .opacity : .move(edge: .bottom).combined(with: .opacity))
                .task(id: toast.id) {
                    // VoiceOver needs longer to reach the button.
                    try? await Task.sleep(for: .seconds(voiceOver ? 20 : 6))
                    if !Task.isCancelled, model.toast?.id == toast.id { model.toast = nil }
                }
            }
        }
        .animation(.spring(duration: 0.35, bounce: 0), value: model.toast?.id)
    }
}
