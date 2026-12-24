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
            .paragraph("First line continues here."),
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
        #expect(MarkdownBlock.parse("| not a table\nstill text") == [.paragraph("| not a table still text")])
    }

    @Test func pipeLinesThatAreNotATableContinueTheParagraphAbove() {
        #expect(MarkdownBlock.parse("Choose one\n| or the other\nof them") == [
            .paragraph("Choose one | or the other of them"),
        ])
        #expect(MarkdownBlock.parse("Choose one\n| a | b |") == [.paragraph("Choose one | a | b |")])
    }

    @Test func autolinksOnTheirOwnLineAreKept() {
        #expect(MarkdownBlock.parse("<https://knode.md>") == [.paragraph("<https://knode.md>")])
        #expect(MarkdownBlock.parse("<p align=\"center\">\n<https://knode.md>\n</p>") == [
            .paragraph("<https://knode.md>"),
        ])
        #expect(MarkdownBlock.parse("<br/>\n<!-- note -->\n</div>") == [])
    }
}
