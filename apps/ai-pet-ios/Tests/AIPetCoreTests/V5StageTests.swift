import Foundation
import CoreGraphics
import AIPetCore

@MainActor enum V5StageTests {
    static func run() throws {
        try toolbar()
        try browsing()
        try placements()
        try matrix()
    }

    private static func browsing() throws {
        var s = V5StageState()
        let target = RelayTarget(login: "user", host: "host", role: "gpt", backend: "codex", account: "", workspace: "old")
        for mode in [V5Mode.floating, .fullScreen] {
            s.present(mode)
            let layout = V5StageLayout(safe: CGRect(x: 0, y: 0, width: 393, height: 630), state: s, voice: .idle)
            let pet = try require(layout.pet)
            let foot = try require(layout.targets)
            try expect(foot.minY > pet.maxY && foot.height >= 44)
            s.setPicker(.workspace)
            s.setPicker(.session, workspace: "new")
            try expect(s.browsingWorkspace == "new" && target.workspace == "old")
            let preview = target.browsing(s.browsingWorkspace)
            try expect(preview.workspace == "new" && preview.host == target.host && preview.account == target.account)
            s.setPicker(nil)
            try expect(s.browsingWorkspace == nil && target.browsing(nil) == target)
            s.setPicker(.session, workspace: "new")
            s.setComposing(true)
            try expect(s.picker == nil && s.browsingWorkspace == nil)
            s.setComposing(false)
        }
    }

    private static func toolbar() throws {
        var gate = V5StartGate()
        let first = try require(gate.begin(voice: .idle))
        try expect(gate.begin(voice: .idle) == nil)
        gate.cancel()
        let next = try require(gate.begin(voice: .paused))
        gate.finish(first)
        try expect(gate.starting && gate.begin(voice: .paused) == nil)
        gate.finish(next)
        try expect(!gate.starting && gate.begin(voice: .listening) == nil)
        var s = V5StageState(mode: .floating)
        try expect(V5StageLayout.icon == 20 && V5StageLayout.hit == 44 && V5StageLayout.mic == 38)
        try expect(s.placement.size == 160)
        try expect(s.controls(voice: .idle, muted: false) == [.keyboard, .more, .start])
        try expect(s.tapPet(voice: .idle) == nil)
        try expect(s.controls(voice: .idle, muted: false) == [.start])
        try expect(s.controls(voice: .connecting, muted: false) == [.hangUp])
        try expect(s.controls(voice: .listening, muted: true) == [.unmute, .hangUp])
        try expect(s.controls(voice: .speaking, muted: false) == [.interrupt, .mute, .hangUp])
        try expect(s.controls(voice: .paused, muted: true) == [.resume, .hangUp])
        try expect(s.tapPet(voice: .speaking) == .interrupt)
        try expect(s.showsTargets(voice: .paused))
        s.placement.pinned = false
        try expect(!s.showsTargets(voice: .idle))
        try expect(s.showsTargets(voice: .listening))
        s.placement.quickSwitch = false
        try expect(!s.showsTargets(voice: .listening))
        s.peek(voice: .speaking)
        try expect(!s.peeking)
        s.peek(voice: .idle)
        let safe = CGRect(x: 0, y: 0, width: 393, height: 600)
        try expect(V5StageLayout(safe: safe, state: s, voice: .idle).peek != nil)
        try expect(V5StageLayout(safe: safe, state: s, voice: .listening).toolbar != nil)
        _ = s.tapPet(voice: .idle)
        s.setComposing(true)
        try expect(s.controls(voice: .idle, muted: false) == [.close, .send])
        try expect(s.controls(voice: .paused, muted: true) == [.close, .send, .hangUp])
        let before = s
        for _ in 0..<5 {
            s.present(.fullScreen)
            try expect(s.composing && s.controls(voice: .speaking, muted: true).last == .hangUp)
            s.present(.floating)
            try expect(s == before)
        }
        s.setPicker(.session)
        try expect(!s.composing)
        s.endCallPresentation()
        try expect(!s.expanded && !s.peeking && s.picker == nil)
        try expect(V5Voice(resumeRequested: true, paused: false, connecting: false,
                           active: false, ready: false, state: "idle") == .paused)
        try expect(V5Voice(resumeRequested: true, paused: true, connecting: true,
                           active: false, ready: false, state: "idle") == .connecting)
        try expect(V5Voice(resumeRequested: false, paused: false, connecting: false,
                           active: true, ready: false, state: "speaking") == .connecting)
    }

