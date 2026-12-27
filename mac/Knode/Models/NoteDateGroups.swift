import Foundation

/// The notes of the sidebar by when they last changed, as Notes and Mail do it.
struct NoteDateGroup: Identifiable {
    var title: String
    var notes: [NodeSummary]
    var id: String { title }

    /// `notes` come newest first and stay in their order.
    static func groups(of notes: [NodeSummary], now: Date = .now, calendar: Calendar = .current) -> [NoteDateGroup] {
        var groups: [NoteDateGroup] = []
        for note in notes {
            let title = title(for: note.updatedAt, now: now, calendar: calendar)
            if groups.last?.title == title { groups[groups.count - 1].notes.append(note) } else { groups.append(NoteDateGroup(title: title, notes: [note])) }
        }
        return groups
    }

    private static func title(for date: Date, now: Date, calendar: Calendar) -> String {
        let today = calendar.startOfDay(for: now)
        let days = calendar.dateComponents([.day], from: calendar.startOfDay(for: date), to: today).day ?? 0
        switch days {
        case ...0: return String(localized: "Today")
        case 1: return String(localized: "Yesterday")
        case 2...7: return String(localized: "Last 7 days")
        case 8...30: return String(localized: "Last 30 days")
        default:
            let sameYear = calendar.isDate(date, equalTo: now, toGranularity: .year)
            let text = date.formatted(sameYear ? .dateTime.month(.wide) : .dateTime.month(.wide).year())
            return text.prefix(1).uppercased() + text.dropFirst()
        }
    }
}
