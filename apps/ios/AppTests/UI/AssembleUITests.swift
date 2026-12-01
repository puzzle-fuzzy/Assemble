import CryptoKit
import Foundation
import XCTest

/// 在模拟器里真的把应用跑起来，对着本机一次性起的服务端走完：
/// 扫码配对登录 → 名单 → 打开到点提醒 → 切到后台 → 系统通知弹出 → 点它定位到那一条 → 标成看过了。
///
/// "电脑那一侧"由测试程序自己扮演：用测试账户登录网页、生成二维码、点允许，再用一台
/// "桌面设备"的令牌往账户里放一条日程和一条提醒。需要的东西经环境变量交给测试进程
/// （xcodebuild 会把 `TEST_RUNNER_` 开头的变量转过来）：`ASSEMBLE_ORIGIN`、`ASSEMBLE_EMAIL`、`ASSEMBLE_PASSWORD`。
@MainActor
final class PairingFlowUITests: XCTestCase {
    private var web: WebSide!
    private var control: PlannerControl!
    private let app = XCUIApplication()
    private let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")

    override func setUpWithError() throws {
        continueAfterFailure = false
        // xcodebuild 把命令行上 `TEST_RUNNER_` 开头的变量交给测试进程；名字带不带前缀都认。
        func setting(_ name: String) -> String? {
            let environment = ProcessInfo.processInfo.environment
            return environment[name] ?? environment["TEST_RUNNER_\(name)"]
        }
        let origin = try XCTUnwrap(setting("ASSEMBLE_ORIGIN"), "the isolated runner must provide ASSEMBLE_ORIGIN")
        let url = try XCTUnwrap(URL(string: origin))
        guard url.scheme == "http", url.host == "127.0.0.1", url.port != nil,
              url.user == nil, url.password == nil, url.query == nil, url.fragment == nil,
              url.path.isEmpty || url.path == "/"
        else { throw WebSide.Failure(description: "UI acceptance only permits the owned loopback service") }
        let controlURL = try XCTUnwrap(URL(string: try XCTUnwrap(setting("ASSEMBLE_TEST_CONTROL"))))
        guard controlURL.scheme == url.scheme, controlURL.host == url.host, controlURL.port == url.port,
              controlURL.path.hasPrefix("/__assemble_ios_driver/")
        else { throw WebSide.Failure(description: "the planner fault control must belong to the isolated proxy") }
        control = PlannerControl(endpoint: controlURL)
        web = WebSide(
            origin: url,
            email: setting("ASSEMBLE_EMAIL") ?? "iostest@example.test",
            password: try XCTUnwrap(setting("ASSEMBLE_PASSWORD"), "ASSEMBLE_PASSWORD must reach the test process")
        )
        app.launchEnvironment["ASSEMBLE_SERVER_ORIGIN"] = origin
    }

    override func tearDownWithError() throws {
        app.terminate()
    }

