import AppKit
import AVFoundation
import Observation
import SwiftUI

/// A moment of a recording as a transcript writes it, `HH:MM:SS`, and as a link says it:
/// `[[Transcript of the meeting#00:12:03]]`.
enum Moment {
    static let scheme = "knode-moment"

    static func text(_ milliseconds: Int) -> String {
        let seconds = max(milliseconds, 0) / 1000
        return String(format: "%02d:%02d:%02d", seconds / 3600, seconds / 60 % 60, seconds % 60)
    }

    static func milliseconds(_ text: some StringProtocol) -> Int? {
        let parts = text.split(separator: ":", omittingEmptySubsequences: false)
        guard parts.count == 3, parts.allSatisfy({ $0.count >= 2 && $0.allSatisfy(\.isASCII) }) else { return nil }
        let numbers = parts.compactMap { Int($0) }
        guard numbers.count == 3, numbers.allSatisfy({ $0 >= 0 }), numbers[1] < 60, numbers[2] < 60 else { return nil }
        return ((numbers[0] * 60 + numbers[1]) * 60 + numbers[2]) * 1000
    }

    /// The title a link names and the moment after its `#`, if it has one.
    static func split(_ link: String) -> (title: String, milliseconds: Int?) {
        guard let hash = link.lastIndex(of: "#"), let moment = milliseconds(link[link.index(after: hash)...]) else { return (link, nil) }
        return (String(link[..<hash]), moment)
    }

    /// The moment a link in the preview of a transcript leads to.
    static func milliseconds(of url: URL) -> Int? {
        guard url.scheme == scheme else { return nil }
        return milliseconds(url.absoluteString.dropFirst(scheme.count + 1))
    }

    /// The time of a turn of a transcript, `**Me** (00:12:03): …`, made a link that plays it.
    static func linked(_ paragraph: String) -> String {
        guard let match = paragraph.prefixMatch(of: #/\*\*.+?\*\* \((\d\d+:\d\d:\d\d)\): /#), milliseconds(match.1) != nil else { return paragraph }
        return paragraph.replacingCharacters(in: match.1.startIndex..<match.1.endIndex, with: "[\(match.1)](\(scheme):\(match.1))")
    }
}

/// The audio of a recording, to play from a moment.
struct PlayableAudio: Sendable {
    /// Its tracks, played together. Their names say what they are; the files may have none.
    var tracks: [(name: String, url: URL)]

    /// The kind of the node a transcript is (`recordings::TRANSCRIPT_KIND`).
    static let transcriptKind = "transcript"
}

/// Plays a recording from any moment, its tracks together. The audio is only opened to play it.
@MainActor
@Observable
final class RecordingPlayer {
    private(set) var isPlaying = false
    private(set) var position = 0
    private(set) var duration = 0
    private(set) var isReady = false
    var errorMessage: String?

    @ObservationIgnored private let player = AVPlayer()
    @ObservationIgnored private var observer: Any?
    @ObservationIgnored private var folder: URL?
    @ObservationIgnored private var ended: Task<Void, Never>?

