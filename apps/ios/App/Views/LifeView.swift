import AssembleCore
import SwiftUI

/// 文字先落本机再同步。这里展示已有结果，不在手机上模拟模型执行。
struct LifeView: View {
    @Environment(AppModel.self) private var model
    @State private var text = ""
    @State private var saving = false
    @State private var showingReminder = false
    @State private var discarding: LifeOutboxItem?
    @FocusState private var textFocused: Bool

    private var life: LifeModel { model.life }

    var body: some View {
        List {
            if let problem = life.problem {
                Section { Label(problem, systemImage: "exclamationmark.circle").font(.footnote) }
            }
            if !life.available {
                Section { Text(Words.lifeStorageUnavailable).foregroundStyle(.secondary) }
            }
            Section {
                TextEditor(text: $text)
                    .focused($textFocused)
                    .frame(minHeight: 100)
                    .overlay(alignment: .topLeading) {
                        if text.isEmpty {
                            Text(Words.lifeTextPlaceholder).foregroundStyle(.secondary)
                                .padding(.top, 8).padding(.leading, 5).allowsHitTesting(false)
                        }
                    }
                    .accessibilityLabel(Words.lifeTextPlaceholder)
                    .accessibilityIdentifier("life.capture.text")
                Button(Words.lifeSave) {
                    saving = true
                    Task {
                        if await life.saveCapture(text) { text = ""; textFocused = false }
                        saving = false
                    }
                }
                .disabled(saving || !life.available || !LifeOutbox.validText(text))
                .accessibilityIdentifier("life.capture.save")
            }

            if !life.pending.isEmpty {
                Section {
                    ForEach(life.pending) { item in
                        VStack(alignment: .leading, spacing: 6) {
                            switch item.payload {
                            case let .capture(text, _, _):
                                Text(verbatim: String(text.prefix(100)))
                            case let .reminder(title, dueAt, _):
                                Text(verbatim: title)
                                Text(Words.lifeTime(dueAt)).font(.caption).foregroundStyle(.secondary)
                            }
                            Text(item.failure == .expiredReminder ? Words.lifeExpiredPending : Words.lifeAwaitingUpload)
                                .font(.caption).foregroundStyle(.secondary)
                            if item.failure == .expiredReminder {
                                Button(Words.lifeDiscardPending) { discarding = item }
                                    .font(.caption)
                            }
                        }
                        .accessibilityIdentifier("life.pending.\(item.id)")
                    }
                    Button(Words.lifeRetry) { life.refreshSoon() }
                        .disabled(life.refreshing)
                        .accessibilityIdentifier("life.retry")
                } header: { Text(Words.lifePending) }
            }

            Section(Words.lifeRecords) {
                if life.captures.isEmpty {
                    Text(Words.lifeEmpty).foregroundStyle(.secondary)
                }
                ForEach(life.captures) { capture in
                    NavigationLink {
                        LifeCaptureView(initial: capture)
                    } label: {
                        VStack(alignment: .leading, spacing: 6) {
                            Text(verbatim: String(capture.text.prefix(160))).lineLimit(3)
                            Text("\(Words.lifeTime(capture.recordedAt)) · \(Words.lifeSynced)")
                                .font(.caption).foregroundStyle(.secondary)
                        }
                    }
                    .accessibilityIdentifier("life.capture.\(capture.id)")
                }
            }

            Section(Words.lifeReviews) {
                if life.reviews.isEmpty {
                    Text(Words.lifeNoReviews).foregroundStyle(.secondary)
                }
                ForEach(life.reviews) { review in
                    NavigationLink {
                        LifeReviewView(id: review.id)
                    } label: {
                        VStack(alignment: .leading, spacing: 4) {
                            Text(review.slotDate + (review.manual ? " · " + Words.lifeManual : ""))
                            Text(Words.lifeStatus(review.status)).font(.caption).foregroundStyle(.secondary)
                        }
                    }
                    .accessibilityIdentifier("life.review.\(review.id)")
                }
            }

            Section(Words.lifeTasks) {
                if life.tasks.isEmpty { Text(Words.lifeNoTasks).foregroundStyle(.secondary) }
                ForEach(life.tasks) { task in
                    VStack(alignment: .leading, spacing: 7) {
                        Text(verbatim: task.title).strikethrough(task.status == .done)
                        if let date = task.plannedDate { Text("计划 \(date)").font(.caption).foregroundStyle(.secondary) }
                        if let due = task.dueAt { Text("截止 \(Words.lifeTime(due))").font(.caption).foregroundStyle(.secondary) }
                        if let notes = task.notes { Text(verbatim: notes).font(.footnote).textSelection(.enabled) }
                        Button(task.status == .done ? Words.lifeReopen : Words.lifeDone) {
                            Task { _ = await life.setTask(task, status: task.status == .done ? .open : .done) }
                        }
                        .disabled(life.changing)
                        .font(.footnote)
                    }
                    .accessibilityIdentifier("life.task.\(task.id)")
                }
            }
        }
        .navigationTitle(Words.life)
        .scrollDismissesKeyboard(.interactively)
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Button { showingReminder = true } label: { Image(systemName: "bell.badge") }
                    .accessibilityLabel(Words.lifeImmediate)
                    .accessibilityIdentifier("life.immediate")
            }
        }
        .refreshable { await life.refresh() }
        .task { life.refreshSoon() }
        .sheet(isPresented: $showingReminder) { LifeReminderForm() }
        .confirmationDialog(Words.lifeDiscardQuestion, isPresented: Binding(
            get: { discarding != nil }, set: { if !$0 { discarding = nil } }
        ), titleVisibility: .visible) {
            if let item = discarding {
                Button(Words.lifeDiscardPending, role: .destructive) {
                    Task { await life.discardPending(item) }
                    discarding = nil
                }
            }
        } message: { Text(Words.lifeDiscardBody) }
    }
}

