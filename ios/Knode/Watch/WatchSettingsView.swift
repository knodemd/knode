import SwiftUI

/// Where what is recorded on the Apple Watch goes.
struct WatchSettingsView: View {
    @Environment(AppModel.self) private var model
    @State private var space = ""

    var body: some View {
        KForm {
            Section {
                Picker("Space", selection: $space) {
                    ForEach(model.spaces.filter { model.sync.canWrite(in: $0.id) }) { Text($0.name).tag($0.id) }
                }
            } footer: {
                Text("What you record on your Apple Watch goes to this space. Choose one of its projects on the watch. This iPhone turns the recordings into text: nothing is sent anywhere else.").kMeta()
            }
        }
        .navigationTitle("Apple Watch")
        .navigationBarTitleDisplayMode(.inline)
        .onAppear { space = model.watchSpace.id }
        .onChange(of: space) { _, space in
            guard space != model.watchSpace.id else { return }
            model.library.settings.watchSpace = space
            Task { await model.tellWatch() }
        }
    }
}
