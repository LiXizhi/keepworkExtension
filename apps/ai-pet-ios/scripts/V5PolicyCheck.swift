import Foundation
import AIPetCore

// Standalone runner compiled with the working tree's AIPetCore sources.
@main struct V5PolicyCheck {
    static func rows(_ file: String) throws -> [[String]] {
        let url = URL(fileURLWithPath: CommandLine.arguments[1]).appendingPathComponent(file + ".tsv")
        return try String(contentsOf: url, encoding: .utf8).split(separator: "\n").dropFirst()
            .map { $0.split(separator: "\t").map(String.init) }
    }

    static func target(_ row: [String]) -> RelayTarget {
        RelayTarget(login: row[1], host: row[2], role: row[3], backend: row[4], account: row[5], workspace: row[6])
    }

    @MainActor static func main() throws {
        let panels = try String(contentsOfFile: CommandLine.arguments[2], encoding: .utf8).split(separator: "\n")
        precondition(panels.count == 24)
        precondition(V5StageLayout.icon == 20 && V5StageLayout.hit == 44 && V5StageLayout.mic == 38)
        for panel in panels {
            let t = panel.split(separator: "\t")
            let left = t[2] == "left"
            let placement = V5Placement(size: Int(t[1])!, edge: left ? .left : .right)
            var state = V5StageState(mode: .floating, placement: placement)
            state.setPicker(left ? .session : .workspace)
            let rect = CGRect(x: 10, y: 30, width: Int(t[0])!, height: 780)
            let layout = V5StageLayout(safe: rect, state: state, voice: .idle)
            if t[3] == "fallback" {
                precondition(layout.panel == nil && layout.fallback == .pickerWidth)
            } else {
                let box = layout.panel!, pet = layout.pet!
                precondition(box.width == CGFloat(Int(t[4])!) && box.height - 88 == 176)
                precondition(t[3] == "left" ? box.maxX <= pet.minX : box.minX >= pet.maxX)
                precondition(rect.contains(box))
            }
            state.setPicker(nil)
            precondition(state.placement == placement)
        }
        print("PASS iOS layout constants and 24 shared panel cases")
        let targets = try rows("targets")
        let a = target(targets[0])
        for row in targets {
            let b = target(row)
            precondition((a.grantScope == b.grantScope) == Bool(row[7]), row[0])
            precondition((a.identity == b.identity) == Bool(row[8]), row[0])
        }
        let receipts = try rows("receipts")
        for row in receipts {
            let json = try JSONSerialization.data(withJSONObject: ["requestId": row[1], "state": row[2], "future": 1])
            let result = try JSONDecoder().decode(RelaySubmission.self, from: json)
            precondition(result.acknowledges("r1") == Bool(row[4]), row[0])
        }
        let rig = Rig()
        do {
            try rig.voice.startByUser(rig.admission(permission: false), now: rig.now)
            preconditionFailure("mic denied")
        } catch AdmissionError.denied {}
        rig.voice.visibilityChanged(isVisible: true)
        precondition(rig.io.starts == 0)
        try rig.start()
        let old = rig.voice.outputFence!
        rig.voice.permissionRevoked()
        rig.voice.select(nil)
        rig.voice.select(rig.context)
        rig.voice.visibilityChanged(isVisible: true)
        rig.voice.interruptionEnded()
        precondition(!rig.io.capture && rig.io.starts == 1)
        precondition(!rig.voice.receiveAudio(Data([1]), fence: old, sequence: 1, now: rig.now))
        print("PASS Swift \(targets.count) scope + \(receipts.count) ack rows, VoiceSession revoke and return")
    }
}