    private static func placements() throws {
        var s = V5StageState()
        func layout(_ width: CGFloat, _ h: CGFloat = 768, row: CGFloat = 44,
                    minimum: CGFloat = 136) -> V5StageLayout {
            V5StageLayout(safe: CGRect(x: 17, y: 39, width: width, height: h), state: s,
                          voice: .paused, messageHeight: 500,
                          measuredRow: row, readableWidth: minimum)
        }
        let original = layout(393)
        try expect(original.pet?.midX == 213.5 && original.bubbles?.width == 312)
        s.setPicker(.workspace)
        let open = layout(393)
        try expect(open.temporaryDock && open.panel?.width == 188 && open.panel?.height == 264)
        try expect(open.panel!.maxX + 10 == open.pet!.minX)
        s.setPicker(nil)
        try expect(layout(393) == original)
        s.present(.floating)
        try expect(layout(393).bubbles?.width == 283)
        s.placement.move(x: 0.1, y: 0.15, released: true)
        try expect(s.placement.x == 0 && s.placement.edge == .left)
        s.placement.move(x: 0.5, y: 0.8, released: false)
        s.setPicker(.session)
        try expect(layout(393).side == .left && layout(393).panel!.minX == layout(393).pet!.maxX + 10)
        s.placement.resize(Int.max)
        try expect(layout(393).panel?.width == 163)
        try expect(layout(360).fallback == .pickerWidth && layout(320).fallback == .pickerWidth)
        try expect(layout(366).panel?.width == 136 && layout(365).panel == nil)
        try expect(layout(393, minimum: 164).fallback == .dynamicType)
        try expect(layout(393, 319, row: 80).fallback == .pickerRows)
        try expect(layout(393, 320, row: 80).panel?.height == 320)
        try expect(s.placement.size == 200 && s.placement.x == 0.5)
        s.placement.resize(Int.min)
        try expect(s.placement.size == 120 && layout(320).panel?.width == 146)
        s.placement.resize(155)
        try expect(s.placement.size == 160)
        s.setComposing(true)
        let ime = V5StageLayout(safe: CGRect(x: 0, y: 40, width: 320, height: 680), keyboardTop: 152,
                                state: s, voice: .paused, editorHeight: 56)
        try expect(ime.fallback == .controlsOnly && ime.pet == nil && ime.targets == nil)
        try expect(ime.toolbar!.maxY <= 152 && ime.toolbar!.height == 56)
    }

    private static func matrix() throws {
        var count = 0
        for size in V5Placement.sizes {
            for width: CGFloat in [320, 360, 393, 768, 852] {
                for height: CGFloat in [100, 260, 320, 750] {
                    for x: CGFloat in [0, 0.3, 0.5, 0.75, 1] {
                        for y: CGFloat in [0, 0.5, 1] {
                            for mode: V5Mode in [.floating, .fullScreen] {
                                for action in 0...2 {
                                    var state = V5StageState(mode: mode, placement: .init(size: size, x: x, y: y))
                                    if action == 1 { state.setPicker(.session) }
                                    if action == 2 { state.setComposing(true) }
                                    let safe = CGRect(x: 22, y: 44, width: width, height: 768)
                                    let l = V5StageLayout(safe: safe, keyboardTop: 44 + height, state: state,
                                                          voice: .speaking, messageHeight: 300)
                                    try expect(l.toolbar != nil && l.toolbar!.height == 44)
                                    if let pet = l.pet {
                                        try expect(pet.width == CGFloat(size) && pet.height == pet.width)
                                        try expect(l.toolbar!.maxY + 6 == pet.minY)
                                    }
                                    let frames = [l.pet, l.panel, l.toolbar, l.bubbles, l.targets].compactMap { $0 }
                                    for (i, frame) in frames.enumerated() {
                                        try expect(l.available.insetBy(dx: -0.001, dy: -0.001).contains(frame))
                                        for other in frames.dropFirst(i + 1) {
                                            try expect(!frame.intersects(other))
                                        }
                                    }
                                    count += 1
                                }
                            }
                        }
                    }
                }
            }
        }
        try expect(count == 16_200)
        print("PASS \(count) V5 safe-area/keyboard combinations")
    }
}
