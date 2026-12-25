import ActivityKit
import SwiftUI
import WidgetKit
import AIPetCore

/// System surfaces use static local art and ActivityKit timers/state transitions, with no audio
/// capture, networking, message previews, or continuously animated characters.
struct PetLiveActivity: Widget {
    var body: some WidgetConfiguration {
        ActivityConfiguration(for: PetActivityAttributes.self) { context in
            if context.attributes.isStandby {
                pet(size: 100, pose: .idle)
                    .frame(maxWidth: .infinity)
                    .accessibilityLabel("小伴待命，轻点打开 Chat")
                    .widgetURL(PetActivityAttributes.standbyURL)
            } else if context.attributes.kind == .voice {
                HStack {
                    Label(context.state.statusHeadline, systemImage: "waveform")
                    Spacer()
                    Text("返回陪伴").foregroundStyle(.teal)
                }.padding().widgetURL(PetActivityAttributes.chatURL)
            } else if context.attributes.isRemoteTask {
                remoteLockScreen(context)
            } else {
                HStack(spacing: 14) {
                    pet(size: 60, pose: finished(context) ? .happy : .idle)
                    VStack(alignment: .leading, spacing: 5) {
                        Text(finished(context) ? "这段陪伴已结束" : "小伴陪你专注")
                            .font(.headline)
                        Text("AI Pet · 离线体验")
                            .font(.caption).foregroundStyle(Color.black.opacity(0.55))
                        Label("点这里，和小伴聊聊", systemImage: "bubble.left.and.bubble.right.fill")
                            .font(.caption).foregroundStyle(.teal)
                    }
                    Spacer(minLength: 0)
                    countdown(context)
                        .font(.system(.title3, design: .rounded, weight: .semibold))
                        .frame(width: 70)
                }
                .padding(18)
                .foregroundStyle(Color.black.opacity(0.85))
                .activityBackgroundTint(Color(red: 0.94, green: 0.98, blue: 0.97))
                .activitySystemActionForegroundColor(.teal)
                .widgetURL(PetActivityAttributes.chatURL)
            }
        } dynamicIsland: { context in
            DynamicIsland {
                DynamicIslandExpandedRegion(.leading) {
                    pet(size: 46, pose: islandPose(context))
                }
                DynamicIslandExpandedRegion(.trailing) {
                    if context.attributes.isRemoteTask {
                        remoteTrailingExpanded(context)
                    } else if !context.attributes.isStandby {
                        countdown(context)
                            .font(.system(.title2, design: .rounded, weight: .semibold))
                            .frame(width: 90).padding(.top, 8)
                    }
                }
                DynamicIslandExpandedRegion(.bottom) {
                    if context.attributes.isRemoteTask {
                        remoteBottomExpanded(context)
                    } else if context.attributes.kind == .voice {
                        Label(context.state.statusHeadline + " · 点按返回", systemImage: "waveform")
                    } else if !context.attributes.isStandby {
                        HStack {
                            VStack(alignment: .leading, spacing: 4) {
                                Text(finished(context) ? "陪伴完成" : "小伴陪你专注").font(.headline)
                                Text("离线体验 · 点按进入聊天").font(.caption).foregroundStyle(.secondary)
                            }
                            Spacer()
                            Image(systemName: "bubble.left.and.bubble.right.fill")
                                .font(.title3).foregroundStyle(.teal)
                        }.padding(.bottom, 5)
                    }
                }
            } compactLeading: {
                pet(size: 24, pose: islandPose(context))
            } compactTrailing: {
                if context.attributes.isRemoteTask {
                    remoteCompactTrailing(context)
                } else if !context.attributes.isStandby {
                    countdown(context).font(.caption.monospacedDigit()).frame(width: 45)
                }
            } minimal: {
                if context.attributes.isRemoteTask && context.state.pendingApprovalCount > 0 {
                    Image(systemName: "exclamationmark.triangle.fill")
                        .foregroundStyle(.orange)
                } else {
                    pet(size: 24, pose: islandPose(context))
                }
            }
            .widgetURL(destinationURL(context))
            .keylineTint(accentColor(context))
        }
    }

