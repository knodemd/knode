import Foundation
import Testing
@testable import Knode

@Suite struct MarkdownBlockTests {
    @Test func parsesTheCommonBlocks() {
        let markdown = """
        # Title

        First line
        continues here.

        > A quote

        - item
        - [ ] todo
        - [x] done
        1. one
        ---
        ```swift
        let x = 1
        ```
        """
        #expect(MarkdownBlock.parse(markdown) == [
            .heading(level: 1, text: "Title"),
            .paragraph("First line\ncontinues here."),
            .quote("A quote"),
            .bullet("item", checked: nil),
            .bullet("todo", checked: false),
            .bullet("done", checked: true),
            .numbered(1, "one"),
            .rule,
            .code(language: "swift", text: "let x = 1"),
        ])
    }

    @Test func hashWithoutSpaceIsNotAHeading() {
        #expect(MarkdownBlock.parse("#tag") == [.paragraph("#tag")])
    }

    @Test func unclosedFenceKeepsItsCode() {
        #expect(MarkdownBlock.parse("```\nopen") == [.code(language: nil, text: "open")])
    }

    @Test func wikiLinksBecomeNodeLinks() throws {
        let ids = "01JZWORK000000000000000000/01JZN0TE000000000000000000"
        let target = try #require(CrossReference.target(of: "knode:" + ids.lowercased()))
        let text = "See [[knode:\(ids)|my take]], ![[knode:\(ids)]] and `[[knode:\(ids)|x]]`."
        #expect(InlineMarkdown.wikiLinks(in: text) == "See my take, \(CrossReference.noWords) and `[[knode:\(ids)|x]]`.")
        let link = "[my take\(CrossReference.sign)](knode://reference/\(ids))"
        #expect(InlineMarkdown.wikiLinks(in: "See [[knode:\(ids)|my take]].", followed: [target]) == "See \(link).")
        #expect(CrossReference.target(of: try #require(URL(string: target.url))) == target)
        #expect(CrossReference.target(of: "Work: plan") == nil)
        #expect(NodeSummary.excerpt(of: "# [[knode:\(ids)|my take]] today") == "my take today")
        #expect(MarkdownBlock.embeds("![[knode:\(ids)|x]]") == nil)

        #expect(InlineMarkdown.wikiLinks(in: "See [[Two Words]].") == "See [Two Words](knode://node/Two%20Words).")
        #expect(InlineMarkdown.wikiLinks(in: "Code `[[kept]]` here") == "Code `[[kept]]` here")
        #expect(InlineMarkdown.wikiLinks(in: "In [[SQLite for local data|SQLite]].") == "In [SQLite](knode://node/SQLite%20for%20local%20data).")
        let url = try #require(URL(string: "knode://node/Two%20Words"))
        #expect(InlineMarkdown.linkedTitle(url) == "Two Words")
        #expect(InlineMarkdown.linkedTitle(URL(string: "https://knode.md")!) == nil)
    }

    @Test func rendersInlineMarkdown() {
        let rendered = InlineMarkdown.render("Some **bold** and [[Note]]")
        #expect(String(rendered.characters) == "Some bold and Note")
        #expect(rendered.runs.contains { $0.link?.scheme == "knode" })
    }

    @Test func readsAReadmeWithABannerAndATable() {
        let markdown = """
        <p align="center">
        <img src="https://example.com/banner.png" alt="Knode web" width="100%">
        </p>

        The site.
        | Path | What |
        |---|:--|
        | `src/pages/` | The pages \\| and more |
        | `public/` |
        """
        #expect(MarkdownBlock.parse(markdown) == [
            .image(alt: "Knode web", source: "https://example.com/banner.png"),
            .paragraph("The site."),
            .table(header: ["Path", "What"], rows: [["`src/pages/`", "The pages | and more"], ["`public/`", ""]]),
        ])
    }

    @Test func linesThatOnlyLookLikeATableStayText() {
        #expect(MarkdownBlock.parse("| not a table\nstill text") == [.paragraph("| not a table\nstill text")])
    }

    @Test func listsInsideListsKeepTheirLevel() {
        #expect(MarkdownBlock.parse("- one\n  - two\n    - three\n  - two again\n- one again\n\n1. a\n   1. b\n\t- [x] c\n\nText\n\n  - its own") == [
            .bullet("one", checked: nil), .bullet("two", checked: nil, level: 1), .bullet("three", checked: nil, level: 2),
            .bullet("two again", checked: nil, level: 1), .bullet("one again", checked: nil),
            .numbered(1, "a"), .numbered(1, "b", level: 1), .bullet("c", checked: true, level: 1),
            .paragraph("Text"), .bullet("its own", checked: nil),
        ])
    }

    @Test func shortLinesStayLinesAndWrappedTextFlows() {
        #expect(MarkdownBlock.parse("Bread\nMilk\nTea") == [.paragraph("Bread\nMilk\nTea")])
        #expect(MarkdownBlock.parse("> Roses are red\n> Violets are blue") == [.quote("Roses are red\nViolets are blue")])
        let wrapped = "This text was wrapped by hand near the usual margin of about\nseventy or eighty letters, so it flows again."
        #expect(MarkdownBlock.parse(wrapped) == [.paragraph(wrapped.replacing("\n", with: " "))])
        // A long word that did not fit on the line does not make it one of its own.
        #expect(MarkdownBlock.parse("A line that ends a little early for\nelectroencephalographically long words.") == [
            .paragraph("A line that ends a little early for electroencephalographically long words."),
        ])
        #expect(MarkdownBlock.joined(["A line broken on purpose with the mark that Markdown has for this\\", "goes on below"]) == "A line broken on purpose with the mark that Markdown has for this\ngoes on below")
    }

    @Test func pipeLinesThatAreNotATableContinueTheParagraphAbove() {
        #expect(MarkdownBlock.parse("Choose one\n| or the other\nof them") == [
            .paragraph("Choose one\n| or the other\nof them"),
        ])
        #expect(MarkdownBlock.parse("Choose one\n| a | b |") == [.paragraph("Choose one\n| a | b |")])
    }

    @Test func autolinksOnTheirOwnLineAreKept() {
        #expect(MarkdownBlock.parse("<https://knode.md>") == [.paragraph("<https://knode.md>")])
        #expect(MarkdownBlock.parse("<p align=\"center\">\n<https://knode.md>\n</p>") == [
            .paragraph("<https://knode.md>"),
        ])
        #expect(MarkdownBlock.parse("<br/>\n<!-- note -->\n</div>") == [])
    }
}
