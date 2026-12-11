import ActivityKit
import AIPetCore
import SwiftUI
import UIKit.UIGestureRecognizerSubclass

struct StandbySettings: View {
    @Binding var minutes: Int
    @State private var input = ""
    @State private var remoteURLInput = ""
    @State private var urlInvalid = false
    @ObservedObject private var iconManager = AppIconManager.shared

    var body: some View {
        NavigationStack {
            Form {
                Section("AI Pet 待命") {
                    LabeledContent("空闲分钟数") {
                        TextField("1", text: $input)
                            .keyboardType(.numberPad)
                            .multilineTextAlignment(.trailing)
                            .accessibilityLabel("空闲分钟数")
                    }
                    Button("保存") {
                        if let value = Int(input), value >= 0 { minutes = value }
                        UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
                    }
                    .disabled(Int(input).map { $0 < 0 || $0 == minutes } ?? true)
                    Text("默认 1 分钟，设为 0 可关闭。待命时屏幕仅显示小伴，点按进入 Chat。允许实时活动后，手动回到主屏幕或锁屏，也可从灵动岛或锁屏卡片进入 Chat。")
                        .font(.footnote).foregroundStyle(.secondary)
                }

                Section("应用图标（大肥鱼表情轮换）") {
                    Toggle("跟随官网远程配置定期自动换表情", isOn: $iconManager.autoSyncEnabled)
                    ForEach(AppIconPreset.allCases) { preset in
                        Button {
                            Task { await iconManager.selectManual(preset) }
                        } label: {
                            HStack {
                                Text(preset.label).foregroundStyle(.primary)
                                Spacer()
                                if iconManager.activePreset == preset {
                                    Image(systemName: "checkmark").foregroundStyle(.tint)
                                }
                            }
                        }
                    }
                    TextField(AppIconManager.defaultRemoteConfigURL, text: $remoteURLInput)
                        .keyboardType(.URL)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                    Button(iconManager.syncing ? "正在同步官网表情…" : "立即同步官网表情") {
                        if iconManager.saveCustomRemoteURL(remoteURLInput) {
                            urlInvalid = false
                            iconManager.autoSyncEnabled = true
                            Task { await iconManager.syncRemoteIfNeeded(force: true) }
                        } else {
                            urlInvalid = true
                        }
                    }
                    .disabled(iconManager.syncing)
                    if urlInvalid {
                        Text("远程配置地址必须使用 https:// 或留空。").font(.footnote).foregroundStyle(.red)
                    }
                    if !iconManager.lastStatus.isEmpty {
                        Text(iconManager.lastStatus).font(.footnote).foregroundStyle(.secondary)
                    }
                }
            }
            .navigationTitle("设置")
            .onAppear {
                input = String(minutes)
                remoteURLInput = iconManager.customRemoteURL
                iconManager.refreshActiveState()
            }
        }
    }
}

// Observe input on the scene's window, including its sheets and web view.
// The recognizer never claims a gesture or delays delivery to other controls.
@MainActor private final class ActivityRecognizer: UIGestureRecognizer {
    var activity: (() -> Void)?
    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent) { activity?() }
    override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent) { activity?() }
    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent) { activity?(); state = .failed }
    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent) { state = .failed }
    override func pressesBegan(_ presses: Set<UIPress>, with event: UIPressesEvent) { activity?(); state = .failed }
    override func canPrevent(_ preventedGestureRecognizer: UIGestureRecognizer) -> Bool { false }
    override func canBePrevented(by preventingGestureRecognizer: UIGestureRecognizer) -> Bool { false }
}

struct StandbyWindowProbe: UIViewRepresentable {
    let monitor: PetStandby
    final class Probe: UIView {
        weak var monitor: PetStandby?
        override func didMoveToWindow() {
            super.didMoveToWindow()
            if let window { monitor?.attach(window) }
        }
    }
    func makeUIView(context: Context) -> Probe {
        let probe = Probe()
        probe.monitor = monitor
        probe.isUserInteractionEnabled = false
        return probe
    }
    func updateUIView(_ view: Probe, context: Context) {}
}

@MainActor final class PetStandby: NSObject, ObservableObject {
    static let webInput = Notification.Name("KeepWorkStandbyWebInput")
    var minutes = 1 { didSet { restart() } }
    var active = false { didSet { restart() } }
    var openChat: (() -> Void)?
    private weak var window: UIWindow?
    private let recognizer = ActivityRecognizer()
    private var overlay: UIView?
    private var petController: UIViewController?
    private var timer: Timer?
    private var activityUpdate: Task<Void, Never>?
    private var lastInput = ProcessInfo.processInfo.systemUptime


