import Foundation

/// Presentation only. Voice, drafts, identity and asynchronous requests stay with the root coordinator.
public enum V5Voice: Equatable, Sendable {
    case idle, connecting, listening, thinking, speaking, paused

    public init(resumeRequested: Bool, paused: Bool, connecting: Bool, active: Bool, ready: Bool, state: String) {
        if connecting { self = .connecting }
        else if paused || resumeRequested { self = .paused }
        else if !active { self = .idle }
        else if !ready { self = .connecting }
        else if state == "speaking" { self = .speaking }
        else if state == "thinking" { self = .thinking }
        else { self = .listening }
    }
}

public enum V5Control: Hashable, Sendable {
    case keyboard, more, start, resume, mute, unmute, interrupt, hangUp, close, send
}

public enum V5Picker: String, Identifiable, Sendable {
    case workspace, session
    public var id: String { rawValue }
}

public enum V5Edge: String, Sendable { case left, right }
public enum V5Mode: Sendable { case floating, fullScreen }

/// Store these fields as preferences, never the temporarily displaced layout.
public struct V5Placement: Equatable, Sendable {
    public static let sizes = stride(from: 120, through: 200, by: 10)
    public static let defaultSize = 160
    public private(set) var size = defaultSize
    public private(set) var edge: V5Edge
    public private(set) var x: CGFloat
    public private(set) var y: CGFloat
    public var snap: Bool
    public var pinned: Bool
    public var quickSwitch: Bool

    public init(size: Int = defaultSize, edge: V5Edge = .right, x: CGFloat? = nil,
                y: CGFloat = 0.8, snap: Bool = true, pinned: Bool = true, quickSwitch: Bool = true) {
        self.edge = edge
        self.x = Self.unit(x ?? (edge == .left ? 0 : 1))
        self.y = Self.unit(y)
        self.snap = snap
        self.pinned = pinned
        self.quickSwitch = quickSwitch
        resize(size)
    }

    public mutating func resize(_ points: Int) {
        size = (min(200, max(120, points)) + 5) / 10 * 10
    }

    public mutating func move(x: CGFloat, y: CGFloat, released: Bool) {
        self.x = Self.unit(x)
        self.y = Self.unit(y)
        if self.x != 0.5 { edge = self.x < 0.5 ? .left : .right }
        if released && snap { self.x = edge == .left ? 0 : 1 }
    }

    private static func unit(_ value: CGFloat) -> CGFloat { min(1, max(0, value)) }
}

public struct V5StageState: Equatable, Sendable {
    public var placement: V5Placement
    public private(set) var mode: V5Mode
    public private(set) var expanded = true
    public private(set) var peeking = false
    public private(set) var composing = false
    public private(set) var picker: V5Picker?
    /// Temporary scope of the session list. The coordinator still owns the active workspace.
    public private(set) var browsingWorkspace: String?

    public init(mode: V5Mode = .fullScreen, placement: V5Placement = .init()) {
        self.mode = mode
        self.placement = placement
    }

    public mutating func present(_ mode: V5Mode) {
        self.mode = mode
        peeking = false
    }

    public mutating func setPicker(_ picker: V5Picker?, workspace: String? = nil) {
        self.picker = picker
        browsingWorkspace = picker == .session ? workspace : nil
        if picker != nil { composing = false; peeking = false }
    }

    public mutating func setComposing(_ enabled: Bool) {
        composing = enabled
        if enabled { setPicker(nil); peeking = false }
    }

    public mutating func endCallPresentation() {
        expanded = false
        peeking = false
        composing = false
        setPicker(nil)
    }

    public mutating func peek(voice: V5Voice) {
        guard voice == .idle, mode == .floating, picker == nil, !composing else { return }
        peeking = true
    }

    /// Only speaking has an engine action. No tap on the pet can start or resume audio.
    public mutating func tapPet(voice: V5Voice) -> V5Control? {
        if peeking { peeking = false }
        else if picker != nil { setPicker(nil) }
        else if voice == .speaking { return .interrupt }
        else if voice == .idle && !composing { expanded.toggle() }
        return nil
    }

    public func showsTargets(voice: V5Voice) -> Bool {
        placement.quickSwitch && (placement.pinned || expanded || voice != .idle || picker != nil)
    }

    public func controls(voice: V5Voice, muted: Bool) -> [V5Control] {
        if composing { return voice == .idle ? [.close, .send] : [.close, .send, .hangUp] }
        let mic: V5Control = muted ? .unmute : .mute
        switch voice {
        case .idle: return expanded ? [.keyboard, .more, .start] : [.start]
        case .connecting: return [.hangUp]
        case .paused: return [.resume, .hangUp]
        case .thinking, .speaking: return [.interrupt, mic, .hangUp]
        case .listening: return [mic, .hangUp]
        }
    }
}

/// Held by the root across route changes. Covers the interval before the engine
/// publishes connecting, including async login and permission checks.
public struct V5StartGate: Sendable {
    private var pending: UUID?
    public init() {}
    public var starting: Bool { pending != nil }

    public mutating func begin(voice: V5Voice) -> UUID? {
        guard !starting, voice == .idle || voice == .paused else { return nil }
        let id = UUID()
        pending = id
        return id
    }

    public mutating func finish(_ id: UUID) {
        if id == pending { pending = nil }
    }

    public mutating func cancel() { pending = nil }
}
