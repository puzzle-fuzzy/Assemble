-- 单一共享片库保留原记录标识、状态、内容和图片引用；旧版本编辑必须重新加载。
UPDATE media_entries
SET scope='shared', owner_id=NULL, version=version+1,
    data=json_set(data,'$.scope','shared','$.owner',json('null'),
        '$.published',json('true'),'$.version',version+1)
WHERE scope<>'shared' OR owner_id IS NOT NULL OR json_extract(data,'$.published') IS NOT 1;

-- 不同旧片库可能收录同一来源，不能为了合并归属删除其中一条记录。
-- 新导入在写事务内查找共享来源；索引保留检索能力，历史重复记录仍各自可访问。
CREATE TABLE media_identities_shared (
    entry_id TEXT NOT NULL REFERENCES media_entries(id) ON DELETE CASCADE,
    scope_key TEXT NOT NULL CHECK(scope_key='shared'),
    provider TEXT NOT NULL,
    media_type TEXT NOT NULL,
    external_id TEXT NOT NULL,
    PRIMARY KEY(entry_id,provider,media_type,external_id)
) STRICT;
INSERT INTO media_identities_shared
SELECT entry_id,'shared',provider,media_type,external_id FROM media_identities;
DROP TABLE media_identities;
ALTER TABLE media_identities_shared RENAME TO media_identities;
CREATE INDEX media_identities_source ON media_identities(scope_key,provider,media_type,external_id,entry_id);

UPDATE media_jobs SET owner_key='shared',data=json_set(data,'$.scope','shared');
-- 同一个旧请求重试仍返回原条目或任务，不能因为入口改名而丢失幂等回执。
UPDATE media_mutations SET operation=replace(operation,':private',':shared')
WHERE operation IN ('create:private','job:private');

CREATE TRIGGER media_shared_insert BEFORE INSERT ON media_entries
WHEN NEW.scope<>'shared' OR NEW.owner_id IS NOT NULL OR json_extract(NEW.data,'$.published') IS NOT 1
BEGIN SELECT RAISE(ABORT,'media library must be shared'); END;
CREATE TRIGGER media_shared_update BEFORE UPDATE ON media_entries
WHEN NEW.scope<>'shared' OR NEW.owner_id IS NOT NULL OR json_extract(NEW.data,'$.published') IS NOT 1
BEGIN SELECT RAISE(ABORT,'media library must be shared'); END;
