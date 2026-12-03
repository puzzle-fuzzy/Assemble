-- 初始空白以虚拟版本 0 返回；清空后仍保留版本，旧页面不能借空白重置绕过冲突。
CREATE TABLE shared_text (
    account_id TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    text TEXT NOT NULL CHECK(length(CAST(text AS BLOB)) <= 65536),
    version INTEGER NOT NULL CHECK(version > 0)
) STRICT;
