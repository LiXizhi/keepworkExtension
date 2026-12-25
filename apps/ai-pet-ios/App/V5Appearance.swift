import AIPetCore
import SwiftUI
import ImageIO

/// Bind to the root placement. Only these display preferences belong in UserDefaults.
enum V5AppearancePreferences {
    private static let key = "kw.v5.stage.placement"

    static func load(from defaults: UserDefaults = .standard) -> V5Placement {
        guard let saved = defaults.dictionary(forKey: key) else { return .init() }
        return V5Placement(size: saved["size"] as? Int ?? V5Placement.defaultSize,
                           edge: V5Edge(rawValue: saved["edge"] as? String ?? "") ?? .right,
                           x: (saved["x"] as? NSNumber).map { CGFloat($0.doubleValue) },
                           y: CGFloat((saved["y"] as? NSNumber)?.doubleValue ?? 0.8),
                           snap: saved["snap"] as? Bool ?? true,
                           pinned: saved["pinned"] as? Bool ?? true,
                           quickSwitch: saved["quickSwitch"] as? Bool ?? true)
    }

    static func save(_ p: V5Placement, to defaults: UserDefaults = .standard) {
        defaults.set(["size": p.size, "edge": p.edge.rawValue, "x": Double(p.x), "y": Double(p.y),
                      "snap": p.snap, "pinned": p.pinned, "quickSwitch": p.quickSwitch], forKey: key)
    }
}

struct V5Appearance<Pet: View>: View {
    @Binding var placement: V5Placement
    @ViewBuilder let pet: () -> Pet

    var body: some View {
        Form {
            Section {
                pet().frame(width: CGFloat(placement.size), height: CGFloat(placement.size))
                    .frame(maxWidth: .infinity, minHeight: 200)
                LabeledContent("角色大小", value: "\(placement.size) pt")
                Slider(value: Binding(get: { Double(placement.size) }, set: { placement.resize(Int($0.rounded())) }),
                       in: 120...200, step: 10) { Text("角色大小") }
                    .accessibilityValue("\(placement.size) 点")
                Button("重置大小") { placement.resize(V5Placement.defaultSize) }
            }
            Section {
                Toggle("拖动后自动贴边", isOn: $placement.snap)
                Toggle("收起时保留工作区和会话", isOn: $placement.pinned).disabled(!placement.quickSwitch)
                Toggle("快捷切换", isOn: $placement.quickSwitch)
            } footer: {
                Text("仅在应用内悬浮。连接电脑后，即使关闭快捷切换，也能从更多工具选择工作区和会话。")
            }
        }
        .navigationTitle("悬浮外观")
    }
}

/// Use as a full-screen background only. The app bundles v5_jade.png and v5_night.png.
struct V5StageBackdrop: View {
    let night: Bool
    @Environment(\.displayScale) private var scale
    @State private var image: CGImage?

    var body: some View {
        GeometryReader { proxy in
            let pixels = max(1, Int((max(proxy.size.width, proxy.size.height) * scale).rounded(.up)))
            ZStack {
                if let image {
                    Image(decorative: image, scale: scale).resizable().scaledToFill()
                } else { (night ? Color.indigo : Color.stageMint) }
            }
            .frame(width: proxy.size.width, height: proxy.size.height)
            .clipped()
            .task(id: "\(night)-\(pixels)") {
                let name = night ? "v5_night" : "v5_jade"
                let decoded = await Task.detached(priority: .utility) {
                    Self.thumbnail(named: name, pixels: pixels)
                }.value
                if !Task.isCancelled { image = decoded }
            }
        }
        .accessibilityHidden(true).allowsHitTesting(false)
    }

    nonisolated private static func thumbnail(named name: String, pixels: Int) -> CGImage? {
        guard let url = Bundle.main.url(forResource: name, withExtension: "png"),
              let source = CGImageSourceCreateWithURL(url as CFURL, nil) else { return nil }
        return CGImageSourceCreateThumbnailAtIndex(source, 0, [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceThumbnailMaxPixelSize: pixels,
            kCGImageSourceShouldCacheImmediately: true
        ] as CFDictionary)
    }
}

/// Use in the full-screen header and the floating More menu.
struct V5StageModeButton: View {
    @Binding var state: V5StageState
    var body: some View {
        let full = state.mode == .fullScreen
        Button {
            state.present(full ? .floating : .fullScreen)
        } label: {
            Label(full ? "应用内悬浮" : "全屏陪伴",
                  systemImage: full ? "rectangle.inset.bottomright.filled" : "arrow.up.left.and.arrow.down.right")
                .frame(minHeight: 44)
        }
        .buttonStyle(V5Press())
    }
}
