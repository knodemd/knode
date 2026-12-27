import Foundation

/// The notes of the sidebar by when they last changed, as Notes and Mail do it.
struct NoteDateGroup: Identifiable {
    var title: String
    var notes: [NodeSummary]
    var id: String { title }

    /// `notes` come newest first and stay in their order.
    static func groups(of notes: [NodeSummary], now: Date = .now, calendar: Calendar = .current) -> [NoteDateGroup] {
        var groups: [NoteDateGroup] = []
        // From when the last group reaches: a space may list 10,000 notes, and most need no more
        // than this comparison.
        var start = Date.distantFuture
        for note in notes {
            if note.updatedAt < start || groups.isEmpty {
                let next = group(for: note.updatedAt, now: now, calendar: calendar)
                start = next.start
                if groups.last?.title != next.title { groups.append(NoteDateGroup(title: next.title, notes: [])) }
            }
            groups[groups.count - 1].notes.append(note)
        }
        return groups
    }

    /// The group of a date, and the first moment that is in it.
    private static func group(for date: Date, now: Date, calendar: Calendar) -> (title: String, start: Date) {
        let today = calendar.startOfDay(for: now)
        func ago(_ days: Int) -> Date { calendar.date(byAdding: .day, value: -days, to: today) ?? today }
        let recent: [(String, Date)] = [
            (String(localized: "Today"), today), (String(localized: "Yesterday"), ago(1)),
            (String(localized: "Last 7 days"), ago(7)), (String(localized: "Last 30 days"), ago(30)),
        ]
        if let found = recent.first(where: { date >= $0.1 }) { return found }
        let sameYear = calendar.isDate(date, equalTo: now, toGranularity: .year)
        let text = date.formatted(sameYear ? .dateTime.month(.wide) : .dateTime.month(.wide).year())
        return (text.prefix(1).uppercased() + text.dropFirst(), calendar.dateInterval(of: .month, for: date)?.start ?? date)
    }
}
