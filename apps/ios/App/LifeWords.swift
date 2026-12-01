import AssembleCore
import Foundation

extension Words {
    static let life = "随手记"
    static let lifeHint = "先记下来，留给晚间整理。"
    static let lifeTextPlaceholder = "今天做了什么、准备做什么，或有什么想法？"
    static let lifeSave = "记下来"
    static let lifeRecords = "我的记录"
    static let lifePending = "本机待确认"
    static let lifePendingUpload = "有内容已保存在本机，尚未确认上传成功。可以重试。"
    static let lifeLocalStorageFailed = "本机记录没能可靠读写，尚未覆盖原记录。请稍后重试。"
    static let lifeStorageUnavailable = "本机记录存储暂不可用。"
    static let lifeInvalidText = "请填写有效文字；内容过长时分成几条记录。"
    static let lifeInvalidReminder = "请填写标题，并选择还没过去的提醒时间。"
    static let lifeSynced = "已同步"
    static let lifeAwaitingUpload = "已存本机，待上传"
    static let lifeRetry = "重试同步"
    static let lifeEmpty = "还没有记录。随手写下第一条吧。"
    static let lifeReviews = "每日回顾"
    static let lifeNoReviews = "还没有回顾。Mac 上的 Codex 整理后会同步到这里。"
    static let lifeTasks = "待办"
    static let lifeNoTasks = "还没有待办。"
    static let lifeImmediate = "即时提醒"
    static let lifeReminderTitle = "提醒什么"
    static let lifeReminderTime = "什么时候"
    static let lifeNotes = "备注"
    static let lifeCreateReminder = "保存提醒"
    static let lifeReminderHint = "创建后同步到日程，不等晚间整理；离线时会先保存在本机。"
    static let lifeBeijing = "北京时间"
    static let lifeFacts = "今天的记录"
    static let lifeSuggestions = "建议安排"
    static let lifeQuestions = "待补充"
    static let lifeSource = "查看原始记录"
    static let lifeSourceUnavailable = "原记录已删除或暂时无法读取。"
    static let lifeApply = "采纳"
    static let lifeDismiss = "忽略"
    static let lifeApplied = "已采纳"
    static let lifeDismissed = "已忽略"
    static let lifeInvalidated = "来源已变化，需要重新整理"
    static let lifeEdit = "编辑记录"
    static let lifeRemove = "删除记录"
    static let lifeRemoveQuestion = "删除这条记录？"
    static let lifeRemoveBody = "原文会被删除，引用它的未采纳建议也会失效。已经采纳的安排会保留。"
    static let lifeSaveChanges = "保存修改"
    static let lifeDeleted = "这条原记录已删除。"
    static let lifeDone = "完成待办"
    static let lifeReopen = "恢复为待办"
    static let lifeManual = "手动整理"
    static let lifeExpiredPending = "时间已过，未再提交。请先核对日程里是否已有这条提醒。"
    static let lifeDiscardPending = "移除本机待传项"
    static let lifeDiscardQuestion = "已经核对这条待传内容？"
    static let lifeDiscardBody = "只移除此手机的待传副本，不会取消服务器可能已经创建的记录或提醒。"

    static func lifeStatus(_ status: LifeReviewStatus) -> String {
        switch status {
        case .queued: "等待 Mac 整理"
        case .running: "正在整理"
        case .completed: "回顾已完成"
        case .failed: "本次整理未完成"
        case .invalidated: lifeInvalidated
        }
    }

    static func lifeTime(_ value: WireTime) -> String {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "zh_CN")
        formatter.timeZone = TimeZone(identifier: "Asia/Shanghai")
        formatter.dateFormat = "yyyy-MM-dd HH:mm"
        return formatter.string(from: value.date)
    }

    static func lifeAction(_ action: LifeAction) -> String {
        switch action {
        case let .task(value):
            var lines = ["待办"]
            if let date = value.plannedDate { lines.append("计划 \(date)") }
            if let due = value.dueAt { lines.append("截止 \(lifeTime(due))") }
            if let notes = value.notes { lines.append(notes) }
            return lines.joined(separator: "\n")
        case let .reminder(value):
            return ["提醒 · \(lifeTime(value.dueAt))", value.notes].compactMap { $0 }.joined(separator: "\n")
        case let .schedule(value):
            var lines = ["日程 · \(lifeTime(value.startAt))"]
            if let end = value.endAt { lines.append("到 \(lifeTime(end))") }
            if let location = value.location { lines.append("\(location.label) \(location.address)") }
            if value.repeat != .none { lines.append(repeatRule(value.repeat, until: value.repeatUntil)) }
            if let notes = value.notes { lines.append(notes) }
            return lines.joined(separator: "\n")
        }
    }
}
