import Darwin
import Foundation
import AIPetCore

/// Discovers mobile-relay instances on the same Wi-Fi LAN via Bonjour.
/// Only surfaces peers advertising an RFC1918 private IPv4 address and a valid 64-hex SHA-256 certificate pin.
@MainActor
final class LanDiscoveryIOS: ObservableObject {
    static var serviceType: String { "\(BrandConfig.shared.mdnsServiceType)." }
    static let legacyServiceType = "_keepwork-relay._tcp."

    struct DiscoveredMac: Identifiable, Equatable, Sendable {
        let id: String
        let serviceName: String
        let deviceId: String
        let hostName: String
        let ip: String
        let port: Int
        let certSha256: String

        var httpsURLString: String { "https://\(ip):\(port)" }

        var shortPin: String {
            guard certSha256.count >= 16 else { return "" }
            return "\(certSha256.prefix(8))…\(certSha256.suffix(6))"
        }
    }

    @Published private(set) var hosts: [DiscoveredMac] = []
    @Published private(set) var statusMessage: String = "正在自动搜索同一 Wi-Fi 下的电脑…"

    private var browsers: [NetServiceBrowser] = []
    private var delegateProxy: BonjourDelegateProxy?
    private var resolvingServices: [String: NetService] = [:]
    private var discoveredByKey: [String: DiscoveredMac] = [:]
    private var serviceNameToKey: [String: String] = [:]
    private var started = false

    func start() {
        guard !started else { return }
        started = true
        statusMessage = "正在自动搜索同一 Wi-Fi 下的电脑…"

        let proxy = BonjourDelegateProxy(owner: self)
        self.delegateProxy = proxy
        var types = [Self.serviceType]
        if Self.serviceType != Self.legacyServiceType {
            types.append(Self.legacyServiceType)
        }
        browsers = types.map { type in
            let b = NetServiceBrowser()
            b.includesPeerToPeer = false
            b.delegate = proxy
            b.schedule(in: .main, forMode: .common)
            b.searchForServices(ofType: type, inDomain: "local.")
            return b
        }
    }

    func stop() {
        guard started else { return }
        started = false
        for b in browsers {
            b.stop()
            b.delegate = nil
        }
        browsers.removeAll()
        for service in resolvingServices.values {
            service.stop()
            service.delegate = nil
        }
        resolvingServices.removeAll()
        delegateProxy = nil
    }

    fileprivate func handleFound(service: NetService) {
        guard started else { return }
        let name = service.name
        if let old = resolvingServices[name] {
            old.stop()
            old.delegate = nil
        }
        resolvingServices[name] = service
        service.delegate = delegateProxy
        service.schedule(in: .main, forMode: .common)
        service.resolve(withTimeout: 6.0)
    }

    fileprivate func handleRemoved(serviceName: String) {
        if let existing = resolvingServices.removeValue(forKey: serviceName) {
            existing.stop()
            existing.delegate = nil
        }
        if let key = serviceNameToKey.removeValue(forKey: serviceName) {
            discoveredByKey.removeValue(forKey: key)
            publishHosts()
        }
    }