    func testPairingSignInRemindersAndOpeningANotification() async throws {
        // ---- "电脑"：登录网页，生成二维码，再往账户里放一条日程和一条提醒 ----
        try await web.signIn()
        let (pairingID, address) = try await web.newPairingCode()
        let stamp = Int64(Date().timeIntervalSince1970 * 1000)
        let desktop = try await web.registerDesktop()
        try await web.createSchedule(token: desktop, title: "iOS 验收日程", startAt: stamp + 2 * 86_400_000)
        // 服务端每十秒查一次到点的提醒。先放一条马上到点的，看它什么时候被标成通知，就知道这个节拍。
        let tick = try await web.tickMoment(token: desktop)

        // ---- "手机"：粘贴配对地址，认领，显示六位数字 ----
        app.launch()
        XCTAssertTrue(app.buttons["signin.scan"].waitForExistence(timeout: 15), "登录页要出来")
        app.buttons["signin.paste"].tap()
        // 多行的输入框在界面测试里是哪一种元素不完全固定，按标识找。
        let field = app.descendants(matching: .any).matching(identifier: "pairing.address").firstMatch
        XCTAssertTrue(field.waitForExistence(timeout: 10), "粘贴框要出来")
        field.tap()
        field.typeText(address)
        let go = app.buttons["pairing.continue"]
        XCTAssertTrue(go.waitForExistence(timeout: 5))
        go.tap()
        let code = app.staticTexts["pairing.code"]
        XCTAssertTrue(code.waitForExistence(timeout: 20), "认领之后要显示六位数字")
        XCTAssertEqual(code.label.count, 6, "显示的是一个六位数字：\(code.label)")
        XCTAssertTrue(code.label.allSatisfy(\.isNumber))
        keepScreenshot("01-认领之后显示六位数字")
        XCTAssertTrue(app.buttons["signin.scan"].exists, "本人点了允许之前不登录")

        // ---- "电脑"：核对之后点允许 ----
        try await web.approve(pairingID)
        XCTAssertTrue(app.staticTexts["iOS 验收日程"].waitForExistence(timeout: 30), "登录之后名单里要有那条日程")
        keepScreenshot("02-登录之后的名单")

        // 先验同步与排程，再建立即将到点的提醒，避免测试动作吃掉通知的等待窗口。
        try await verifySyncFailureAndRecovery()
        try await verifyPendingRequestsAndRelaunch()
        try await verifyLifeCaptureReviewAndImmediateReminder(token: desktop)

        // 登录之后再放一条到点的提醒：它得在"打开到点提醒"之后才到点，并且安排在服务端刚查完之后——
        // 这样等测试点开横幅时，名单里它已经被标成"已到点"了。真人多是通知响了一会儿才点，走的就是这条路
        // （提醒一到点、详情就自己关上的毛病，就是这样撞出来的）。
        let dueAt = Self.justBeforeTheNextTick(tick: tick, noEarlierThan: Int64(Date().timeIntervalSince1970 * 1000) + 95_000)
        try await web.createReminder(token: desktop, title: "iOS 验收提醒", dueAt: dueAt)
        XCTAssertTrue(app.staticTexts["iOS 验收提醒"].waitForExistence(timeout: 40), "名单里要有那条提醒")

        // ---- 真实系统回读要包含刚刚建立的到点提醒 ----
        app.buttons["home.account"].tap()
        try reveal("account.notifications.pendingCount")
        try await waitFor("the actual pending system requests include schedule and reminder") {
            (self.count("account.notifications.pendingCount") ?? 0) >= 2
        }
        keepScreenshot("02b-系统里确实排着日程与提醒")
        app.buttons["完成"].tap()
        XCTAssertTrue(app.buttons["home.account"].waitForExistence(timeout: 5))

        // ---- 切到后台，等系统通知 ----
        XCUIDevice.shared.press(.home)
        let banner = springboard.descendants(matching: .any)
            .matching(NSPredicate(format: "label CONTAINS %@", "iOS 验收提醒"))
            .firstMatch
        let found = banner.waitForExistence(timeout: 190)
        XCTAssertTrue(found, "到点之后要有系统通知")
        keepScreenshot("03-到点之后的系统通知")
        guard found else { throw WebSide.Failure(description: "no notification banner appeared") }
        // 横幅刚出现的那一瞬还在做入场的动画，这时候点它不算。等它停稳再点。
        try await Task.sleep(for: .seconds(1.5))
        banner.tap()
        // 点横幅把应用带到前台。没带起来、横幅还在的话再点一次。
        var inFront = app.wait(for: .runningForeground, timeout: 10)
        if !inFront, banner.exists {
            banner.tap()
            inFront = app.wait(for: .runningForeground, timeout: 10)
        }
        XCTAssertTrue(inFront, "点开通知要把应用带到前台")
        guard inFront else { throw WebSide.Failure(description: "tapping the notification did not bring the app to the front") }

        // ---- 点开通知：定位到那一条提醒 ----
        let dismiss = app.buttons["看过了"]
        let located = dismiss.waitForExistence(timeout: 20)
        XCTAssertTrue(located, "点开通知要定位到那条提醒")
        keepScreenshot("04-点开通知定位到那一条")
        guard located else { throw WebSide.Failure(description: "opening the notification did not locate the reminder") }
        dismiss.tap()

        // ---- 标成看过了：详情自己收起来，名单里那一条不在了 ----
        let detail = app.navigationBars["iOS 验收提醒"]
        let closed = expectation(for: NSPredicate(format: "exists == false"), evaluatedWith: detail)
        await fulfillment(of: [closed], timeout: 15)
        XCTAssertFalse(detail.exists, "看过了之后详情要收起来")
        let row = app.staticTexts["iOS 验收提醒"]
        let removed = expectation(for: NSPredicate(format: "exists == false"), evaluatedWith: row)
        await fulfillment(of: [removed], timeout: 15)
        keepScreenshot("05-看过了之后")
        XCTAssertFalse(row.exists, "看过了之后名单里不再有这一条")

        // 服务端到点之后十几秒之内才为这条提醒生成通知。等它一定生成过了，再让手机读一次名单：
        // 办完的那一条，它迟到的通知也要算看过，不能在"没读的通知"里再冒出来。
        let generatedBy = Date(timeIntervalSince1970: TimeInterval(dueAt) / 1000 + 12)
        let wait = generatedBy.timeIntervalSinceNow
        if wait > 0 {
            try await Task.sleep(for: .seconds(wait))
        }
        // 下拉刷新。SwiftUI 的 List 在这一版系统里不是 Table，按整个应用来滑。
        app.swipeDown()
        let stayedAway = expectation(for: NSPredicate(format: "exists == false"), evaluatedWith: row)
        await fulfillment(of: [stayedAway], timeout: 15)
        try await Task.sleep(for: .seconds(3))
        keepScreenshot("06-它迟到的通知来了之后")
        XCTAssertFalse(row.exists, "它迟到的通知不能再出现在名单里")

        // ---- 服务端那一边：那条提醒确实标成了看过了 ----
        let planner = try await web.planner(token: desktop)
        let reminders = try XCTUnwrap(planner["reminders"] as? [[String: Any]])
        let reminder = try XCTUnwrap(reminders.first { ($0["title"] as? String) == "iOS 验收提醒" })
        XCTAssertEqual(reminder["status"] as? String, "dismissed")
    }

