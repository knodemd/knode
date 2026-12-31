import KnodeCore
import PhotosUI
import SwiftUI
import UniformTypeIdentifiers

/// The note as it is written: its title, its Markdown and the bar with what is hard to type.
struct NoteEditor: View {
    @Bindable var note: NoteModel
    var editor: EditorController
    @State private var picking = false
    @State private var importing = false
    @State private var photographing = false
    @State private var photos: [PhotosPickerItem] = []
    @State private var suggestions: [SearchHit] = []
    @State private var pictures: [String: UIImage] = [:]
    @ScaledMetric private var key = 44
    @Environment(AppModel.self) private var model

    /// The start of the line that is this far down the text.
    static func lineStart(near place: Double, in text: String) -> Int {
        let text = text as NSString
        return text.lineRange(for: NSRange(location: min(Int(place * Double(text.length)), text.length), length: 0)).location
    }

    var body: some View {
        MarkdownTextView(
            title: note.title, text: note.body, pictures: pictures, controller: editor,
            onTitle: { note.title = $0 }, onType: { note.type($0, over: $1) }, onComposing: { note.isComposing = $0 }, onFiles: { attach($0.map { FileToAdd($0) }) }
        )
        .ignoresSafeArea(.container, edges: .top)
        .frame(maxWidth: 720)
        .frame(maxWidth: .infinity)
        .safeAreaInset(edge: .bottom) {
            VStack(spacing: 8) { AddingFiles(count: note.adding); bar }.padding(.horizontal, 12).padding(.bottom, 8)
        }
        .photosPicker(isPresented: $picking, selection: $photos, matching: .any(of: [.images, .videos]))
        .onChange(of: photos) { _, items in
            guard !items.isEmpty else { return }
            photos = []
            attach(items.map { item in
                FileToAdd(name: nil) {
                    guard let file = try? await item.loadTransferable(type: PickedFile.self) else { throw FileProblem.unread }
                    return file.url
                }
            })
        }
        .fileImporter(isPresented: $importing, allowedContentTypes: [.item], allowsMultipleSelection: true) { result in
            switch result {
            case .success(let urls): attach(urls.map { url in
                FileToAdd(name: url.lastPathComponent) {
                    guard let copy = await Task.detached(operation: { PickedFile.copy(url) }).value else { throw FileProblem.unread }
                    return copy
                }
            })
            case .failure(let error): model.show(error)
            }
        }
        .fullScreenCover(isPresented: $photographing) {
            CameraView { file in photographing = false; if let file { attach([FileToAdd(file)]) } }.ignoresSafeArea()
        }
        .task {
            // A new note starts at its title; one that has it, at its text.
            if let place = note.editFrom { note.editFrom = nil; editor.focus(at: place) } else if note.title.isEmpty { editor.focusTitle() } else { editor.focus(at: note.place.map { Self.lineStart(near: $0, in: note.body) }) }
        }
        .task(id: note.attachments) { await loadPictures() }
        .task(id: editor.linkQuery) {
            guard let query = editor.linkQuery, !query.isEmpty else { suggestions = []; return }
            let found = (try? await note.store.search(query, limit: 8)) ?? []
            if !Task.isCancelled { suggestions = found.filter { $0.node.id != note.node?.id } }
        }
    }

    @ViewBuilder private var bar: some View {
        // As wide as its buttons, in the middle; it scrolls only where they do not fit.
        ViewThatFits(in: .horizontal) {
            keys
            ScrollView(.horizontal, showsIndicators: false) { keys }.scrollBounceBehavior(.basedOnSize, axes: .horizontal)
        }
        .fixedSize(horizontal: false, vertical: true)
        .glassEffect(.regular, in: .capsule)
        .clipShape(.capsule)
        .buttonStyle(.plain)
    }

    private var keys: some View {
            HStack(spacing: 2) {
                if editor.linkQuery != nil {
                    ForEach(suggestions, id: \.node.id) { hit in
                        Button { editor.completeLink(hit.node.title) } label: {
                            Label { Text(hit.node.title).font(KFont.text(.subheadline, .medium)).lineLimit(1) } icon: { Glyph(.link, points: 14) }
                                .padding(.horizontal, 14).frame(height: key)
                        }
                    }
                    if suggestions.isEmpty {
                        Text("Type the title of a note to link it").font(KFont.text(.subheadline)).foregroundStyle(Color.kMuted).padding(.horizontal, 14).frame(height: key)
                    }
                } else {
                    button("Heading", .heading) { editor.line("## ") }
                    button("Bold", .bold) { editor.wrap("**") }
                    button("List", .list) { editor.line("- ") }
                    button("Task", .tasks) { editor.line("- [ ] ") }
                    button("Link to a note", .link) { editor.focus(); editor.insert("[[") }
                    Menu {
                        Button { picking = true } label: { KLabel("Photo or Video", glyph: .image) }
                        if UIImagePickerController.isSourceTypeAvailable(.camera) {
                            Button { photographing = true } label: { KLabel("Take Photo", glyph: .focus) }
                        }
                        Button { importing = true } label: { KLabel("File", glyph: .file) }
                    } label: { Glyph(.attach).frame(width: key + 4, height: key).contentShape(.rect) }
                        .accessibilityLabel("Attach")
                    if editor.isFocused || editor.isTitleFocused {
                        button("Hide keyboard", .down) { editor.endEditing() }
                    }
                }
            }
            .padding(.horizontal, 6)
    }