    fileprivate func handleResolved(name: String, port: Int, addresses: [Data], txtData: Data?) {
        guard started else { return }
        guard port > 0 && port <= 65535 else { return }
        guard let ip = Self.pickPrivateIPv4(from: addresses) else { return }

        let txtDict: [String: Data]
        if let txtData {
            txtDict = NetService.dictionary(fromTXTRecord: txtData)
        } else {
            txtDict = [:]
        }

        func txtString(_ key: String) -> String {
            guard let data = txtDict[key] else { return "" }
            return String(decoding: data, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
        }

        let certPin = RelayURLValidator.normalizeSHA256(txtString("cert"))
        guard !certPin.isEmpty else { return } // Never surface unpinned LAN endpoints.

        let deviceId = txtString("id")
        let rawHost = txtString("host")
        let displayHost = rawHost.isEmpty ? (name.isEmpty ? ip : name) : rawHost
        let key = !deviceId.isEmpty ? deviceId : "\(ip):\(port)"

        let mac = DiscoveredMac(
            id: key,
            serviceName: name,
            deviceId: deviceId,
            hostName: displayHost,
            ip: ip,
            port: port,
            certSha256: certPin
        )
        discoveredByKey[key] = mac
        if !name.isEmpty {
            serviceNameToKey[name] = key
        }
        publishHosts()
    }

    fileprivate func handleSearchError(code: Int) {
        guard started else { return }
        statusMessage = "局域网扫描受限（错误码 \(code)），请检查 iOS「本地网络」权限"
    }

    private func publishHosts() {
        let sorted = discoveredByKey.values.sorted { $0.hostName.localizedCaseInsensitiveCompare($1.hostName) == .orderedAscending }
        hosts = sorted
        statusMessage = sorted.isEmpty
            ? "正在自动搜索同一 Wi-Fi 下的电脑…"
            : "发现 \(sorted.count) 台同一 Wi-Fi 下的电脑，请选择要连接哪一台："
    }

    private static func pickPrivateIPv4(from addresses: [Data]) -> String? {
        for data in addresses {
            guard data.count >= MemoryLayout<sockaddr_in>.size else { continue }
            let ip: String? = data.withUnsafeBytes { raw in
                guard let sa = raw.baseAddress?.assumingMemoryBound(to: sockaddr.self),
                      sa.pointee.sa_family == sa_family_t(AF_INET) else {
                    return nil
                }
                let sin = raw.baseAddress!.assumingMemoryBound(to: sockaddr_in.self)
                var addr = sin.pointee.sin_addr
                var buffer = [CChar](repeating: 0, count: Int(INET_ADDRSTRLEN))
                guard inet_ntop(AF_INET, &addr, &buffer, socklen_t(INET_ADDRSTRLEN)) != nil else {
                    return nil
                }
                let bytes = buffer.prefix { $0 != 0 }.map { UInt8(bitPattern: $0) }
                return String(decoding: bytes, as: UTF8.self)
            }
            if let ip, RelayURLValidator.isPrivateLanIPv4(ip) {
                return ip
            }
        }
        return nil
    }
}

private struct SendableNetServiceBox: @unchecked Sendable {
    let service: NetService
}

private final class BonjourDelegateProxy: NSObject, NetServiceBrowserDelegate, NetServiceDelegate, @unchecked Sendable {
    private weak var owner: LanDiscoveryIOS?

    init(owner: LanDiscoveryIOS) {
        self.owner = owner
    }

    func netServiceBrowser(_ browser: NetServiceBrowser, didFind service: NetService, moreComing: Bool) {
        let box = SendableNetServiceBox(service: service)
        Task { @MainActor [weak owner] in
            owner?.handleFound(service: box.service)
        }
    }

    func netServiceBrowser(_ browser: NetServiceBrowser, didRemove service: NetService, moreComing: Bool) {
        let name = service.name
        Task { @MainActor [weak owner] in
            owner?.handleRemoved(serviceName: name)
        }
    }

    func netServiceBrowser(_ browser: NetServiceBrowser, didNotSearch errorDict: [String: NSNumber]) {
        let code = errorDict[NetService.errorCode]?.intValue ?? -1
        Task { @MainActor [weak owner] in
            owner?.handleSearchError(code: code)
        }
    }

    func netServiceDidResolveAddress(_ sender: NetService) {
        let name = sender.name
        let port = sender.port
        let addresses = sender.addresses ?? []
        let txtData = sender.txtRecordData()
        Task { @MainActor [weak owner] in
            owner?.handleResolved(name: name, port: port, addresses: addresses, txtData: txtData)
        }
    }

    func netService(_ sender: NetService, didNotResolve errorDict: [String: NSNumber]) {
        // Non-fatal: another address or interface may still resolve.
    }
}
