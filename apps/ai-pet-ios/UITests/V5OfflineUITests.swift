import XCTest

/// Use an unpaired, signed-out simulator. These checks never tap the microphone,
/// open a provider, request pairing, send a message or accept system alerts.
final class V5OfflineUITests: XCTestCase {
    @MainActor
    private func launch(welcome: Bool = false) throws -> XCUIApplication {
        #if !targetEnvironment(simulator)
        throw XCTSkip("Offline UI checks use a disposable simulator.")
        #else
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = [
            "-kw.v5.enabled", "YES",
            "-kw.v5.introduced", welcome ? "NO" : "YES",
            "-kw.mobileRelay.role.v1", "gpt",
            "-baifan.appIcon.autoSync", "NO"
        ]
        app.launch()
        return app
        #endif
    }

    @MainActor
    private func visible(_ element: XCUIElement, file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertTrue(element.exists || element.waitForExistence(timeout: 8),
                      "Missing \(element)", file: file, line: line)
    }

    @MainActor
    private func tap(_ element: XCUIElement, file: StaticString = #filePath, line: UInt = #line) {
        visible(element, file: file, line: line)
        XCTAssertTrue(element.isHittable || element.wait(for: \.isHittable, toEqual: true, timeout: 5),
                      "Not hittable \(element)", file: file, line: line)
        element.tap()
    }

    @MainActor
    private func checkHome(_ app: XCUIApplication) {
        visible(app.buttons["悬浮"])
        visible(app.buttons["v5-keyboard"])
        visible(app.buttons["start-doubao-realtime"])
        XCTAssertFalse(app.buttons["stop-doubao-realtime"].exists)
        XCTAssertFalse(app.alerts.firstMatch.exists)
    }

    @MainActor
    func testInactivityKeepsCompanionAvailable() throws {
        let app = try launch()
        checkHome(app)
        // Wait beyond the old one-minute deadline without touching the app.
        XCTAssertFalse(app.buttons["v5-keyboard"].waitForNonExistence(timeout: 65))
        XCTAssertTrue(app.buttons["v5-keyboard"].isHittable)
        checkHome(app)
        tap(app.buttons["v5-tab-person"])
        tap(app.buttons["使用偏好"])
        visible(app.navigationBars["设置"])
        XCTAssertFalse(app.textFields["空闲分钟数"].exists)
    }

    @MainActor
    private func openLocalFiles(_ app: XCUIApplication) {
        tap(app.buttons["v5-tab-person"])
        tap(app.buttons["v5-local-files"])
        visible(app.navigationBars["本机文件"])
    }

