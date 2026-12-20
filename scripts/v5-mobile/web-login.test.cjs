const {readFileSync} = require('node:fs')
const {join} = require('node:path')
const {test} = require('node:test')
const assert = require('node:assert/strict')
const vm = require('node:vm')

// Run the actual isolated-world script. No WebKit, keychain, cookies or credentials.
function documentSync() {
    const swift = readFileSync(join(__dirname, '../../apps/ai-pet-ios/App/ExtensionChat.swift'), 'utf8')
    const match = swift.match(/let authSyncScript = """([\s\S]+?)"""/)
    assert.ok(match)
    const messages = []
    let token = '', poll, lastID
    const window = {
        localStorage: {getItem() { return token }, removeItem() { token = '' }},
        location: {reload() {}},
        webkit: {messageHandlers: {keepworkAuthSync: {postMessage({epoch, token, observation}) { lastID = observation; messages.push([epoch, token]) }}}},
        addEventListener() {}
    }
    vm.runInNewContext(match[1], {window, document: {addEventListener() {}}, setInterval(fn) { poll = fn }})
    return {messages, set(value) { token = value }, begin: window.beginTrustedSync, clear: (id = lastID) => window.clearTrustedLogin(id),
        observation: () => lastID, token: () => token, poll}
}

test('A logout immediately before closing chat is reported once, even before the poll', () => {
    const page = documentSync()
    page.set('a'.repeat(20))
    page.begin('visible', false)
    page.poll()
    page.set('')
    page.begin('leaving', true)
    page.set('b'.repeat(20))
    page.poll()
    assert.deepEqual(page.messages, [['visible', 'a'.repeat(20)], ['leaving', '']])
    page.begin('return', false)
    assert.deepEqual(page.messages.at(-1), ['return', 'b'.repeat(20)])
})

test('Reload and return both resync empty storage without repeating periodic messages', () => {
    const page = documentSync()
    page.begin('new-doc', false)
    page.poll()
    page.begin('resume', false)
    page.poll()
    assert.deepEqual(page.messages, [['new-doc',''], ['resume','']])
})

test('An incomplete login is ignored, then same-document login and logout propagate', () => {
    const page = documentSync()
    page.set('short')
    page.begin('first', false)
    page.set('c'.repeat(20))
    page.poll()
    page.set('')
    page.poll()
    assert.deepEqual(page.messages, [['first', 'c'.repeat(20)], ['first', '']])
})

test('A→B just before leaving is detected, and a hidden page cannot continue publishing', () => {
    const page = documentSync()
    page.set('a'.repeat(20))
    page.begin('visible', false)
    page.set('b'.repeat(20))
    page.begin('leaving', true)
    page.set('c'.repeat(20))
    page.poll()
    assert.deepEqual(page.messages, [['visible', 'a'.repeat(20)], ['leaving', 'b'.repeat(20)]])
    page.begin('reshown', false)
    assert.deepEqual(page.messages.at(-1), ['reshown', 'c'.repeat(20)])
})

test('A queued sign-out cannot remove a replacement credential', () => {
    const page = documentSync()
    page.set('a'.repeat(20))
    page.begin('old', false)
    const previous = page.observation()
    page.set('b'.repeat(20))
    page.clear()
    assert.equal(page.token(), 'b'.repeat(20))
    page.poll()
    page.clear(previous)
    assert.equal(page.token(), 'b'.repeat(20))
    page.clear()
    assert.equal(page.token(), '')
})

