-- 授权账户、设备与执行入口分开保存。旧记录没有证据时保持未知，不改写历史身份。
ALTER TABLE audit_log ADD COLUMN source_kind TEXT NOT NULL DEFAULT 'unknown'
 CHECK(source_kind IN ('unknown','web','device','maintenance','system'));
ALTER TABLE audit_log ADD COLUMN source_name TEXT
 CHECK(source_name IS NULL OR (source_kind='maintenance' AND length(source_name) BETWEEN 1 AND 120));
