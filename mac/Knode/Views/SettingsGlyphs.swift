// Icons this part of the app needs that the brand set does not have yet, drawn on the 7 x 7 Knode
// grid with the same half-cell corners. Each one is to be proposed for brand.json.

extension KGlyph {
    /// Start: a triangle pointing right.
    static let play = KGlyph(rows: ["..#....", "..##...", "..###..", "..####.", "..###..", "..##...", "..#...."], title: String(localized: "Start"))
    /// Stop: a square.
    static let stop = KGlyph(rows: [".......", ".#####.", ".#####.", ".#####.", ".#####.", ".#####.", "......."], title: String(localized: "Stop"))
    /// A key, for an agent's key and revoking it.
    static let key = KGlyph(rows: [".###...", "##.##..", ".###...", "..#....", "..##...", "..#....", "..##..."], title: String(localized: "Key"))
    /// Refresh: an arrow going round.
    static let refresh = KGlyph(rows: ["..###.#", ".#...##", "#...###", "#......", "#.....#", ".#...#.", "..###.."], title: String(localized: "Refresh"))
    /// The devices of a person.
    static let phone = KGlyph(rows: [".#####.", ".#...#.", ".#...#.", ".#...#.", ".#...#.", ".#.#.#.", ".#####."], title: String(localized: "Phone"))
    static let tablet = KGlyph(rows: ["#######", "#.....#", "#.....#", "#.....#", "#.....#", "#..#..#", "#######"], title: String(localized: "Tablet"))
    static let laptop = KGlyph(rows: [".......", ".#####.", ".#...#.", ".#...#.", ".#####.", ".......", "#######"], title: String(localized: "Laptop"))
    static let desktop = KGlyph(rows: ["#######", "#.....#", "#.....#", "#######", "...#...", "..###..", "......."], title: String(localized: "Computer"))
    /// Power, for starting at login and quitting.
    static let power = KGlyph(rows: ["...#...", ".#.#.#.", "#..#..#", "#.....#", "#.....#", ".#...#.", "..###.."], title: String(localized: "Power"))
}

extension KGlyph {
    /// Record: a filled dot, for starting a recording.
    static let record = KGlyph(rows: [".......", "..###..", ".#####.", ".#####.", ".#####.", "..###..", "......."], title: String(localized: "Record"))
    /// Pause: two bars.
    static let pause = KGlyph(rows: [".......", ".##.##.", ".##.##.", ".##.##.", ".##.##.", ".##.##.", "......."], title: String(localized: "Pause"))
}
