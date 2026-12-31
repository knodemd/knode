import AVFoundation
import AVKit
import KnodeCore
import PDFKit
import QuickLook
import QuickLookThumbnailing
import SwiftUI
import UniformTypeIdentifiers

/// An attachment where the note shows it: a picture, a player, the first page of a PDF, or a row
/// for any other file. All of them open whole with a tap.
struct AttachmentView: View {
    var attachment: Attachment
    var store: SpaceStore
    /// Takes it out of the note, where the note can be changed.
    var remove: (() -> Void)?
    @State private var removing = false
    @State private var file: URL?
    @State private var isMissing = false
    /// Being brought from another device, which happens when the note is on screen.
    @State private var isComing = false
    @Environment(AppModel.self) private var model
    @State private var preview: URL?
    @State private var thumbnail: UIImage?
    @Environment(\.displayScale) private var scale

    private var type: UTType { UTType(mimeType: attachment.mediaType) ?? UTType(filenameExtension: (attachment.name as NSString).pathExtension) ?? .data }

    var body: some View {
        content
            .contextMenu {
                if let file { Button { preview = file } label: { KLabel("Open", glyph: .show) } }
                if let remove {
                    Button(role: .destructive) { if file == nil { removing = true } else { remove() } } label: { KLabel("Remove", glyph: .delete) }
                        .tint(.red)
                }
            }
            .confirmationDialog("Remove “\(attachment.name)” from the note?", isPresented: $removing, titleVisibility: .visible) {
                Button("Remove", role: .destructive) { remove?() }
            } message: { Text("The file is not on this device, so this can't be undone here.") }
            .quickLookPreview($preview)
            .task(id: attachment.hash) {
                do {
                    file = try await store.file(of: attachment)
                    if file == nil {
                        isMissing = true
                        await bring()
                    }
                    isMissing = file == nil
                    if let file, type.conforms(to: .image) || type.conforms(to: .pdf) { await makeThumbnail(file) }
                } catch { isMissing = true }
            }
    }

    @ViewBuilder private var content: some View {
        if let file, type.conforms(to: .audio) {
            AudioPlayerView(url: file, name: attachment.name)
        } else if let file, type.conforms(to: .movie) {
            VideoView(url: file)
        } else if type.conforms(to: .image) || type.conforms(to: .pdf), !isMissing {
            Button { preview = file } label: {
                if let thumbnail {
                    Image(uiImage: thumbnail).resizable().scaledToFit()
                        .frame(maxHeight: 520)
                        .clipShape(.rect(cornerRadius: 12))
                        .overlay { RoundedRectangle(cornerRadius: 12).stroke(Color.kLine, lineWidth: 1) }
                } else {
                    RoundedRectangle(cornerRadius: 12).fill(Color.kPanel).frame(height: 180)
                }
            }
            .buttonStyle(.plain)
            .accessibilityLabel(attachment.name)
            .accessibilityHint("Opens it whole")
        } else {
            Button { preview = file } label: {
                HStack(spacing: 14) {
                    Glyph(.file, points: 24.5).foregroundStyle(Color.kBrand).accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 3) {
                        Text(attachment.name).font(KFont.text(.callout, .medium)).lineLimit(2)
                        Text(isComing ? String(localized: "On its way to this device…") : isMissing ? String(localized: "Not on this device") : Int64(clamping: attachment.size).formatted(.byteCount(style: .file)))
                            .kMeta()
                    }
                    Spacer(minLength: 0)
                }
                .padding(14)
                .background(Color.kPanel, in: .rect(cornerRadius: 12))
                .overlay { RoundedRectangle(cornerRadius: 12).stroke(Color.kLine, lineWidth: 1) }
            }
            .buttonStyle(.plain)
            .disabled(file == nil)
        }
    }

    private func bring() async {
        guard model.sync.carrier(of: model.space.id) != nil else { return }
        isComing = true
        defer { isComing = false }
        if (try? await model.sync.fetchFile(attachment.hash, of: model.space.id)) == true { file = try? await store.file(of: attachment) }
    }

    private func makeThumbnail(_ file: URL) async {
        let request = QLThumbnailGenerator.Request(fileAt: file, size: CGSize(width: 680, height: 900), scale: min(scale, 2), representationTypes: .thumbnail)
        if let made = try? await QLThumbnailGenerator.shared.generateBestRepresentation(for: request) {
            thumbnail = made.uiImage
        } else {
            isMissing = true
        }
    }
}

