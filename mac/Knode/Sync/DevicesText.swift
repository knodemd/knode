import CoreImage
import CoreImage.CIFilterBuiltins
import Foundation

/// What the app says about devices.
enum DevicesText {
    /// What to do before a device can be connected, in the app's words for what it knows.
    static func advice(of host: DevicesHost) -> String {
        CoreText.text("error.devices_\(host.readiness)", fallback: host.advice ?? String(localized: "Something went wrong"))
    }

    static func error(_ error: any Error) -> String { SyncText.error(error) }
    static func error(kind: String?, message: String?) -> String { SyncText.error(kind: kind, message: message) }

    /// The two halves of the number, easier to compare.
    static func spaced(_ number: String) -> String {
        number.count == 6 ? "\(number.prefix(3)) \(number.suffix(3))" : number
    }

    /// Time left as minutes and seconds.
    static func left(until end: Date, now: Date = .now) -> String {
        Duration.seconds(max(0, end.timeIntervalSince(now).rounded())).formatted(.time(pattern: .minuteSecond))
    }

    static func seen(_ device: DeviceList.Device, now: Date = .now) -> String {
        let seen = Date(timeIntervalSince1970: TimeInterval(device.lastSeenAt))
        // The devices that are on say so every few minutes.
        if now.timeIntervalSince(seen) < 120 { return String(localized: "Seen just now") }
        return String(localized: "Last seen \(SyncText.ago(milliseconds: device.lastSeenAt * 1000))")
    }

    /// The drawing of a device, by what people and systems call them.
    static func glyph(of name: String) -> KGlyph {
        let name = name.lowercased()
        func has(_ words: String...) -> Bool { words.contains { name.contains($0) } }
        if has("ipad", "tablet") { return .tablet }
        if has("iphone", "phone", "pixel", "galaxy", "android", "móvil", "movil") { return .phone }
        if has("book", "laptop", "portátil", "portatil", "thinkpad") { return .laptop }
        return .desktop
    }
}

/// A QR as an image with whole pixels for each of its squares, so it is always sharp.
enum QRCode {
    /// Dark squares on white, about `side` points wide at two pixels a point.
    static func image(_ text: String, side: CGFloat) -> CGImage? {
        let filter = CIFilter.qrCodeGenerator()
        filter.message = Data(text.utf8)
        filter.correctionLevel = "M"
        guard let code = filter.outputImage else { return nil }
        let scale = max(1, (side * 2 / code.extent.width).rounded(.down))
        let large = code.samplingNearest().transformed(by: CGAffineTransform(scaleX: scale, y: scale))
        return CIContext(options: [.useSoftwareRenderer: true]).createCGImage(large, from: large.extent)
    }
}
