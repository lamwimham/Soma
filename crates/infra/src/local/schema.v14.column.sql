-- v14: 同步资格生成列；迁移执行器仅在旧库缺少该列时执行。
ALTER TABLE memory_items ADD COLUMN sync_eligible INTEGER GENERATED ALWAYS AS (
    CASE WHEN COALESCE(json_extract(record, '$.provenance.type'), '') IN ('user_authored', 'agent_confirmed')
         AND COALESCE(json_extract(record, '$.scope_kind'), 'global') = 'global'
         AND COALESCE(json_extract(record, '$.sensitivity'), 'normal') <> 'secret_ref'
         AND COALESCE(json_extract(record, '$.status'), 'active') IN ('active', 'archived', 'superseded')
    THEN 1 ELSE 0 END
) VIRTUAL;
