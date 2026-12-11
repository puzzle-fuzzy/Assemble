-- 只有实际参与远控会话轮询的桌面客户端才登记为被控端。
ALTER TABLE devices ADD COLUMN remote_host INTEGER NOT NULL DEFAULT 0 CHECK (remote_host IN (0, 1));