private struct LifeReminderForm: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var title = ""
    @State private var notes = ""
    @State private var date = Date().addingTimeInterval(600)
    @State private var saving = false

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    TextField(Words.lifeReminderTitle, text: $title)
                        .accessibilityIdentifier("life.reminder.title")
                    DatePicker(Words.lifeReminderTime, selection: $date)
                        .environment(\.timeZone, TimeZone(identifier: "Asia/Shanghai")!)
                        .accessibilityIdentifier("life.reminder.time")
                    TextField(Words.lifeNotes, text: $notes, axis: .vertical)
                } footer: { Text(Words.lifeBeijing + "。" + Words.lifeReminderHint) }
                if let problem = model.life.problem {
                    Section { Text(problem).foregroundStyle(.secondary) }
                }
            }
            .navigationTitle(Words.lifeImmediate)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button(Words.cancel) { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    Button(Words.lifeCreateReminder) {
                        saving = true
                        Task {
                            if await model.life.saveImmediateReminder(title: title, dueAt: date, notes: notes) { dismiss() }
                            saving = false
                        }
                    }
                    .disabled(saving || !LifeOutbox.validSingleLine(title))
                    .accessibilityIdentifier("life.reminder.save")
                }
            }
        }
    }
}

struct LifeCaptureView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let initial: LifeCapture
    @State private var current: LifeCapture?
    @State private var editingBase: LifeCapture?
    @State private var editing = false
    @State private var text = ""
    @State private var deleting = false
    @State private var problem: String?

    private var capture: LifeCapture { current ?? initial }

    var body: some View {
        List {
            if let problem { Section { Text(problem).foregroundStyle(.secondary) } }
            Section {
                if capture.deletedAt != nil {
                    Text(Words.lifeDeleted).foregroundStyle(.secondary)
                } else {
                    Text(verbatim: capture.text).textSelection(.enabled)
                    Text(Words.lifeTime(capture.recordedAt) + " · " + Words.lifeBeijing)
                        .font(.caption).foregroundStyle(.secondary)
                }
            }
            if capture.deletedAt == nil {
                Section {
                    Button(Words.lifeEdit) { editingBase = capture; text = capture.text; editing = true }
                        .accessibilityIdentifier("life.capture.edit")
                    Button(Words.lifeRemove, role: .destructive) { deleting = true }
                        .accessibilityIdentifier("life.capture.remove")
                }
            }
        }
        .navigationTitle(Words.lifeRecords)
        .task(id: model.life.contentRevision) { await reload() }
        .refreshable { await reload() }
        .sheet(isPresented: $editing) {
            NavigationStack {
                Form {
                    TextEditor(text: $text).frame(minHeight: 220).accessibilityIdentifier("life.capture.editText")
                    if let problem = model.life.problem { Text(problem).foregroundStyle(.secondary) }
                }
                .navigationTitle(Words.lifeEdit)
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) { Button(Words.cancel) { editing = false } }
                    ToolbarItem(placement: .confirmationAction) {
                        Button(Words.lifeSaveChanges) {
                            Task {
                                if await model.life.update(editingBase ?? capture, text: text) { editing = false }
                                await reload()
                            }
                        }
                        .disabled(model.life.changing || !LifeOutbox.validText(text))
                        .accessibilityIdentifier("life.capture.editSave")
                    }
                }
            }
        }
        .confirmationDialog(Words.lifeRemoveQuestion, isPresented: $deleting, titleVisibility: .visible) {
            Button(Words.lifeRemove, role: .destructive) {
                Task { if await model.life.remove(capture) { dismiss() } }
            }
        } message: { Text(Words.lifeRemoveBody) }
    }

    private func reload() async {
        do {
            let value = try await model.life.capture(initial.id)
            guard !Task.isCancelled else { return }
            current = value
            problem = nil
        } catch { if !Task.isCancelled { problem = Words.describe(error) } }
    }
}