    private func verifySyncFailureAndRecovery() async throws {
        app.buttons["home.account"].tap()
        try await waitFor("the initial planner success is observable") {
            self.element("account.sync.lastApplied").exists &&
                self.element("account.sync.status").label == "名单已取得"
        }
        try await control.setMode("hold")
        try await tapRefresh()
        try await control.waitUntilHeld()
        try await waitFor("the actual held planner HTTP request is shown as refreshing") {
            self.element("account.sync.status").label == "正在同步名单…"
        }
        let lastSuccess = try XCTUnwrap(value("account.sync.lastApplied"))
        XCTAssertFalse(lastSuccess.isEmpty)
        XCTAssertEqual(value("account.sync.lastApplied"), lastSuccess, "读取中不能把最后成功时间改成开始时间")
        try await control.setMode("fail")
        try await waitFor("failed HTTP keeps the prior successful planner") {
            self.element("account.sync.status").label == "同步失败，保留上次名单"
        }
        XCTAssertEqual(value("account.sync.lastApplied"), lastSuccess, "失败不能改写最后成功时间")
        keepScreenshot("R22-01-真实HTTP失败保留上次成功时间")
        app.buttons["完成"].tap()
        XCTAssertTrue(app.staticTexts["iOS 验收日程"].waitForExistence(timeout: 10), "失败后仍保留真实旧名单")
        XCTAssertTrue(element("home.syncFailure").waitForExistence(timeout: 10))

        try await control.setMode("pass")
        app.buttons["home.account"].tap()
        try await tapRefresh()
        try await waitFor("recovering HTTP clears the planner failure") {
            self.element("account.sync.status").label == "名单已取得"
        }
        XCTAssertNotNil(value("account.sync.lastApplied"))
        keepScreenshot("R22-02-真实HTTP恢复后同步成功")
        app.buttons["完成"].tap()
        try await waitFor("the recovered home view has no stale sync error") {
            !self.element("home.syncFailure").exists
        }
    }