/// Plays a voice note or any audio file inside the note.
struct AudioPlayerView: View {
    var url: URL
    var name: String
    @State private var player: AVPlayer
    @State private var isPlaying = false
    @State private var position = 0.0
    @State private var duration = 0.0
    @Environment(AppModel.self) private var model
    @ScaledMetric private var side = 44

    /// Playing takes the audio of the device from the microphone, so not while it records.
    private var isRecording: Bool { model.recorder.phase != .idle }

    init(url: URL, name: String) {
        self.url = url
        self.name = name
        _player = State(initialValue: AVPlayer(url: url))
    }

    var body: some View {
        HStack(spacing: 14) {
            Button { toggle() } label: {
                Glyph(isPlaying ? .pause : .play, points: 17.5)
                    .foregroundStyle(Color.kOnAccent)
                    .frame(width: side, height: side)
                    .background(Color.kAccent.opacity(isRecording ? 0.4 : 1), in: .circle)
            }
            .buttonStyle(.plain)
            .disabled(isRecording)
            .accessibilityHint(Text("You can play it when the recording ends."), isEnabled: isRecording)
            .accessibilityLabel(isPlaying ? "Pause" : "Play")
            VStack(spacing: 4) {
                Slider(value: Binding { position } set: { position = $0; seek($0) }, in: 0...max(duration, 0.1))
                    .tint(Color.kBrand)
                    .accessibilityLabel(name)
                    .accessibilityValue(Text(Duration.seconds(position), format: .time(pattern: .minuteSecond)))
                HStack {
                    Text(Duration.seconds(position), format: .time(pattern: .minuteSecond))
                    Spacer()
                    Text(Duration.seconds(duration), format: .time(pattern: .minuteSecond))
                }
                .kMeta()
                .monospacedDigit()
                .accessibilityHidden(true)
            }
        }
        .padding(14)
        .background(Color.kPanel, in: .rect(cornerRadius: 12))
        .overlay { RoundedRectangle(cornerRadius: 12).stroke(Color.kLine, lineWidth: 1) }
        .task {
            duration = (try? await AVURLAsset(url: url).load(.duration).seconds).flatMap { $0.isFinite ? $0 : nil } ?? 0
        }
        .task(id: isPlaying) {
            while isPlaying, !Task.isCancelled {
                position = min(player.currentTime().seconds, duration)
                if duration > 0, position >= duration - 0.05 { isPlaying = false; position = 0; seek(0); player.pause() }
                try? await Task.sleep(for: .milliseconds(100))
            }
        }
        .onChange(of: isRecording) { if isRecording { player.pause(); isPlaying = false } }
        .onDisappear { player.pause(); isPlaying = false }
    }

    private func toggle() {
        if isPlaying { player.pause() } else {
            try? AVAudioSession.sharedInstance().setCategory(.playback, mode: .spokenAudio)
            try? AVAudioSession.sharedInstance().setActive(true)
            player.play()
        }
        isPlaying.toggle()
    }

    private func seek(_ seconds: Double) {
        player.seek(to: CMTime(seconds: seconds, preferredTimescale: 600), toleranceBefore: .zero, toleranceAfter: .zero)
    }
}

private struct VideoView: View {
    var url: URL
    @State private var player: AVPlayer
    @State private var ratio = 16.0 / 9

    init(url: URL) {
        self.url = url
        _player = State(initialValue: AVPlayer(url: url))
    }

    var body: some View {
        VideoPlayer(player: player)
            .aspectRatio(ratio, contentMode: .fit)
            .frame(maxHeight: 520)
            .clipShape(.rect(cornerRadius: 12))
            .task {
                guard let track = try? await AVURLAsset(url: url).loadTracks(withMediaType: .video).first,
                      let (size, transform) = try? await track.load(.naturalSize, .preferredTransform) else { return }
                let shown = size.applying(transform)
                if shown.height != 0 { ratio = abs(shown.width / shown.height) }
            }
            .onDisappear { player.pause() }
    }
}
