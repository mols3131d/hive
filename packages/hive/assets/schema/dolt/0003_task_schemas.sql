-- A missing row means no schema was selected for this work record.
CREATE TABLE task_schemas (
  issue_id CHAR(36) PRIMARY KEY,
  schema_json LONGTEXT NOT NULL,
  FOREIGN KEY (issue_id) REFERENCES issues(id),
  CONSTRAINT task_schema_object CHECK (
    OCTET_LENGTH(schema_json) <= 65535 AND
    JSON_VALID(schema_json) AND JSON_TYPE(schema_json) = 'OBJECT'
    AND JSON_LENGTH(schema_json) = 3
    AND COALESCE(JSON_TYPE(JSON_EXTRACT(schema_json, '$.name')) = 'STRING'
      AND JSON_TYPE(JSON_EXTRACT(schema_json, '$.artifacts')) = 'ARRAY'
      AND JSON_TYPE(JSON_EXTRACT(schema_json, '$.skills')) = 'ARRAY', FALSE)
  )
);