    /// 使用公开业务接口和真实界面；整理结果是明确的合成夹具，不冒充一次模型分析。
    private func verifyLifeCaptureReviewAndImmediateReminder(token: String) async throws {
        let stamp = UUID().uuidString.prefix(8)
        let note = "iOS life capture \(stamp)"
        app.tabBars.buttons["随手记"].tap()
        let field = element("life.capture.text")
        XCTAssertTrue(field.waitForExistence(timeout: 15))
        field.tap()
        field.typeText(note)
        app.buttons["life.capture.save"].tap()
        let capture = try await web.waitForLifeCapture(token: token, text: note)
        let captureID = try XCTUnwrap(capture["id"] as? String)
        let rowID = "life.capture.\(captureID)"
        try await waitFor("the confirmed capture is shown after persistence and upload", timeout: 35) { self.element(rowID).exists }
        try reveal(rowID)
        element(rowID).tap()
        XCTAssertTrue(app.staticTexts[note].waitForExistence(timeout: 15))
        keepScreenshot("LIFE-01-真实文字创建与服务端回读")
        app.navigationBars.buttons.element(boundBy: 0).tap()

        let reminderTitle = "iOS immediate \(stamp)"
        app.buttons["life.immediate"].tap()
        let title = element("life.reminder.title")
        XCTAssertTrue(title.waitForExistence(timeout: 10))
        title.tap()
        title.typeText(reminderTitle)
        app.buttons["life.reminder.save"].tap()
        let reminders = try await web.waitForLifeReminder(token: token, title: reminderTitle)
        XCTAssertEqual(reminders.count, 1, "one stable immediate intent creates one server reminder")
        keepScreenshot("LIFE-02-即时提醒通过真实接口保存")

        let taskTitle = "iOS reviewed task \(stamp)"
        let reviewID = try await web.createSyntheticLifeReview(token: token, captureID: captureID, taskTitle: taskTitle)
        app.swipeDown()
        let reviewRow = "life.review.\(reviewID)"
        try await waitFor("the saved review reaches the iOS list", timeout: 40) { self.element(reviewRow).exists }
        try reveal(reviewRow)
        element(reviewRow).tap()
        let apply = app.buttons["采纳"].firstMatch
        XCTAssertTrue(apply.waitForExistence(timeout: 20))
        if !apply.isHittable { app.swipeUp() }
        apply.tap()
        XCTAssertTrue(app.staticTexts["已采纳"].waitForExistence(timeout: 20))
        let tasks = try await web.lifeTasks(token: token)
        XCTAssertEqual(tasks.filter { $0["title"] as? String == taskTitle }.count, 1)
        keepScreenshot("LIFE-03-回顾建议采纳为一条待办")

        let source = app.buttons["查看原始记录"].firstMatch
        if !source.isHittable { app.swipeDown() }
        XCTAssertTrue(source.waitForExistence(timeout: 10))
        source.tap()
        XCTAssertTrue(app.staticTexts[note].waitForExistence(timeout: 15), "review findings can reopen their authenticated original capture")
        keepScreenshot("LIFE-04-回顾来源返回原始文字")
        app.tabBars.buttons["日程"].tap()
        XCTAssertTrue(app.buttons["home.account"].waitForExistence(timeout: 10))
    }

    private func verifyPendingRequestsAndRelaunch() async throws {
        app.buttons["home.account"].tap()
        try await setReminders(true)
        try reveal("account.notifications.pendingCount")
        try await waitFor("authorized system settings and actual pending readback are shown") {
            self.value("account.notifications.permission")?.hasPrefix("已允许") == true &&
                (self.count("account.notifications.pendingCount") ?? 0) >= 1
        }
        let latest = try XCTUnwrap(value("account.notifications.pendingLatest"))
        XCTAssertTrue(latest.contains("年") && latest.contains(":"), "最晚时间是系统回读出的完整日期时间")
        XCTAssertTrue(element("account.notifications.permissionObserved").exists)
        XCTAssertTrue(element("account.notifications.pendingObserved").exists)
        XCTAssertFalse(element("account.notifications.pendingUnknown").exists)
        try reveal("account.notifications.failed")
        XCTAssertEqual(count("account.notifications.failed"), 0)
        keepScreenshot("R22-03-系统权限与实际待发通知")

        try await setReminders(false)
        try reveal("account.notifications.pendingCount")
        try await waitFor("turning reminders off actually removes all pending requests") {
            self.count("account.notifications.pendingCount") == 0
        }
        XCTAssertEqual(value("account.notifications.pendingLatest"), "没有待发通知")
        XCTAssertTrue(value("account.notifications.permission")?.hasPrefix("已允许") == true, "本机开关不冒充系统权限")
        keepScreenshot("R22-04-关闭后系统待发归零")
        try await setReminders(true)
        try reveal("account.notifications.pendingCount")
        try await waitFor("turning reminders back on restores actual system requests") {
            (self.count("account.notifications.pendingCount") ?? 0) >= 1
        }
        app.buttons["完成"].tap()

        // 同一本次专用模拟器里真的结束并重开；不卸载、不预置登录，检验系统权限与会话持久化。
        app.terminate()
        app.launch()
        XCTAssertTrue(app.staticTexts["iOS 验收日程"].waitForExistence(timeout: 30), "冷启动用真实保存的合成账户登录恢复名单")
        app.buttons["home.account"].tap()
        try reveal("account.notifications.pendingCount")
        try await waitFor("relaunch preserves granted permission, local preference and actual requests") {
            Self.isOn(self.app.switches["account.reminders"]) &&
                self.value("account.notifications.permission")?.hasPrefix("已允许") == true &&
                (self.count("account.notifications.pendingCount") ?? 0) >= 1 &&
                self.element("account.sync.status").label == "名单已取得"
        }
        keepScreenshot("R22-05-同一隔离设备冷启动恢复")
        app.buttons["完成"].tap()
    }

    private func element(_ identifier: String) -> XCUIElement {
        app.descendants(matching: .any).matching(identifier: identifier).firstMatch
    }

