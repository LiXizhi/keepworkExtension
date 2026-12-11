import AIPetCore
import Foundation
import UIKit

/// Manages bundled 大肥鱼 multi-expression iOS app icons via `UIApplication.setAlternateIconName`.
/// Supports both manual user selection and periodic official website remote rotation (`app-icon.json`).
@MainActor
final class AppIconManager: ObservableObject {
    static let shared = AppIconManager()
    static let defaultRemoteConfigURL = "https://cdn.keepwork.com/keepwork/baifan/app-icon.json"

    private static let keyAuto = "baifan.appIcon.autoSync"
    private static let keyCustomURL = "baifan.appIcon.customRemoteURL"
    private static let keyETag = "baifan.appIcon.remoteETag"
    private static let keyLastSync = "baifan.appIcon.lastSyncEpoch"
    private static let keyCachedJSON = "baifan.appIcon.cachedJSON"
    private static let syncCooldownSeconds: TimeInterval = 6 * 60 * 60
    private static let maxConfigBytes = 64 * 1024

    @Published private(set) var activePreset: AppIconPreset
    @Published var autoSyncEnabled: Bool {
        didSet {
            defaults.set(autoSyncEnabled, forKey: Self.keyAuto)
            if autoSyncEnabled {
                Task { await applyCachedScheduleIfNeeded() }
            }
        }
    }
    @Published var customRemoteURL: String
    @Published private(set) var lastStatus: String = ""
    @Published private(set) var syncing: Bool = false

    private let defaults: UserDefaults

    private init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        let initialAuto = defaults.object(forKey: Self.keyAuto) as? Bool ?? true
        self.autoSyncEnabled = initialAuto
        self.customRemoteURL = defaults.string(forKey: Self.keyCustomURL) ?? ""
        self.activePreset = AppIconPreset.from(alternateIconName: UIApplication.shared.alternateIconName)
    }

    var effectiveRemoteURLString: String {
        let trimmed = customRemoteURL.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.hasPrefix("https://") ? trimmed : Self.defaultRemoteConfigURL
    }

    func refreshActiveState() {
        activePreset = AppIconPreset.from(alternateIconName: UIApplication.shared.alternateIconName)
    }

    @discardableResult
    func saveCustomRemoteURL(_ raw: String) -> Bool {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty {
            customRemoteURL = ""
            defaults.removeObject(forKey: Self.keyCustomURL)
            defaults.removeObject(forKey: Self.keyETag)
            return true
        }
        guard trimmed.hasPrefix("https://"), URL(string: trimmed) != nil else {
            return false
        }
        customRemoteURL = trimmed
        defaults.set(trimmed, forKey: Self.keyCustomURL)
        defaults.removeObject(forKey: Self.keyETag)
        return true
    }

    func selectManual(_ preset: AppIconPreset) async {
        autoSyncEnabled = false
        await applyIcon(preset, reason: "已手动切换为「\(preset.label)」")
    }

    func syncRemoteIfNeeded(force: Bool) async {
        if !force && !autoSyncEnabled { return }
        if syncing { return }
        let now = Date().timeIntervalSince1970
        let last = defaults.double(forKey: Self.keyLastSync)
        if !force && (now - last) < Self.syncCooldownSeconds {
            await applyCachedScheduleIfNeeded()
            return
        }
        guard let url = URL(string: effectiveRemoteURLString), url.scheme == "https" else {
            lastStatus = "远程配置地址必须使用 https://"
            return
        }
        syncing = true
        defer { syncing = false }

        var request = URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 6)
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        if let etag = defaults.string(forKey: Self.keyETag), !etag.isEmpty {
            request.setValue(etag, forHTTPHeaderField: "If-None-Match")
        }

        do {
            let (data, response) = try await URLSession.shared.data(for: request)
            guard let http = response as? HTTPURLResponse else {
                lastStatus = "同步跳过，保留当前图标"
                return
            }
            defaults.set(Date().timeIntervalSince1970, forKey: Self.keyLastSync)
            if http.statusCode == 304 {
                lastStatus = "官网表情配置已是最新（304）"
                if autoSyncEnabled { await applyCachedScheduleIfNeeded() }
                return
            }
            guard http.statusCode == 200 else {
                lastStatus = "官网配置暂未发布或不可达（HTTP \(http.statusCode)），保留当前图标"
                return
            }
            guard data.count <= Self.maxConfigBytes else {
                lastStatus = "官网配置超出大小限制，保留当前图标"
                return
            }
            let config = try JSONDecoder().decode(RemoteAppIconConfig.self, from: data)
            if let etag = http.value(forHTTPHeaderField: "ETag"), !etag.isEmpty {
                defaults.set(etag, forKey: Self.keyETag)
            }
            defaults.set(data, forKey: Self.keyCachedJSON)

            if let recommended = config.resolveRecommendedPreset(at: Date()) {
                let campaignSuffix = (config.campaign?.isEmpty == false) ? "（\(config.campaign!)）" : ""
                let msg = "官网推荐「\(recommended.label)」\(campaignSuffix)"
                if autoSyncEnabled {
                    await applyIcon(recommended, reason: msg)
                } else {
                    lastStatus = msg
                }
            } else {
                let raw = config.activeIcon ?? ""
                lastStatus = raw.isEmpty
                    ? "官网配置未指定图标，保留当前图标"
                    : "当前版本未预置「\(raw)」，已自动保持现有图标"
            }
        } catch {
            lastStatus = "同步跳过（离线或网络异常），保留当前图标"
        }
    }

    private func applyCachedScheduleIfNeeded() async {
        guard autoSyncEnabled,
              let data = defaults.data(forKey: Self.keyCachedJSON),
              let config = try? JSONDecoder().decode(RemoteAppIconConfig.self, from: data),
              let recommended = config.resolveRecommendedPreset(at: Date()) else {
            return
        }
        if recommended != activePreset {
            await applyIcon(recommended, reason: "已按官网计划切换为「\(recommended.label)」")
        }
    }

    private func applyIcon(_ preset: AppIconPreset, reason: String) async {
        refreshActiveState()
        guard preset != activePreset else {
            lastStatus = reason
            return
        }
        guard UIApplication.shared.supportsAlternateIcons else {
            lastStatus = "当前系统环境不支持动态切换图标"
            return
        }
        do {
            try await UIApplication.shared.setAlternateIconName(preset.alternateIconName)
            activePreset = preset
            lastStatus = reason
        } catch {
            lastStatus = "切换图标未完成：\(error.localizedDescription)"
        }
    }
}
