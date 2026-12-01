-- 文字只保留当前原文；整理输入冻结标识和版本，不复制正文到历史快照。
CREATE TABLE life_state (
    account_id TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    sequence INTEGER NOT NULL DEFAULT 0 CHECK(sequence>=0),
    processed_through INTEGER NOT NULL DEFAULT 0 CHECK(processed_through>=0 AND processed_through<=sequence)
);
CREATE TABLE life_captures (
    id TEXT PRIMARY KEY,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    version INTEGER NOT NULL CHECK(version>0),
    sequence INTEGER NOT NULL CHECK(sequence>0),
    deleted_at INTEGER,
    data TEXT NOT NULL
);
CREATE INDEX life_capture_changes ON life_captures(account_id,sequence);
CREATE TABLE life_requests (
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    operation TEXT NOT NULL,
    request_id TEXT NOT NULL,
    fingerprint TEXT NOT NULL,
    resource_id TEXT NOT NULL,
    PRIMARY KEY(account_id,operation,request_id)
);
CREATE TABLE life_reviews (
    id TEXT PRIMARY KEY,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    slot_date TEXT NOT NULL,
    slot_key TEXT NOT NULL,
    status TEXT NOT NULL,
    data TEXT NOT NULL,
    fence INTEGER NOT NULL DEFAULT 0 CHECK(fence>=0),
    worker_id TEXT,
    lease_until INTEGER,
    retry_after INTEGER NOT NULL DEFAULT 0,
    result TEXT,
    result_fingerprint TEXT,
    UNIQUE(account_id,slot_key)
);
CREATE INDEX life_review_queue ON life_reviews(account_id,status,retry_after);
CREATE TABLE life_review_inputs (
    review_id TEXT NOT NULL REFERENCES life_reviews(id) ON DELETE CASCADE,
    capture_id TEXT NOT NULL REFERENCES life_captures(id) ON DELETE CASCADE,
    version INTEGER NOT NULL,
    position INTEGER NOT NULL,
    PRIMARY KEY(review_id,capture_id),
    UNIQUE(review_id,position)
);
CREATE TABLE life_review_claims (
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    device_id TEXT NOT NULL,
    request_id TEXT NOT NULL,
    review_id TEXT NOT NULL REFERENCES life_reviews(id) ON DELETE CASCADE,
    fence INTEGER NOT NULL,
    fingerprint TEXT NOT NULL,
    PRIMARY KEY(account_id,device_id,request_id)
);
CREATE TABLE life_tasks (
    id TEXT PRIMARY KEY,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    data TEXT NOT NULL
);
CREATE TABLE life_proposals (
    id TEXT PRIMARY KEY,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    review_id TEXT NOT NULL REFERENCES life_reviews(id) ON DELETE CASCADE,
    action_id TEXT NOT NULL,
    generation INTEGER NOT NULL,
    data TEXT NOT NULL,
    source_ids TEXT NOT NULL,
    resource_kind TEXT,
    resource_id TEXT,
    applied_version INTEGER,
    UNIQUE(review_id,generation,action_id)
);
