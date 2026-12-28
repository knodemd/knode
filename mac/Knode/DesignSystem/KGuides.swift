import SwiftUI

// What the app explains with: tiles, cards to choose from, steps, small diagrams and the fine
// print folded away. One line says what something does; the picture says how; the rest waits in
// `KMore` for who wants it.

/// What a tile draws: a Knode icon, the logo or app icon of a source or agent, or an emoji.
enum KSymbol: Hashable {
    case glyph(KGlyph)
    /// An AI, by the id `knode connect` gives it.
    case agent(String)
    /// An app things come from, by the id of its source.
    case source(String)
    case emoji(String)
}

/// A symbol in a rounded square, in the colour of the brand.
struct KTile: View {
    var symbol: KSymbol
    var size: CGFloat = 32
    /// Filled with the accent: what is chosen, done or the centre of a drawing.
    var isFilled = false
    @Environment(\.kTheme) private var theme

    init(_ symbol: KSymbol, size: CGFloat = 32, isFilled: Bool = false) {
        self.symbol = symbol
        self.size = size
        self.isFilled = isFilled
    }

    init(_ glyph: KGlyph, size: CGFloat = 32, isFilled: Bool = false) { self.init(.glyph(glyph), size: size, isFilled: isFilled) }

    var body: some View {
        if case .source(let id) = symbol {
            SourceIcon(sourceID: id, size: size)
        } else {
            let ink = isFilled ? theme.onAccent : theme.mark
            RoundedRectangle(cornerRadius: size * 0.28, style: .continuous)
                .fill(isFilled ? theme.accent : theme.highlight)
                .frame(width: size, height: size)
                .overlay {
                    switch symbol {
                    case .glyph(let glyph): KIcon(glyph, points: (size * 0.44 / 3.5).rounded() * 3.5, color: ink)
                    case .agent(let id):
                        if let logo = KLogo(id) {
                            logo.fill(ink, style: FillStyle(eoFill: true)).frame(width: size * 0.58, height: size * 0.58)
                        } else {
                            KIcon(.terminal, points: (size * 0.44 / 3.5).rounded() * 3.5, color: ink)
                        }
                    case .emoji(let emoji): Text(emoji).font(KFont.ui(size * 0.5))
                    case .source: EmptyView()
                    }
                }
                .accessibilityHidden(true)
        }
    }
}

/// One of a few ways to go, as a card: a tile, a name and a line. Selected, it takes the colour
/// of the brand.
struct KChoiceCard: View {
    var symbol: KSymbol
    var title: String
    var detail: String
    var badge: String?
    var isSelected: Bool
    var action: () -> Void
    @Environment(\.kTheme) private var theme
    @State private var hovering = false

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: KRadius.control, style: .continuous)
        Button(action: action) {
            VStack(alignment: .leading, spacing: KSpace.x3) {
                HStack(alignment: .top) {
                    KTile(symbol, size: 36, isFilled: isSelected)
                    Spacer(minLength: KSpace.x2)
                    if let badge { KChip(badge, kind: isSelected ? .solid : .accent) }
                }
                VStack(alignment: .leading, spacing: 3) {
                    Text(title).font(KFont.ui(14, .semibold)).foregroundStyle(theme.fg)
                    Text(detail).font(KFont.ui(12)).foregroundStyle(theme.muted).lineSpacing(2)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .multilineTextAlignment(.leading)
            }
            .padding(KSpace.x4)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            .background(shape.fill(isSelected ? theme.highlight : hovering ? theme.hoverFill : .clear))
            .overlay(shape.strokeBorder(isSelected ? theme.indigo : hovering ? theme.muted.opacity(0.6) : theme.line, lineWidth: isSelected ? 1.5 : 1))
            .contentShape(shape)
        }
        .buttonStyle(KPlainButtonStyle())
        .onHover { hovering = $0 }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel([title, badge].compactMap(\.self).joined(separator: ", "))
        .accessibilityHint(detail)
        .accessibilityAddTraits(isSelected ? [.isButton, .isSelected] : .isButton)
    }
}

/// Choice cards side by side, all as tall as the tallest.
struct KChoices<Content: View>: View {
    @ViewBuilder var content: Content

    var body: some View {
        HStack(alignment: .top, spacing: KSpace.x3) { content }
            .fixedSize(horizontal: false, vertical: true)
    }
}

