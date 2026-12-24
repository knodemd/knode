import Foundation
import KnodeCore

/// What a photo's file says about it (`PhotoMetadataReader`). Every part is optional.
struct PhotoMetadataDraft: Hashable, Sendable {
    var takenAt: Date?
    var latitude: Double?
    var longitude: Double?
    var place: String?
    var camera: String?
    var width: Int?
    var height: Int?

    var core: PhotoMetadata {
        PhotoMetadata(
            takenAt: takenAt?.unixMilliseconds, latitude: latitude, longitude: longitude, place: place,
            camera: camera, width: width.flatMap(UInt32.init(exactly:)), height: height.flatMap(UInt32.init(exactly:))
        )
    }
}

/// What this device read in a photo (`VisionPhotoReader`).
struct PhotoReadingDraft: Hashable, Sendable {
    var text: String
    var labels: [String]
    var description: String?
    var metadata: PhotoMetadataDraft
}