    private func value(_ identifier: String) -> String? {
        let field = element(identifier)
        return field.exists ? field.value as? String : nil
    }

    private func count(_ identifier: String) -> Int? {
        value(identifier).flatMap { Int($0) }
    }

    private func reveal(_ identifier: String) throws {
        let field = element(identifier)
        for _ in 0..<8 where !field.isHittable { app.swipeUp() }
        guard field.exists else { throw WebSide.Failure(description: "the account status field is unavailable: \(identifier)") }
    }

    private func tapRefresh() async throws {
        let button = app.buttons["account.sync.refresh"]
        for _ in 0..<8 where !button.isHittable { app.swipeUp() }
        guard button.isHittable else {
            throw WebSide.Failure(description: "the account refresh action is not available")
        }
        try await waitFor("the account refresh action is enabled") { button.isEnabled }
        button.tap()
    }

    private func setReminders(_ enabled: Bool) async throws {
        // Form 会把屏幕外的虚拟行也报告成 hittable。重新打开账户页回到开头，
        // 再核对真实窗口内的几何位置，不能照旧行的坐标点到下面的状态区。
        let done = app.buttons["完成"]
        guard done.exists else { throw WebSide.Failure(description: "the account sheet is not open") }
        done.tap()
        let account = app.buttons["home.account"]
        try await waitFor("the account sheet is dismissed before reopening") {
            !done.exists && account.isHittable
        }
        account.tap()
        let toggle = app.switches["account.reminders"]
        try await waitFor("the reopened account sheet contains the reminders toggle") { toggle.exists }
        for _ in 0..<8 where !remindersToggleIsInViewport(toggle) { app.swipeDown() }
        try await waitFor("the reminders toggle is physically visible and enabled") {
            self.remindersToggleIsInViewport(toggle) && toggle.isHittable && toggle.isEnabled
        }
        if Self.isOn(toggle) != enabled {
            // 行中间是空的：点右端的真实开关。
            toggle.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.5)).tap()
        }
        try await waitFor("the reminders preference is applied", timeout: 30) {
            if enabled { self.allowNotificationPermissionIfAsked() }
            return Self.isOn(toggle) == enabled && !self.element("account.notifications.refreshing").exists
        }
    }

    private func remindersToggleIsInViewport(_ toggle: XCUIElement) -> Bool {
        guard toggle.exists else { return false }
        let window = app.windows.firstMatch.frame
        let top = max(window.minY, app.navigationBars["账户"].frame.maxY)
        let viewport = CGRect(x: window.minX, y: top, width: window.width, height: window.maxY - top)
        let frame = toggle.frame
        return frame.width > 0 && frame.height > 0 && viewport.contains(frame)
    }

    private func waitFor(_ description: String, timeout: TimeInterval = 20, _ condition: () -> Bool) async throws {
        let deadline = Date().addingTimeInterval(timeout)
        while !condition(), Date() < deadline { try await Task.sleep(for: .milliseconds(200)) }
        guard condition() else {
            XCTFail(description)
            throw WebSide.Failure(description: description)
        }
    }

    /// 留一张截图在测试报告里：看完之后可以去核对界面。截的是整块屏幕——
    /// 应用在后台的时候截它自己是黑的。
    private func keepScreenshot(_ name: String) {
        let attachment = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    /// 服务端下一次查到点提醒的时刻再往前八百毫秒：到点之后不到一秒，服务端就把它标成"已到点"。
    /// `tick` 是刚量到的一次巡检的时刻；两者都是毫秒。
    static func justBeforeTheNextTick(tick: Int64, noEarlierThan: Int64) -> Int64 {
        let period: Int64 = 10_000
        let phase = tick % period
        var next = noEarlierThan - (noEarlierThan - phase) % period
        if next < noEarlierThan {
            next += period
        }
        return next - 800
    }

    /// 开关的读数。开的时候是 1，可它是数字还是文字随系统版本变过，所以按它的描述认。
    private static func isOn(_ toggle: XCUIElement) -> Bool {
        let text = String(describing: toggle.value ?? "").lowercased()
        return text == "1" || text == "on" || text == "开"
    }

    /// 系统问"允许通知吗"的时候替用户点允许。这个框可能挂在桌面的名下，也可能挂在应用的名下，两边都找。
    private func allowNotificationPermissionIfAsked() {
        for alert in [springboard.alerts.firstMatch, app.alerts.firstMatch] where alert.exists {
            for title in ["允许", "Allow", "OK", "好"] {
                let button = alert.buttons[title]
                if button.exists {
                    button.tap()
                    return
                }
            }
        }
    }
}