/// A number in a circle, or a mark once done.
struct KStepNumber: View {
    var number: Int
    var isDone = false
    var isActive = true
    var size: CGFloat = 22
    @Environment(\.kTheme) private var theme

    var body: some View {
        Circle().fill(isActive || isDone ? theme.accent : theme.panel)
            .overlay(Circle().strokeBorder(isActive || isDone ? .clear : theme.line))
            .overlay {
                if isDone {
                    KIcon(.done, points: size * 0.44, color: theme.onAccent)
                } else {
                    Text("\(number)").font(KFont.ui(size * 0.52, .semibold)).foregroundStyle(isActive ? theme.onAccent : theme.muted)
                }
            }
            .frame(width: size, height: size)
            .accessibilityHidden(true)
    }
}

/// Where the person is in a few steps, across the top of a sheet.
struct KStepsBar: View {
    let steps: [String]
    let current: Int
    @Environment(\.kTheme) private var theme

    var body: some View {
        HStack(spacing: KSpace.x3) {
            ForEach(Array(steps.enumerated()), id: \.offset) { index, name in
                HStack(spacing: KSpace.x2) {
                    KStepNumber(number: index + 1, isDone: index < current, isActive: index == current, size: 20)
                    Text(name).font(KFont.ui(12, index == current ? .semibold : .medium))
                        .foregroundStyle(index == current ? theme.fg : theme.muted).lineLimit(1).fixedSize()
                }
                if index < steps.count - 1 {
                    Capsule().fill(index < current ? theme.indigo : theme.line).frame(height: 2).frame(minWidth: 12, maxWidth: .infinity)
                }
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Step \(current + 1) of \(steps.count), \(steps.indices.contains(current) ? steps[current] : "")")
    }
}

/// One step of a guide, with room for what is done in it. A line joins it to the next.
struct KStep<Content: View>: View {
    var number: Int
    var title: String
    var detail: String?
    var isDone = false
    var isLast = false
    @ViewBuilder var content: Content
    @Environment(\.kTheme) private var theme

    init(_ number: Int, _ title: String, detail: String? = nil, isDone: Bool = false, isLast: Bool = false,
         @ViewBuilder content: () -> Content = { EmptyView() }) {
        self.number = number
        self.title = title
        self.detail = detail
        self.isDone = isDone
        self.isLast = isLast
        self.content = content()
    }

    var body: some View {
        HStack(alignment: .top, spacing: KSpace.x3) {
            VStack(spacing: KSpace.x1) {
                KStepNumber(number: number, isDone: isDone)
                if !isLast { Capsule().fill(theme.line).frame(width: 2).frame(maxHeight: .infinity) }
            }
            VStack(alignment: .leading, spacing: KSpace.x3) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(title).font(KFont.ui(14, .semibold)).foregroundStyle(theme.fg).fixedSize(horizontal: false, vertical: true)
                        .accessibilityLabel("Step \(number), \(title)")
                    if let detail { KExplanation(detail) }
                }
                .padding(.top, 2)
                content
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.bottom, isLast ? 0 : KSpace.x5)
        }
    }
}

/// How something works, as a row of tiles joined by arrows.
struct KFlow: View {
    struct Stop: Hashable {
        var symbols: [KSymbol]
        var title: String
        var isFilled = false

        init(_ symbol: KSymbol, _ title: String, isFilled: Bool = false) { self.init([symbol], title, isFilled: isFilled) }
        init(_ glyph: KGlyph, _ title: String, isFilled: Bool = false) { self.init([.glyph(glyph)], title, isFilled: isFilled) }
        init(_ symbols: [KSymbol], _ title: String, isFilled: Bool = false) {
            self.symbols = symbols
            self.title = title
            self.isFilled = isFilled
        }
    }

    var stops: [Stop]
    @Environment(\.kTheme) private var theme

    init(_ stops: [Stop]) { self.stops = stops }

