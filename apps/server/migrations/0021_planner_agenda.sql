-- 修订号只覆盖日程与提醒的当前记录，不把通知已读当成日历变化。
-- 行触发器覆盖 HTTP、到点推进与维护导入；事务回滚也一并回滚修订号。
ALTER TABLE accounts ADD COLUMN planner_revision INTEGER NOT NULL DEFAULT 0
    CHECK(planner_revision >= 0);

CREATE TRIGGER schedules_revision_insert AFTER INSERT ON schedules
BEGIN
    UPDATE accounts SET planner_revision=planner_revision+1 WHERE id=NEW.account_id;
END;
CREATE TRIGGER schedules_revision_delete AFTER DELETE ON schedules
BEGIN
    UPDATE accounts SET planner_revision=planner_revision+1 WHERE id=OLD.account_id;
END;
CREATE TRIGGER schedules_revision_update AFTER UPDATE ON schedules
WHEN OLD.id IS NOT NEW.id OR OLD.account_id IS NOT NEW.account_id
    OR OLD.title IS NOT NEW.title OR OLD.location_label IS NOT NEW.location_label
    OR OLD.location_address IS NOT NEW.location_address OR OLD.start_at IS NOT NEW.start_at
    OR OLD.end_at IS NOT NEW.end_at OR OLD.repeat IS NOT NEW.repeat
    OR OLD.repeat_until IS NOT NEW.repeat_until OR OLD.remind_before IS NOT NEW.remind_before
    OR OLD.notes IS NOT NEW.notes OR OLD.status IS NOT NEW.status OR OLD.version IS NOT NEW.version
    OR OLD.created_by IS NOT NEW.created_by OR OLD.created_at IS NOT NEW.created_at
    OR OLD.updated_at IS NOT NEW.updated_at
BEGIN
    UPDATE accounts SET planner_revision=planner_revision+1
    WHERE id=OLD.account_id OR id=NEW.account_id;
END;

CREATE TRIGGER reminders_revision_insert AFTER INSERT ON reminders
BEGIN
    UPDATE accounts SET planner_revision=planner_revision+1 WHERE id=NEW.account_id;
END;
CREATE TRIGGER reminders_revision_delete AFTER DELETE ON reminders
BEGIN
    UPDATE accounts SET planner_revision=planner_revision+1 WHERE id=OLD.account_id;
END;
CREATE TRIGGER reminders_revision_update AFTER UPDATE ON reminders
WHEN OLD.id IS NOT NEW.id OR OLD.account_id IS NOT NEW.account_id
    OR OLD.title IS NOT NEW.title OR OLD.due_at IS NOT NEW.due_at OR OLD.notes IS NOT NEW.notes
    OR OLD.status IS NOT NEW.status OR OLD.version IS NOT NEW.version
    OR OLD.created_by IS NOT NEW.created_by OR OLD.created_at IS NOT NEW.created_at
    OR OLD.updated_at IS NOT NEW.updated_at
BEGIN
    UPDATE accounts SET planner_revision=planner_revision+1
    WHERE id=OLD.account_id OR id=NEW.account_id;
END;

CREATE INDEX reminders_agenda_time ON reminders(account_id,due_at,id);
CREATE INDEX reminders_unhandled_time ON reminders(account_id,due_at,id)
    WHERE status IN ('scheduled','fired');
CREATE INDEX schedules_agenda_once_start ON schedules(account_id,start_at,id)
    WHERE repeat='none';
CREATE INDEX schedules_agenda_once_end ON schedules(account_id,end_at,start_at,id)
    WHERE repeat='none' AND end_at IS NOT NULL;
CREATE INDEX schedules_agenda_repeating ON schedules(account_id,start_at,id)
    WHERE repeat<>'none';
