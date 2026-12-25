import Foundation

// No Keychain access, system broadcast, credentials or real images.
@main
struct ScreenLinkCheck {
    @MainActor static func main() async throws {
        var next: TimeInterval = 0
        func sample(_ time: TimeInterval) -> Bool { ScreenLink.admitSample(at: time, nextSample: &next) }
        precondition(sample(10) && !sample(10.999) && sample(11))
        precondition(!sample(11.999) && sample(12))
        precondition(sample(90) && !sample(90) && !sample(90.999) && sample(91))
        precondition(!sample(.nan) && !sample(.infinity) && sample(92))
        precondition(!ScreenLink.isFresh(captured: 10, now: 9.999))
        precondition(ScreenLink.isFresh(captured: 10, now: 12.499))
        precondition(!ScreenLink.isFresh(captured: 10, now: 12.5))
        precondition(!ScreenLink.isFresh(captured: 10, now: 12.501))
        print("PASS 1 s sampling, no catch-up bursts, strict 2.5 s freshness")


        let grant = ScreenLink(port: 9123)
        let copy = try JSONDecoder().decode(ScreenLink.self, from: JSONEncoder().encode(grant))
        let synthetic = Data(repeating: 0x6c, count: 24_576)
        let captured = ScreenLink.now
        let record = grant.packet(jpeg: synthetic, captured: captured)!
        let length = record.withUnsafeBytes { Int($0.loadUnaligned(as: UInt32.self).bigEndian) }
        precondition(record.count == length + 4)
        let wire = Data(record.dropFirst(4))
        precondition(wire.range(of: synthetic) == nil)
        let opened = copy.open(wire, after: 0)
        precondition(opened?.jpeg == synthetic && opened?.captured == captured)
        precondition(copy.open(wire, after: captured) == nil, "Replay rejected")
        precondition(ScreenLink(port: grant.port).open(wire, after: 0) == nil, "New session, new key")
        var forged = wire
        forged[forged.count / 2] ^= 0x2
        precondition(copy.open(forged, after: 0) == nil)
        precondition(copy.open(wire.dropLast(), after: 0) == nil)
        for timestamp in [captured - ScreenLink.maxAge - 1, captured + 3600, .infinity, .nan] {
            let invalid = grant.packet(jpeg: synthetic, captured: timestamp)!
            precondition(copy.open(invalid.dropFirst(4), after: 0) == nil)
        }
        precondition(grant.packet(jpeg: Data(), captured: captured) == nil)
        precondition(grant.packet(jpeg: Data(count: ScreenLink.maxBytes), captured: captured) == nil)
        print("PASS encrypted frame, key isolation, corruption, size, timestamp, replay")

        // Exercise the production timer with a replacement and no further callbacks.
        var slot: Data? = Data([1])
        let old = ScreenLink.scheduleExpiry(captured: captured) { slot = nil }
        await Task.yield()
        old.cancel()
        slot = Data([2])
        let stamp = ScreenLink.now
        let current = ScreenLink.scheduleExpiry(captured: stamp) { slot = nil }
        await old.value
        precondition(slot == Data([2]), "A canceled timer must not erase a newer frame")
        await current.value
        precondition(slot == nil && ScreenLink.now - stamp >= 2.49)
        precondition(copy.open(wire, after: 0) == nil, "A delayed valid packet must not refresh the TTL")
        print("PASS replaced timer, automatic release without new frames, delayed packet rejected")
    }
}