    var body: some View {
        HStack(alignment: .top, spacing: 0) {
            ForEach(Array(stops.enumerated()), id: \.offset) { index, stop in
                VStack(spacing: KSpace.x2) {
                    HStack(spacing: -6) {
                        ForEach(Array(stop.symbols.enumerated()), id: \.offset) { _, symbol in
                            KTile(symbol, size: 38, isFilled: stop.isFilled)
                                .background(RoundedRectangle(cornerRadius: 11, style: .continuous).fill(theme.panel))
                        }
                    }
                    Text(stop.title).font(KFont.ui(12, .medium)).foregroundStyle(theme.fg)
                        .multilineTextAlignment(.center).lineLimit(2).frame(maxWidth: 130)
                }
                .frame(maxWidth: .infinity)
                if index < stops.count - 1 {
                    HStack(spacing: 4) {
                        Line().stroke(theme.indigo.opacity(0.6), style: StrokeStyle(lineWidth: 2, lineCap: .round, dash: [0.1, 6])).frame(height: 2)
                        KIcon(.forward, size: .xs, color: theme.mark)
                    }
                    .frame(width: 46, height: 38)
                }
            }
        }
        .padding(.vertical, KSpace.x2)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(stops.map(\.title).joined(separator: ", "))
    }

    private struct Line: Shape {
        func path(in rect: CGRect) -> Path { Path { $0.move(to: CGPoint(x: rect.minX, y: rect.midY)); $0.addLine(to: CGPoint(x: rect.maxX, y: rect.midY)) } }
    }
}

/// Short things worth knowing, each with its icon, in a row or on more lines when they do not fit.
struct KPoints: View {
    struct Point: Hashable {
        var glyph: KGlyph
        var text: String
        init(_ glyph: KGlyph, _ text: String) { self.glyph = glyph; self.text = text }
    }

    var points: [Point]
    @Environment(\.kTheme) private var theme

    init(_ points: [Point]) { self.points = points }

    var body: some View {
        KWrap(spacing: KSpace.x2) {
            ForEach(points, id: \.self) { point in
                HStack(spacing: 6) {
                    KIcon(point.glyph, size: .xs, color: theme.mark).accessibilityHidden(true)
                    Text(point.text).font(KFont.ui(12, .medium)).foregroundStyle(theme.fg)
                }
                .padding(.horizontal, 10)
                .frame(minHeight: 26)
                .background(Capsule().fill(theme.hoverFill))
            }
        }
    }
}

/// Lays its views in rows, starting another when one is full.
struct KWrap: Layout {
    var spacing: CGFloat = 8

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let rows = rows(in: proposal.width ?? .infinity, subviews)
        return CGSize(width: proposal.width ?? rows.map(\.width).max() ?? 0, height: rows.map(\.height).reduce(0, +) + spacing * CGFloat(max(rows.count - 1, 0)))
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var y = bounds.minY
        for row in rows(in: bounds.width, subviews) {
            var x = bounds.minX
            for index in row.items {
                let size = size(of: subviews[index], in: bounds.width)
                subviews[index].place(at: CGPoint(x: x, y: y + (row.height - size.height) / 2), proposal: ProposedViewSize(size))
                x += size.width + spacing
            }
            y += row.height + spacing
        }
    }

    private struct Row { var items: [Int] = []; var width: CGFloat = 0; var height: CGFloat = 0 }

    private func size(of view: LayoutSubview, in width: CGFloat) -> CGSize {
        let ideal = view.sizeThatFits(.unspecified)
        return ideal.width <= width ? ideal : view.sizeThatFits(ProposedViewSize(width: width, height: nil))
    }

    private func rows(in width: CGFloat, _ subviews: Subviews) -> [Row] {
        var rows = [Row()]
        for index in subviews.indices {
            let size = size(of: subviews[index], in: width)
            let last = rows[rows.count - 1]
            if !last.items.isEmpty, last.width + spacing + size.width > width { rows.append(Row()) }
            let gap = rows[rows.count - 1].items.isEmpty ? 0 : spacing
            rows[rows.count - 1].items.append(index)
            rows[rows.count - 1].width += gap + size.width
            rows[rows.count - 1].height = max(rows[rows.count - 1].height, size.height)
        }
        return rows
    }
}

