-- 联系人仅属于一个账户；名字归一化后复用，重复保存不会新增同名人物。
CREATE TABLE planner_contacts (
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    id TEXT NOT NULL,
    name TEXT NOT NULL CHECK(length(name) > 0),
    PRIMARY KEY(account_id,id),
    UNIQUE(account_id,name)
) STRICT;

-- 复合外键把关系两端的账户也纳入约束，不能只凭全局日程标识建立跨账户关联。
CREATE UNIQUE INDEX schedules_account_identity ON schedules(account_id,id);
CREATE TABLE schedule_participants (
    account_id TEXT NOT NULL,
    schedule_id TEXT NOT NULL,
    contact_id TEXT NOT NULL,
    position INTEGER NOT NULL CHECK(position >= 0),
    PRIMARY KEY(account_id,schedule_id,contact_id),
    UNIQUE(account_id,schedule_id,position),
    FOREIGN KEY(account_id,schedule_id) REFERENCES schedules(account_id,id) ON DELETE CASCADE,
    FOREIGN KEY(account_id,contact_id) REFERENCES planner_contacts(account_id,id) ON DELETE CASCADE
) STRICT;
CREATE INDEX schedule_participants_contact ON schedule_participants(account_id,contact_id,schedule_id);
