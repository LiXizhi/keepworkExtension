import Foundation

/// Bundled 大肥鱼 multi-expression app icon presets shared by iOS app and unit tests.
public enum AppIconPreset: String, CaseIterable, Codable, Identifiable, Sendable {
    case `default` = "default"
    case happy = "happy"
    case thinking = "thinking"
    case sleeping = "sleeping"
    case cake = "cake"
    case determined = "determined"

    public var id: String { rawValue }

    public var label: String {
        switch self {
        case .default: return "糖醋大厨（默认）"
        case .happy: return "开心送花"
        case .thinking: return "认真搬砖"
        case .sleeping: return "摸鱼打盹"
        case .cake: return "干饭吃蛋糕"
        case .determined: return "加油鼓劲"
        }
    }

    /// Value passed to `UIApplication.shared.setAlternateIconName(_:)`.
    public var alternateIconName: String? {
        switch self {
        case .default: return nil
        case .happy: return "AppIconHappy"
        case .thinking: return "AppIconThinking"
        case .sleeping: return "AppIconSleeping"
        case .cake: return "AppIconCake"
        case .determined: return "AppIconDetermined"
        }
    }

    public static func from(id raw: String?) -> AppIconPreset? {
        guard let trimmed = raw?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(),
              !trimmed.isEmpty else { return nil }
        return AppIconPreset(rawValue: trimmed)
    }

    public static func from(alternateIconName raw: String?) -> AppIconPreset {
        guard let name = raw, !name.isEmpty else { return .default }
        return Self.allCases.first(where: { $0.alternateIconName == name }) ?? .default
    }
}

public struct AppIconScheduleWindow: Codable, Equatable, Sendable {
    public let id: String
    public let startAt: String
    public let endAt: String

    public init(id: String, startAt: String, endAt: String) {
        self.id = id
        self.startAt = startAt
        self.endAt = endAt
    }
}

public struct RemoteAppIconConfig: Codable, Equatable, Sendable {
    public let schemaVersion: Int?
    public let activeIcon: String?
    public let campaign: String?
    public let updatedAt: String?
    public let schedule: [AppIconScheduleWindow]?

    public init(
        schemaVersion: Int? = 1,
        activeIcon: String?,
        campaign: String? = nil,
        updatedAt: String? = nil,
        schedule: [AppIconScheduleWindow]? = nil
    ) {
        self.schemaVersion = schemaVersion
        self.activeIcon = activeIcon
        self.campaign = campaign
        self.updatedAt = updatedAt
        self.schedule = schedule
    }

    /// Resolves the recommended bundled preset for `now`, honoring `schedule` first and
    /// falling back to `activeIcon`. Unknown future IDs are safely ignored (returns `nil`).
    public func resolveRecommendedPreset(at now: Date = Date()) -> AppIconPreset? {
        if let windows = schedule {
            for item in windows {
                guard let preset = AppIconPreset.from(id: item.id),
                      let start = Self.parseISO8601(item.startAt),
                      let end = Self.parseISO8601(item.endAt),
                      now >= start && now <= end else {
                    continue
                }
                return preset
            }
        }
        return AppIconPreset.from(id: activeIcon)
    }

    private static func parseISO8601(_ raw: String) -> Date? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        let withFractional = ISO8601DateFormatter()
        withFractional.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        if let date = withFractional.date(from: trimmed) { return date }
        let plain = ISO8601DateFormatter()
        plain.formatOptions = [.withInternetDateTime]
        return plain.date(from: trimmed)
    }
}
