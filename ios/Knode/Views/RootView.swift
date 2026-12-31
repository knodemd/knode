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
    @State private var leftLink = false
    @State private var compact: NavigationSplitViewColumn = .content
    @Environment(\.horizontalSizeClass) private var width

    var body: some View {
        @Bindable var model = model
        // Above the columns and not over them: their bars, with Back and Done, stay in reach.
        VStack(spacing: 0) {
            RecordingBar()
            UnsavedBar()
            columns
        }
        .background(Color.kBackground)
        .overlay(alignment: .bottom) { ToastView() }
        .onChange(of: model.sheet) { _, sheet in
            // An invitation opened from a link takes the place of the first run, which then goes on.
            if sheet == nil, !model.library.settings.welcomed { model.sheet = .welcome }
        }
        .sheet(item: $model.sheet) { sheet in
            Group {
                switch sheet {
                case .welcome: WelcomeView()
                case .settings: SettingsView()
                case .newSpace: NewSpaceView()
                case .record: RecordView()
                case .devices: SpaceSheet { DevicesScreen() }
                case .sharing: SpaceSheet { SharingScreen() }
                case .connect: ConnectView()
                case .space: SpaceSheet { SpaceSyncScreen(space: model.space) }
                case .people: SpaceSheet { PeopleScreen(space: model.space) }
                case .invitation: OpenInvitationView()
                }
            }
            .environment(model)
            .errorAlert(model)
            .knodeStyle()
        }
        .sheet(item: $model.moving) { MoveToProjectView(note: $0).environment(model).errorAlert(model).knodeStyle() }
        .offersToEndLinks(model)
        .errorAlert(model)
    }

    @ViewBuilder private var columns: some View {
        @Bindable var model = model
        NavigationSplitView(columnVisibility: $visibility, preferredCompactColumn: $compact) {
            SidebarView()
                .navigationSplitViewColumnWidth(min: 240, ideal: 280, max: 340)
        } content: {
            NoteListView(showsSpaces: visibility != .all)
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
        // While the window appears or turns, the split view opens or closes the sidebar by itself.
        .onChange(of: visibility) {
            let wanted: NavigationSplitViewVisibility = isWide ? .all : .doubleColumn
            if !hasSettled, visibility != wanted { visibility = wanted }
        }
        // From the start: a note may be open before the columns are.
        .onChange(of: model.route, initial: true) { _, route in
            if route != nil { compact = .detail } else if compact == .detail { compact = .content }
        }
        .onChange(of: model.path) { before, now in
            guard now.count < before.count, model.route != nil else { return }
            // Back from a link: the split view then says that the whole column closed.
            leftLink = true
            Task { leftLink = false }
        }
        .onChange(of: compact) { _, column in
            if leftLink, column != .detail, model.route != nil { compact = .detail; return }
            // Going back on an iPhone closes the note, so the same row opens it again.
            if column != .detail, model.route != nil { model.route = nil }
        }
        .onChange(of: model.searchesAsked) {
            guard width == .compact else { return }
            model.route = nil
            compact = .content
        }
        .onChange(of: model.section) { _, section in
            guard !model.sectionIsReplaced else { model.sectionIsReplaced = false; return }
            if section != nil, compact == .sidebar { compact = .content }
        }
    }
}

extension View {
    /// Shows the errors of the app over this screen. Every sheet has it too: an alert of the screen
    /// under a sheet does not show.
    func errorAlert(_ model: AppModel) -> some View { modifier(ErrorAlert(model: model)) }
}

private struct ErrorAlert: ViewModifier {
    let model: AppModel
    @State private var id = UUID()

    func body(content: Content) -> some View {
        content
            .onAppear { model.screens.append(id) }
            .onDisappear { model.screens.removeAll { $0 == id } }
            .alert(model.linksGoOn > 0 ? Text("\(model.linksGoOn) links go on working") : Text("Something went wrong"),
                   isPresented: Binding { model.error != nil && model.screens.last == id } set: { if !$0 { model.error = nil; model.linksGoOn = 0 } }) {
                Button("OK") {}
            } message: { Text(model.error ?? "") }
    }
}

/// What is said and its button, side by side; one under the other in the largest text sizes, where a
/// button beside text would split its word.
private struct Beside<Content: View>: View {
    var spacing: CGFloat = 10
    @ViewBuilder var content: Content
    @Environment(\.dynamicTypeSize) private var size

    var body: some View {
        let layout = size.isAccessibilitySize ? AnyLayout(VStackLayout(alignment: .leading, spacing: spacing)) : AnyLayout(HStackLayout(spacing: spacing))
        layout { content }
    }
}

/// Text that is not in its space yet, for as long as it is not.
private struct UnsavedBar: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        let stranded = model.stranded.count
        let waiting = model.unsaved.failed.count - stranded
        if stranded > 0 {
            Beside {
                Glyph(.show, points: 16, beside: .subheadline).foregroundStyle(Color.kMuted).accessibilityHidden(true)
                Text("\(stranded) texts were written in a space you can only read now.").font(KFont.text(.subheadline, .medium))
                    .frame(maxWidth: .infinity, alignment: .leading)
                Button("Copy") { model.copyStranded() }.font(KFont.text(.subheadline, .semibold))
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 8)
            .background(Color.kPanel)
            .accessibilityElement(children: .contain)
        }
        if waiting > 0 {
            Beside {
                Glyph(.warning, points: 16, beside: .subheadline).foregroundStyle(Color.kDanger).accessibilityHidden(true)
                Text("\(waiting) notes not saved yet. Your text is kept here.").font(KFont.text(.subheadline, .medium))
                    .frame(maxWidth: .infinity, alignment: .leading)
                Button("Try Again") { Task { await model.openNote?.save(); await model.retryUnsaved() } }.font(KFont.text(.subheadline, .semibold))
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 8)
            .background(Color.kPanel)
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("unsaved")
        }
    }
}

private struct NothingOpen: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        VStack(spacing: 14) {
            Glyph(.knode, points: 42).foregroundStyle(Color.kBrand)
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
    @Environment(\.dynamicTypeSize) private var size
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver

    var body: some View {
        ZStack {
            if let toast = model.toast {
                Beside(spacing: 14) {
                    Text(toast.message).font(KFont.text(.subheadline, .medium)).lineLimit(size.isAccessibilitySize ? 5 : 2)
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
                .padding(.vertical, size.isAccessibilitySize ? 14 : 0)
                .frame(minHeight: 48)
                .glassEffect(.regular.interactive(), in: .rect(cornerRadius: size.isAccessibilitySize ? 28 : 24))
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
