import Foundation
import CryptoKit

struct WorkspaceIssue: Error {
    let message: String
    init(_ message: String) { self.message = message }
}

// In-memory model of the mobile workspace tools. Record write attempts BEFORE
// validation so a denied write cannot accidentally count as a successful guard.
final class FakeRPC {
    var entries: [String: Data]
    let inaccessible: String?
    var trace: [String] = []
    var writes: [[String: any Sendable]] = []
    var beforeCommit: (() -> Void)?
    var listed: [String] = []
    var reads: [String] = []

    init(_ entries: [String: Data], inaccessible: String?) {
        self.entries = entries
        self.inaccessible = inaccessible
    }

    func files(in folder: String = "") throws -> [String] {
        trace.append("list(\(folder.isEmpty ? "." : folder))")
        listed.append(folder)
        guard folder != inaccessible else { throw WorkspaceIssue("Cannot enumerate parent") }
        let prefix = folder.isEmpty ? "" : folder + "/"
        return Set(entries.keys.compactMap { key -> String? in
            guard key.hasPrefix(prefix) else { return nil }
            let leaf = String(key.dropFirst(prefix.count))
            // Rust workspace_list represents immediate directories with a trailing slash.
            if let slash = leaf.firstIndex(of: "/") { return String(leaf[...slash]) }
            return leaf
        }).sorted()
    }

    func call(_ tool: String, _ arguments: [String: any Sendable] = [:]) throws -> String {
        let path = arguments["path"] as? String ?? ""
        trace.append("\(tool)(\(path))")
        switch tool {
        case "read_file":
            reads.append(path)
            guard let bytes = entries[path] else { throw WorkspaceIssue("No such file") }
            guard bytes.count <= 1_048_576 else { throw WorkspaceIssue("File exceeds 1 MiB") }
            guard let value = String(data: bytes, encoding: .utf8) else { throw WorkspaceIssue("Invalid UTF-8") }
            return value
        case "write_file":
            writes.append(arguments)
            beforeCommit?()
            guard let value = arguments["content"] as? String else { throw WorkspaceIssue("Missing content") }
            if arguments["createOnly"] as? Bool == true {
                guard entries[path] == nil else { throw WorkspaceIssue("Conflict") }
            } else if let hash = arguments["expectedSha256"] as? String {
                guard let bytes = entries[path],
                      SHA256.hash(data: bytes).map({ String(format: "%02x", $0) }).joined() == hash
                else { throw WorkspaceIssue("Conflict") }
            }
            entries[path] = Data(value.utf8)
            return "Saved"
        default:
            fatalError("Unexpected tool: \(tool)")
        }
    }
}

@main struct WorkspaceSaveCheck {
    static func main() {
        var passed = 0
        var total = 0
        let replacement = "新内容 🌱\n"
        let old = Data("旧内容".utf8)
        let oversized = Data(repeating: 65, count: 1_048_577)
        let binary = Data([0xff, 0xfe, 0xc0, 0x80])

        func check(_ label: String, path: String, parent: String, existing: Data? = nil,
                   original: String? = nil, denyList: Bool = false, allow: Bool = false,
                   neighbors: [String: Data] = [:]) {
            total += 1
            var initial = neighbors
            initial[path] = existing
            let rpc = FakeRPC(initial, inaccessible: denyList ? parent : nil)
            var error: String?
            do { try rpc.save(name: path, content: replacement, original: original) }
            catch let failure as WorkspaceIssue { error = failure.message }
            catch let failure { error = "Unexpected: \(failure)" }
            var expected = initial
            if allow { expected[path] = Data(replacement.utf8) }
            let request = rpc.writes.first ?? [:]
            let condition = original != nil ? request["expectedSha256"] is String : request["createOnly"] as? Bool == true
            let writeOK = allow ? (rpc.writes.count == 1 && request.count == 3 && condition
                && request["path"] as? String == path && request["content"] as? String == replacement)
                : rpc.writes.isEmpty
            let checkedParent = !denyList || rpc.listed.contains(parent)
            let checkedOriginal = original == nil || rpc.reads == [path]
            let ok = (error == nil) == allow && writeOK && rpc.entries == expected
                && checkedParent && checkedOriginal
            if ok { passed += 1 }
            print("\(ok ? "PASS" : "FAIL") \(label) | writes=\(rpc.writes.count) | \(rpc.trace.joined(separator: " -> ")) | \(error ?? "saved")")
        }

        check("oversize duplicate", path: "big.txt", parent: "", existing: oversized)
        check("binary duplicate in subfolder", path: "草稿/字节.bin", parent: "草稿", existing: binary)
        check("readable duplicate", path: "note.md", parent: "", existing: old)
        check("empty duplicate deep in tree", path: "a/b/n", parent: "a/b", existing: Data())
        check("externally modified edit", path: "a/n", parent: "a", existing: old, original: "更早的内容")
        check("externally deleted edit", path: "gone", parent: "", original: "旧内容")
        check("unreadable edit", path: "n", parent: "", existing: binary, original: "旧内容")
        check("cannot enumerate root", path: "n", parent: "", denyList: true)
        check("cannot enumerate parent", path: "a/b/n", parent: "a/b", denyList: true)
        check("create at root", path: "n", parent: "", allow: true, neighbors: ["a/n": old])
        check("create in subfolder", path: "a/b/n", parent: "a/b", allow: true,
              neighbors: ["n": old, "a/n": binary, "a/b/nn": oversized])
        check("edit same original", path: "草稿/笔记", parent: "草稿", existing: old,
              original: "旧内容", allow: true)
        check("edit empty original", path: "empty", parent: "", existing: Data(), original: "", allow: true)
        check("case alias of existing file", path: "notes/README.MD", parent: "notes",
              neighbors: ["notes/ReadMe.md": old])
        check("directory shares requested name", path: "notes/archive", parent: "notes",
              neighbors: ["notes/archive/old.md": old])
        let composed = "caf\u{00E9}"
        let decomposed = "cafe\u{0301}"
        precondition(composed == decomposed && !composed.utf8.elementsEqual(decomposed.utf8))
        check("canonically equal but different UTF-8 edit", path: "notes/cafe.txt", parent: "notes",
              existing: Data(decomposed.utf8), original: composed)
        func race(_ label: String, original: String?, concurrent: Data?) {
            total += 1
            let rpc = FakeRPC([:], inaccessible: nil)
            rpc.entries["document"] = original.map { Data($0.utf8) }
            rpc.beforeCommit = { [unowned rpc] in rpc.entries["document"] = concurrent }
            var refused = false
            do { try rpc.save(name: "document", content: replacement, original: original) }
            catch { refused = true }
            let ok = refused && rpc.writes.count == 1 && rpc.entries["document"] == concurrent
            if ok { passed += 1 }
            print("\(ok ? "PASS" : "FAIL") \(label) | conditional writes=\(rpc.writes.count)")
        }
        race("file appeared after listing", original: nil, concurrent: old)
        race("file deleted after read", original: "旧内容", concurrent: nil)
        race("different UTF-8 after read", original: composed, concurrent: Data(decomposed.utf8))
        race("empty file changed after read", original: "", concurrent: old)
        print("\(passed)/\(total) checks passed")
        if passed != total { exit(1) }
    }
}