/// 驱动自己提供的回环故障门；应用与服务端没有测试专属接口。
final class PlannerControl: @unchecked Sendable {
    private let endpoint: URL
    private let session = URLSession(configuration: .ephemeral)

    init(endpoint: URL) { self.endpoint = endpoint }

    func setMode(_ mode: String) async throws {
        var request = URLRequest(url: endpoint)
        request.httpMethod = "POST"
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.httpBody = try JSONSerialization.data(withJSONObject: ["mode": mode])
        let (_, response) = try await session.data(for: request)
        guard (response as? HTTPURLResponse)?.statusCode == 200 else {
            throw WebSide.Failure(description: "the isolated planner fault gate rejected a mode change")
        }
    }

    func waitUntilHeld() async throws {
        let deadline = Date().addingTimeInterval(15)
        while Date() < deadline {
            let (data, response) = try await session.data(from: endpoint)
            guard (response as? HTTPURLResponse)?.statusCode == 200 else {
                throw WebSide.Failure(description: "the isolated planner fault gate is unavailable")
            }
            let state = try JSONSerialization.jsonObject(with: data) as? [String: Any]
            if (state?["held"] as? Int ?? 0) > 0 { return }
            try await Task.sleep(for: .milliseconds(100))
        }
        throw WebSide.Failure(description: "the app made no planner HTTP request to the isolated hold gate")
    }
}

/// 扮演"电脑那一侧"：登录网页、生成并批准配对、用一台桌面设备的令牌调接口。
final class WebSide: @unchecked Sendable {
    struct Failure: Error, CustomStringConvertible {
        let description: String
    }

    private let origin: URL
    private let email: String
    private let password: String
    private let session: URLSession
    private var csrf = ""

    init(origin: URL, email: String, password: String) {
        self.origin = origin
        self.email = email
        self.password = password
        // 会存 Cookie（这是"已登录的浏览器"），但不跟随重定向：跳到哪里正是要读的东西。
        session = URLSession(configuration: .ephemeral, delegate: RedirectStopper(), delegateQueue: nil)
    }

    private func request(_ method: String, _ path: String, body: Data? = nil, headers: [String: String] = [:]) -> URLRequest {
        // 直接拼：`appending(path:)` 会把查询串里的问号当成路径的一部分转义掉。
        var request = URLRequest(url: URL(string: origin.absoluteString + path)!)
        request.httpMethod = method
        request.setValue(origin.absoluteString, forHTTPHeaderField: "Origin")
        if let body {
            request.httpBody = body
        }
        for (name, value) in headers {
            request.setValue(value, forHTTPHeaderField: name)
        }
        return request
    }

    private func send(_ request: URLRequest) async throws -> (String, HTTPURLResponse) {
        let (data, response) = try await session.data(for: request)
        return (String(decoding: data, as: UTF8.self), try XCTUnwrap(response as? HTTPURLResponse))
    }

    private func form(_ path: String, _ fields: [(String, String)]) async throws -> (String, HTTPURLResponse) {
        var allowed = CharacterSet.alphanumerics
        allowed.insert(charactersIn: "-._*")
        let body = fields
            .map { "\($0.0)=\($0.1.addingPercentEncoding(withAllowedCharacters: allowed) ?? "")" }
            .joined(separator: "&")
        return try await send(
            request("POST", path, body: Data(body.utf8), headers: ["Content-Type": "application/x-www-form-urlencoded"])
        )
    }

    private func readCSRF(from page: String) throws -> String {
        let pattern = ##"name="csrf" value="([^"]+)""##
        let regex = try NSRegularExpression(pattern: pattern)
        guard let match = regex.firstMatch(in: page, range: NSRange(page.startIndex..., in: page)),
              let range = Range(match.range(at: 1), in: page)
        else { throw Failure(description: "the page has no csrf field") }
        return String(page[range])
    }

    func signIn() async throws {
        let (page, _) = try await send(request("GET", "/web/login"))
        csrf = try readCSRF(from: page)
        let (answer, response) = try await form("/web/login", [("email", email), ("password", password), ("next", "/web/account"), ("csrf", csrf)])
        guard response.statusCode == 303, response.value(forHTTPHeaderField: "Location") == "/web/account" else {
            throw Failure(description: "signing in on the web answered \(response.statusCode) → \(response.value(forHTTPHeaderField: "Location") ?? "nowhere"): \(answer.prefix(600))")
        }
    }

