-- 旧提交键没有保存原始输入，不可拿当前记录补造指纹；保持 NULL 并在重放时明确拒绝。
ALTER TABLE planner_mutations ADD COLUMN fingerprint TEXT
    CHECK (fingerprint IS NULL OR (length(fingerprint) = 64 AND fingerprint NOT GLOB '*[^0-9a-f]*'));
