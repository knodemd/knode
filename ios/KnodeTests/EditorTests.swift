import SwiftUI
import Testing
import UIKit
@testable import Knode

@MainActor
struct EditorTests {
    /// What is seen at each character.
    private func look(_ view: UITextView) -> [String] {
        (0..<view.textStorage.length).map { index in
            let all = view.textStorage.attributes(at: index, effectiveRange: nil)
            return [NSAttributedString.Key.font, .foregroundColor, .paragraphStyle, .strikethroughStyle, .underlineStyle, .init("knodeLineStart")]
                .map { all[$0].map { ($0 as? UIColor).map { "\($0.resolvedColor(with: .current).cgColor.components ?? [])" } ?? "\($0)" } ?? "-" }.joined(separator: " ")
        }
    }

    /// Colouring only what changed must look the same as colouring everything.
    @Test(arguments: [
        ("a", "**bold**"), ("a", "```\n"), ("```", ""), ("# T", "\n- [ ] x"), ("code", "\n```\n"), ("| a", "|---|\n"),
    ]) func coloursAnEditAsTheWhole(place: String, typed: String) throws {
        let source = "# Title\na line\n```\ncode\n```\n| a | b |\n- [x] done\nend"
        let view = PastingTextView()
        view.text = source
        MarkdownColours.apply(to: view)
        let range = (source as NSString).range(of: place)
        let new = (source as NSString).replacingCharacters(in: range, with: typed)
        view.textStorage.replaceCharacters(in: range, with: typed)
        MarkdownColours.update(view, edited: NSRange(location: range.location, length: (typed as NSString).length))
        let whole = PastingTextView()
        whole.text = new
        MarkdownColours.apply(to: whole)
        #expect(view.text == new)
        let (edited, all) = (look(view), look(whole))
        let first = zip(edited, all).enumerated().first { $1.0 != $1.1 }
        #expect(first == nil, "\(String(describing: first))")
    }

    /// The title takes its room at the top of the text and goes away with it.
    @Test func theTitleScrollsWithTheText() {
        let page = WritingView()
        page.frame = CGRect(x: 0, y: 0, width: 390, height: 300)
        page.text.text = String(repeating: "A line\n", count: 200)
        page.layoutIfNeeded()
        let line = page.title.frame.height
        #expect(page.text.textContainerInset.top == line + 8)
        page.title.show(String(repeating: "a long title ", count: 12))
        page.setNeedsLayout()
        page.layoutIfNeeded()
        #expect(page.title.frame.height > line * 2)
        #expect(page.text.textContainerInset.top == page.title.frame.height + 8)
        page.text.contentOffset.y = 500
        page.placeTitle()
        #expect(page.title.frame.minY == -500)
        #expect(page.title.frame.maxY < 0)
    }

    /// The cursor is in sight wherever a very long note opens, and at its start so is the title.
    @Test func aLongNoteOpensAtItsCursor() async throws {
        let page = WritingView()
        page.title.show("Title")
        page.text.text = String(repeating: "Some words about Ada and the engine.\n", count: 9_000)
        let window = UIWindow(windowScene: try #require(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first))
        let screen = UIViewController()
        window.rootViewController = screen
        window.makeKeyAndVisible()
        defer { window.isHidden = true }
        page.frame = CGRect(x: 0, y: 0, width: 390, height: 400)
        screen.view.addSubview(page)
        page.layoutIfNeeded()
        page.text.becomeFirstResponder()
        for place in [page.text.textStorage.length, page.text.textStorage.length / 2, 0] {
            page.text.selectedRange = NSRange(location: place, length: 0)
            page.showCursor(fromTop: true)
            page.layoutIfNeeded()
            let cursor = page.text.convert(page.text.caretRect(for: try #require(page.text.selectedTextRange?.end)), to: page)
            #expect(page.bounds.inset(by: page.text.adjustedContentInset).insetBy(dx: 0, dy: -1).contains(cursor), "\(place): \(cursor)")
        }
        #expect(page.title.frame.minY == page.text.adjustedContentInset.top)
    }

    @Test func aKeyInALongNoteIsQuick() {
        let view = PastingTextView()
        view.text = String(repeating: "Some **words** about [[Ada]] and the engine.\n", count: 4_000)
        MarkdownColours.apply(to: view)
        let time = ContinuousClock().measure {
            for key in 0..<20 { MarkdownColours.update(view, edited: NSRange(location: 90_000 + key, length: 1)) }
        }
        // It was 118 ms for one, on the machine of the review.
        #expect(time < .milliseconds(400))
        print("Twenty keys in 180 KB:", time)
    }

    @Test func aTapFindsItsPlaceInTheSource() {
        let source = "# Title\n\nfirst line\nand second\n\n- one\n- two **bold**\n\n| A | B |\n|---|---|\n| 1 | 2 |\n"
        let blocks = MarkdownBlock.parse(source)
        let ends = BlockPlaces.find(blocks, in: source).map { String((source as NSString).substring(to: $0).split(separator: "\n").last ?? "") }
        #expect(ends == ["# Title", "first line", "- one", "- two **bold**", "| A | B |"])
    }

    @Test func typingOverATextThatWasJustMergedKeepsIt() async throws {
        let test = try TestLibrary()
        test.library.settings.welcomed = true
        let app = try await AppModel.start(library: test.library)
        let made = try await app.store.create(title: "Idea", body: "sound")
        let note = NoteModel(route: .note(made.id), app: app)
        await note.load()
        try await app.store.update(made.id, body: "sound\n\n[[Transcript]]")
        note.type("sound\nmine", over: "sound")
        await note.save()
        #expect(note.body == "sound\nmine\n\n[[Transcript]]")
        // The editor had not shown the merge yet when the next letter came.
        note.type("sound\nmine!", over: "sound\nmine")
        await note.save()
        #expect(try await app.store.node(made.id).body == "sound\nmine!\n\n[[Transcript]]")
    }
}

struct ThemeTests {
    /// iOS reads these two before any code runs, so they are written twice.
    @MainActor @Test(arguments: [("Launch", Theme.background), ("AccentColor", Theme.accent)])
    func theAssetsHaveTheColoursOfTheTheme(name: String, ink: Theme.Ink) throws {
        let asset = try #require(UIColor(named: name))
        for style in [UIUserInterfaceStyle.light, .dark] {
            let traits = UITraitCollection(userInterfaceStyle: style)
            let (a, b) = (parts(asset, traits), parts(UIColor(ink), traits))
            #expect(zip(a, b).allSatisfy { abs($0 - $1) < 0.003 })
        }
    }

    private func parts(_ colour: UIColor, _ traits: UITraitCollection) -> [CGFloat] {
        var (red, green, blue, alpha): (CGFloat, CGFloat, CGFloat, CGFloat) = (0, 0, 0, 0)
        colour.resolvedColor(with: traits).getRed(&red, green: &green, blue: &blue, alpha: &alpha)
        return [red, green, blue, alpha]
    }

    @Test func writingGoesOnAtTheLineThatWasBeingRead() {
        let text = "one\ntwo\nthree\nfour"
        #expect(NoteEditor.lineStart(near: 0, in: text) == 0)
        #expect(NoteEditor.lineStart(near: 0.5, in: text) == 8)
        #expect(NoteEditor.lineStart(near: 1, in: text) == 14)
        #expect(NoteEditor.lineStart(near: 0.5, in: "") == 0)
    }

    @Test func linksOfYourOwnKindKeepTheirWords() {
        #expect(CoreText.link("goes well with") == "goes well with")
    }
}
