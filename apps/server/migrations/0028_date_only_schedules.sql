-- 旧记录保持原时刻；仅新建或显式修改为纯日期的日程使用日期精度。
-- start_at 对纯日期只作北京时间日期索引，不是实际时刻，不参与通知调度。
ALTER TABLE schedules ADD COLUMN date_only INTEGER NOT NULL DEFAULT 0 CHECK(date_only IN (0, 1));
