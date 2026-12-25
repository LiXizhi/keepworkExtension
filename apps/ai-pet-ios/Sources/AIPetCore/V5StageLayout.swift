import Foundation
import CoreGraphics

public struct V5StageLayout: Equatable, Sendable {
    public static let hit: CGFloat = 44
    public static let icon: CGFloat = 20
    public static let mic: CGFloat = 38
    public static let gap: CGFloat = 6

    public enum Fallback: Equatable, Sendable {
        case pickerWidth, pickerRows, dynamicType, controlsOnly, insufficientSpace
    }

    /// Coordinates are local to the stage. Supply keyboardTop only if the host has not
    /// already consumed keyboard insets through SwiftUI's keyboard safe area.
    public let available: CGRect
    public private(set) var toolbar: CGRect?
    public private(set) var pet: CGRect?
    public private(set) var targets: CGRect?
    public private(set) var bubbles: CGRect?
    public private(set) var panel: CGRect?
    public private(set) var peek: CGRect?
    public private(set) var fallback: Fallback?
    public private(set) var rowHeight: CGFloat
    public private(set) var side: V5Edge
    public private(set) var temporaryDock = false
    public private(set) var travel = CGSize.zero

    public init(safe: CGRect, keyboardTop: CGFloat? = nil, state: V5StageState,
                voice: V5Voice, messageHeight: CGFloat = 0,
                measuredRow: CGFloat = 44, readableWidth: CGFloat = 136,
                editorHeight: CGFloat = 44) {
        let height = max(0, min(keyboardTop ?? safe.maxY, safe.maxY) - safe.minY)
        let width = max(0, safe.width - 20)
        let bounds = CGRect(x: safe.minX + 10, y: safe.minY, width: width, height: height)
        available = bounds
        let p = state.placement
        let full = state.mode == .fullScreen
        let x = full ? 0.5 : p.x
        side = x == 0.5 ? p.edge : (x < 0.5 ? .left : .right)
        rowHeight = max(Self.hit, measuredRow.rounded(.up))
        if state.peeking && voice == .idle && !full && min(width, height) >= Self.hit {
            let d = min(52, width, height)
            peek = CGRect(x: side == .left ? bounds.minX : bounds.maxX - d,
                          y: bounds.minY + p.y * (height - d), width: d, height: d)
            return
        }

        let count = state.controls(voice: voice, muted: false).count
        let divider: CGFloat = voice != .idle && count > 1 ? 1 : 0
        let buttonWidth = Self.hit * CGFloat(count) + divider
        let minWidth = buttonWidth + (state.composing ? 44 : 0)
        guard width >= minWidth, height >= Self.hit else { fallback = .insufficientSpace; return }
        let barWidth = state.composing ? min(307, width) : buttonWidth
        let barHeight = state.composing ? min(height, max(Self.hit, editorHeight)) : Self.hit
        let size = CGFloat(p.size)
        let groupWidth = min(width, max(144, size))
        let showPet = width >= size && height >= barHeight + Self.gap + size
        let petHeight = showPet ? Self.gap + size : 0
        let showFoot = showPet && state.showsTargets(voice: voice)
            && height >= barHeight + petHeight + Self.gap + Self.hit
        let groupHeight = barHeight + petHeight + (showFoot ? Self.gap + Self.hit : 0)
        travel = CGSize(width: width - groupWidth, height: height - groupHeight)
        var left = bounds.minX + x * travel.width
        let top = bounds.minY + (full ? 0.8 : p.y) * travel.height

        if !showPet { fallback = .controlsOnly }
        else if state.picker != nil {
            let minimum = max(136, readableWidth)
            let maxWidth = min(188, travel.width - 10)
            let rows = min(4, (height / rowHeight).rounded(.down) - 2)
            if maxWidth < minimum { fallback = maxWidth < 136 ? .pickerWidth : .dynamicType }
            else if rows < 2 { fallback = .pickerRows }
            else {
                let clearance = side == .right ? left - bounds.minX : bounds.maxX - left - groupWidth
                if clearance - 10 < minimum {
                    left = side == .right ? bounds.maxX - groupWidth : bounds.minX
                    temporaryDock = true
                }
                let w = temporaryDock ? maxWidth : min(188, clearance - 10)
                let h = (rows + 2) * rowHeight
                panel = CGRect(x: side == .right ? left - 10 - w : left + groupWidth + 10,
                               y: max(bounds.minY, top + groupHeight - h), width: w, height: h)
            }
        }

        let center = left + groupWidth / 2
        func aligned(_ w: CGFloat) -> CGFloat {
            min(bounds.maxX - w, max(bounds.minX, center - w / 2))
        }
        toolbar = CGRect(x: aligned(barWidth), y: top, width: barWidth, height: barHeight)
        if showPet {
            pet = CGRect(x: center - size / 2, y: top + barHeight + Self.gap, width: size, height: size)
        }
        if showFoot {
            targets = CGRect(x: left, y: top + groupHeight - Self.hit, width: groupWidth, height: Self.hit)
        }
        let h = min(messageHeight, top - bounds.minY - 12)
        if h >= Self.hit && state.picker == nil {
            let w = min(full ? 312 : 283, width)
            let origin = full ? aligned(w) : (side == .right ? left + groupWidth - w : left)
            bubbles = CGRect(x: max(bounds.minX, min(bounds.maxX - w, origin)),
                             y: top - 12 - h, width: w, height: h)
        }
    }
}
