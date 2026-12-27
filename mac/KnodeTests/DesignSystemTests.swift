import AppKit
import KnodeBrand
import SwiftUI
import Testing
@testable import Knode

@MainActor
struct DesignSystemTests {
    @Test func themeTokensMatchTheWebsite() {
        // `src/index.css` of knodemd/web.
        let dark = KPalette.dark, light = KPalette.light
        #expect([dark.bg, dark.panel, dark.line, dark.fg, dark.muted, dark.mark, dark.accent, dark.onAccent]
            == [0x17123A, 0x231D57, 0x393278, 0xECEEFF, 0xB7B4E4, 0x818CF8, 0x818CF8, 0x0B0B14])
        #expect([light.bg, light.panel, light.line, light.fg, light.muted, light.mark, light.accent, light.onAccent]
            == [0xDBDFFF, 0xEAECFF, 0xB3BBF5, 0x17123A, 0x453F7D, 0x4F46E5, 0x4338CA, 0xFFFFFF])
    }

    @Test func themeFollowsTheColorSchemeAndTheColors() {
        #expect(KTheme.resolved(for: .dark) == .dark)
        #expect(KTheme.resolved(for: .light) == .light)
        #expect(KTheme.dark.isDark && !KTheme.light.isDark)
        #expect(KTheme.resolved(for: .dark, colors: .ink).palette == .ink)
        // On paper indigo is never text: the hover colour stays ink and gets an underline.
        let paper = KTheme.resolved(for: .light, colors: .ink)
        #expect(paper.hover == paper.fg && paper.hoverUnderline)
        #expect(!KTheme.light.hoverUnderline && !KTheme.dark.hoverUnderline)
    }

    @Test func appKitColorsResolveForEachAppearance() throws {
        let bg = KColor.ns(\.bg)
        func hex(_ color: NSColor, _ name: NSAppearance.Name) throws -> UInt32 {
            var resolved: NSColor?
            try #require(NSAppearance(named: name)).performAsCurrentDrawingAppearance {
                resolved = color.usingColorSpace(.sRGB)
            }
            let c = try #require(resolved)
            return UInt32((c.redComponent * 255).rounded()) << 16 | UInt32((c.greenComponent * 255).rounded()) << 8
                | UInt32((c.blueComponent * 255).rounded())
        }
        #expect(try hex(bg, .darkAqua) == KColors.current.palette(dark: true).bg)
        #expect(try hex(bg, .aqua) == KColors.current.palette(dark: false).bg)
        #expect(try hex(KColor.ns(\.accent), .aqua) == KColors.current.palette(dark: false).accent)
        #expect(try hex(KColor.indigo, .aqua) == KColors.current.palette(dark: false).glow)
    }

    @Test func fontsAreRegisteredAtLaunch() {
        #expect(KFont.register())
        #expect(KFont.isAvailable(KFont.geistName))
        #expect(KFont.isAvailable(KFont.geistMonoName))
        #expect(KFont.isAvailable(KnodeFonts.blockName))
        #expect(KFont.isAvailable(KnodeFonts.lineName))
        #expect(KFont.nsUI(13).fontName == KFont.geistName)
        #expect(KFont.nsMono(13).fontName == KFont.geistMonoName)
    }

    @Test func geistWeightsUseTheVariableAxis() throws {
        let font = KFont.nsUI(15, .semibold)
        #expect(font.familyName == "Geist")
        let variation = try #require(CTFontCopyVariation(font as CTFont) as? [NSNumber: NSNumber])
        #expect(variation[NSNumber(value: 0x7767_6874)]?.doubleValue == 600)
    }


    @Test @MainActor func popoversOpenWhereAskedWhenTheyFit() {
        let m = KFloatingPresenter.margin
        let window = NSRect(x: 0, y: 0, width: 1200, height: 800)
        let button = NSRect(x: 100, y: 600, width: 80, height: 30)
        let size = NSSize(width: 300, height: 200)
        let below = KFloatingPresenter.origin(size: size, anchor: button, edge: .below, point: nil, window: window, screen: nil)
        #expect(below == NSPoint(x: button.minX - m, y: button.minY - 6 - size.height + m))
        let leading = KFloatingPresenter.origin(size: size, anchor: NSRect(x: 900, y: 600, width: 80, height: 30),
                                                edge: .leading, point: nil, window: window, screen: nil)
        #expect(leading.y == 630 - size.height + m)
    }

    @Test @MainActor func aPopoverBelowAButtonNearTheRightEdgeLinesUpWithItsRightEdge() {
        let m = KFloatingPresenter.margin
        let window = NSRect(x: 0, y: 0, width: 1200, height: 800)
        let button = NSRect(x: 1050, y: 740, width: 100, height: 30)
        let size = NSSize(width: 360, height: 400)
        let origin = KFloatingPresenter.origin(size: size, anchor: button, edge: .below, point: nil, window: window, screen: nil)
        #expect(origin.x + size.width - m == button.maxX)
        #expect(origin.x + size.width - m <= window.maxX)
    }

    @Test @MainActor func aPopoverBesideAButtonNearTheBottomGrowsUp() {
        let m = KFloatingPresenter.margin
        let window = NSRect(x: 0, y: 0, width: 1200, height: 800)
        let button = NSRect(x: 900, y: 20, width: 280, height: 36)
        let size = NSSize(width: 340, height: 560)
        let origin = KFloatingPresenter.origin(size: size, anchor: button, edge: .leading, point: nil, window: window, screen: nil)
        #expect(origin.y + m == button.minY)
        #expect(origin.y + size.height - m <= window.maxY)
    }

    @Test @MainActor func popoversStayOnTheScreen() {
        let screen = NSRect(x: 0, y: 0, width: 1000, height: 700)
        let window = NSRect(x: 600, y: 0, width: 1200, height: 800)
        let button = NSRect(x: 950, y: 300, width: 40, height: 30)
        let size = NSSize(width: 300, height: 200)
        let origin = KFloatingPresenter.origin(size: size, anchor: button, edge: .trailing, point: nil, window: window, screen: screen)
        #expect(origin.x + size.width <= screen.maxX)
    }
}
