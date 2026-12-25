import Foundation
import CryptoKit
import Security

/// A one-use rendezvous for the app and its ReplayKit extension. Only the port and
/// ephemeral key enter Keychain. No screen, transcript, identity or login token does.
struct ScreenLink: Codable, Sendable {
    static let maxBytes = 512 * 1024
    static let maxDuration: TimeInterval = 600
    static let startWindow: TimeInterval = 45
    static let sampleInterval: TimeInterval = 1
    static let maxAge: TimeInterval = 2.5
    static var now: TimeInterval { Double(clock_gettime_nsec_np(CLOCK_MONOTONIC_RAW)) / 1e9 }

    // Skip missed intervals instead of sending catch-up frames after a slow write.
    static func admitSample(at time: TimeInterval, nextSample: inout TimeInterval) -> Bool {
        guard time.isFinite, time >= nextSample else { return false }
        nextSample = time + sampleInterval
        return true
    }

    static func isFresh(captured: TimeInterval, now: TimeInterval = ScreenLink.now) -> Bool {
        (0..<maxAge).contains(now - captured)
    }

    // Time in the encoder and local transport already counts toward the deadline.
    @MainActor
    static func scheduleExpiry(captured: TimeInterval, discard: @escaping @MainActor () -> Void) -> Task<Void, Never> {
        Task {
            let remaining = max(0, captured + maxAge - ScreenLink.now)
            do { try await Task.sleep(for: .seconds(remaining)) } catch { return }
            guard !Task.isCancelled else { return }
            discard()
        }
    }

    let port: UInt16
    private let created: TimeInterval
    private let secret: Data

    init(port: UInt16) {
        self.port = port
        created = Self.now
        secret = SymmetricKey(size: .bits256).withUnsafeBytes { Data($0) }
    }

    private static func query(group: String?) -> [String: Any] {
        var value: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: "com.baifan.screen.rendezvous",
            kSecAttrAccount as String: "one-shot"
        ]
        if let group { value[kSecAttrAccessGroup as String] = group }
        return value
    }

    // The host has its own app ID first and the extension app ID second in its
    // entitlement. The extension only sees its own default Keychain group.
    func publish(group: String) -> Bool {
        guard let data = try? JSONEncoder().encode(self) else { return false }
        Self.remove(group: group)
        var query = Self.query(group: group)
        query[kSecValueData as String] = data
        query[kSecAttrAccessible as String] = kSecAttrAccessibleWhenUnlockedThisDeviceOnly
        return SecItemAdd(query as CFDictionary, nil) == errSecSuccess
    }

    static func remove(group: String) {
        SecItemDelete(query(group: group) as CFDictionary)
    }

    static func consume() -> ScreenLink? {
        let query = query(group: nil)
        var request = query
        request[kSecReturnData as String] = true
        var value: CFTypeRef?
        guard SecItemCopyMatching(request as CFDictionary, &value) == errSecSuccess,
              SecItemDelete(query as CFDictionary) == errSecSuccess,
              let data = value as? Data, let link = try? JSONDecoder().decode(Self.self, from: data),
              link.port != 0, link.secret.count == 32, (0...startWindow).contains(now - link.created) else { return nil }
        return link
    }

    // Authenticated, bounded records even if another local app guesses the port.
    func packet(jpeg: Data, captured: TimeInterval) -> Data? {
        guard !jpeg.isEmpty, jpeg.count <= Self.maxBytes - 36 else { return nil }
        var payload = withUnsafeBytes(of: captured.bitPattern.bigEndian) { Data($0) }
        payload.append(jpeg)
        guard let sealed = try? AES.GCM.seal(payload, using: SymmetricKey(data: secret)).combined else { return nil }
        var result = withUnsafeBytes(of: UInt32(sealed.count).bigEndian) { Data($0) }
        result.append(sealed)
        return result
    }

    func open(_ bytes: Data, after previous: TimeInterval) -> (jpeg: Data, captured: TimeInterval)? {
        guard (37...Self.maxBytes).contains(bytes.count),
              let box = try? AES.GCM.SealedBox(combined: bytes),
              let payload = try? AES.GCM.open(box, using: SymmetricKey(data: secret)) else { return nil }
        let time = TimeInterval(bitPattern: payload.withUnsafeBytes { $0.loadUnaligned(as: UInt64.self).bigEndian })
        guard time > previous, time >= created, Self.isFresh(captured: time) else { return nil }
        return (Data(payload.dropFirst(8)), time)
    }
}
