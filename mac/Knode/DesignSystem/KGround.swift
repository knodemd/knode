import KnodeBrand
import SwiftUI

/// The ground of knode.md: a grid of dots with a few pieces of rounded cells on it, very quiet.
/// For the few places with room to spare: the welcome screen and the home of a space.
struct KGround: View {
    var cell: CGFloat = 16
    @Environment(\.kTheme) private var theme

    /// The pieces the pattern repeats, on the grid of the brand, always the same.
    private static let rows = [
        "....................................",
        "..##.......#..............##........",
        "...#..............#........#........",
        "........##.................#...#....",
        "....#...............###.............",
        "..............#.......#.............",
        "..............#..................##.",
        ".###...................#.........#..",
        ".........#.......##.................",
        ".........##....................#....",
        "..#.........................#.......",
        "......#...........#.........##......",
    ]

    var body: some View {
        Canvas { context, size in
            let ink = theme.isDark ? theme.fg : theme.mark
            var dots = Path()
            for x in stride(from: cell, to: size.width, by: cell * 2) {
                for y in stride(from: cell, to: size.height, by: cell * 2) {
                    dots.addEllipse(in: CGRect(x: x - 0.75, y: y - 0.75, width: 1.5, height: 1.5))
                }
            }
            context.fill(dots, with: .color(ink.opacity(0.13)))
            let tile = CGSize(width: cell * CGFloat(Self.rows[0].count), height: cell * CGFloat(Self.rows.count))
            for x in stride(from: 0, to: size.width, by: tile.width) {
                for y in stride(from: 0, to: size.height, by: tile.height) {
                    for (row, line) in Self.rows.enumerated() {
                        for (column, mark) in line.enumerated() where mark == "#" {
                            let place = CGRect(x: x + CGFloat(column) * cell, y: y + CGFloat(row) * cell, width: cell, height: cell)
                            context.fill(Self.piece(row, column, in: place), with: .color(ink.opacity(0.05)))
                        }
                    }
                }
            }
        }
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }

    /// One cell, rounded by half a cell where nothing touches it.
    private static func piece(_ row: Int, _ column: Int, in rect: CGRect) -> Path {
        func on(_ row: Int, _ column: Int) -> Bool {
            guard rows.indices.contains(row) else { return false }
            let line = Array(rows[row])
            return line.indices.contains(column) && line[column] == "#"
        }
        let up = on(row - 1, column), down = on(row + 1, column), left = on(row, column - 1), right = on(row, column + 1)
        let r = rect.width / 2.4
        return Path(roundedRect: rect, cornerRadii: RectangleCornerRadii(
            topLeading: up || left ? 0 : r, bottomLeading: down || left ? 0 : r,
            bottomTrailing: down || right ? 0 : r, topTrailing: up || right ? 0 : r))
    }
}
