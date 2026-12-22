import Foundation
import Testing
@testable import Knode

@MainActor
struct PromptsTests {
    @Test func promptsWaitForAWindowAndShowOneAtATime() async throws {
        let prompts = KPrompts()
        let first = Task { await prompts.ask("Install?", "", confirm: "Install", cancel: "Not Now") }
        try await settle()
        #expect(prompts.current == nil)

        let window = UUID()
        prompts.windowInFront(window)
        #expect(prompts.current?.title == "Install?" && prompts.host == window)
        let second = Task { await prompts.tell("Installed", "") }
        try await settle()
        #expect(prompts.current?.title == "Install?")

        prompts.respond(true)
        #expect(await first.value)
        #expect(prompts.current?.title == "Installed" && prompts.current?.cancel == nil)
        prompts.respond(false)
        await second.value
        #expect(prompts.current == nil)
    }

    @Test func aPromptWithNoWindowOpensOne() async throws {
        let prompts = KPrompts()
        let window = UUID()
        prompts.openWindow = { prompts.windowInFront(window) }
        let answer = Task { await prompts.ask("Install?", "", confirm: "Install", cancel: "Not Now") }
        #expect(try await eventually { prompts.host == window })
        prompts.respond(true)
        #expect(await answer.value)
    }

    @Test func aPromptMovesToAnotherWindowWhenItsOwnCloses() async throws {
        let prompts = KPrompts()
        let (main, settings) = (UUID(), UUID())
        prompts.windowInFront(main)
        prompts.windowInFront(settings)
        let answer = Task { await prompts.ask("Move?", "", confirm: "Move", cancel: "Do Not Move") }
        try await settle()
        #expect(prompts.host == settings)
        prompts.windowClosed(settings)
        #expect(prompts.host == main && prompts.current?.title == "Move?")
        prompts.windowClosed(main)
        #expect(prompts.current == nil)
        prompts.windowInFront(main)
        prompts.respond(false)
        #expect(await answer.value == false)
    }

    private func settle() async throws { try await Task.sleep(for: .milliseconds(30)) }
}
