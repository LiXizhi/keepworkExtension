import Foundation

/// One mono 24 kHz reply. A WebSocket delta need not end on a sample boundary.
public struct RealtimePCMStream {
    public enum Format: Sendable { case int16, float32 }

    private let declared: Format?
    public private(set) var format: Format?
    private var pending = Data()
    private var leadingSilence = Data()

    public init(format: Format? = nil) {
        declared = format
        self.format = format
    }

    public mutating func reset() {
        pending = Data()
        leadingSilence = Data()
        format = declared
    }

    public mutating func decode(_ chunk: Data) -> [Float] {
        if pending.isEmpty {
            pending = chunk
        } else {
            pending.append(chunk)
        }
        if format == nil {
            // Float32 +0 and -0 are silent, but -0 also encodes the PCM16 pair
            // [0, -32768]. Keep those bytes until the reply format is known.
            let aligned = pending.withUnsafeBytes { raw in
                var offset = 0
                while offset + 4 <= raw.count {
                    let bits = raw.loadUnaligned(fromByteOffset: offset, as: UInt32.self)
                    guard Float(bitPattern: UInt32(littleEndian: bits)) == 0 else { break }
                    offset += 4
                }
                return offset
            }
            if aligned > 0 {
                let keep = min(aligned, 192_000 - leadingSilence.count)
                leadingSilence.append(contentsOf: pending.prefix(keep))
                pending = pending.dropFirst(aligned)
            }
            format = Self.detect(pending)
        }
        guard let format else { return [] }
        if !leadingSilence.isEmpty {
            leadingSilence.append(pending)
            pending = leadingSilence
            leadingSilence = Data()
        }
        let width = format == .float32 ? 4 : 2
        let count = pending.count / width
        guard count > 0 else { return [] }
        let output = pending.withUnsafeBytes { raw -> [Float] in
            var samples = [Float](repeating: 0, count: count)
            for index in 0..<count {
                if format == .float32 {
                    let bits = raw.loadUnaligned(fromByteOffset: index * 4, as: UInt32.self)
                    let value = Float(bitPattern: UInt32(littleEndian: bits))
                    samples[index] = value.isFinite ? min(1, max(-1, value)) : 0
                } else {
                    let bits = raw.loadUnaligned(fromByteOffset: index * 2, as: Int16.self)
                    samples[index] = Float(Int16(littleEndian: bits)) / 32768
                }
            }
            return samples
        }
        // Copy at most three bytes so a short tail never retains a whole delta.
        pending = Data(pending.suffix(pending.count % width))
        return output
    }

    /// Drain short replies at audio.done. A cancelled reply uses reset() instead.
    public mutating func finish() -> [Float] {
        defer { reset() }
        if format == nil && !leadingSilence.isEmpty && pending.count < 4 && pending.allSatisfy({ $0 == 0 }) {
            // A partial signed zero adds no format evidence at end of stream.
            return [Float](repeating: 0, count: (leadingSilence.count + pending.count) / 2)
        }
        guard !pending.isEmpty else { return [] }
        if format == nil { format = Self.detect(pending, final: true) ?? .int16 }
        return decode(Data())
    }

    // The gateway advertises "pcm" without a sample width. Prefer the contract's
    // PCM16 unless the first 64 nonzero words resemble normalized Float32 and
    // their PCM16 interpretation is jagged. Quiet PCM16 often looks like tiny
    // finite floats. A steady PCM16 offset can also look like a valid float.
    private static func detect(_ data: Data, final: Bool = false) -> Format? {
        data.withUnsafeBytes { raw in
            var words = 0
            var invalid = 0
            var step = 0
            for index in 0..<min(raw.count / 4, 2048) {
                let bits = UInt32(littleEndian: raw.loadUnaligned(fromByteOffset: index * 4, as: UInt32.self))
                let value = abs(Float(bitPattern: bits))
                if value == 0 { continue }
                words += 1
                // Allow slight source overshoot. Decoded values are still clamped.
                if !(1e-20...1.1).contains(value) { invalid += 1 }
                if invalid > 2 { return .int16 }
                let low = Int(Int16(truncatingIfNeeded: bits))
                let high = Int(Int16(truncatingIfNeeded: bits >> 16))
                step += abs(high - low)
                if words == 64 { return step > 2048 * words ? .float32 : .int16 }
            }
            if final && words >= 16 && invalid == 0 && step > 2048 * words { return .float32 }
            return raw.count >= 8192 ? .int16 : nil
        }
    }
}

/// One microphone run of 16 kHz mono PCM16LE. Keep the full trailing pause
/// for speech recognition, then send periodic audio while a screen tool runs.
public struct ScreenVoiceUplink: Sendable {
    private static let tail = 25_600     // 1.6 seconds
    private static let interval = 3_200 // 200 milliseconds
    private var quietSamples = 0

    public init() {}

    public mutating func reset() {
        quietSamples = 0
    }

    /// Pass through ordinary calls, incomplete samples, and the entire first
    /// buffer above the quiet threshold. No audio is retained between calls.
    public mutating func shouldSend(_ pcm: Data, screenActive: Bool) -> Bool {
        guard screenActive, !pcm.isEmpty, pcm.count.isMultiple(of: 2) else {
            reset()
            return true
        }
        let quiet = pcm.withUnsafeBytes { raw in
            for offset in stride(from: 0, to: raw.count, by: 2) {
                let bits = raw.loadUnaligned(fromByteOffset: offset, as: Int16.self)
                let sample = Int16(littleEndian: bits)
                if sample < -32 || sample > 32 { return false }
            }
            return true
        }
        guard quiet else {
            reset()
            return true
        }

        // Capture conversion yields varying buffer sizes. Keep a buffer that
        // straddles the tail, and carry interval overshoot to avoid drift.
        let inTail = quietSamples < Self.tail
        quietSamples += pcm.count / 2
        if quietSamples >= Self.tail + Self.interval {
            quietSamples = Self.tail + (quietSamples - Self.tail) % Self.interval
            return true
        }
        return inTail
    }
}
