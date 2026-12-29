-- document_index is the zero-based position in the saved schema's artifacts list.
CREATE TABLE task_artifacts (
  issue_id CHAR(36) NOT NULL,
  document_index SMALLINT UNSIGNED NOT NULL,
  artifact_id CHAR(36) NOT NULL,
  PRIMARY KEY (issue_id, document_index),
  UNIQUE (artifact_id),
  FOREIGN KEY (issue_id) REFERENCES task_schemas(issue_id),
  -- Match the column order of artifact_issues_reverse for Dolt constraints verify.
  FOREIGN KEY (issue_id, artifact_id) REFERENCES artifact_issues(issue_id, artifact_id)
);