    /// 生成一张二维码，交出这一次配对的 id 和页面上的那一串地址。
    func newPairingCode() async throws -> (String, String) {
        let (page, _) = try await send(request("GET", "/web/pairing"))
        csrf = try readCSRF(from: page)
        let (_, response) = try await form("/web/pairing", [("csrf", csrf)])
        XCTAssertEqual(response.statusCode, 303)
        let location = try XCTUnwrap(response.value(forHTTPHeaderField: "Location"))
        let id = try XCTUnwrap(location.split(separator: "=").last.map(String.init))
        let (shown, shownResponse) = try await send(request("GET", location))
        let marker = "break-all text-sm select-all\">"
        guard let start = shown.range(of: marker)?.upperBound, let end = shown[start...].firstIndex(of: "<") else {
            throw Failure(description: "the pairing page does not show the address; location was \(location), answered \(shownResponse.statusCode): \(shown.prefix(300))")
        }
        return (id, String(shown[start..<end]))
    }

    func approve(_ id: String) async throws {
        let (page, _) = try await send(request("GET", "/web/pairing"))
        csrf = try readCSRF(from: page)
        let (_, response) = try await form("/web/pairing/\(id)", [("csrf", csrf), ("choice", "allow")])
        XCTAssertEqual(response.statusCode, 303)
    }

    /// 替一台桌面设备走"授权 → 换码"，拿到它的令牌。回调地址上没有人听，授权码从跳转地址里读。
    func registerDesktop() async throws -> String {
        let verifier = Self.random()
        let state = Self.random()
        let challenge = Self.base64url(Data(SHA256.hash(data: Data(verifier.utf8))))
        let redirect = "http://127.0.0.1:54321/callback"
        let device: [String: Any] = ["name": "验收用的电脑", "platform": "macos"]
        let authorization: [String: Any] = [
            "redirectUri": redirect, "codeChallenge": challenge, "state": state, "device": device,
        ]
        let encoded = Self.base64url(try JSONSerialization.data(withJSONObject: authorization))
        let (page, _) = try await send(request("GET", "/desktop/authorize?request=\(encoded)"))
        csrf = try readCSRF(from: page)
        let (_, response) = try await form("/desktop/authorize", [("request", encoded), ("csrf", csrf), ("choice", "allow")])
        XCTAssertEqual(response.statusCode, 303)
        let location = try XCTUnwrap(response.value(forHTTPHeaderField: "Location"))
        guard let code = URLComponents(string: location)?.queryItems?.first(where: { $0.name == "code" })?.value else {
            throw Failure(description: "the redirect carries no code: \(location)")
        }
        let exchange: [String: Any] = ["code": code, "codeVerifier": verifier, "redirectUri": redirect, "device": device]
        let (answer, response2) = try await send(
            request("POST", "/v1/auth/desktop/exchange", body: try JSONSerialization.data(withJSONObject: exchange), headers: ["Content-Type": "application/json"])
        )
        guard response2.statusCode == 200 else { throw Failure(description: "exchange answered \(response2.statusCode): \(answer)") }
        let json = try XCTUnwrap(try JSONSerialization.jsonObject(with: Data(answer.utf8)) as? [String: Any])
        return try XCTUnwrap(json["token"] as? String)
    }

    private func call(_ method: String, _ path: String, token: String, body: [String: Any]? = nil) async throws -> [String: Any] {
        let headers = ["Authorization": "Bearer \(token)", "Content-Type": "application/json"]
        let (text, response) = try await send(
            request(method, path, body: try body.map { try JSONSerialization.data(withJSONObject: $0) }, headers: headers)
        )
        guard (200..<300).contains(response.statusCode) else {
            throw Failure(description: "\(method) \(path) answered \(response.statusCode): \(text)")
        }
        return (try? JSONSerialization.jsonObject(with: Data(text.utf8))) as? [String: Any] ?? [:]
    }

    func createSchedule(token: String, title: String, startAt: Int64) async throws {
        _ = try await call("POST", "/v1/schedules", token: token, body: ["title": title, "startAt": Self.iso(startAt)])
    }

    func createReminder(token: String, title: String, dueAt: Int64) async throws {
        _ = try await call("POST", "/v1/reminders", token: token, body: ["title": title, "dueAt": Self.iso(dueAt)])
    }

    func planner(token: String) async throws -> [String: Any] {
        try await call("GET", "/v1/planner", token: token)
    }

    func waitForLifeCapture(token: String, text: String) async throws -> [String: Any] {
        let deadline = Date().addingTimeInterval(35)
        repeat {
            let page = try await call("GET", "/v1/life/captures?pageSize=100", token: token)
            if let value = (page["items"] as? [[String: Any]])?.first(where: { $0["text"] as? String == text }) { return value }
            try await Task.sleep(for: .milliseconds(200))
        } while Date() < deadline
        throw Failure(description: "the iOS capture was not confirmed by the real service")
    }

