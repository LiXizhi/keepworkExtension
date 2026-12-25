import ReplayKit
import CoreImage
import Network

// All connection state lives on one queue. ReplayKit supplies borrowed buffers,
// so encode synchronously before returning, never queue a backlog of frames.
final class SampleHandler: RPBroadcastSampleHandler, @unchecked Sendable {
    private let queue = DispatchQueue(label: "phone-screen.samples")
    private let context = CIContext(options: [.cacheIntermediates: false])
    private var connection: NWConnection?
    private var link: ScreenLink?
    private var sending = false
    private var nextSample: TimeInterval = 0
    private var ended = false

    override func broadcastStarted(withSetupInfo setupInfo: [String: NSObject]?) {
        queue.sync {
            guard let ticket = ScreenLink.consume(), let port = NWEndpoint.Port(rawValue: ticket.port) else {
                finish("请先从白饭军团的「看手机屏幕」中开启共享。")
                return
            }
            link = ticket
            let channel = NWConnection(host: "127.0.0.1", port: port, using: .tcp)
            connection = channel
            channel.stateUpdateHandler = { [weak self] state in
                switch state {
                case .failed, .waiting: self?.finish("连接已结束，请重新开启屏幕共享。")
                default: break
                }
            }
            channel.start(queue: queue)
            // The app never sends data. EOF or any inbound byte revokes capture.
            channel.receive(minimumIncompleteLength: 1, maximumLength: 1) { [weak self] _, _, _, _ in
                self?.finish("手机屏幕共享已停止。")
            }
            queue.asyncAfter(deadline: .now() + ScreenLink.maxDuration) { [weak self] in
                self?.finish("已达到 10 分钟上限，手机屏幕共享已停止。")
            }
        }
    }

    override func broadcastPaused() {
        queue.sync { finish("系统已暂停录屏，手机屏幕共享已停止。") }
    }

    override func broadcastFinished() {
        queue.sync { finish(nil) }
    }

    private func finish(_ message: String?) {
        guard !ended else { return }
        ended = true
        connection?.cancel()
        connection = nil
        link = nil
        if let message {
            finishBroadcastWithError(NSError(domain: "PhoneScreenBroadcast", code: 1,
                                             userInfo: [NSLocalizedDescriptionKey: message]))
        }
    }

    override func processSampleBuffer(_ sampleBuffer: CMSampleBuffer, with sampleBufferType: RPSampleBufferType) {
        guard sampleBufferType == .video else { return }
        queue.sync {
            let now = ScreenLink.now
            guard !ended, !sending, let connection, let link,
                  let buffer = CMSampleBufferGetImageBuffer(sampleBuffer),
                  ScreenLink.admitSample(at: now, nextSample: &nextSample) else { return }
            autoreleasepool {
                let raw = CMGetAttachment(sampleBuffer, key: RPVideoSampleOrientationKey as CFString,
                                          attachmentModeOut: nil) as? NSNumber
                let orientation = CGImagePropertyOrientation(rawValue: raw?.uint32Value ?? 1) ?? .up
                let image = CIImage(cvPixelBuffer: buffer).oriented(orientation)
                let scale = min(1, 1440 / max(image.extent.width, image.extent.height))
                let small = image.transformed(by: CGAffineTransform(scaleX: scale, y: scale))
                let quality = CIImageRepresentationOption(rawValue: kCGImageDestinationLossyCompressionQuality as String)
                guard let jpeg = context.jpegRepresentation(of: small, colorSpace: CGColorSpaceCreateDeviceRGB(),
                                                             options: [quality: 0.74]),
                      let packet = link.packet(jpeg: jpeg, captured: now) else {
                    finish("当前画面处理失败，请重试或选择一张截图。")
                    return
                }
                sending = true
                connection.send(content: packet, completion: .contentProcessed { [weak self] error in
                    self?.sending = false
                    if error != nil { self?.finish("手机屏幕共享已停止。") }
                })
            }
        }
    }
}
