#if DEBUG
import KnodeCore
import UIKit

/// Example notes of an invented person, for the screenshots.
enum DemoNotes {
    @MainActor static func fill(_ model: AppModel) async throws {
        let store = model.store
        model.library.settings.person = "Ada"
        for name in ["Garden", "Studio"] { _ = try await model.library.create(named: name) }

        let agent = Provenance(kind: .agent, actor: "claude-code", session: "s1", source: nil)
        let engine = try await store.createProject(named: "Analytical Engine")
        let old = try await store.create(title: "Bernoulli numbers", body: "The seventh is **−1/30**. Worked out by hand first, then as a table of operations.\n\nSee [[Note G]].")
        _ = try await store.setTags(["maths"], of: old.id)
        let trip = try await store.create(title: "Weekend in Lisbon", body: "- [x] Book the train\n- [ ] Miradouro da Graça at sunset\n- [ ] Pastéis, the ones Grace likes")
        _ = try await store.setTags(["travel"], of: trip.id)
        let decision = try await store.run {
            try $0.createNode(title: "Decision: store numbers as decimals", body: "Binary was considered and left out: the operators read decimals.\n\nPart of [[Analytical Engine]].", by: agent)
        }
        try await store.addToProject(decision.id, project: engine.id)
        let note = try await store.create(title: "Note G", body: Self.noteG)
        _ = try await store.setTags(["maths", "engine"], of: note.id)
        if let image = image() {
            try await store.attach(image, to: note.id)
        }
        _ = try await store.run {
            try $0.createNode(title: "Call with Grace", body: "Grace asked for a shorter table and for [[Note G]] to say why the cycle repeats.", by: agent)
        }
        model.changed()
    }

    static let noteG = """
    The engine **weaves algebraic patterns** just as the loom weaves flowers and leaves. This note works \
    out the numbers of [[Bernoulli numbers|Bernoulli]] with nothing but the engine.

    ## The table

    | Step | Operation | Result |
    |---|---|---|
    | 1 | `V2 × V3` | 2n |
    | 2 | `V4 − V1` | 2n − 1 |
    | 3 | `V5 + V1` | 2n + 1 |

    ![[diagram.png]]

    ## Still to do

    - [x] Check the sign of the seventh
    - [ ] Shorten the table, as Grace asked
    - [ ] Explain why the cycle repeats

    > It can do whatever we know how to order it to perform.

    ```
    for n in 1...7 {
        run(cycle: n)
    }
    ```
    """

    private static func image() -> URL? {
        let size = CGSize(width: 1200, height: 640)
        let image = UIGraphicsImageRenderer(size: size).image { context in
            UIColor(hex: 0x818CF8).setFill()
            context.fill(CGRect(origin: .zero, size: size))
            for row in 0..<8 {
                for column in 0..<15 where (row * 7 + column * 3) % 5 < 2 {
                    UIColor(hex: 0x0B0B14).setFill()
                    context.fill(CGRect(x: column * 80, y: row * 80, width: 80, height: 80))
                }
            }
        }
        let url = FileManager.default.temporaryDirectory.appending(path: "diagram.png")
        try? image.pngData()?.write(to: url)
        return url
    }
}
#endif
