import ImageIO
import UIKit

/// A small picture of a photo, read without opening it whole: an extension has little memory.
enum Thumbnail {
    static func of(_ url: URL, pixels: Int = 660, scale: CGFloat = 1) -> UIImage? {
        guard let source = CGImageSourceCreateWithURL(url as CFURL, nil),
              let image = CGImageSourceCreateThumbnailAtIndex(source, 0, [
                  kCGImageSourceCreateThumbnailFromImageAlways: true, kCGImageSourceCreateThumbnailWithTransform: true,
                  kCGImageSourceThumbnailMaxPixelSize: pixels,
              ] as CFDictionary) else { return nil }
        return UIImage(cgImage: image, scale: scale, orientation: .up)
    }
}