    func attach(_ window: UIWindow) {
        guard self.window !== window else { return }
        self.window?.removeGestureRecognizer(recognizer)
        if self.window == nil { updateActivity(show: false) }
        self.window = window
        recognizer.cancelsTouchesInView = false
        recognizer.delaysTouchesBegan = false
        recognizer.delaysTouchesEnded = false
        recognizer.activity = { [weak self] in self?.recordInput() }
        window.addGestureRecognizer(recognizer)
        let center = NotificationCenter.default
        center.removeObserver(self)
        for name in [UITextField.textDidChangeNotification, UITextView.textDidChangeNotification, Self.webInput] {
            center.addObserver(self, selector: #selector(recordInput), name: name, object: nil)
        }
        restart()
    }

    @objc private func recordInput() { lastInput = ProcessInfo.processInfo.systemUptime }
    private func restart() {
        timer?.invalidate()
        timer = nil
        recordInput()
        guard active, minutes > 0, overlay == nil, window != nil else { return }
        schedule(after: Double(minutes) * 60)
    }
    private func schedule(after duration: TimeInterval) {
        let timer = Timer(timeInterval: duration, target: self, selector: #selector(checkDeadline), userInfo: nil, repeats: false)
        self.timer = timer
        RunLoop.main.add(timer, forMode: .common)
    }
    @objc private func checkDeadline() {
        guard active, let window, let scene = window.windowScene, scene.activationState == .foregroundActive else { return }
        let remaining = Double(minutes) * 60 - (ProcessInfo.processInfo.systemUptime - lastInput)
        if remaining > 0 { schedule(after: remaining); return }
        window.endEditing(true)
        let cover = UIView(frame: window.bounds)
        cover.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        cover.backgroundColor = .systemBackground
        cover.accessibilityViewIsModal = true
        let button = UIButton(type: .custom)
        button.translatesAutoresizingMaskIntoConstraints = false
        button.accessibilityLabel = "唤醒小伴并打开 Chat"
        button.addAction(UIAction { [weak self] _ in self?.wake(openChat: true) }, for: .touchUpInside)
        cover.addSubview(button)
        NSLayoutConstraint.activate([
            button.centerXAnchor.constraint(equalTo: cover.centerXAnchor),
            button.centerYAnchor.constraint(equalTo: cover.centerYAnchor),
            button.widthAnchor.constraint(equalToConstant: 200),
            button.heightAnchor.constraint(equalToConstant: 200)
        ])
        let pet = UIHostingController(rootView: DeveloperPetView(pose: .sleeping, mouth: 0, locale: .simplifiedChinese))
        pet.view.backgroundColor = .clear
        pet.view.frame = CGRect(x: 0, y: 0, width: 200, height: 200)
        pet.view.isUserInteractionEnabled = false
        pet.view.accessibilityElementsHidden = true
        button.addSubview(pet.view)
        petController = pet
        overlay = cover
        window.addSubview(cover)
        UIAccessibility.post(notification: .screenChanged, argument: button)
        updateActivity(show: true)
    }

    // ActivityKit authorization can wait synchronously for its system service.
    // Keep all its operations off the UI thread, and serialize show / hide so a
    // slow request cannot leave a live activity behind after the user wakes Chat.
    private func updateActivity(show: Bool) {
        let previous = activityUpdate
        previous?.cancel()
        activityUpdate = Task.detached(priority: .utility) {
            await previous?.value
            guard !Task.isCancelled else { return }
            let activities = Activity<PetActivityAttributes>.activities.filter { $0.attributes.isStandby }
            if show {
                guard !activities.contains(where: { $0.activityState == .active }),
                      ActivityAuthorizationInfo().areActivitiesEnabled, !Task.isCancelled else { return }
                let state = PetActivityAttributes.ContentState(startedAt: Date(), endsAt: .distantFuture, ended: false)
                _ = try? Activity.request(
                    attributes: PetActivityAttributes(petID: "standby", sessionID: UUID().uuidString),
                    content: ActivityContent(state: state, staleDate: nil), pushType: nil)
            } else {
                for item in activities { await item.end(nil, dismissalPolicy: .immediate) }
            }
        }
    }

    func wake(openChat: Bool) {
        overlay?.removeFromSuperview()
        overlay = nil
        petController = nil
        updateActivity(show: false)
        restart()
        guard openChat else { return }
        // A modal may hold an unsaved document. Present Chat above it so returning
        // to the editor preserves its draft and navigation stack.
        if var presenter = window?.rootViewController?.presentedViewController {
            while let next = presenter.presentedViewController { presenter = next }
            if !(presenter is UIHostingController<ExtensionChatView>) {
                presenter.present(UIHostingController(rootView: ExtensionChatView()), animated: true)
            }
        } else {
            self.openChat?()
        }
    }
}