private struct LifeSourceView: View {
    @Environment(AppModel.self) private var model
    let id: String
    @State private var capture: LifeCapture?
    @State private var problem: String?

    var body: some View {
        Group {
            if let capture { LifeCaptureView(initial: capture) }
            else if let problem { ContentUnavailableView(problem, systemImage: "doc.text.magnifyingglass") }
            else { ProgressView() }
        }
        .task {
            do { capture = try await model.life.capture(id) }
            catch { problem = Words.lifeSourceUnavailable }
        }
    }
}

private struct LifeSources: View {
    let ids: [String]
    var body: some View {
        ForEach(Array(ids.enumerated()), id: \.offset) { index, id in
            NavigationLink(ids.count == 1 ? Words.lifeSource : Words.lifeSource + " \(index + 1)") {
                LifeSourceView(id: id)
            }
            .font(.footnote)
        }
    }
}

struct LifeReviewView: View {
    @Environment(AppModel.self) private var model
    let id: String
    @State private var detail: LifeReviewDetail?
    @State private var problem: String?

    var body: some View {
        List {
            if let problem { Section { Text(problem).foregroundStyle(.secondary) } }
            if let detail {
                Section {
                    Text(detail.review.slotDate)
                    Text(Words.lifeStatus(detail.review.status)).foregroundStyle(.secondary)
                }
                if detail.review.status == .completed, let result = detail.result {
                    Section(Words.lifeFacts) {
                        ForEach(Array(result.facts.enumerated()), id: \.offset) { _, fact in
                            VStack(alignment: .leading, spacing: 8) {
                                Text(verbatim: fact.text).textSelection(.enabled)
                                LifeSources(ids: fact.sourceIds)
                            }
                        }
                    }
                    Section(Words.lifeSuggestions) {
                        ForEach(detail.proposals) { proposal in
                            VStack(alignment: .leading, spacing: 8) {
                                Text(verbatim: proposal.action.title).font(.headline)
                                Text(verbatim: Words.lifeAction(proposal.action)).font(.footnote).textSelection(.enabled)
                                if let suggestion = result.suggestions.first(where: { $0.actionId == proposal.actionId }) {
                                    LifeSources(ids: suggestion.sourceIds)
                                }
                                switch proposal.status {
                                case .pending:
                                    HStack {
                                        Button(Words.lifeApply) { Task { _ = await model.life.apply(proposal); await reload() } }
                                            .buttonStyle(.borderedProminent)
                                        Button(Words.lifeDismiss) { Task { _ = await model.life.dismiss(proposal); await reload() } }
                                            .buttonStyle(.bordered)
                                    }
                                    .disabled(model.life.changing)
                                case .applied: Text(Words.lifeApplied).font(.caption).foregroundStyle(.secondary)
                                case .dismissed: Text(Words.lifeDismissed).font(.caption).foregroundStyle(.secondary)
                                case .invalidated: Text(Words.lifeInvalidated).font(.caption).foregroundStyle(.secondary)
                                }
                            }
                            .accessibilityIdentifier("life.proposal.\(proposal.id)")
                        }
                    }
                    if !result.questions.isEmpty {
                        Section(Words.lifeQuestions) {
                            ForEach(Array(result.questions.enumerated()), id: \.offset) { _, question in Text(verbatim: question) }
                        }
                    }
                }
                if let problem = model.life.problem { Section { Text(problem).foregroundStyle(.secondary) } }
            } else if problem == nil { ProgressView() }
        }
        .navigationTitle(Words.lifeReviews)
        .task(id: model.life.contentRevision) { await reload() }
        .refreshable { await reload() }
    }

    private func reload() async {
        do {
            let value = try await model.life.review(id)
            guard !Task.isCancelled else { return }
            detail = value
            problem = nil
        } catch { if !Task.isCancelled { problem = Words.describe(error) } }
    }
}