    func waitForLifeReminder(token: String, title: String) async throws -> [[String: Any]] {
        let deadline = Date().addingTimeInterval(35)
        repeat {
            let values = (try await planner(token: token))["reminders"] as? [[String: Any]] ?? []
            let found = values.filter { $0["title"] as? String == title }
            if !found.isEmpty { return found }
            try await Task.sleep(for: .milliseconds(200))
        } while Date() < deadline
        throw Failure(description: "the iOS immediate reminder was not confirmed by the real service")
    }

    func lifeTasks(token: String) async throws -> [[String: Any]] {
        (try await call("GET", "/v1/life/tasks", token: token))["items"] as? [[String: Any]] ?? []
    }

    func createSyntheticLifeReview(token: String, captureID: String, taskTitle: String) async throws -> String {
        let claimed = try await call("POST", "/v1/life/reviews/claim", token: token, body: [
            "requestId": "ios-ui-" + UUID().uuidString.lowercased(), "manual": true,
        ])
        let claim = try XCTUnwrap(claimed["claim"] as? [String: Any])
        let review = try XCTUnwrap(claim["review"] as? [String: Any])
        let id = try XCTUnwrap(review["id"] as? String)
        let lease = try XCTUnwrap(claim["lease"] as? [String: Any])
        let fence = try XCTUnwrap(lease["fence"] as? NSNumber).int64Value
        let inputs = try await call("GET", "/v1/life/reviews/\(id)/inputs?fence=\(fence)&pageSize=100", token: token)
        let original = (inputs["items"] as? [[String: Any]])?.compactMap { $0["capture"] as? [String: Any] } ?? []
        XCTAssertTrue(original.contains { $0["id"] as? String == captureID })
        _ = try await call("POST", "/v1/life/reviews/\(id)/result", token: token, body: [
            "requestId": "ios-result-" + UUID().uuidString.lowercased(), "fence": fence,
            "result": [
                "facts": [["text": "A recorded test event", "sourceIds": [captureID]]],
                "questions": [],
                "suggestions": [[
                    "actionId": "ios-ui-task", "sourceIds": [captureID],
                    "action": ["kind": "task", "content": ["title": taskTitle]],
                ]],
            ],
        ])
        return id
    }

    /// 放一条马上到点的"探针"，等服务端把它标成通知，回那一次巡检的时刻（毫秒）。
    /// 服务端每十秒查一次到点的提醒，起点在启动时就定下了；知道这个节拍，别的提醒就能安排在"刚查完"到点。
    /// 探针的通知马上标成已读，名单里不留它。
    func tickMoment(token: String) async throws -> Int64 {
        try await createReminder(token: token, title: "探针", dueAt: Int64(Date().timeIntervalSince1970 * 1000) + 1_000)
        let by = Date().addingTimeInterval(15)
        while Date() < by {
            let current = try await planner(token: token)
            let notifications = current["notifications"] as? [[String: Any]] ?? []
            if let note = notifications.first(where: { ($0["title"] as? String) == "探针" }),
               let id = note["id"] as? String,
               let raised = (note["raisedAt"] as? String).flatMap(Self.instant),
               id.isEmpty == false {
                _ = try await call("POST", "/v1/notifications/read", token: token, body: ["ids": [id]])
                return raised
            }
            try await Task.sleep(for: .milliseconds(250))
        }
        throw Failure(description: "the server did not raise the probe reminder within 15 seconds")
    }

    private static func random() -> String {
        base64url(Data((0..<32).map { _ in UInt8.random(in: 0...255) }))
    }

    private static func base64url(_ data: Data) -> String {
        data.base64EncodedString()
            .replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "=", with: "")
    }

    private static func instant(_ spelling: String) -> Int64? {
        let formatter = ISO8601DateFormatter()
        formatter.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        guard let date = formatter.date(from: spelling) else { return nil }
        return Int64(date.timeIntervalSince1970 * 1000)
    }

    private static func iso(_ millis: Int64) -> String {
        let formatter = ISO8601DateFormatter()
        formatter.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        return formatter.string(from: Date(timeIntervalSince1970: TimeInterval(millis) / 1000))
    }
}

/// 不跟随重定向。
final class RedirectStopper: NSObject, URLSessionTaskDelegate {
    func urlSession(
        _ session: URLSession,
        task: URLSessionTask,
        willPerformHTTPRedirection response: HTTPURLResponse,
        newRequest request: URLRequest,
        completionHandler: @escaping (URLRequest?) -> Void
    ) {
        completionHandler(nil)
    }
}
