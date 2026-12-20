-- Add an optional public slug to existing Project records.
ALTER TABLE projects
  ADD COLUMN slug VARBINARY(100) NULL,
  ADD CONSTRAINT project_slug_unique UNIQUE (slug);
