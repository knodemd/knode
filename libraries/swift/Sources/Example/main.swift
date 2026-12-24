// swift run Example [path of a new space]

import Foundation
import Knode

let path = CommandLine.arguments.dropFirst().first
    ?? FileManager.default.temporaryDirectory
        .appendingPathComponent("\(UUID().uuidString).knode").path
let ada = Author(name: "Ada")

let space = try Space.create(path: path, name: "Garden")
let beds = try space.createNode(
    node: NewNode(title: "Beds", body: "Tomato, then basil.", tags: ["garden"]), by: ada)
_ = try space.createNode(
    node: NewNode(title: "Plan", body: "Dig the [[Beds]] in March."), by: ada)

for hit in try space.search(query: "tom", limit: 10) {
    print("\(hit.title): \(hit.snippet)")
}
for link in try space.links(id: beds.id) {
    print("Beds is \(link.label) \(link.title)")
}
print(path)
