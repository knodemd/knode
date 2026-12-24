import Foundation

// What only the Mac app says: `CoreText.swift` is in the iPhone app too.
extension CoreText {
    /// Why a source stopped, by the kind of its error. What the core says about the kinds that
    /// tell nothing by themselves (`failed`, `space`) stays as it is, and so does what this app
    /// itself says of the sources it reads, already in the person's language.
    static func sourceError(_ error: SourceStatus.LastError, of source: String) -> String {
        if [CalendarWire.source, PhotosLibraryWire.source].contains(source) { return SourceText.sentence(error.message) }
        return text("source.error.\(error.kind)", fallback: SourceText.sentence(error.message))
    }

    /// How a built-in kind of link reads from one of its nodes. The kinds a space defines keep
    /// the words the person gave them.
    static func linkLabel(_ kind: String, outgoing: Bool, direction: LinkDirection, fallback: String) -> String {
        text("link.\(kind)" + (outgoing || direction == .symmetric ? "" : ".inverse"), fallback: fallback)
    }
}