    @MainActor
    func testWelcomeAndThreeTabs() throws {
        let app = try launch(welcome: true)
        visible(app.buttons["本机文件"])
        tap(app.buttons["进入陪伴"])
        checkHome(app)
        XCTAssertFalse(app.buttons["v5-tab-folder"].exists)
        XCTAssertEqual(app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'v5-tab-'")).count, 3)
        openLocalFiles(app)
        visible(app.buttons["open-remote-console"])
        visible(app.buttons["create-file"])
        tap(app.buttons["v5-tab-clock"])
        visible(app.navigationBars["对话记录"])
        tap(app.buttons["v5-tab-person"])
        visible(app.navigationBars["我的"])
        visible(app.buttons["登录"])
        tap(app.buttons["选择伙伴"])
        let roles = app.navigationBars["选择伙伴"]
        visible(roles)
        visible(app.buttons.matching(NSPredicate(format: "label CONTAINS %@", "哈基米")).firstMatch)
        tap(roles.buttons["完成"])
        XCTAssertTrue(roles.waitForNonExistence(timeout: 5))
        tap(app.buttons["v5-tab-heart"])
        checkHome(app)
        XCTAssertFalse(app.buttons["进入陪伴"].exists)
    }

    @MainActor
    func testInAppFloatingAndReturn() throws {
        let app = try launch()
        checkHome(app)
        tap(app.buttons["悬浮"])
        visible(app.buttons["open-remote-console"])
        visible(app.buttons["v5-keyboard"])
        XCTAssertEqual(app.buttons.matching(identifier: "start-doubao-realtime").count, 1)
        XCTAssertFalse(app.buttons["悬浮"].exists)
        tap(app.buttons["v5-tab-heart"])
        checkHome(app)
        XCTAssertFalse(app.buttons["open-remote-console"].exists)
    }

    @MainActor
    func testQuickTargetsAndFloatingActions() throws {
        let app = try launch()
        for floating in [false, true] {
            if floating { tap(app.buttons["悬浮"]) }
            let workspace = app.buttons["quick-workspace"]
            let session = app.buttons["quick-session"]
            visible(workspace)
            visible(session)
            XCTAssertLessThanOrEqual(workspace.frame.maxX, session.frame.minX + 1)
            let avatars = app.buttons.matching(NSPredicate(format: "label == %@", "小龙女")).allElementsBoundByIndex
            let avatar = try XCTUnwrap(avatars.max { $0.frame.height < $1.frame.height })
            for entry in [workspace, session] {
                XCTAssertGreaterThanOrEqual(entry.frame.minY, avatar.frame.maxY - 1)
                tap(entry)
                let prompt = app.alerts["连接电脑"]
                visible(prompt.buttons["电脑配对与管理"])
                tap(prompt.buttons["取消"])
                XCTAssertTrue(prompt.waitForNonExistence(timeout: 5))
            }
        }
        tap(app.buttons["v5-more"])
        visible(app.navigationBars["快捷操作"])
        for action in ["全屏陪伴", "角色动作", "电脑任务与审批", "偏好与授权", "停止悬浮"] {
            visible(app.buttons[action])
        }
        tap(app.buttons["停止悬浮"])
        XCTAssertTrue(app.buttons["v5-keyboard"].waitForNonExistence(timeout: 5))
        tap(app.buttons["v5-tab-heart"])
        checkHome(app)
    }

    @MainActor
    func testPhoneScreenStartsOffAndRequiresLogin() throws {
        let app = try launch()
        checkHome(app)
        XCTAssertFalse(app.buttons["phone-screen-stop"].exists)
        tap(app.buttons["v5-more"])
        tap(app.buttons["看手机屏幕"])
        visible(app.staticTexts["请先登录，再开启屏幕共享。"])
        XCTAssertFalse(app.buttons["phone-screen-prepare"].exists)
        XCTAssertFalse(app.buttons["phone-screen-photo"].exists)
        tap(app.navigationBars["看手机屏幕"].buttons["关闭"])
        openLocalFiles(app)
        visible(app.buttons["open-remote-console"])
        XCTAssertFalse(app.buttons["phone-screen-stop"].exists)
    }

    @MainActor
    func testOfflineKeyboardKeepsUnsentDraft() throws {
        let app = try launch()
        checkHome(app)
        let field = app.textFields["chat-input"]
        let sample = "v5offline"
        tap(app.buttons["v5-keyboard"])
        visible(field)
        let before = field.value as? String ?? ""
        if before != sample {
            guard before.isEmpty || before == field.placeholderValue else {
                XCTFail("Use a clean simulator. An existing draft was left unchanged.")
                return
            }
            tap(field)
            field.typeText(sample)
        }
        XCTAssertEqual(field.value as? String, sample)
        XCTAssertTrue(app.buttons["send-chat"].isEnabled)
        tap(app.buttons["v5-close"])
        checkHome(app)
        tap(app.buttons["v5-keyboard"])
        visible(field)
        XCTAssertEqual(field.value as? String, sample)
        tap(app.buttons["v5-close"])
        checkHome(app)
    }

    @MainActor
    private func openAppearance(_ app: XCUIApplication) {
        tap(app.buttons["v5-tab-person"])
        tap(app.buttons["悬浮外观"])
        visible(app.navigationBars["悬浮外观"])
    }

    @MainActor
    private func checkSize(_ points: Int, in app: XCUIApplication) {
        let value = NSPredicate(format: "value BEGINSWITH %@", "\(points)")
        visible(app.sliders.matching(value).firstMatch)
    }

    @MainActor
    private func checkStageSize(_ points: CGFloat, in app: XCUIApplication, floating: Bool = false) throws {
        if floating { visible(app.buttons["v5-keyboard"]) }
        else { checkHome(app) }
        // The header and character share a name. Only the character has a square hit area.
        let frames = app.buttons.matching(NSPredicate(format: "label == %@", "小龙女"))
            .allElementsBoundByIndex.map(\.frame)
        let pet = try XCTUnwrap(frames.max { $0.height < $1.height })
        XCTAssertEqual(pet.width, points, accuracy: 1)
        XCTAssertEqual(pet.height, points, accuracy: 1)
        XCTAssertTrue(app.frame.contains(pet))
        for id in ["v5-keyboard", "v5-more", "start-doubao-realtime"] {
            let control = app.buttons[id]
            XCTAssertTrue(control.isHittable)
            XCTAssertGreaterThanOrEqual(control.frame.width, 43.5)
            XCTAssertLessThanOrEqual(control.frame.maxY, pet.minY + 1)
        }
    }

    @MainActor
    func testAppearancePersistsMaximumAndResetsSize() throws {
        let app = try launch()
        openAppearance(app)
        let slider = app.sliders.firstMatch
        visible(slider)
        slider.adjust(toNormalizedSliderPosition: 0)
        checkSize(120, in: app)
        slider.adjust(toNormalizedSliderPosition: 1)
        checkSize(200, in: app)
        tap(app.navigationBars["悬浮外观"].buttons["完成"])
        tap(app.buttons["v5-tab-heart"])
        try checkStageSize(200, in: app)
        tap(app.buttons["悬浮"])
        visible(app.buttons["open-remote-console"])
        try checkStageSize(200, in: app, floating: true)
        tap(app.buttons["v5-tab-heart"])
        app.terminate()
        app.launch()
        try checkStageSize(200, in: app)
        openAppearance(app)
        checkSize(200, in: app)
        tap(app.buttons["重置大小"])
        checkSize(160, in: app)
        tap(app.navigationBars["悬浮外观"].buttons["完成"])
        tap(app.buttons["v5-tab-heart"])
        try checkStageSize(160, in: app)
    }

    @MainActor
    func testEmptyRoleAndComputerRecordsAreSeparate() throws {
        let app = try launch()
        tap(app.buttons["v5-tab-clock"])
        visible(app.navigationBars["对话记录"])
        let local = app.staticTexts["这里会显示当前会话的对话。"]
        let remote = app.staticTexts["暂无可显示的电脑记录"]
        visible(local)
        XCTAssertFalse(remote.exists)
        let source = app.segmentedControls.firstMatch
        tap(source.buttons["电脑"])
        visible(remote)
        XCTAssertFalse(local.exists)
        XCTAssertFalse(app.buttons["保存到角色记忆"].exists)
        tap(source.buttons["角色"])
        visible(local)
        XCTAssertFalse(remote.exists)
        XCTAssertFalse(app.buttons["保存到角色记忆"].exists)
        tap(app.buttons["v5-tab-heart"])
        checkHome(app)
    }

    @MainActor
    private func requestRole(_ name: String, in app: XCUIApplication) {
        tap(app.buttons["v5-tab-person"])
        tap(app.buttons["选择伙伴"])
        visible(app.navigationBars["选择伙伴"])
        tap(app.buttons.matching(NSPredicate(format: "label CONTAINS %@", name)).firstMatch)
        visible(app.alerts["核对切换目标"])
    }

    @MainActor
    func testRoleChangeRequiresConfirmation() throws {
        let app = try launch()
        let review = app.alerts["核对切换目标"]
        let roles = app.navigationBars["选择伙伴"]
        let original = app.buttons.matching(NSPredicate(format: "label == %@", "小龙女")).firstMatch
        let next = app.buttons.matching(NSPredicate(format: "label == %@", "哈基米")).firstMatch
        visible(original)
        requestRole("哈基米", in: app)
        tap(review.buttons["取消"])
        XCTAssertTrue(review.waitForNonExistence(timeout: 5))
        tap(roles.buttons["完成"])
        tap(app.buttons["v5-tab-heart"])
        visible(original)
        XCTAssertFalse(next.exists)
        requestRole("哈基米", in: app)
        tap(review.buttons["确认切换"])
        XCTAssertTrue(roles.waitForNonExistence(timeout: 5))
        tap(app.buttons["v5-tab-heart"])
        checkHome(app)
        visible(next)
        XCTAssertFalse(original.exists)
        requestRole("小龙女", in: app)
        tap(review.buttons["确认切换"])
        XCTAssertTrue(roles.waitForNonExistence(timeout: 5))
        tap(app.buttons["v5-tab-heart"])
        visible(original)
    }

    @MainActor
    func testSystemReturnWaitsForUnsavedFileDiscard() throws {
        let app = try launch()
        let filename = "v5-unsaved-" + UUID().uuidString.lowercased() + ".txt"
        let text = "V5-128"
        let name = app.textFields["file-name"]
        let body = app.textViews["file-content"]
        let editor = app.navigationBars["新建文件"]
        openLocalFiles(app)
        tap(app.buttons["create-file"])
        tap(name)
        name.typeText(filename)
        tap(body)
        body.typeText(text)
        XCTAssertEqual(name.value as? String, filename)
        XCTAssertEqual(body.value as? String, text)

        // Send the URL via the OS, without launching another app instance.
        // Requiring a background-to-foreground transition proves delivery.
        let url = try XCTUnwrap(URL(string: "baifan://chat"))
        XCUIDevice.shared.press(.home)
        XCTAssertTrue(app.wait(for: .runningBackground, timeout: 5) || app.state == .runningBackgroundSuspended)
        XCUIDevice.shared.system.open(url)
        XCTAssertTrue(app.wait(for: .runningForeground, timeout: 8))
        visible(editor)
        XCTAssertEqual(name.value as? String, filename)
        XCTAssertEqual(body.value as? String, text)
        XCTAssertTrue(app.buttons["save-file"].isEnabled)
        tap(editor.buttons["取消"])
        tap(app.buttons["放弃更改"])
        XCTAssertTrue(editor.waitForNonExistence(timeout: 5))

        // No tab tap here. The deferred return must run when the editor closes.
        checkHome(app)
        XCTAssertFalse(app.buttons["create-file"].exists)
        openLocalFiles(app)
        visible(app.buttons["create-file"])
        XCTAssertFalse(app.buttons[filename].exists)
        tap(app.buttons["v5-tab-heart"])
        checkHome(app)
    }

    @MainActor
    func testNewLocalFileRejectsDuplicateAndKeepsOriginal() throws {
        let app = try launch()
        let filename = "v5-" + UUID().uuidString.lowercased() + ".txt"
        let text = "V5-125"
        openLocalFiles(app)
        let create = app.buttons["create-file"]
        let name = app.textFields["file-name"]
        let body = app.textViews["file-content"]
        let save = app.buttons["save-file"]
        let file = app.buttons[filename]
        visible(create)
        XCTAssertFalse(file.exists)
        tap(create)
        visible(name)
        XCTAssertFalse(save.isEnabled)
        tap(name)
        name.typeText(filename)
        XCTAssertEqual(name.value as? String, filename)
        tap(body)
        body.typeText(text)
        XCTAssertEqual(body.value as? String, text)
        tap(save)
        visible(file)

        // Reuse only this test's new name. A failed save must preserve the editor.
        tap(create)
        tap(name)
        name.typeText(filename)
        XCTAssertEqual(name.value as? String, filename)
        tap(body)
        body.typeText("V5-999")
        tap(save)
        let failure = app.alerts["保存失败"]
        visible(failure.staticTexts["文件名已存在。"])
        tap(failure.buttons["好"])
        XCTAssertEqual(body.value as? String, "V5-999")
        tap(app.navigationBars["新建文件"].buttons["取消"])
        tap(app.buttons["放弃更改"])
        XCTAssertTrue(name.waitForNonExistence(timeout: 5))

        tap(file)
        visible(body)
        XCTAssertEqual(body.value as? String, text)
        // Exercise the original-content precondition through the embedded writer.
        tap(body)
        body.typeText("7")
        let edited = try XCTUnwrap(body.value as? String)
        XCTAssertEqual(edited.count, text.count + 1)
        tap(save)
        XCTAssertTrue(body.waitForNonExistence(timeout: 5))
        tap(file)
        visible(body)
        XCTAssertEqual(body.value as? String, edited)
        tap(app.navigationBars[filename].buttons["取消"])
        tap(app.buttons["v5-tab-heart"])
        checkHome(app)
    }
}
