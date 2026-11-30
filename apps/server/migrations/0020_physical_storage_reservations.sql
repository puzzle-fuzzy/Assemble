-- 分片、合并文件与内容库暂存可同时存在；已提交的旧分片会话保留真实峰值承诺。
UPDATE upload_reservations SET bytes=bytes*3
WHERE id IN (SELECT id FROM drive_uploads WHERE state='receiving');
