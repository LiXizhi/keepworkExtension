import Foundation
import AIPetCore

@MainActor enum RealtimePCM16Tests {
    static func check() throws {
        var stream = RealtimePCMStream(format: .int16)
        try expect(stream.decode(Data()).isEmpty)
        let limits = Data([0x00, 0x80, 0xff, 0xff, 0, 0, 1, 0, 0xff, 0x7f, 0x34, 0x12])
        let values: [Int16] = [.min, -1, 0, 1, .max, 0x1234]
        let normalized = values.map { Float($0) / 32768 }
        try expect(stream.decode(limits) == normalized)
        for (index, byte) in limits.enumerated() {
            let output = stream.decode(Data([byte]))
            try expect(output == (index.isMultiple(of: 2) ? [] : [normalized[index / 2]]))
            try expect(stream.decode(Data()).isEmpty)
        }

        // A cancelled reply's last low byte must never prefix the next reply.
        try expect(stream.decode(Data([0x34, 0x12, 0xab])) == [Float(0x1234) / 32768])
        stream.reset()
        try expect(stream.decode(limits) == normalized)
        try expect(stream.decode(Data([0xcd])).isEmpty)
        stream.reset()
        stream.reset()
        try expect(stream.decode(Data([0x00])).isEmpty)
        try expect(stream.decode(Data([0x80])) == [-1])

        // Encode known samples independently of the decoder and the host byte order.
        let samples = (0..<4800).map { Int16(truncatingIfNeeded: $0 * 7919 + 12345) }
        let expected = samples.map { Float($0) / 32768 }
        var bytes = Data([0xaa, 0xbb, 0xcc])
        for sample in samples {
            let bits = UInt16(bitPattern: sample)
            bytes.append(UInt8(truncatingIfNeeded: bits))
            bytes.append(UInt8(bits >> 8))
        }
        bytes.append(0xdd)
        let payload = bytes[3..<(bytes.endIndex - 1)]
        try expect(payload.startIndex == 3 && payload.count == 9600)

        // Check each call, including the precise point when a complete sample is due.
        func verify(_ sizes: [Int], slices: Bool = false) throws {
            var decoder = RealtimePCMStream(format: .int16)
            var offset = 0
            for size in sizes {
                let end = offset + size
                let chunk = payload[(payload.startIndex + offset)..<(payload.startIndex + end)]
                let output = decoder.decode(slices ? chunk : Data(chunk))
                try expect(output.count == end / 2 - offset / 2)
                try expect(output.elementsEqual(expected[(offset / 2)..<(end / 2)]))
                offset = end
            }
            try expect(offset == payload.count)
            try expect(decoder.decode(Data()).isEmpty)
        }

        try verify(Array(repeating: 480, count: 20))
        try verify([479, 481] + Array(repeating: 480, count: 18))
        try verify([481, 0, 480, 479] + Array(repeating: 480, count: 17), slices: true)
        try verify([959, 8641])
        try verify([1, 2, 0, 3, 9594], slices: true)

        var seed: UInt64 = 0x5eed
        var remaining = payload.count
        var sizes: [Int] = []
        while remaining > 0 {
            seed = seed &* 6364136223846793005 &+ 1442695040888963407
            let size = min(remaining, Int((seed >> 32) % 511) + 1)
            sizes.append(size)
            remaining -= size
        }
        try verify(sizes)
        try verify(sizes, slices: true)
        try checkScreenUplink()
    }

