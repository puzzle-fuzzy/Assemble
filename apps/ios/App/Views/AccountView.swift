import AssembleCore
import SwiftUI
import UIKit

/// 账户页：是谁、这台手机叫什么、到点提醒的开关、退出登录。
struct AccountView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var confirmingSignOut = false
    @State private var switchingReminders = false

    var body: some View {
        NavigationStack {
            Form {
                if let account = model.account {
                    Section(Words.account) {
                        LabeledContent("账户", value: account.displayName)
                        if let email = account.email {
                            LabeledContent("邮箱", value: email)
                        }
                    }
                }
                if let device = model.device {
                    Section(Words.thisDevice) {
                        Text(device.name)
                    }
                }
                Section {
                    Toggle(isOn: remindersBinding) {
                        Text(Words.remindersToggle)
                    }
                    .disabled(switchingReminders || model.notificationsRefreshing)
                    .accessibilityIdentifier("account.reminders")
                } footer: {
                    if model.permissionObservation?.settings.authorization == .denied {
                        Text(Words.notificationsDenied)
                        Button(Words.openSettings) {
                            // 系统的"设置"里这一页才能重新允许通知；应用里没法替用户改。
                            if let url = URL(string: UIApplication.openSettingsURLString) {
                                UIApplication.shared.open(url)
                            }
                        }
                        .font(.footnote)
                    } else {
                        Text(Words.remindersHint)
                    }
                }
                Section {
                    VStack(alignment: .leading, spacing: 4) {
                        Text(Words.plannerSyncStatus(model.plannerSync))
                            .accessibilityIdentifier("account.sync.status")
                        if let applied = model.plannerSync.lastAppliedAt {
                            Text(Words.plannerLastApplied(applied))
                                .font(.footnote)
                                .foregroundStyle(.secondary)
                                .accessibilityIdentifier("account.sync.lastApplied")
                                .accessibilityValue(Words.observationTime(applied))
                        }
                        if model.notificationsRefreshing {
                            Text(Words.checkingNotifications)
                                .font(.footnote)
                                .foregroundStyle(.secondary)
                                .accessibilityIdentifier("account.notifications.refreshing")
                        }
                    }
                    permissionStatus
                    pendingStatus
                    schedulingStatus
                    Button(Words.refreshReminderStatus) {
                        Task { await model.refresh() }
                    }
                    .disabled(model.plannerSync.refreshing || model.notificationsRefreshing || switchingReminders)
                    .accessibilityIdentifier("account.sync.refresh")
                } header: {
                    Text(Words.reminderStatus)
                } footer: {
                    Text(Words.observationHint)
                }
                Section(Words.service) {
                    Text(model.serviceLabel)
                }
                Section {
                    Button(role: .destructive) {
                        confirmingSignOut = true
                    } label: {
                        Text(Words.signOut)
                            .frame(maxWidth: .infinity)
                    }
                    .accessibilityIdentifier("account.signOut")
                }
            }
            .navigationTitle(Words.account)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("完成") { dismiss() }
                }
            }
            .confirmationDialog(Words.signOut, isPresented: $confirmingSignOut, titleVisibility: .visible) {
                Button(Words.signOut, role: .destructive) {
                    Task {
                        await model.signOut()
                        dismiss()
                    }
                }
            } message: {
                Text(Words.signOutConfirm)
            }
            .onChange(of: model.phase) { _, phase in
                // 在别处（比如令牌失效）退出了登录：这一页也收起来。
                if phase != .signedIn {
                    dismiss()
                }
            }
        }
    }

    @ViewBuilder
    private var permissionStatus: some View {
        if let observation = model.permissionObservation {
            VStack(alignment: .leading, spacing: 4) {
                LabeledContent(Words.notificationPermission, value: Words.notificationPermissionDescription(observation.settings))
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel(Words.notificationPermission)
                    .accessibilityValue(Words.notificationPermissionDescription(observation.settings))
                    .accessibilityIdentifier("account.notifications.permission")
                Text(Words.notificationFeatures(observation.settings))
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                Text(Words.observedAt(observation.observedAt))
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .accessibilityIdentifier("account.notifications.permissionObserved")
                    .accessibilityValue(Words.observationTime(observation.observedAt))
            }
        } else {
            Text(Words.permissionNotObserved)
                .foregroundStyle(.secondary)
                .accessibilityIdentifier("account.notifications.permission")
        }
    }

    @ViewBuilder
    private var pendingStatus: some View {
        if let observation = model.pendingObservation {
            VStack(alignment: .leading, spacing: 4) {
                LabeledContent(Words.pendingCount, value: "\(observation.count) 条")
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel(Words.pendingCount)
                    .accessibilityIdentifier("account.notifications.pendingCount")
                    .accessibilityValue(String(observation.count))
                LabeledContent(Words.pendingLatest, value: Words.pendingLatestDescription(observation))
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel(Words.pendingLatest)
                    .accessibilityIdentifier("account.notifications.pendingLatest")
                    .accessibilityValue(Words.pendingLatestDescription(observation))
                Text(Words.observedAt(observation.observedAt))
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .accessibilityIdentifier("account.notifications.pendingObserved")
                    .accessibilityValue(Words.observationTime(observation.observedAt))
                if let qualification = Words.pendingQualification(observation) {
                    Text(qualification)
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                        .accessibilityIdentifier("account.notifications.pendingUnknown")
                        .accessibilityValue(String(observation.undatedCount))
                }
            }
        } else {
            Text(Words.pendingNotObserved)
                .foregroundStyle(.secondary)
                .accessibilityIdentifier("account.notifications.pendingCount")
        }
    }

    @ViewBuilder
    private var schedulingStatus: some View {
        if let observation = model.schedulingObservation {
            VStack(alignment: .leading, spacing: 4) {
                Text(Words.schedulingCompleted(observation.completedAt))
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                    .accessibilityIdentifier("account.notifications.scheduledAt")
                    .accessibilityValue(Words.observationTime(observation.completedAt))
                Text(Words.plannedNotifications(observation.plannedCount))
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                LabeledContent(Words.acceptedRequests, value: "\(observation.acceptedCount) 次")
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel(Words.acceptedRequests)
                    .accessibilityIdentifier("account.notifications.accepted")
                    .accessibilityValue(String(observation.acceptedCount))
                LabeledContent(Words.failedRequests, value: "\(observation.failedCount) 次")
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel(Words.failedRequests)
                    .accessibilityIdentifier("account.notifications.failed")
                    .accessibilityValue(String(observation.failedCount))
                if observation.limited {
                    Text(Words.planningLimited)
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                        .accessibilityIdentifier("account.notifications.limited")
                }
            }
        } else {
            Text(Words.schedulingNotObserved)
                .foregroundStyle(.secondary)
        }
    }

    private var remindersBinding: Binding<Bool> {
        Binding(
            get: { model.remindersEnabled },
            set: { value in
                Task {
                    switchingReminders = true
                    await model.setReminders(enabled: value)
                    switchingReminders = false
                }
            }
        )
    }
}
