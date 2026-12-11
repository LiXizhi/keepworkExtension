import Foundation
import AIPetCore

struct AppIconCatalogTests {
    @MainActor func resolvesScheduleAndIgnoresUnknownFutureIds() throws {
        let json = """
        {
          "schemaVersion": 1,
          "activeIcon": "happy",
          "campaign": "2026-12-test",
          "schedule": [
            {
              "id": "future_2028_dragon",
              "startAt": "2026-12-10T00:00:00Z",
              "endAt": "2026-12-20T00:00:00Z"
            },
            {
              "id": "cake",
              "startAt": "2026-12-10T00:00:00Z",
              "endAt": "2026-12-20T00:00:00Z"
            }
          ]
        }
        """
        let config = try JSONDecoder().decode(RemoteAppIconConfig.self, from: Data(json.utf8))
        let formatter = ISO8601DateFormatter()
        let inWindow = try require(formatter.date(from: "2026-12-15T12:00:00Z"))
        let outWindow = try require(formatter.date(from: "2026-12-25T12:00:00Z"))

        try expect(config.resolveRecommendedPreset(at: inWindow) == .cake)
        try expect(config.resolveRecommendedPreset(at: outWindow) == .happy)

        let unknownOnly = RemoteAppIconConfig(activeIcon: "unknown_future_pose")
        try expect(unknownOnly.resolveRecommendedPreset(at: inWindow) == nil)
        try expect(AppIconPreset.default.alternateIconName == nil)
        try expect(AppIconPreset.from(alternateIconName: "AppIconCake") == .cake)
        try expect(AppIconPreset.from(alternateIconName: "NonExistent") == .default)
    }
}