    @ViewBuilder
    private func remoteLockScreen(_ context: ActivityViewContext<PetActivityAttributes>) -> some View {
        let state = context.state
        let tint = accentColor(context)
        let role = state.roleName.isEmpty ? "AI 桌宠" : state.roleName
        let meta = [state.backendLabel, state.workspaceName].filter { !$0.isEmpty }.joined(separator: " · ")
        let headline = context.isStale ? "状态已暂停同步 · 点按刷新" : (state.statusHeadline.isEmpty ? state.phase.defaultHeadline : state.statusHeadline)

        HStack(spacing: 14) {
            pet(size: 58, pose: islandPose(context))
            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 6) {
                    Text(role).font(.headline)
                    if !meta.isEmpty {
                        Text(meta)
                            .font(.caption)
                            .foregroundStyle(Color.black.opacity(0.6))
                            .lineLimit(1)
                    }
                }
                Label(headline, systemImage: actionSymbol(state))
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(tint)
                    .lineLimit(1)
                Text(state.pendingApprovalCount > 0 ? "轻点回到 App 处理待审批操作" : "轻点打开远程电脑控制台")
                    .font(.caption)
                    .foregroundStyle(Color.black.opacity(0.55))
            }
            Spacer(minLength: 0)
            remoteRightStatus(context)
        }
        .padding(16)
        .foregroundStyle(Color.black.opacity(0.86))
        .activityBackgroundTint(state.pendingApprovalCount > 0
                                ? Color(red: 1.0, green: 0.96, blue: 0.89)
                                : Color(red: 0.94, green: 0.98, blue: 0.97))
        .activitySystemActionForegroundColor(tint)
        .widgetURL(destinationURL(context))
    }

    @ViewBuilder
    private func remoteTrailingExpanded(_ context: ActivityViewContext<PetActivityAttributes>) -> some View {
        let state = context.state
        VStack(alignment: .trailing, spacing: 4) {
            if !state.backendLabel.isEmpty {
                Text(state.backendLabel)
                    .font(.caption2.weight(.semibold))
                    .padding(.horizontal, 8)
                    .padding(.vertical, 3)
                    .background(accentColor(context).opacity(0.22), in: Capsule())
                    .foregroundStyle(accentColor(context))
            }
            remoteRightStatus(context)
        }
        .padding(.top, 4)
    }

    @ViewBuilder
    private func remoteBottomExpanded(_ context: ActivityViewContext<PetActivityAttributes>) -> some View {
        let state = context.state
        let role = state.roleName.isEmpty ? "AI 桌宠" : state.roleName
        let ws = state.workspaceName.isEmpty ? "" : " · \(state.workspaceName)"
        let headline = context.isStale ? "点按回到 App 同步最新进度" : (state.statusHeadline.isEmpty ? state.phase.defaultHeadline : state.statusHeadline)
        HStack(spacing: 10) {
            VStack(alignment: .leading, spacing: 3) {
                Text("\(role)\(ws)")
                    .font(.subheadline.weight(.semibold))
                    .lineLimit(1)
                Label(headline, systemImage: actionSymbol(state))
                    .font(.caption)
                    .foregroundStyle(accentColor(context))
                    .lineLimit(1)
            }
            Spacer(minLength: 4)
            Text(state.pendingApprovalCount > 0 ? "处理审批" : "控制台")
                .font(.caption.weight(.semibold))
                .padding(.horizontal, 10)
                .padding(.vertical, 5)
                .background(accentColor(context).opacity(0.2), in: Capsule())
                .foregroundStyle(accentColor(context))
        }
        .padding(.bottom, 4)
    }

    @ViewBuilder
    private func remoteCompactTrailing(_ context: ActivityViewContext<PetActivityAttributes>) -> some View {
        let state = context.state
        if context.isStale {
            Image(systemName: "arrow.clockwise.circle")
                .foregroundStyle(.secondary)
        } else if state.pendingApprovalCount > 0 || state.phase == .waitingApproval {
            HStack(spacing: 2) {
                Image(systemName: "exclamationmark.triangle.fill")
                Text("\(max(1, state.pendingApprovalCount))")
            }
            .font(.caption2.weight(.bold))
            .foregroundStyle(.orange)
        } else if state.phase == .running {
            Text(timerInterval: state.startedAt...max(state.startedAt, state.endsAt), countsDown: false)
                .font(.caption2.monospacedDigit())
                .foregroundStyle(.teal)
                .frame(width: 44)
        } else if state.phase == .listening {
            Image(systemName: "waveform")
                .foregroundStyle(.cyan)
        } else if state.phase == .completed {
            Image(systemName: "checkmark.circle.fill")
                .foregroundStyle(.green)
        } else if state.phase == .error {
            Image(systemName: "exclamationmark.circle.fill")
                .foregroundStyle(.red)
        } else {
            Image(systemName: "sparkles")
                .foregroundStyle(.teal)
        }
    }

    @ViewBuilder
    private func remoteRightStatus(_ context: ActivityViewContext<PetActivityAttributes>) -> some View {
        let state = context.state
        if context.isStale {
            Image(systemName: "arrow.clockwise.circle")
                .font(.title3)
                .foregroundStyle(.secondary)
        } else if state.pendingApprovalCount > 0 || state.phase == .waitingApproval {
            Label("\(max(1, state.pendingApprovalCount)) 项审批", systemImage: "exclamationmark.triangle.fill")
                .font(.caption.weight(.bold))
                .foregroundStyle(.orange)
        } else if state.phase == .running {
            Text(timerInterval: state.startedAt...max(state.startedAt, state.endsAt), countsDown: false)
                .font(.system(.callout, design: .rounded, weight: .semibold))
                .monospacedDigit()
                .foregroundStyle(.teal)
                .frame(width: 60, alignment: .trailing)
        } else if state.phase == .listening {
            Image(systemName: "waveform.circle.fill")
                .font(.title3)
                .foregroundStyle(.cyan)
        } else if state.phase == .completed {
            Image(systemName: "checkmark.circle.fill")
                .font(.title3)
                .foregroundStyle(.green)
        } else if state.phase == .error {
            Image(systemName: "exclamationmark.circle.fill")
                .font(.title3)
                .foregroundStyle(.red)
        } else {
            Image(systemName: "bolt.horizontal.circle.fill")
                .font(.title3)
                .foregroundStyle(.teal)
        }
    }

    private func destinationURL(_ context: ActivityViewContext<PetActivityAttributes>) -> URL {
        if context.attributes.isStandby { return PetActivityAttributes.standbyURL }
        if context.attributes.isRemoteTask {
            return context.state.pendingApprovalCount > 0
                ? PetActivityAttributes.approvalURL
                : PetActivityAttributes.remoteTaskURL
        }
        return PetActivityAttributes.chatURL
    }

    private func islandPose(_ context: ActivityViewContext<PetActivityAttributes>) -> DemoPose {
        if context.attributes.isStandby { return .idle }
        if context.attributes.isRemoteTask {
            return context.isStale ? .sleeping : context.state.phase.petPose
        }
        return finished(context) ? .happy : .idle
    }

    private func accentColor(_ context: ActivityViewContext<PetActivityAttributes>) -> Color {
        guard context.attributes.isRemoteTask else { return .teal }
        if context.isStale { return .secondary }
        switch context.state.phase {
        case .waitingApproval: return .orange
        case .running: return .teal
        case .listening: return .cyan
        case .completed: return .green
        case .error: return .red
        case .offline, .idle: return .teal
        }
    }

    private func actionSymbol(_ state: PetActivityAttributes.ContentState) -> String {
        if state.pendingApprovalCount > 0 || state.phase == .waitingApproval {
            return "exclamationmark.triangle.fill"
        }
        if state.phase == .listening { return "waveform" }
        if state.phase == .completed { return "checkmark.circle.fill" }
        if state.phase == .error { return "exclamationmark.circle.fill" }
        if state.phase == .offline { return "wifi.slash" }
        switch state.actionSlug {
        case "testing": return "checkmark.shield"
        case "coding": return "chevron.left.forwardslash.chevron.right"
        case "writing": return "pencil.line"
        case "research": return "magnifyingglass"
        case "review": return "eye"
        case "deployment": return "shippingbox"
        default: return "sparkles"
        }
    }

    private func finished(_ context: ActivityViewContext<PetActivityAttributes>) -> Bool {
        context.state.ended || context.isStale || context.state.endsAt <= Date()
    }

    @ViewBuilder
    private func countdown(_ context: ActivityViewContext<PetActivityAttributes>) -> some View {
        if context.attributes.kind == .voice {
            Text(context.state.startedAt, style: .timer).monospacedDigit()
        } else if finished(context) {
            Image(systemName: "checkmark.circle.fill")
                .foregroundStyle(.teal).accessibilityLabel("陪伴已结束")
        } else {
            Text(timerInterval: context.state.startedAt...max(context.state.startedAt, context.state.endsAt), countsDown: true)
                .monospacedDigit().foregroundStyle(.teal)
                .multilineTextAlignment(.trailing)
        }
    }

    private func pet(size: CGFloat, pose: DemoPose) -> some View {
        DeveloperPetView(pose: pose, mouth: 0, locale: .simplifiedChinese)
            .frame(width: size, height: size)
    }
}