/// The fine print, folded: a line to click, and what it hides.
struct KMore<Content: View>: View {
    var title: String
    @ViewBuilder var content: Content
    @State private var isOpen = false
    @Environment(\.kTheme) private var theme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    init(_ title: String = String(localized: "How it works"), @ViewBuilder content: () -> Content) {
        self.title = title
        self.content = content()
    }

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x2) {
            Button {
                withAnimation(KMotion.animation(reduceMotion: reduceMotion)) { isOpen.toggle() }
            } label: {
                HStack(spacing: 6) {
                    KIcon(.forward, size: .xs).rotationEffect(.degrees(isOpen ? 90 : 0))
                    Text(title).font(KFont.ui(12, .medium))
                }
            }
            .buttonStyle(KLinkButtonStyle(muted: true))
            .accessibilityValue(isOpen ? String(localized: "Expanded") : String(localized: "Collapsed"))
            if isOpen {
                VStack(alignment: .leading, spacing: KSpace.x2) { content }
                    .padding(.leading, KSpace.x4)
                    .transition(.opacity)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// Text to take somewhere else, such as a prompt or an address, with its copy button.
struct KCopyBox: View {
    var text: String?
    var lines = 3
    var copyTitle = String(localized: "Copy")
    @State private var copied = false
    @Environment(\.kTheme) private var theme

    var body: some View {
        HStack(alignment: .top, spacing: KSpace.x3) {
            Text(text ?? "…").font(KFont.mono(12)).foregroundStyle(theme.fg).lineSpacing(3)
                .lineLimit(lines).textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
                .kTooltip(text)
            KButton(copied ? String(localized: "Copied") : copyTitle, icon: copied ? .done : .copy, kind: .primary, size: .small) {
                guard let text else { return }
                NSPasteboard.general.clearContents()
                NSPasteboard.general.setString(text, forType: .string)
                copied = true
            }
            .fixedSize()
            .disabled(text == nil)
        }
        .padding(KSpace.x3)
        .background(RoundedRectangle(cornerRadius: KRadius.control, style: .continuous).fill(theme.field))
        .overlay(RoundedRectangle(cornerRadius: KRadius.control, style: .continuous).strokeBorder(theme.line))
        .onChange(of: text) { copied = false }
    }
}

/// A number and what it counts, for what something did.
struct KStat: View {
    var value: String
    var title: String
    @Environment(\.kTheme) private var theme

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(value).kBlockStyle(24).foregroundStyle(theme.mark).lineLimit(1)
            Text(title).font(KFont.ui(12)).foregroundStyle(theme.muted).lineLimit(1)
        }
        .padding(KSpace.x3)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: KRadius.control, style: .continuous).fill(theme.hoverFill))
        .accessibilityElement(children: .combine)
    }
}

/// Where folders are dropped or chosen.
struct KDropZone: View {
    var title: String
    var detail: String
    var isCompact = false
    /// Whether several folders can be dropped at once.
    var takesSeveral = true
    var choose: () -> Void
    var drop: ([URL]) -> Void
    @Environment(\.kTheme) private var theme
    @State private var isTargeted = false
    @State private var hovering = false

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: KRadius.control, style: .continuous)
        Button(action: choose) {
            HStack(spacing: KSpace.x3) {
                KTile(isCompact ? .add : .folder, size: isCompact ? 24 : 36, isFilled: isTargeted)
                VStack(alignment: .leading, spacing: 2) {
                    Text(title).font(KFont.ui(13, .semibold)).foregroundStyle(theme.fg)
                    if !isCompact { Text(detail).font(KFont.ui(12)).foregroundStyle(theme.muted) }
                }
                Spacer(minLength: 0)
            }
            .padding(isCompact ? KSpace.x2 : KSpace.x4)
            .frame(maxWidth: .infinity)
            .background(shape.fill(isTargeted ? theme.highlight : hovering ? theme.hoverFill : .clear))
            .overlay(shape.strokeBorder(isTargeted || hovering ? theme.indigo : theme.muted.opacity(0.5), style: StrokeStyle(lineWidth: 1.5, dash: [5, 5])))
            .contentShape(shape)
        }
        .buttonStyle(KPlainButtonStyle())
        .onHover { hovering = $0 }
        .dropDestination(for: URL.self) { urls, _ in
            // Not a package, such as an app, a Photos library or a space of Knode.
            let folders = urls.filter { url in
                let values = try? url.resourceValues(forKeys: [.isDirectoryKey, .isPackageKey])
                return values?.isDirectory == true && values?.isPackage != true && url.pathExtension != "knode"
            }
            guard !folders.isEmpty, takesSeveral || folders.count == 1 else { return false }
            drop(folders)
            return true
        } isTargeted: { isTargeted = $0 }
        .accessibilityHint(detail)
    }
}