// Exercise the actual Swift identity transitions with in-memory stores and
// synthetic document/cookie events. Never touch WebKit or the user's Keychain.
test('Swift identity ownership, cookie fallback, departure and stale callbacks', t => {
    const {spawnSync} = require('node:child_process')
    const source = readFileSync(join(__dirname, '../../apps/ai-pet-ios/App/KeepworkAuthBridge.swift'), 'utf8')
    function method(start, end) {
        const i = source.indexOf(start)
        const j = source.indexOf(end, i)
        assert.ok(i >= 0 && j > i, start)
        return source.slice(i, j)
    }
    const program = `
import Foundation
@MainActor final class UserDefaults {
    static let standard = UserDefaults()
    var values = [String:Any]()
    func bool(forKey key:String) -> Bool { values[key] as? Bool ?? false }
    func set(_ value:Any, forKey key:String) { values[key] = value }
    func removeObject(forKey key:String) { values.removeValue(forKey:key) }
    func string(forKey key:String) -> String? { values[key] as? String }
}
@MainActor class NotificationCenter {
    static let \`default\` = NotificationCenter()
    var changes = 0
    func post(name:String, object:Any?) { if name == "baifan.auth.changed" { changes += 1 } }
}
enum CompanionSessionPolicy { static func usable(_ token:String) -> Bool { token.count >= 16 } }
@MainActor enum Bridge {
    static var baifan = false
    static let keychainService = "keepwork", baifanKeychainService = "baifan"
    static var saved = "", dedicated = "", cookie = ""
    static func readToken() -> String { saved }
    static func saveToken(_ value:String) { saved = value }
    static func clearToken() { saved = "" }
    static func readBaifanToken() -> String { dedicated }
    static func saveBaifanToken(_ value:String) { dedicated = value }
    static func clearBaifanToken() { dedicated = "" }
    static func fingerprint(_ value:String) -> String { value }
    static func chatCookie() async -> String { cookie }
    ${method('@MainActor private(set) static var revision', '    private static var baifan:')}
    ${method('    private static var service:', '    private static func fingerprint')}
    ${method('    static var currentToken:', '    @MainActor static func signOut()')}
    ${method('    @MainActor static func syncTokenFromWebCookies()', '    static func startDoubao')}
    static func read(_ token:String, storage:Bool = true, visible:Bool = true) {
        let id = beginDocumentCheck(departing: !visible)
        reconcileWebLogin(token, fromStorage:storage, visible:visible, expected:id)
    }
    static func check() async {
        let a = String(repeating:"a",count:20), b = String(repeating:"b",count:20)
        let c = String(repeating:"c",count:20), d = String(repeating:"d",count:20)
        read(a)
        read(a)
        precondition(NotificationCenter.default.changes == 1)
        let departing = beginDocumentCheck(departing:true)
        let duringCheck = await syncTokenFromWebCookies()
        precondition(duringCheck.isEmpty)
        reconcileWebLogin(b, fromStorage:true, visible:false, expected:departing)
        precondition(currentToken.isEmpty && saved.isEmpty)
        read(b)
        guard currentToken == b else { fatalError("visible login") }
        let stale = beginDocumentCheck(departing:true)
        read(c)
        reconcileWebLogin("", fromStorage:true, visible:false, expected:stale)
        reconcileWebLogin(b, fromStorage:true, visible:true, expected:stale)
        precondition(currentToken == c)
        read("", visible:false)
        precondition(currentToken.isEmpty)
        cookie = a
        read(cookie, storage:false)
        let validCookie = await syncTokenFromWebCookies()
        precondition(validCookie == a && !UserDefaults.standard.bool(forKey:storageSourceKey))
        cookie = b
        let changed = await syncTokenFromWebCookies()
        precondition(changed.isEmpty && currentToken.isEmpty)
        read(cookie, storage:false, visible:false)
        precondition(currentToken.isEmpty)
        read(cookie, storage:false)
        precondition(currentToken == b)
        cookie = ""
        let removed = await syncTokenFromWebCookies()
        precondition(removed.isEmpty && currentToken.isEmpty)
        read(d)
        baifan = true
        precondition(currentToken.isEmpty && !needsCookieCheck)
        dedicated = a
        read("")
        read(b, storage:false)
        precondition(currentToken == a)
        read(b)
        read("",visible:false)
        precondition(currentToken.isEmpty && saved == d)
        baifan = false
        let pending = beginDocumentCheck(departing:true)
        abandonDocumentCheck(pending)
        precondition(currentToken.isEmpty)
    }
}
await Bridge.check()
`
    const swift = spawnSync('swift', ['-swift-version', '6', '-'], {
        input:program, encoding:'utf8', timeout:45000
    })
    if (swift.error?.code === 'ENOENT') return t.skip('Swift 6 unavailable')
    assert.equal(swift.status, 0, swift.error?.message || swift.stderr)
})
