import ActivityKit
import AIPetCore
import SwiftUI
import UIKit

struct CompanionSettings: View {
    @AppStorage("kw.v5.enabled") private var v5 = false
    @State private var remoteURLInput = ""
    @State private var urlInvalid = false
    @ObservedObject private var iconManager = AppIconManager.shared

    var body: some View {
        NavigationStack {
            Form {
                if !v5 {
                    Section("陪伴界面") {
                        Button("体验 V5 陪伴") { v5 = true }
                    }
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
                    TextField("留空默认使用官方配置（仅限 https://）", text: $remoteURLInput)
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
                        Text("请输入有效的 HTTPS 地址，不能包含空格或账号密码。留空恢复默认。").font(.footnote).foregroundStyle(.red)
                    }
                    if !iconManager.lastStatus.isEmpty {
                        Text(iconManager.lastStatus).font(.footnote).foregroundStyle(.secondary)
                    }
                }
            }
            .navigationTitle("设置")
            .onAppear {
                remoteURLInput = iconManager.customRemoteURL
                iconManager.refreshActiveState()
            }
        }
    }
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

/// Only the explicit night-mode button may cover the current screen.
@MainActor final class PetStandby: ObservableObject {
    var openChat: (() -> Void)?
    var openStage: (() -> Void)?
    var blocksStandby: (() -> Bool)?
    private weak var window: UIWindow?
    private var overlay: UIView?
    private var petController: UIViewController?
    private var activityUpdate: Task<Void, Never>?

    func attach(_ window: UIWindow) {
        guard self.window !== window else { return }
        if self.window == nil { updateActivity(show: false) }
        self.window = window
    }

    func enterNightMode() {
        guard overlay == nil, let window, window.windowScene?.activationState == .foregroundActive,
              blocksStandby?() != true, window.rootViewController?.presentedViewController == nil else { return }
        window.endEditing(true)
        let cover = UIView(frame: window.bounds)
        cover.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        cover.backgroundColor = .systemBackground
        cover.accessibilityViewIsModal = true
        let button = UIButton(type: .custom)
        button.translatesAutoresizingMaskIntoConstraints = false
        button.accessibilityLabel = "打开 Chat"
        button.addAction(UIAction { [weak self] _ in self?.wake(openChat: true) }, for: .touchUpInside)
        let backdrop = UIImageView(image: UIImage(named: "v5_night"))
        backdrop.contentMode = .scaleAspectFill
        backdrop.frame = cover.bounds
        backdrop.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        cover.addSubview(backdrop)
        let back = UIButton(configuration: .filled())
        back.setTitle("退出夜间待命", for: .normal)
        back.translatesAutoresizingMaskIntoConstraints = false
        back.addAction(UIAction { [weak self] _ in self?.wake(openChat: false); self?.openStage?() }, for: .touchUpInside)
        cover.addSubview(back)
        NSLayoutConstraint.activate([
            back.centerXAnchor.constraint(equalTo: cover.centerXAnchor),
            back.bottomAnchor.constraint(equalTo: cover.safeAreaLayoutGuide.bottomAnchor, constant: -28)
        ])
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