    private static func checkScreenUplink() throws {
        func silence(_ samples: Int) -> Data { Data(repeating: 0, count: samples * 2) }
        let frame = silence(640) // 40 ms
        var normal = ScreenVoiceUplink()
        var screen = ScreenVoiceUplink()
        var count = 0
        for n in 1...250 {
            try expect(normal.shouldSend(frame, screenActive: false))
            let sent = screen.shouldSend(frame, screenActive: true)
            try expect(sent == (n <= 40 || n.isMultiple(of: 5)))
            if sent { count += 1 }
        }
        try expect(count == 82)

        // Exactly +/-32 stays quiet, including in a nonzero, unaligned slice.
        let edge = Data([0xff, 0x20, 0, 0xe0, 0xff, 0xff])
        try expect(!screen.shouldSend(edge[1..<5], screenActive: true))
        for value: Int16 in [33, -33, .max, .min] {
            var voice = frame
            let bits = UInt16(bitPattern: value)
            let index = value > 0 ? 0 : frame.count - 2
            voice[index] = UInt8(truncatingIfNeeded: bits)
            voice[index + 1] = UInt8(bits >> 8)
            try expect(screen.shouldSend(voice, screenActive: true))
            for _ in 0..<40 { try expect(screen.shouldSend(frame, screenActive: true)) }
            try expect(!screen.shouldSend(frame, screenActive: true))
        }

        // Discontinuities and closing a grant must give the next run a full tail.
        for (bytes, active) in [(frame, false), (Data(), true), (silence(639) + Data([0]), true)] {
            try expect(screen.shouldSend(bytes, screenActive: active))
            try expect(screen.shouldSend(silence(25_599), screenActive: true))
            try expect(screen.shouldSend(silence(2), screenActive: true))
            try expect(!screen.shouldSend(silence(3_198), screenActive: true))
            try expect(screen.shouldSend(silence(1), screenActive: true))
        }

        // Example 48 kHz -> 16 kHz conversion: 1024 input samples yield
        // alternating lengths. Check absolute sample boundaries over many periods.
        screen.reset()
        var consumed = 0
        for n in 0..<600 {
            let length = n % 3 == 2 ? 342 : 341
            let end = consumed + length
            let keep = consumed < 25_600 || end / 3_200 > consumed / 3_200
            try expect(screen.shouldSend(silence(length), screenActive: true) == keep)
            consumed = end
        }
    }

    static func checkDetection() throws {
        func bytes(_ samples: [Float]) -> Data {
            var data = Data()
            for sample in samples {
                var bits = sample.bitPattern.littleEndian
                withUnsafeBytes(of: &bits) { data.append(contentsOf: $0) }
            }
            return data
        }
        var stream = RealtimePCMStream()
        let wave: [Float] = (0..<2400).map { Float(0.25 * sin(Double($0) * 2 * .pi * 440 / 24000)) }
        let input = [Float](repeating: 0, count: 95) + wave
        let payload = bytes(input)
        var output: [Float] = []
        for start in stride(from: 0, to: payload.count, by: 137) {
            output += stream.decode(payload[start..<min(start + 137, payload.count)])
        }
        try expect(stream.format == .float32)
        try expect(output == input)
        try expect(stream.decode(bytes([.infinity, -.infinity, .nan, -2, 2])) == [0, 0, 0, -1, 1])
        try expect(stream.decode(Data([0xaa, 0xbb, 0xcc])).isEmpty)
        try expect(stream.finish().isEmpty && stream.format == nil)

        try expect(stream.decode(Data(repeating: 0, count: 12288)).isEmpty)
        try expect(stream.format == nil)
        try expect(stream.decode(payload) == [Float](repeating: 0, count: 3072) + input)
        stream.reset()
        try expect(stream.decode(bytes([Float](repeating: -0.0, count: 160))).isEmpty)
        try expect(stream.decode(payload) == [Float](repeating: 0, count: 160) + input)
        stream.reset()
        let offsetPCM = Data(repeating: 0x3e, count: 512)
        try expect(stream.decode(offsetPCM).count == 256 && stream.format == .int16)
        stream.reset()
        let short = Array(wave.prefix(40))
        try expect(stream.decode(bytes(short)).isEmpty)
        try expect(stream.finish() == short)
        let loud = wave.map { $0 * 4.2 }
        try expect(stream.decode(bytes(loud)) == loud.map { min(1, max(-1, $0)) })
        stream.reset()
        let ints = wave.map { Int16($0 * 32768) }
        let integerPCM = ints.map { $0.littleEndian }.withUnsafeBytes { Data($0) }
        try expect(stream.decode(Data([0, 0, 0, 0x80])).isEmpty)
        try expect(stream.decode(integerPCM).prefix(2).elementsEqual([0, -1]))
        stream.reset()
        for remainder in 0...3 {
            let silence = bytes([Float](repeating: -0.0, count: 96)) + Data(repeating: 0, count: remainder)
            try expect(stream.decode(silence).isEmpty)
            try expect(stream.finish() == [Float](repeating: 0, count: silence.count / 2))
        }
        let left = stream.decode(integerPCM.prefix(479))
        let right = stream.decode(integerPCM.dropFirst(479))
        try expect(stream.format == .int16)
        try expect(left + right == ints.map { Float($0) / 32768 })
        stream.reset()
        try expect(stream.decode(Data([1, 0, 2, 0, 3])).isEmpty)
        try expect(stream.finish() == [1 / 32768, 2 / 32768])
        try expect(stream.decode(Data(repeating: 0, count: 100)).isEmpty)
        stream.reset()
        try expect(stream.decode(payload) == input)
        stream.reset()
        try expect(stream.decode(Data(repeating: 1, count: 512)).count == 256)
        try expect(stream.format == .int16)
    }
}