    private func loadPictures() async {
        var found: [String: UIImage] = [:]
        for attachment in note.attachments where attachment.mediaType.hasPrefix("image/") {
            if let picture = pictures[attachment.name] { found[attachment.name] = picture; continue }
            guard let file = try? await note.store.file(of: attachment) else { continue }
            found[attachment.name] = await Task.detached { Thumbnail.of(file, pixels: 1_400, scale: 2) }.value
        }
        if !Task.isCancelled, found != pictures { pictures = found }
    }

    private func button(_ title: LocalizedStringKey, _ glyph: KGlyph, action: @escaping () -> Void) -> some View {
        Button(action: action) { Glyph(glyph).frame(width: key + 4, height: key).contentShape(.rect) }
            .accessibilityLabel(title)
    }

    private func attach(_ files: [FileToAdd]) {
        guard !files.isEmpty else { return }
        Task { editor.insertBlock(await note.attach(files)) }
    }
}

/// Says that files are on their way into the note.
struct AddingFiles: View {
    let count: Int
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        ZStack {
            if count > 0 {
                HStack(spacing: 10) {
                    ProgressView()
                    Text("Adding \(count) files…").font(KFont.text(.subheadline, .medium))
                }
                .padding(.horizontal, 20)
                .padding(.vertical, 8)
                .frame(minHeight: 44)
                .glassEffect(.regular, in: .capsule)
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("adding-files")
                .transition(.opacity)
            }
        }
        .animation(reduceMotion ? nil : .easeOut(duration: 0.2), value: count > 0)
    }
}

enum FileProblem: LocalizedError {
    case unread
    var errorDescription: String? { String(localized: "It couldn't be read. If it is in iCloud, check the connection and try again.") }
}

/// A file from the photo library or from Files, copied where the app can read it for as long as it
/// needs.
struct PickedFile: Transferable {
    var url: URL

    static var transferRepresentation: some TransferRepresentation {
        FileRepresentation(importedContentType: .movie) { try received($0) }
        FileRepresentation(importedContentType: .image) { try received($0) }
    }

    private static func received(_ file: ReceivedTransferredFile) throws -> PickedFile {
        guard let copy = copy(file.file) else { throw StoreError.other(file.file.lastPathComponent) }
        return PickedFile(url: copy)
    }

    nonisolated static func copy(_ url: URL) -> URL? {
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        let folder = FileManager.default.temporaryDirectory.appending(path: "Picked/\(UUID().uuidString)", directoryHint: .isDirectory)
        let copy = folder.appending(path: url.lastPathComponent)
        do {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            try FileManager.default.copyItem(at: url, to: copy)
            return copy
        } catch { return nil }
    }
}

/// The camera of the system, for one photo.
private struct CameraView: UIViewControllerRepresentable {
    var done: (URL?) -> Void

    func makeCoordinator() -> Coordinator { Coordinator(done: done) }

    func makeUIViewController(context: Context) -> UIImagePickerController {
        let picker = UIImagePickerController()
        picker.sourceType = .camera
        picker.delegate = context.coordinator
        return picker
    }

    func updateUIViewController(_ picker: UIImagePickerController, context: Context) {}

    final class Coordinator: NSObject, UIImagePickerControllerDelegate, UINavigationControllerDelegate {
        let done: (URL?) -> Void
        init(done: @escaping (URL?) -> Void) { self.done = done }

        func imagePickerControllerDidCancel(_ picker: UIImagePickerController) { done(nil) }

        func imagePickerController(_ picker: UIImagePickerController, didFinishPickingMediaWithInfo info: [UIImagePickerController.InfoKey: Any]) {
            guard let data = (info[.originalImage] as? UIImage)?.jpegData(compressionQuality: 0.9) else { return done(nil) }
            let name = Date.now.formatted(.verbatim("\(year: .defaultDigits)-\(month: .twoDigits)-\(day: .twoDigits) \(hour: .twoDigits(clock: .twentyFourHour, hourCycle: .zeroBased)).\(minute: .twoDigits).\(second: .twoDigits)", timeZone: .current, calendar: .current))
            let file = FileManager.default.temporaryDirectory.appending(path: "Photo \(name).jpg")
            // One that could not be written is said when it is read.
            try? data.write(to: file)
            done(file)
        }
    }
}