    /// Opens the audio. The files of a space have no extension, so each is read through a link
    /// that has its name's.
    func load(_ audio: PlayableAudio) async {
        close()
        let folder = FileManager.default.temporaryDirectory.appending(path: "Knode Playing/\(UUID().uuidString)", directoryHint: .isDirectory)
        self.folder = folder
        do {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
            let composition = AVMutableComposition()
            for (index, track) in audio.tracks.enumerated() {
                let link = folder.appending(path: "\(index)-\((track.name as NSString).lastPathComponent)")
                try FileManager.default.createSymbolicLink(at: link, withDestinationURL: track.url)
                let asset = AVURLAsset(url: link)
                guard let source = try await asset.loadTracks(withMediaType: .audio).first else { continue }
                let range = try await source.load(.timeRange)
                try composition.addMutableTrack(withMediaType: .audio, preferredTrackID: kCMPersistentTrackID_Invalid)?
                    .insertTimeRange(range, of: source, at: .zero)
            }
            guard composition.duration.seconds > 0 else { throw TranscriptionError.unreadableAudio(String(localized: "the file has no audio")) }
            duration = Int(composition.duration.seconds * 1000)
            let item = AVPlayerItem(asset: composition.copy() as? AVComposition ?? composition)
            player.replaceCurrentItem(with: item)
            observer = player.addPeriodicTimeObserver(forInterval: CMTime(value: 1, timescale: 4), queue: .main) { [weak self] time in
                MainActor.assumeIsolated {
                    guard let self, self.isPlaying, time.isNumeric else { return }
                    self.position = Int(time.seconds * 1000)
                }
            }
            ended = Task { [weak self] in
                for await _ in NotificationCenter.default.notifications(named: AVPlayerItem.didPlayToEndTimeNotification, object: item).map({ _ in () }) {
                    self?.isPlaying = false
                    self?.seek(to: 0)
                }
            }
            isReady = true
        } catch is CancellationError {
            close()
        } catch {
            close()
            errorMessage = String(localized: "The audio could not be opened: \(error.localizedDescription)")
        }
    }

    func seek(to milliseconds: Int) {
        position = min(max(milliseconds, 0), duration)
        player.seek(to: CMTime(value: Int64(position), timescale: 1000), toleranceBefore: .zero, toleranceAfter: .zero)
    }

    func play(from milliseconds: Int) {
        guard isReady else { return }
        seek(to: milliseconds)
        play()
    }

    func play() {
        guard isReady else { return }
        player.play()
        isPlaying = true
    }

    func pause() {
        player.pause()
        isPlaying = false
    }

    func close() {
        pause()
        if let observer { player.removeTimeObserver(observer) }
        observer = nil
        ended?.cancel()
        ended = nil
        player.replaceCurrentItem(with: nil)
        if let folder { try? FileManager.default.removeItem(at: folder) }
        folder = nil
        isReady = false
        position = 0
        duration = 0
        errorMessage = nil
    }
}

/// The bar that plays a recording, over its note or its transcript.
struct RecordingPlayerBar: View {
    let player: RecordingPlayer
    /// Copies a link to the moment it is at, for another note.
    var copyLink: ((Int) -> Void)?
    @Environment(\.kTheme) private var theme

    var body: some View {
        HStack(spacing: KSpace.x3) {
            KIconButton(player.isPlaying ? .pause : .play, title: player.isPlaying ? String(localized: "Pause") : String(localized: "Play"), size: .small) {
                player.isPlaying ? player.pause() : player.play()
            }
            Text(Moment.text(player.position)).font(KFont.mono(12)).foregroundStyle(theme.fg)
            track
            Text(Moment.text(player.duration)).font(KFont.mono(12)).foregroundStyle(theme.muted)
            if let copyLink {
                KIconButton(.link, title: String(localized: "Copy a link to this moment"), size: .small) { copyLink(player.position) }
            }
        }
        .padding(.horizontal, 28)
        .padding(.vertical, KSpace.x2)
        .background(theme.panel)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Recording")
    }

    private var track: some View {
        GeometryReader { geo in
            KProgress(value: player.duration > 0 ? Double(player.position) / Double(player.duration) : 0)
                .frame(maxHeight: .infinity)
                .contentShape(Rectangle())
                .gesture(DragGesture(minimumDistance: 0).onChanged { value in
                    player.seek(to: Int(min(max(value.location.x / max(geo.size.width, 1), 0), 1) * Double(player.duration)))
                })
        }
        .frame(height: 20)
        .accessibilityElement()
        .accessibilityLabel("Position")
        .accessibilityValue(Moment.text(player.position))
        .accessibilityAdjustableAction { direction in
            player.seek(to: player.position + (direction == .increment ? 10_000 : -10_000))
        }
    }
}

extension EnvironmentValues {
    /// Plays the recording of the note shown from a moment; `nil` when it has none.
    @Entry var playMoment: (@MainActor (Int) -> Void)?
}
