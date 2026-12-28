@preconcurrency import AVFoundation
import SwiftUI

/// The camera, looking for a QR. Where it can't be used it says why, and what to do.
struct CodeScanner: View {
    /// Gets each QR it sees.
    var found: @MainActor (String) -> Void
    @Environment(\.openURL) private var openURL
    @Environment(\.scenePhase) private var phase
    @State private var access = AVCaptureDevice.authorizationStatus(for: .video)

    private static var hasCamera: Bool { AVCaptureDevice.default(for: .video) != nil }

    var body: some View {
        ZStack {
            if !Self.hasCamera {
                message(.warning, "There is no camera to use here", "Copy the code on your Mac and paste it below.")
            } else if access == .authorized {
                CameraView(found: found)
                    .overlay { RoundedRectangle(cornerRadius: 28).stroke(.white.opacity(0.9), lineWidth: 3).padding(44) }
                    .accessibilityElement()
                    .accessibilityLabel("Camera")
                    .accessibilityHint("Point it at the code on your Mac")
            } else if access == .notDetermined {
                Color.kPanel
            } else {
                message(.`private`, "Knode can't use the camera", "Allow it in the Settings app, or paste the code below.") {
                    Button("Open Settings") { if let url = URL(string: UIApplication.openSettingsURLString) { openURL(url) } }
                        .font(KFont.text(.body, .semibold)).frame(minHeight: 44)
                }
            }
        }
        .frame(maxWidth: .infinity)
        .frame(minHeight: 220)
        .background(Color.kPanel)
        .clipShape(.rect(cornerRadius: 24))
        .overlay { RoundedRectangle(cornerRadius: 24).stroke(Color.kLine) }
        .task {
            guard Self.hasCamera, access == .notDetermined else { return }
            _ = await AVCaptureDevice.requestAccess(for: .video)
            access = AVCaptureDevice.authorizationStatus(for: .video)
        }
        .onChange(of: phase) { _, phase in if phase == .active { access = AVCaptureDevice.authorizationStatus(for: .video) } }
    }

    private func message(_ glyph: KGlyph, _ title: LocalizedStringKey, _ text: LocalizedStringKey, @ViewBuilder action: () -> some View = { EmptyView() }) -> some View {
        VStack(spacing: 10) {
            Glyph(glyph, points: 28).foregroundStyle(Color.kMuted).accessibilityHidden(true)
            Text(title).font(KFont.text(.body, .semibold))
            Text(text).font(KFont.text(.subheadline)).foregroundStyle(Color.kMuted)
            action()
        }
        .multilineTextAlignment(.center)
        .fixedSize(horizontal: false, vertical: true)
        .padding(24)
    }
}

private struct CameraView: UIViewRepresentable {
    var found: @MainActor (String) -> Void

    func makeCoordinator() -> Scanner { Scanner() }

    func makeUIView(context: Context) -> PreviewView {
        let view = PreviewView()
        view.preview.videoGravity = .resizeAspectFill
        view.preview.session = context.coordinator.session
        context.coordinator.found = found
        context.coordinator.start(view.preview)
        return view
    }

    func updateUIView(_ view: PreviewView, context: Context) { context.coordinator.found = found }

    /// A square, or less on a low screen.
    func sizeThatFits(_ proposal: ProposedViewSize, uiView: PreviewView, context: Context) -> CGSize? {
        let width = proposal.width ?? 320
        return CGSize(width: width, height: min(width, 340))
    }

    static func dismantleUIView(_ view: PreviewView, coordinator: Scanner) { coordinator.stop() }

    final class PreviewView: UIView {
        override class var layerClass: AnyClass { AVCaptureVideoPreviewLayer.self }
        var preview: AVCaptureVideoPreviewLayer { layer as! AVCaptureVideoPreviewLayer }
    }
}

/// Runs the camera while its view is on screen. It keeps no picture.
@MainActor
private final class Scanner: NSObject, AVCaptureMetadataOutputObjectsDelegate {
    let session = AVCaptureSession()
    var found: (@MainActor (String) -> Void)?
    private let queue = DispatchQueue(label: "md.knode.scanner")
    private var turns: AVCaptureDevice.RotationCoordinator?
    private var turning: NSKeyValueObservation?
    private weak var preview: AVCaptureVideoPreviewLayer?
    private var last: String?

    func start(_ preview: AVCaptureVideoPreviewLayer) {
        guard let camera = AVCaptureDevice.default(for: .video), let input = try? AVCaptureDeviceInput(device: camera), session.canAddInput(input) else { return }
        let output = AVCaptureMetadataOutput()
        session.beginConfiguration()
        session.addInput(input)
        if session.canAddOutput(output) {
            session.addOutput(output)
            output.setMetadataObjectsDelegate(self, queue: .main)
            if output.availableMetadataObjectTypes.contains(.qr) { output.metadataObjectTypes = [.qr] }
        }
        session.commitConfiguration()
        self.preview = preview
        let turns = AVCaptureDevice.RotationCoordinator(device: camera, previewLayer: preview)
        self.turns = turns
        turning = turns.observe(\.videoRotationAngleForHorizonLevelPreview, options: [.initial, .new]) { [weak self] _, change in
            guard let angle = change.newValue else { return }
            Task { @MainActor in
                if let connection = self?.preview?.connection, connection.isVideoRotationAngleSupported(angle) { connection.videoRotationAngle = angle }
            }
        }
        // Starting blocks for a moment.
        queue.async { [session] in session.startRunning() }
    }

    func stop() {
        found = nil
        turning = nil
        queue.async { [session] in session.stopRunning() }
    }

    nonisolated func metadataOutput(_ output: AVCaptureMetadataOutput, didOutput objects: [AVMetadataObject], from connection: AVCaptureConnection) {
        let text = objects.lazy.compactMap { ($0 as? AVMetadataMachineReadableCodeObject)?.stringValue }.first
        MainActor.assumeIsolated {
            // The same one is seen many times a second.
            guard let text, text != last else { return }
            last = text
            found?(text)
        }
    }
}
