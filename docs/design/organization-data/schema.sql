PRAGMA foreign_keys = ON;
-- Required on every write connection: REPLACE must run immutable-row DELETE guards.
PRAGMA recursive_triggers = ON;

CREATE TABLE organizations (
  id TEXT PRIMARY KEY,
  slug TEXT NOT NULL UNIQUE CHECK (
    length(slug) BETWEEN 1 AND 64 AND slug NOT GLOB '*[^a-z0-9-]*'
    AND substr(slug, 1, 1) GLOB '[a-z0-9]'
    AND substr(slug, -1, 1) GLOB '[a-z0-9]'
    AND instr(slug, '--') = 0),
  schema_version INTEGER NOT NULL CHECK (schema_version = 1),
  revision INTEGER NOT NULL CHECK (revision >= 1),
  name TEXT NOT NULL,
  organization_repository_id TEXT NOT NULL,
  state_branch TEXT NOT NULL,
  -- TASK-88: the organization's default definition of done, a JSON array of step texts copied
  -- into a new task's `dod` checklist section when neither the task nor its project names one.
  default_dod_json TEXT CHECK (default_dod_json IS NULL OR (
    json_valid(default_dod_json) AND json_type(default_dod_json) = 'array')),
  -- TASK-389: handles members were renamed away from, a JSON array; never given again.
  retired_handles_json TEXT CHECK (retired_handles_json IS NULL OR (
    json_valid(retired_handles_json) AND json_type(retired_handles_json) = 'array')),
  created_at TEXT,
  created_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (created_by_kind IN ('employee', 'system', 'unknown')),
  created_by_id TEXT,
  updated_at TEXT,
  updated_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (updated_by_kind IN ('employee', 'system', 'unknown')),
  updated_by_id TEXT,
  FOREIGN KEY (id, organization_repository_id) REFERENCES repositories(organization_id, id)
    DEFERRABLE INITIALLY DEFERRED,
  CHECK ((created_by_kind = 'employee' AND created_by_id IS NOT NULL) OR (created_by_kind <> 'employee' AND created_by_id IS NULL)),
  CHECK ((updated_by_kind = 'employee' AND updated_by_id IS NOT NULL) OR (updated_by_kind <> 'employee' AND updated_by_id IS NULL)),
  FOREIGN KEY (id, created_by_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (id, updated_by_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE repositories (
  organization_id TEXT NOT NULL REFERENCES organizations(id),
  id TEXT NOT NULL,
  key TEXT,
  schema_version INTEGER NOT NULL CHECK (schema_version = 1),
  revision INTEGER NOT NULL CHECK (revision >= 1),
kind TEXT NOT NULL CHECK (kind IN ('remote', 'local')),
  remote_url TEXT,
  created_at TEXT,
  created_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (created_by_kind IN ('employee', 'system', 'unknown')),
  created_by_id TEXT,
  updated_at TEXT,
  updated_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (updated_by_kind IN ('employee', 'system', 'unknown')),
  updated_by_id TEXT,
  PRIMARY KEY (organization_id, id),
UNIQUE (organization_id, key),
  CHECK ((kind = 'remote' AND remote_url IS NOT NULL) OR (kind = 'local' AND remote_url IS NULL)),
  CHECK ((created_by_kind = 'employee' AND created_by_id IS NOT NULL) OR (created_by_kind <> 'employee' AND created_by_id IS NULL)),
  CHECK ((updated_by_kind = 'employee' AND updated_by_id IS NOT NULL) OR (updated_by_kind <> 'employee' AND updated_by_id IS NULL)),
  FOREIGN KEY (organization_id, created_by_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, updated_by_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE roles (
  organization_id TEXT NOT NULL REFERENCES organizations(id),
  id TEXT NOT NULL,
  key TEXT CHECK (key IS NULL OR (
    length(key) BETWEEN 1 AND 64 AND key NOT GLOB '*[^a-z0-9-]*'
    AND substr(key, 1, 1) GLOB '[a-z0-9]'
    AND substr(key, -1, 1) GLOB '[a-z0-9]'
    AND instr(key, '--') = 0)),
  schema_version INTEGER NOT NULL CHECK (schema_version = 1),
  revision INTEGER NOT NULL CHECK (revision >= 1),
name TEXT NOT NULL,
  body_markdown TEXT NOT NULL DEFAULT '',
  created_at TEXT,
  created_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (created_by_kind IN ('employee', 'system', 'unknown')),
  created_by_id TEXT,
  updated_at TEXT,
  updated_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (updated_by_kind IN ('employee', 'system', 'unknown')),
  updated_by_id TEXT,
  PRIMARY KEY (organization_id, id),
UNIQUE (organization_id, key),
  CHECK ((created_by_kind = 'employee' AND created_by_id IS NOT NULL) OR (created_by_kind <> 'employee' AND created_by_id IS NULL)),
  CHECK ((updated_by_kind = 'employee' AND updated_by_id IS NOT NULL) OR (updated_by_kind <> 'employee' AND updated_by_id IS NULL)),
  FOREIGN KEY (organization_id, created_by_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, updated_by_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE teams (
  organization_id TEXT NOT NULL REFERENCES organizations(id),
  id TEXT NOT NULL,
  number INTEGER NOT NULL CHECK (number > 0),
  key TEXT GENERATED ALWAYS AS (CASE WHEN number IS NOT NULL THEN 'TEAM-' || number END) VIRTUAL,
  schema_version INTEGER NOT NULL CHECK (schema_version = 1),
  revision INTEGER NOT NULL CHECK (revision >= 1),
name TEXT NOT NULL,
  slug TEXT NOT NULL,
  parent_team_id TEXT,
  lead_employee_id TEXT,
  status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'archived')),
  max_members INTEGER NOT NULL DEFAULT 6 CHECK (max_members >= 1),
  created_at TEXT,
  created_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (created_by_kind IN ('employee', 'system', 'unknown')),
  created_by_id TEXT,
  updated_at TEXT,
  updated_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (updated_by_kind IN ('employee', 'system', 'unknown')),
  updated_by_id TEXT,
  PRIMARY KEY (organization_id, id),
UNIQUE (organization_id, number),
  UNIQUE (organization_id, slug),
  CHECK (parent_team_id IS NULL OR parent_team_id <> id),
  FOREIGN KEY (organization_id, parent_team_id) REFERENCES teams(organization_id, id)
    DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, lead_employee_id, id) REFERENCES employees(organization_id, id, home_team_id)
    DEFERRABLE INITIALLY DEFERRED,
  CHECK ((created_by_kind = 'employee' AND created_by_id IS NOT NULL) OR (created_by_kind <> 'employee' AND created_by_id IS NULL)),
  CHECK ((updated_by_kind = 'employee' AND updated_by_id IS NOT NULL) OR (updated_by_kind <> 'employee' AND updated_by_id IS NULL)),
  FOREIGN KEY (organization_id, created_by_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, updated_by_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE offices (
  organization_id TEXT NOT NULL REFERENCES organizations(id),
  id TEXT NOT NULL,
  slug TEXT NOT NULL CHECK (
    length(slug) BETWEEN 1 AND 64 AND slug NOT GLOB '*[^a-z0-9-]*'
    AND substr(slug, 1, 1) GLOB '[a-z0-9]'
    AND substr(slug, -1, 1) GLOB '[a-z0-9]'
    AND instr(slug, '--') = 0),
  schema_version INTEGER NOT NULL CHECK (schema_version = 1),
  revision INTEGER NOT NULL CHECK (revision >= 1),
name TEXT NOT NULL,
  role TEXT NOT NULL CHECK (role IN ('hq', 'satellite')),
  created_at TEXT,
  created_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (created_by_kind IN ('employee', 'system', 'unknown')),
  created_by_id TEXT,
  updated_at TEXT,
  updated_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (updated_by_kind IN ('employee', 'system', 'unknown')),
  updated_by_id TEXT,
  PRIMARY KEY (organization_id, id),
UNIQUE (organization_id, slug),
  CHECK ((created_by_kind = 'employee' AND created_by_id IS NOT NULL) OR (created_by_kind <> 'employee' AND created_by_id IS NULL)),
  CHECK ((updated_by_kind = 'employee' AND updated_by_id IS NOT NULL) OR (updated_by_kind <> 'employee' AND updated_by_id IS NULL)),
  FOREIGN KEY (organization_id, created_by_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, updated_by_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE structure_documents (
  organization_id TEXT NOT NULL REFERENCES organizations(id),
  id TEXT NOT NULL,
  key TEXT,
  schema_version INTEGER NOT NULL CHECK (schema_version = 1),
  revision INTEGER NOT NULL CHECK (revision >= 1),
kind TEXT NOT NULL CHECK (kind IN ('process', 'standard')),
  owner_employee_id TEXT,
  status TEXT NOT NULL DEFAULT 'draft' CHECK (status IN ('draft', 'current', 'deprecated')),
  title TEXT NOT NULL,
  team_id TEXT,
  project_id TEXT,
  overridable INTEGER NOT NULL DEFAULT 1 CHECK (overridable IN (0, 1)),
  body_markdown TEXT NOT NULL DEFAULT '',
  created_at TEXT,
  created_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (created_by_kind IN ('employee', 'system', 'unknown')),
  created_by_id TEXT,
  updated_at TEXT,
  updated_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (updated_by_kind IN ('employee', 'system', 'unknown')),
  updated_by_id TEXT,
  PRIMARY KEY (organization_id, id),
  CHECK (status <> 'current' OR owner_employee_id IS NOT NULL),
  FOREIGN KEY (organization_id, owner_employee_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
CHECK (team_id IS NULL OR project_id IS NULL),
  FOREIGN KEY (organization_id, team_id) REFERENCES teams(organization_id, id)
    DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, project_id) REFERENCES projects(organization_id, id)
    DEFERRABLE INITIALLY DEFERRED,
  CHECK ((created_by_kind = 'employee' AND created_by_id IS NOT NULL) OR (created_by_kind <> 'employee' AND created_by_id IS NULL)),
  CHECK ((updated_by_kind = 'employee' AND updated_by_id IS NOT NULL) OR (updated_by_kind <> 'employee' AND updated_by_id IS NULL)),
  FOREIGN KEY (organization_id, created_by_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, updated_by_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE local_repository_locations (
  organization_id TEXT NOT NULL,
  office_id TEXT NOT NULL,
  repository_id TEXT NOT NULL,
  origin_path TEXT NOT NULL,
  PRIMARY KEY (organization_id, office_id, repository_id),
  FOREIGN KEY (organization_id, office_id) REFERENCES offices(organization_id, id),
  FOREIGN KEY (organization_id, repository_id) REFERENCES repositories(organization_id, id)
) STRICT;

CREATE TABLE repository_caches (
  organization_id TEXT NOT NULL,
  office_id TEXT NOT NULL,
  repository_id TEXT NOT NULL,
  bare_path TEXT NOT NULL,
  PRIMARY KEY (organization_id, office_id, repository_id),
  FOREIGN KEY (organization_id, office_id) REFERENCES offices(organization_id, id),
  FOREIGN KEY (organization_id, repository_id) REFERENCES repositories(organization_id, id)
) STRICT;

CREATE TABLE projects (
  organization_id TEXT NOT NULL REFERENCES organizations(id),
  id TEXT NOT NULL,
  number INTEGER NOT NULL CHECK (number > 0),
  key TEXT GENERATED ALWAYS AS (CASE WHEN number IS NOT NULL THEN 'P-' || number END) VIRTUAL,
  schema_version INTEGER NOT NULL CHECK (schema_version = 1),
  revision INTEGER NOT NULL CHECK (revision >= 1),
slug TEXT NOT NULL CHECK (
    length(slug) > 0 AND slug NOT GLOB '*[^a-z0-9-]*'
    AND substr(slug, 1, 1) GLOB '[a-z0-9]'
    AND substr(slug, -1, 1) GLOB '[a-z0-9]'
    AND instr(slug, '--') = 0),
  name TEXT NOT NULL,
  owner_team_id TEXT NOT NULL,
  archived INTEGER NOT NULL DEFAULT 0 CHECK (archived IN (0, 1)),
  created_at TEXT,
  created_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (created_by_kind IN ('employee', 'system', 'unknown')),
  created_by_id TEXT,
  updated_at TEXT,
  updated_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (updated_by_kind IN ('employee', 'system', 'unknown')),
  updated_by_id TEXT,
  development_process_id TEXT,
  -- TASK-88: NULL inherits the organization's default definition of done; '[]' opts out.
  default_dod_json TEXT CHECK (default_dod_json IS NULL OR (
    json_valid(default_dod_json) AND json_type(default_dod_json) = 'array')),
  PRIMARY KEY (organization_id, id),
UNIQUE (organization_id, number),
  UNIQUE (organization_id, slug),
  UNIQUE (organization_id, id, owner_team_id),
  FOREIGN KEY (organization_id, owner_team_id) REFERENCES teams(organization_id, id)
    DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, development_process_id) REFERENCES development_processes(organization_id, id)
    DEFERRABLE INITIALLY DEFERRED,
  CHECK ((created_by_kind = 'employee' AND created_by_id IS NOT NULL) OR (created_by_kind <> 'employee' AND created_by_id IS NULL)),
  CHECK ((updated_by_kind = 'employee' AND updated_by_id IS NOT NULL) OR (updated_by_kind <> 'employee' AND updated_by_id IS NULL)),
  FOREIGN KEY (organization_id, created_by_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, updated_by_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE project_contributing_teams (
  organization_id TEXT NOT NULL,
  project_id TEXT NOT NULL,
  team_id TEXT NOT NULL,
  PRIMARY KEY (organization_id, project_id, team_id),
  FOREIGN KEY (organization_id, project_id) REFERENCES projects(organization_id, id)
    DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, team_id) REFERENCES teams(organization_id, id)
    DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE project_repositories (
  organization_id TEXT NOT NULL,
  project_id TEXT NOT NULL,
  repository_id TEXT NOT NULL,
  integration_branch TEXT NOT NULL,
  PRIMARY KEY (organization_id, project_id, repository_id),
  FOREIGN KEY (organization_id, project_id) REFERENCES projects(organization_id, id)
    DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, repository_id) REFERENCES repositories(organization_id, id)
    DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE releases (
  organization_id TEXT NOT NULL REFERENCES organizations(id),
  id TEXT NOT NULL,
  number INTEGER NOT NULL CHECK (number > 0),
  key TEXT GENERATED ALWAYS AS (CASE WHEN number IS NOT NULL THEN 'R-' || number END) VIRTUAL,
  schema_version INTEGER NOT NULL CHECK (schema_version = 1),
  revision INTEGER NOT NULL CHECK (revision >= 1),
project_id TEXT NOT NULL,
  title TEXT NOT NULL,
  version_label TEXT,
  body_markdown TEXT NOT NULL DEFAULT '',
  created_at TEXT,
  created_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (created_by_kind IN ('employee', 'system', 'unknown')),
  created_by_id TEXT,
  updated_at TEXT,
  updated_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (updated_by_kind IN ('employee', 'system', 'unknown')),
  updated_by_id TEXT,
  PRIMARY KEY (organization_id, id),
UNIQUE (organization_id, project_id, number),
  UNIQUE (organization_id, id, project_id),
  FOREIGN KEY (organization_id, project_id) REFERENCES projects(organization_id, id)
    DEFERRABLE INITIALLY DEFERRED,
  CHECK ((created_by_kind = 'employee' AND created_by_id IS NOT NULL) OR (created_by_kind <> 'employee' AND created_by_id IS NULL)),
  CHECK ((updated_by_kind = 'employee' AND updated_by_id IS NOT NULL) OR (updated_by_kind <> 'employee' AND updated_by_id IS NULL)),
  FOREIGN KEY (organization_id, created_by_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, updated_by_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE release_repository_commits (
  organization_id TEXT NOT NULL,
  release_id TEXT NOT NULL,
  project_id TEXT NOT NULL,
  repository_id TEXT NOT NULL,
  commit_sha TEXT NOT NULL CHECK (length(commit_sha) > 0),
  PRIMARY KEY (organization_id, release_id, repository_id),
  FOREIGN KEY (organization_id, release_id, project_id) REFERENCES releases(organization_id, id, project_id)
    DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, repository_id) REFERENCES repositories(organization_id, id)
    DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE milestones (
  organization_id TEXT NOT NULL REFERENCES organizations(id),
  id TEXT NOT NULL,
  number INTEGER NOT NULL CHECK (number > 0),
  key TEXT GENERATED ALWAYS AS (CASE WHEN number IS NOT NULL THEN 'M-' || number END) VIRTUAL,
  schema_version INTEGER NOT NULL CHECK (schema_version = 1),
  revision INTEGER NOT NULL CHECK (revision >= 1),
project_id TEXT NOT NULL,
  release_id TEXT NOT NULL,
  title TEXT NOT NULL,
  body_markdown TEXT NOT NULL DEFAULT '',
  created_at TEXT,
  created_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (created_by_kind IN ('employee', 'system', 'unknown')),
  created_by_id TEXT,
  updated_at TEXT,
  updated_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (updated_by_kind IN ('employee', 'system', 'unknown')),
  updated_by_id TEXT,
  PRIMARY KEY (organization_id, id),
UNIQUE (organization_id, release_id, number),
  UNIQUE (organization_id, id, project_id),
  FOREIGN KEY (organization_id, release_id, project_id) REFERENCES releases(organization_id, id, project_id)
    DEFERRABLE INITIALLY DEFERRED,
  CHECK ((created_by_kind = 'employee' AND created_by_id IS NOT NULL) OR (created_by_kind <> 'employee' AND created_by_id IS NULL)),
  CHECK ((updated_by_kind = 'employee' AND updated_by_id IS NOT NULL) OR (updated_by_kind <> 'employee' AND updated_by_id IS NULL)),
  FOREIGN KEY (organization_id, created_by_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, updated_by_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE documents (
  organization_id TEXT NOT NULL REFERENCES organizations(id),
  id TEXT NOT NULL,
  key TEXT,
  schema_version INTEGER NOT NULL CHECK (schema_version = 1),
  revision INTEGER NOT NULL CHECK (revision >= 1),
  project_id TEXT NOT NULL,
  feature_id TEXT,
  release_id TEXT,
  deployment_id TEXT,
  status TEXT NOT NULL DEFAULT 'draft' CHECK (status IN ('draft', 'current', 'deprecated')),
  kind TEXT NOT NULL CHECK (length(kind) BETWEEN 1 AND 64 AND kind NOT GLOB '*[^a-z0-9-]*' AND substr(kind, 1, 1) GLOB '[a-z0-9]'),
  owner_employee_id TEXT,
  title TEXT NOT NULL,
  body_markdown TEXT NOT NULL DEFAULT '',
  created_at TEXT,
  created_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (created_by_kind IN ('employee', 'system', 'unknown')),
  created_by_id TEXT,
  updated_at TEXT,
  updated_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (updated_by_kind IN ('employee', 'system', 'unknown')),
  updated_by_id TEXT,
  summary TEXT,
  path TEXT CHECK (path IS NULL OR (
    length(path) BETWEEN 4 AND 512 AND path NOT GLOB '*[^a-z0-9/._-]*'
    AND substr(path, 1, 1) GLOB '[a-z0-9]' AND path GLOB '*.md'
    AND instr(path, '//') = 0 AND instr(path, '..') = 0 AND instr(path, '/.') = 0)),
  version INTEGER CHECK (version >= 1),
  issued_revision INTEGER CHECK (issued_revision >= 1),
  PRIMARY KEY (organization_id, id),
  UNIQUE (organization_id, project_id, path),
  FOREIGN KEY (organization_id, owner_employee_id) REFERENCES employees(organization_id, id)
    DEFERRABLE INITIALLY DEFERRED,
  CHECK (status <> 'current' OR owner_employee_id IS NOT NULL),
  CHECK ((path IS NOT NULL) = (feature_id IS NULL AND release_id IS NULL AND deployment_id IS NULL AND kind <> 'brief')),
  CHECK (path IS NOT NULL OR kind IN ('brief', 'decision', 'design', 'report', 'changelog')),
  CHECK (summary IS NULL OR path IS NOT NULL),
  CHECK ((version IS NULL) = (issued_revision IS NULL)),
  CHECK (version IS NULL OR (path IS NOT NULL AND issued_revision <= revision AND status <> 'draft')),
  CHECK ((feature_id IS NOT NULL) + (release_id IS NOT NULL) + (deployment_id IS NOT NULL) <= 1),
  CHECK (feature_id IS NULL OR kind IN ('design', 'decision', 'report')),
  CHECK (kind <> 'brief' OR (feature_id IS NULL AND release_id IS NULL AND deployment_id IS NULL)),
  CHECK (kind <> 'changelog' OR release_id IS NOT NULL OR deployment_id IS NOT NULL),
  FOREIGN KEY (organization_id, release_id, project_id) REFERENCES releases(organization_id, id, project_id)
    DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, deployment_id, project_id) REFERENCES deployments(organization_id, id, project_id)
    DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, project_id) REFERENCES projects(organization_id, id)
    DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, feature_id, project_id) REFERENCES features(organization_id, id, project_id)
    DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, id, version, project_id) REFERENCES document_versions(organization_id, document_id, version, project_id)
    DEFERRABLE INITIALLY DEFERRED,
  CHECK ((created_by_kind = 'employee' AND created_by_id IS NOT NULL) OR (created_by_kind <> 'employee' AND created_by_id IS NULL)),
  CHECK ((updated_by_kind = 'employee' AND updated_by_id IS NOT NULL) OR (updated_by_kind <> 'employee' AND updated_by_id IS NULL)),
  FOREIGN KEY (organization_id, created_by_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, updated_by_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE features (
  organization_id TEXT NOT NULL REFERENCES organizations(id),
  id TEXT NOT NULL,
  number INTEGER CHECK (number > 0),
  key TEXT GENERATED ALWAYS AS (CASE WHEN number IS NOT NULL THEN 'F-' || number END) VIRTUAL,
  schema_version INTEGER NOT NULL CHECK (schema_version = 1),
  revision INTEGER NOT NULL CHECK (revision >= 1),
project_id TEXT NOT NULL,
  local_slug TEXT NOT NULL CHECK (
    length(local_slug) > 0 AND local_slug NOT GLOB '*[^a-z0-9-]*'
    AND substr(local_slug, 1, 1) GLOB '[a-z0-9]'
    AND substr(local_slug, -1, 1) GLOB '[a-z0-9]'
    AND instr(local_slug, '--') = 0),
  owner_employee_id TEXT,
  work_type TEXT CHECK (work_type IN ('build', 'run')),
  title TEXT NOT NULL,
  status TEXT NOT NULL CHECK (status IN ('planned', 'in_progress', 'live', 'retired')),
  body_markdown TEXT NOT NULL DEFAULT '',
  created_at TEXT,
  created_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (created_by_kind IN ('employee', 'system', 'unknown')),
  created_by_id TEXT,
  updated_at TEXT,
  updated_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (updated_by_kind IN ('employee', 'system', 'unknown')),
  updated_by_id TEXT,
  delivered_at TEXT,
  retired_reason TEXT,
  replaced_by_feature_id TEXT,
  CHECK (replaced_by_feature_id IS NULL OR replaced_by_feature_id<>id),
  FOREIGN KEY (organization_id,replaced_by_feature_id,project_id)
    REFERENCES features(organization_id,id,project_id) DEFERRABLE INITIALLY DEFERRED,
  PRIMARY KEY (organization_id, id),
  CHECK (status NOT IN ('in_progress', 'live') OR owner_employee_id IS NOT NULL),
  FOREIGN KEY (organization_id, owner_employee_id) REFERENCES employees(organization_id, id)
    DEFERRABLE INITIALLY DEFERRED,
UNIQUE (organization_id, project_id, number),
  UNIQUE (organization_id, project_id, local_slug),
  UNIQUE (organization_id, id, project_id),
  FOREIGN KEY (organization_id, project_id) REFERENCES projects(organization_id, id)
    DEFERRABLE INITIALLY DEFERRED,
  CHECK ((created_by_kind = 'employee' AND created_by_id IS NOT NULL) OR (created_by_kind <> 'employee' AND created_by_id IS NULL)),
  CHECK ((updated_by_kind = 'employee' AND updated_by_id IS NOT NULL) OR (updated_by_kind <> 'employee' AND updated_by_id IS NULL)),
  FOREIGN KEY (organization_id, created_by_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, updated_by_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE tasks (
  organization_id TEXT NOT NULL REFERENCES organizations(id),
  id TEXT NOT NULL,
  office_code TEXT NOT NULL,
  number INTEGER NOT NULL CHECK (number > 0),
  key TEXT GENERATED ALWAYS AS ('T-' || office_code || number) VIRTUAL,
  schema_version INTEGER NOT NULL CHECK (schema_version = 1),
  revision INTEGER NOT NULL CHECK (revision >= 1),
  team_id TEXT NOT NULL,
  assigned_team_id TEXT,
  project_id TEXT,
  type TEXT NOT NULL DEFAULT 'task' CHECK (length(type) > 0),
  work_type TEXT CHECK (work_type IN ('build', 'run')),
  title TEXT NOT NULL,
  status TEXT NOT NULL CHECK (status IN ('todo', 'in_progress', 'blocked', 'cancelled', 'done')),
  assignee_id TEXT,
  body_markdown TEXT NOT NULL DEFAULT '',
  feature_id TEXT,
  milestone_id TEXT,
  priority TEXT NOT NULL DEFAULT 'normal' CHECK (priority IN ('urgent', 'high', 'normal', 'low')),
  effort INTEGER CHECK (effort >= 0),
  severity TEXT,
  resolution TEXT,
  blocked_reason TEXT CHECK (blocked_reason IS NULL OR (
    length(trim(blocked_reason, char(9, 10, 13, 32))) > 0 AND length(blocked_reason) <= 1000)),
  blocked_since TEXT,
  waiting_on_owner INTEGER NOT NULL DEFAULT 0 CHECK (waiting_on_owner IN (0, 1)),
  rank_order INTEGER CHECK (rank_order >= 0),
  -- TASK-88: the attributed closing summary, set on close or by `tasks.final_summary` only.
  final_summary TEXT CHECK (final_summary IS NULL OR (
    length(trim(final_summary)) > 0 AND length(final_summary) <= 8000)),
  final_summary_at TEXT,
  final_summary_by_kind TEXT CHECK (final_summary_by_kind IS NULL OR final_summary_by_kind = 'employee'),
  final_summary_by_id TEXT,
  created_at TEXT,
  created_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (created_by_kind IN ('employee', 'system', 'unknown')),
  created_by_id TEXT,
  updated_at TEXT,
  updated_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (updated_by_kind IN ('employee', 'system', 'unknown')),
  updated_by_id TEXT,
  PRIMARY KEY (organization_id, id),
  CHECK (project_id IS NOT NULL OR (feature_id IS NULL AND milestone_id IS NULL)),
  CHECK (blocked_reason IS NULL OR status = 'blocked'),
  CHECK (blocked_since IS NULL OR status = 'blocked'),
  CHECK (waiting_on_owner = 0 OR status = 'blocked'),
  CHECK ((final_summary IS NULL AND final_summary_at IS NULL AND final_summary_by_kind IS NULL
          AND final_summary_by_id IS NULL)
      OR (final_summary IS NOT NULL AND final_summary_at IS NOT NULL
          AND final_summary_by_kind IS NOT NULL AND final_summary_by_id IS NOT NULL)),
  FOREIGN KEY (organization_id, final_summary_by_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  UNIQUE (organization_id, office_code, number),
  FOREIGN KEY (organization_id, office_code) REFERENCES office_codes(organization_id, code) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, team_id) REFERENCES teams(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, assigned_team_id) REFERENCES teams(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, project_id, team_id) REFERENCES projects(organization_id, id, owner_team_id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, assignee_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, feature_id, project_id) REFERENCES features(organization_id, id, project_id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, milestone_id, project_id) REFERENCES milestones(organization_id, id, project_id) DEFERRABLE INITIALLY DEFERRED,
  CHECK ((created_by_kind = 'employee' AND created_by_id IS NOT NULL) OR (created_by_kind <> 'employee' AND created_by_id IS NULL)),
  CHECK ((updated_by_kind = 'employee' AND updated_by_id IS NOT NULL) OR (updated_by_kind <> 'employee' AND updated_by_id IS NULL)),
  FOREIGN KEY (organization_id, created_by_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, updated_by_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE task_repositories (
  organization_id TEXT NOT NULL,
  task_id TEXT NOT NULL,
  repository_id TEXT NOT NULL,
  branch TEXT,
  integrated_commit TEXT,
  PRIMARY KEY (organization_id, task_id, repository_id),
  FOREIGN KEY (organization_id, task_id) REFERENCES tasks(organization_id, id)
    DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, repository_id) REFERENCES repositories(organization_id, id)
    DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE task_labels (
  organization_id TEXT NOT NULL,
  task_id TEXT NOT NULL,
  label TEXT NOT NULL CHECK (
    length(label) BETWEEN 1 AND 64
    AND label NOT GLOB '*[^a-z0-9._:/-]*'
    AND substr(label, 1, 1) GLOB '[a-z0-9]'
    AND substr(label, -1, 1) GLOB '[a-z0-9]'
  ),
  PRIMARY KEY (organization_id, task_id, label),
  FOREIGN KEY (organization_id, task_id) REFERENCES tasks(organization_id, id)
    DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE task_files (
  organization_id TEXT NOT NULL,
  task_id TEXT NOT NULL,
  role TEXT NOT NULL CHECK (role IN ('reference', 'modified')),
  path TEXT NOT NULL CHECK (
    length(path) BETWEEN 1 AND 1024
    AND substr(path, 1, 1) <> '/'
    AND instr(path, '..') = 0
    AND instr(path, char(0)) = 0
  ),
  PRIMARY KEY (organization_id, task_id, role, path),
  FOREIGN KEY (organization_id, task_id) REFERENCES tasks(organization_id, id)
    DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE record_refs (
  organization_id TEXT NOT NULL REFERENCES organizations(id),
  kind TEXT NOT NULL CHECK (kind IN (
    'organization', 'office', 'team', 'project', 'feature', 'release',
    'milestone', 'deployment', 'task', 'document', 'development_process',
    'media', 'employee', 'repository', 'role'
  )),
  id TEXT NOT NULL,
  is_deleted INTEGER NOT NULL CHECK (is_deleted IN (0, 1)),
  PRIMARY KEY (organization_id, kind, id)
) STRICT;

CREATE TABLE checklist_steps (
  organization_id TEXT NOT NULL,
  target_kind TEXT NOT NULL CHECK (target_kind = 'task'),
  target_id TEXT NOT NULL,
  id TEXT NOT NULL,
  -- TASK-88: acceptance criteria, definition of done, or work steps; `position` is 0-based
  -- and contiguous within its section.
  section TEXT NOT NULL DEFAULT 'work' CHECK (section IN ('acceptance', 'dod', 'work')),
  position INTEGER NOT NULL CHECK (position >= 0),
  text TEXT NOT NULL,
  required INTEGER NOT NULL CHECK (required IN (0, 1)),
  done INTEGER NOT NULL CHECK (done IN (0, 1)),
  linked_task_id TEXT,
  checked_by_employee_id TEXT,
  checked_at TEXT,
  revision INTEGER NOT NULL DEFAULT 1 CHECK (revision>=1),
  CHECK (done = 1 OR (checked_by_employee_id IS NULL AND checked_at IS NULL)),
  FOREIGN KEY (organization_id,target_kind,linked_task_id) REFERENCES record_refs(organization_id,kind,id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id,checked_by_employee_id) REFERENCES employees(organization_id,id) DEFERRABLE INITIALLY DEFERRED,
  PRIMARY KEY (organization_id, target_kind, target_id, id),
  UNIQUE (organization_id, target_kind, target_id, section, position),
  FOREIGN KEY (organization_id, target_kind, target_id) REFERENCES record_refs(organization_id, kind, id)
    DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE comments (
  organization_id TEXT NOT NULL,
  target_kind TEXT NOT NULL CHECK (target_kind = 'task'),
  target_id TEXT NOT NULL,
  id TEXT NOT NULL,
  position INTEGER NOT NULL CHECK (position >= 0),
  author_id TEXT NOT NULL,
  created_at TEXT NOT NULL,
  body_markdown TEXT NOT NULL,
  PRIMARY KEY (organization_id, target_kind, target_id, id),
  UNIQUE (organization_id, target_kind, target_id, position),
  FOREIGN KEY (organization_id, target_kind, target_id) REFERENCES record_refs(organization_id, kind, id)
    DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, author_id) REFERENCES employees(organization_id, id)
    DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE links (
  organization_id TEXT NOT NULL,
  source_kind TEXT NOT NULL CHECK (source_kind IN ('project', 'feature', 'task', 'document')),
  source_id TEXT NOT NULL,
  id TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('depends_on', 'relates_to', 'fixes')),
  target_kind TEXT NOT NULL CHECK (target_kind IN (
    'project', 'feature', 'release', 'milestone', 'deployment',
    'task', 'document', 'development_process', 'media'
  )),
  target_id TEXT NOT NULL,
  PRIMARY KEY (organization_id, source_kind, source_id, id),
  UNIQUE (organization_id, source_kind, source_id, kind, target_kind, target_id),
  CHECK (source_kind <> target_kind OR source_id <> target_id),
  CHECK (kind NOT IN ('depends_on','fixes') OR (source_kind = 'task' AND target_kind = 'task')),
  FOREIGN KEY (organization_id, source_kind, source_id) REFERENCES record_refs(organization_id, kind, id)
    DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, target_kind, target_id) REFERENCES record_refs(organization_id, kind, id)
    DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE tombstones (
  organization_id TEXT NOT NULL REFERENCES organizations(id),
  kind TEXT NOT NULL CHECK (kind IN (
    'project', 'feature', 'release', 'milestone', 'deployment',
    'task', 'document', 'development_process', 'media'
  )),
  id TEXT NOT NULL,
  key TEXT,
  schema_version INTEGER NOT NULL CHECK (schema_version = 1),
  revision INTEGER NOT NULL CHECK (revision >= 1),
  team_id TEXT,
  project_id TEXT,
  office_code TEXT CHECK (office_code IS NULL OR (length(office_code) BETWEEN 1 AND 8 AND office_code NOT GLOB '*[^A-Z]*')),
  number INTEGER CHECK (number > 0),
  type TEXT,
  feature_id TEXT,
  milestone_id TEXT,
  terminal_state TEXT NOT NULL,
  resolution TEXT,
  archived_commit TEXT,
  record_metadata_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(record_metadata_json) AND json_type(record_metadata_json) = 'object'),
  PRIMARY KEY (organization_id, kind, id)
) STRICT;

CREATE TABLE employees (
  organization_id TEXT NOT NULL REFERENCES organizations(id),
  id TEXT NOT NULL,
  handle TEXT NOT NULL CHECK (
    length(handle) BETWEEN 1 AND 64
    AND handle NOT GLOB '*[^a-z0-9._-]*'
    AND substr(handle, 1, 1) GLOB '[a-z0-9]'
    AND substr(handle, -1, 1) <> '.'
    AND instr(handle, '..') = 0
    AND handle <> 'here'),
  schema_version INTEGER NOT NULL CHECK (schema_version = 1),
  revision INTEGER NOT NULL CHECK (revision >= 1),
kind TEXT NOT NULL CHECK (kind IN ('agent', 'person')),
  name TEXT NOT NULL,
  home_team_id TEXT NOT NULL,
  role_id TEXT,
  reports_to_employee_id TEXT,
  body_markdown TEXT NOT NULL DEFAULT '',
  status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'paused', 'inactive')),
  created_at TEXT,
  created_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (created_by_kind IN ('employee', 'system', 'unknown')),
  created_by_id TEXT,
  updated_at TEXT,
  updated_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (updated_by_kind IN ('employee', 'system', 'unknown')),
  updated_by_id TEXT,
  contact TEXT,
  title TEXT,
  focus TEXT,
  role_text TEXT,
  title_in_team TEXT,
  offboarded_at TEXT,
  may_hire INTEGER NOT NULL DEFAULT 0 CHECK (may_hire IN (0, 1)),
  builtin_key TEXT CHECK (builtin_key IS NULL OR (builtin_key IN ('hr', 'chief_of_staff') AND kind = 'agent' AND (builtin_key <> 'hr' OR may_hire = 0))),
  CHECK (kind = 'agent' OR status <> 'paused'),
  CHECK (offboarded_at IS NULL OR status = 'inactive'),
  PRIMARY KEY (organization_id, id),
UNIQUE (organization_id, handle),
  UNIQUE (organization_id, id, home_team_id),
  CHECK (reports_to_employee_id IS NULL OR reports_to_employee_id <> id),
  FOREIGN KEY (organization_id, home_team_id) REFERENCES teams(organization_id, id)
    DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, role_id) REFERENCES roles(organization_id, id)
    DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, reports_to_employee_id) REFERENCES employees(organization_id, id)
    DEFERRABLE INITIALLY DEFERRED,
  CHECK ((created_by_kind = 'employee' AND created_by_id IS NOT NULL) OR (created_by_kind <> 'employee' AND created_by_id IS NULL)),
  CHECK ((updated_by_kind = 'employee' AND updated_by_id IS NOT NULL) OR (updated_by_kind <> 'employee' AND updated_by_id IS NULL)),
  FOREIGN KEY (organization_id, created_by_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, updated_by_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE agent_placements (
  organization_id TEXT NOT NULL,
  employee_id TEXT NOT NULL,
  office_id TEXT NOT NULL,
  placement_generation INTEGER NOT NULL DEFAULT 1 CHECK (placement_generation>=1),
  PRIMARY KEY (organization_id, employee_id),
  FOREIGN KEY (organization_id, employee_id) REFERENCES employees(organization_id, id),
  FOREIGN KEY (organization_id, office_id) REFERENCES offices(organization_id, id)
) STRICT;

CREATE TABLE task_workspaces (
  organization_id TEXT NOT NULL,
  office_id TEXT NOT NULL,
  employee_id TEXT NOT NULL,
  task_id TEXT NOT NULL,
  repository_id TEXT NOT NULL,
  worktree_path TEXT NOT NULL,
  PRIMARY KEY (organization_id, task_id, repository_id, employee_id),
  FOREIGN KEY (organization_id, employee_id) REFERENCES employees(organization_id, id),
  FOREIGN KEY (organization_id, office_id) REFERENCES offices(organization_id, id),
  FOREIGN KEY (organization_id, task_id, repository_id) REFERENCES task_repositories(organization_id, task_id, repository_id)
) STRICT;

CREATE TABLE hire_requests (
  organization_id TEXT NOT NULL REFERENCES organizations(id),
  id TEXT NOT NULL,
  schema_version INTEGER NOT NULL CHECK (schema_version = 1),
  revision INTEGER NOT NULL CHECK (revision >= 1),
  state TEXT NOT NULL CHECK (state IN ('drafting', 'hiring', 'hired', 'withdrawn', 'failed')),
  requested_by_employee_id TEXT NOT NULL,
  home_team_id TEXT NOT NULL,
  role_id TEXT,
  proposal_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(proposal_json) AND json_type(proposal_json) = 'object'),
  reason TEXT NOT NULL DEFAULT '',
  confirmed_at TEXT,
  closed_reason TEXT,
  employee_id TEXT,
  failed_step TEXT,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  PRIMARY KEY (organization_id, id),
  UNIQUE (organization_id, employee_id),
  CHECK ((state IN ('hiring', 'hired', 'failed')) = (confirmed_at IS NOT NULL)),
  CHECK ((state = 'hired') = (employee_id IS NOT NULL)),
  CHECK (state IN ('hiring', 'failed') OR failed_step IS NULL),
  CHECK (state NOT IN ('withdrawn', 'failed') OR (closed_reason IS NOT NULL AND length(closed_reason) > 0)),
  FOREIGN KEY (organization_id, requested_by_employee_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, home_team_id) REFERENCES teams(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, role_id) REFERENCES roles(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, employee_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE team_limit_requests (
  organization_id TEXT NOT NULL REFERENCES organizations(id),
  id TEXT NOT NULL,
  schema_version INTEGER NOT NULL CHECK (schema_version = 1),
  revision INTEGER NOT NULL CHECK (revision >= 1),
  state TEXT NOT NULL CHECK (state IN ('pending', 'approved', 'denied')),
  team_id TEXT NOT NULL,
  requested_by_employee_id TEXT NOT NULL,
  approver_employee_id TEXT NOT NULL,
  current_max_members INTEGER NOT NULL CHECK (current_max_members BETWEEN 1 AND 100),
  requested_max_members INTEGER NOT NULL CHECK (requested_max_members BETWEEN 1 AND 100),
  reason TEXT NOT NULL CHECK (length(reason) > 0),
  decision_reason TEXT,
  decided_by_employee_id TEXT,
  decided_at TEXT,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  PRIMARY KEY (organization_id, id),
  CHECK (requested_max_members > current_max_members),
  CHECK ((state = 'pending') = (decided_by_employee_id IS NULL)),
  CHECK ((state = 'pending') = (decided_at IS NULL)),
  CHECK (state <> 'pending' OR decision_reason IS NULL),
  FOREIGN KEY (organization_id, team_id) REFERENCES teams(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, requested_by_employee_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, approver_employee_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, decided_by_employee_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE watchers (
  organization_id TEXT NOT NULL,
  target_kind TEXT NOT NULL CHECK (target_kind = 'task'),
  target_id TEXT NOT NULL,
  id TEXT NOT NULL,
  watcher_kind TEXT NOT NULL CHECK (watcher_kind IN ('employee', 'owner')),
  watcher_id TEXT,
  PRIMARY KEY (organization_id, target_kind, target_id, id),
  CHECK ((watcher_kind = 'employee' AND watcher_id IS NOT NULL) OR (watcher_kind = 'owner' AND watcher_id IS NULL)),
  FOREIGN KEY (organization_id, target_kind, target_id) REFERENCES record_refs(organization_id, kind, id)
    DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, watcher_id) REFERENCES employees(organization_id, id)
    DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE owner_questions (
  organization_id TEXT NOT NULL,
  target_kind TEXT NOT NULL CHECK (target_kind = 'task'),
  target_id TEXT NOT NULL,
  id TEXT NOT NULL,
  question_comment_id TEXT NOT NULL,
  asked_by_id TEXT NOT NULL,
  state TEXT NOT NULL CHECK (state IN ('open', 'answered', 'cancelled')),
  answer_comment_id TEXT,
  created_at TEXT NOT NULL,
  answered_at TEXT,
  PRIMARY KEY (organization_id, target_kind, target_id, id),
  CHECK ((state = 'answered' AND answer_comment_id IS NOT NULL AND answered_at IS NOT NULL) OR
    (state <> 'answered' AND answer_comment_id IS NULL AND answered_at IS NULL)),
  CHECK (answered_at IS NULL OR answered_at >= created_at),
  FOREIGN KEY (organization_id, target_kind, target_id, question_comment_id) REFERENCES comments(organization_id, target_kind, target_id, id)
    DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, target_kind, target_id, answer_comment_id) REFERENCES comments(organization_id, target_kind, target_id, id)
    DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, asked_by_id) REFERENCES employees(organization_id, id)
    DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE waiting_spans (
  organization_id TEXT NOT NULL,
  target_kind TEXT NOT NULL CHECK (target_kind = 'task'),
  target_id TEXT NOT NULL,
  id TEXT NOT NULL,
  reason TEXT NOT NULL,
  waiting_on_kind TEXT NOT NULL CHECK (waiting_on_kind IN ('owner', 'employee')),
  waiting_on_id TEXT,
  question_id TEXT,
  started_at TEXT NOT NULL,
  ended_at TEXT,
  PRIMARY KEY (organization_id, target_kind, target_id, id),
  CHECK ((waiting_on_kind = 'employee' AND waiting_on_id IS NOT NULL) OR (waiting_on_kind = 'owner' AND waiting_on_id IS NULL)),
  CHECK (ended_at IS NULL OR ended_at >= started_at),
  FOREIGN KEY (organization_id, target_kind, target_id) REFERENCES record_refs(organization_id, kind, id)
    DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, waiting_on_id) REFERENCES employees(organization_id, id)
    DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, target_kind, target_id, question_id) REFERENCES owner_questions(organization_id, target_kind, target_id, id)
    DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE reference_counters (
  organization_id TEXT NOT NULL REFERENCES organizations(id),
  scope_kind TEXT NOT NULL,
  scope_id TEXT NOT NULL,
  entity_kind TEXT NOT NULL,
  last_number INTEGER NOT NULL CHECK (last_number >= 0),
  PRIMARY KEY (organization_id, scope_kind, scope_id, entity_kind),
  CHECK ((scope_kind = 'organization' AND scope_id = organization_id AND entity_kind IN ('team', 'project'))
    OR (scope_kind = 'project' AND entity_kind IN ('feature', 'release'))
    OR (scope_kind = 'release' AND entity_kind = 'milestone')),
  FOREIGN KEY (organization_id, scope_kind, scope_id) REFERENCES record_refs(organization_id, kind, id)
    DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE reference_allocations (
  organization_id TEXT NOT NULL,
  scope_kind TEXT NOT NULL,
  scope_id TEXT NOT NULL,
  entity_kind TEXT NOT NULL,
  number INTEGER NOT NULL CHECK (number > 0),
  entity_id TEXT NOT NULL,
  allocated_at TEXT NOT NULL,
  PRIMARY KEY (organization_id, scope_kind, scope_id, entity_kind, number),
  UNIQUE (organization_id, scope_kind, scope_id, entity_kind, entity_id),
  FOREIGN KEY (organization_id, scope_kind, scope_id, entity_kind)
    REFERENCES reference_counters(organization_id, scope_kind, scope_id, entity_kind)
    DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, entity_kind, entity_id) REFERENCES record_refs(organization_id, kind, id)
    DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE office_codes (
  organization_id TEXT NOT NULL REFERENCES organizations(id),
  code TEXT NOT NULL CHECK (code GLOB '[A-HJ-NP-Z]' OR code GLOB '[A-HJ-NP-Z][A-HJ-NP-Z]'),
  office_id TEXT NOT NULL,
  issued_at TEXT NOT NULL,
  retired_at TEXT,
  PRIMARY KEY (organization_id, code),
  FOREIGN KEY (organization_id, office_id) REFERENCES offices(organization_id, id) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE UNIQUE INDEX office_current_code ON office_codes(organization_id, office_id) WHERE retired_at IS NULL;

CREATE TABLE office_task_counters (
  organization_id TEXT NOT NULL,
  office_code TEXT NOT NULL,
  last_number INTEGER NOT NULL CHECK (last_number >= 0),
  reserved_through INTEGER NOT NULL,
  PRIMARY KEY (organization_id, office_code),
  CHECK (reserved_through >= last_number),
  FOREIGN KEY (organization_id, office_code) REFERENCES office_codes(organization_id, code) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE deployments (
  organization_id TEXT NOT NULL REFERENCES organizations(id),
  id TEXT NOT NULL,
  schema_version INTEGER NOT NULL CHECK (schema_version = 1),
  revision INTEGER NOT NULL CHECK (revision >= 1),
  project_id TEXT NOT NULL,
  release_id TEXT NOT NULL,
  environment TEXT NOT NULL CHECK (length(environment) > 0),
  target TEXT NOT NULL DEFAULT 'primary' CHECK (length(target) > 0),
  operation TEXT NOT NULL DEFAULT 'deploy' CHECK (operation IN ('deploy', 'rollback')),
  rollback_of_id TEXT,
  baseline_deployment_id TEXT,
  status TEXT NOT NULL CHECK (status IN ('queued', 'running', 'succeeded', 'failed', 'cancelled')),
  started_at TEXT,
  finished_at TEXT,
  external_url TEXT,
  body_markdown TEXT NOT NULL DEFAULT '',
  created_at TEXT,
  created_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (created_by_kind IN ('employee', 'system', 'unknown')),
  created_by_id TEXT,
  updated_at TEXT,
  updated_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (updated_by_kind IN ('employee', 'system', 'unknown')),
  updated_by_id TEXT,
  PRIMARY KEY (organization_id, id),
  UNIQUE (organization_id, id, project_id),
  UNIQUE (organization_id, id, project_id, environment, target),
  CHECK (rollback_of_id IS NULL OR rollback_of_id <> id),
  CHECK (baseline_deployment_id IS NULL OR baseline_deployment_id <> id),
  FOREIGN KEY (organization_id, baseline_deployment_id, project_id, environment, target)
    REFERENCES deployments(organization_id, id, project_id, environment, target)
    DEFERRABLE INITIALLY DEFERRED,
  CHECK ((operation = 'deploy' AND rollback_of_id IS NULL) OR (operation = 'rollback' AND rollback_of_id IS NOT NULL)),
  CHECK ((status = 'queued' AND started_at IS NULL AND finished_at IS NULL)
    OR (status = 'running' AND started_at IS NOT NULL AND finished_at IS NULL)
    OR (status IN ('succeeded', 'failed') AND started_at IS NOT NULL AND finished_at IS NOT NULL)
    OR (status = 'cancelled' AND finished_at IS NOT NULL)),
  CHECK (finished_at IS NULL OR started_at IS NULL OR finished_at >= started_at),
  FOREIGN KEY (organization_id, release_id, project_id) REFERENCES releases(organization_id, id, project_id)
    DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, rollback_of_id, project_id, environment, target)
    REFERENCES deployments(organization_id, id, project_id, environment, target)
    DEFERRABLE INITIALLY DEFERRED,
  CHECK ((created_by_kind = 'employee' AND created_by_id IS NOT NULL) OR (created_by_kind <> 'employee' AND created_by_id IS NULL)),
  CHECK ((updated_by_kind = 'employee' AND updated_by_id IS NOT NULL) OR (updated_by_kind <> 'employee' AND updated_by_id IS NULL)),
  FOREIGN KEY (organization_id, created_by_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, updated_by_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE deployment_repository_commits (
  organization_id TEXT NOT NULL,
  deployment_id TEXT NOT NULL,
  project_id TEXT NOT NULL,
  repository_id TEXT NOT NULL,
  commit_sha TEXT NOT NULL CHECK (length(commit_sha) > 0),
  PRIMARY KEY (organization_id, deployment_id, repository_id),
  FOREIGN KEY (organization_id, deployment_id, project_id) REFERENCES deployments(organization_id, id, project_id)
    DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, repository_id) REFERENCES repositories(organization_id, id)
    DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE release_features (
  organization_id TEXT NOT NULL,
  release_id TEXT NOT NULL,
  project_id TEXT NOT NULL,
  feature_id TEXT NOT NULL,
  PRIMARY KEY (organization_id, release_id, feature_id),
  FOREIGN KEY (organization_id, release_id, project_id) REFERENCES releases(organization_id, id, project_id)
    DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, feature_id, project_id) REFERENCES features(organization_id, id, project_id)
    DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE release_tasks (
  organization_id TEXT NOT NULL,
  release_id TEXT NOT NULL,
  project_id TEXT NOT NULL,
  task_id TEXT NOT NULL,
  task_kind TEXT NOT NULL DEFAULT 'task' CHECK (task_kind = 'task'),
  PRIMARY KEY (organization_id, release_id, task_id),
  FOREIGN KEY (organization_id, release_id, project_id) REFERENCES releases(organization_id, id, project_id)
    DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, project_id) REFERENCES projects(organization_id, id)
    DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, task_kind, task_id) REFERENCES record_refs(organization_id, kind, id)
    DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE feature_flags (
  organization_id TEXT NOT NULL REFERENCES organizations(id),
  id TEXT NOT NULL,
  schema_version INTEGER NOT NULL CHECK (schema_version = 1),
  revision INTEGER NOT NULL CHECK (revision >= 1),
  project_id TEXT NOT NULL,
  feature_id TEXT,
  key TEXT NOT NULL CHECK (
    length(key) > 0 AND key NOT GLOB '*[^a-z0-9-]*'
    AND substr(key, 1, 1) GLOB '[a-z0-9]'
    AND substr(key, -1, 1) GLOB '[a-z0-9]'
    AND instr(key, '--') = 0),
  owner_employee_id TEXT,
  status TEXT NOT NULL DEFAULT 'draft' CHECK (status IN ('draft', 'active', 'retired')),
  value_type TEXT NOT NULL CHECK (value_type IN ('boolean', 'string', 'number', 'json')),
  default_value_json TEXT NOT NULL CHECK (json_valid(default_value_json)),
  body_markdown TEXT NOT NULL DEFAULT '',
  created_at TEXT,
  created_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (created_by_kind IN ('employee', 'system', 'unknown')),
  created_by_id TEXT,
  updated_at TEXT,
  updated_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (updated_by_kind IN ('employee', 'system', 'unknown')),
  updated_by_id TEXT,
  PRIMARY KEY (organization_id, id),
  UNIQUE (organization_id, project_id, key),
  UNIQUE (organization_id, id, project_id),
  CHECK (status <> 'active' OR owner_employee_id IS NOT NULL),
  CHECK ((value_type = 'boolean' AND json_type(default_value_json) IN ('true', 'false'))
    OR (value_type = 'string' AND json_type(default_value_json) = 'text')
    OR (value_type = 'number' AND json_type(default_value_json) IN ('integer', 'real'))
    OR value_type = 'json'),
  FOREIGN KEY (organization_id, project_id) REFERENCES projects(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, feature_id, project_id) REFERENCES features(organization_id, id, project_id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, owner_employee_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  CHECK ((created_by_kind = 'employee' AND created_by_id IS NOT NULL) OR (created_by_kind <> 'employee' AND created_by_id IS NULL)),
  CHECK ((updated_by_kind = 'employee' AND updated_by_id IS NOT NULL) OR (updated_by_kind <> 'employee' AND updated_by_id IS NULL)),
  FOREIGN KEY (organization_id, created_by_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, updated_by_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE release_flag_settings (
  organization_id TEXT NOT NULL,
  release_id TEXT NOT NULL,
  project_id TEXT NOT NULL,
  flag_id TEXT NOT NULL,
  environment TEXT NOT NULL CHECK (length(environment) > 0),
  target TEXT NOT NULL DEFAULT 'primary' CHECK (length(target) > 0),
  value_json TEXT NOT NULL CHECK (json_valid(value_json)),
  rollout_rules_json TEXT CHECK (rollout_rules_json IS NULL OR (json_valid(rollout_rules_json) AND json_type(rollout_rules_json) = 'object')),
  PRIMARY KEY (organization_id, release_id, environment, target, flag_id),
  FOREIGN KEY (organization_id, release_id, project_id) REFERENCES releases(organization_id, id, project_id)
    DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, flag_id, project_id) REFERENCES feature_flags(organization_id, id, project_id)
    DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE deployment_flag_settings (
  organization_id TEXT NOT NULL,
  deployment_id TEXT NOT NULL,
  project_id TEXT NOT NULL,
  flag_id TEXT NOT NULL,
  value_json TEXT NOT NULL CHECK (json_valid(value_json)),
  rollout_rules_json TEXT CHECK (rollout_rules_json IS NULL OR (json_valid(rollout_rules_json) AND json_type(rollout_rules_json) = 'object')),
  applied_at TEXT,
  PRIMARY KEY (organization_id, deployment_id, flag_id),
  FOREIGN KEY (organization_id, deployment_id, project_id) REFERENCES deployments(organization_id, id, project_id)
    DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, flag_id, project_id) REFERENCES feature_flags(organization_id, id, project_id)
    DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE model_prices (
  organization_id TEXT NOT NULL REFERENCES organizations(id),
  id TEXT NOT NULL,
  schema_version INTEGER NOT NULL CHECK (schema_version = 1),
  provider TEXT NOT NULL,
  model TEXT NOT NULL,
  effective_from TEXT NOT NULL,
  currency TEXT NOT NULL DEFAULT 'USD' CHECK (currency = 'USD'),
  input_micro_usd_per_million INTEGER CHECK (input_micro_usd_per_million >= 0),
  output_micro_usd_per_million INTEGER CHECK (output_micro_usd_per_million >= 0),
  cache_read_micro_usd_per_million INTEGER CHECK (cache_read_micro_usd_per_million >= 0),
  cache_write_micro_usd_per_million INTEGER CHECK (cache_write_micro_usd_per_million >= 0),
  created_at TEXT NOT NULL,
  created_by_kind TEXT NOT NULL CHECK (created_by_kind IN ('employee', 'system', 'unknown')),
  created_by_id TEXT,
  PRIMARY KEY (organization_id, id),
  UNIQUE (organization_id, provider, model, effective_from),
  UNIQUE (organization_id, id, provider, model),
  CHECK ((created_by_kind = 'employee' AND created_by_id IS NOT NULL) OR (created_by_kind <> 'employee' AND created_by_id IS NULL)),
  FOREIGN KEY (organization_id, created_by_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE usage_records (
  organization_id TEXT NOT NULL REFERENCES organizations(id),
  id TEXT NOT NULL,
  schema_version INTEGER NOT NULL CHECK (schema_version = 1),
  origin_office_id TEXT NOT NULL,
  producer_id TEXT NOT NULL,
  source_event_id TEXT NOT NULL,
  source_sequence INTEGER NOT NULL CHECK (source_sequence >= 1),
  execution_office_id TEXT,
  run_id TEXT,
  actor_kind TEXT NOT NULL CHECK (actor_kind IN ('agent', 'one_off')),
  employee_id TEXT,
  runtime TEXT NOT NULL,
  provider TEXT,
  model TEXT,
  occurred_at TEXT NOT NULL,
  recorded_at TEXT NOT NULL,
  recorded_by_kind TEXT NOT NULL CHECK (recorded_by_kind IN ('employee', 'system', 'unknown')),
  recorded_by_id TEXT,
  normalization_version INTEGER NOT NULL CHECK (normalization_version >= 1),
  source_metadata_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(source_metadata_json) AND json_type(source_metadata_json) = 'object'),
  payload_sha256 TEXT NOT NULL CHECK (length(payload_sha256) = 64 AND payload_sha256 NOT GLOB '*[^0-9a-f]*'),
  input_tokens INTEGER CHECK (input_tokens >= 0),
  output_tokens INTEGER CHECK (output_tokens >= 0),
  cache_read_tokens INTEGER CHECK (cache_read_tokens >= 0),
  cache_write_tokens INTEGER CHECK (cache_write_tokens >= 0),
  reasoning_tokens INTEGER CHECK (reasoning_tokens >= 0),
  token_status TEXT NOT NULL CHECK (token_status IN ('complete', 'partial', 'unavailable')),
  token_issue TEXT,
  price_id TEXT,
  cost_micro_usd INTEGER CHECK (cost_micro_usd >= 0),
  cost_basis TEXT NOT NULL CHECK (cost_basis IN ('runtime_estimate', 'token_estimate', 'unpriced', 'unknown')),
  cost_status TEXT NOT NULL CHECK (cost_status IN ('complete', 'partial', 'unavailable')),
  cost_issue TEXT,
  scope_kind TEXT NOT NULL CHECK (scope_kind IN ('task', 'project', 'team', 'organization')),
  task_id TEXT,
  task_kind TEXT NOT NULL DEFAULT 'task' CHECK (task_kind = 'task'),
  project_id TEXT,
  team_id TEXT,
  feature_id TEXT,
  milestone_id TEXT,
  release_id TEXT,
  task_type_snapshot TEXT,
  work_type TEXT CHECK (work_type IN ('build', 'run')),
  attribution_basis TEXT NOT NULL CHECK (attribution_basis IN ('work_for', 'current_task', 'explicit_context', 'unattributed', 'manual_correction')),
  supersedes_id TEXT,
  correction_kind TEXT CHECK (correction_kind IN ('usage', 'attribution')),
  correction_reason TEXT,
  PRIMARY KEY (organization_id, id),
  UNIQUE (organization_id, origin_office_id, producer_id, source_event_id),
  UNIQUE (organization_id, origin_office_id, producer_id, source_sequence),
  UNIQUE (organization_id, supersedes_id),
  CHECK ((actor_kind = 'agent' AND employee_id IS NOT NULL) OR (actor_kind = 'one_off' AND employee_id IS NULL)),
  CHECK ((recorded_by_kind = 'employee' AND recorded_by_id IS NOT NULL) OR (recorded_by_kind <> 'employee' AND recorded_by_id IS NULL)),
  CHECK (reasoning_tokens IS NULL OR output_tokens IS NULL OR reasoning_tokens <= output_tokens),
  CHECK (token_status <> 'complete' OR (input_tokens IS NOT NULL AND output_tokens IS NOT NULL AND cache_read_tokens IS NOT NULL AND cache_write_tokens IS NOT NULL)),
  CHECK (token_status <> 'unavailable' OR (input_tokens IS NULL AND output_tokens IS NULL AND cache_read_tokens IS NULL AND cache_write_tokens IS NULL AND reasoning_tokens IS NULL)),
  CHECK (token_status = 'complete' OR (token_issue IS NOT NULL AND length(token_issue) > 0)),
  CHECK ((cost_basis IN ('runtime_estimate', 'token_estimate') AND cost_micro_usd IS NOT NULL AND cost_status IN ('complete', 'partial'))
    OR (cost_basis IN ('unpriced', 'unknown') AND cost_micro_usd IS NULL AND cost_status = 'unavailable')),
  CHECK (cost_status = 'complete' OR (cost_issue IS NOT NULL AND length(cost_issue) > 0)),
  CHECK (cost_basis <> 'token_estimate' OR (price_id IS NOT NULL AND token_status <> 'unavailable')),
  CHECK (price_id IS NULL OR (provider IS NOT NULL AND model IS NOT NULL)),
  CHECK ((scope_kind = 'task' AND task_id IS NOT NULL)
    OR (scope_kind = 'project' AND task_id IS NULL AND project_id IS NOT NULL)
    OR (scope_kind = 'team' AND task_id IS NULL AND project_id IS NULL AND team_id IS NOT NULL)
    OR (scope_kind = 'organization' AND task_id IS NULL AND project_id IS NULL AND team_id IS NULL)),
  CHECK (project_id IS NOT NULL OR (feature_id IS NULL AND milestone_id IS NULL AND release_id IS NULL)),
  CHECK ((supersedes_id IS NULL AND correction_kind IS NULL AND correction_reason IS NULL)
    OR (supersedes_id IS NOT NULL AND supersedes_id <> id AND correction_kind IS NOT NULL AND correction_reason IS NOT NULL AND length(correction_reason) > 0)),
  FOREIGN KEY (organization_id, origin_office_id) REFERENCES offices(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, execution_office_id) REFERENCES offices(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, employee_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, recorded_by_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, price_id, provider, model) REFERENCES model_prices(organization_id, id, provider, model) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, task_kind, task_id) REFERENCES record_refs(organization_id, kind, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, project_id) REFERENCES projects(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, team_id) REFERENCES teams(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, feature_id) REFERENCES features(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, milestone_id) REFERENCES milestones(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, release_id) REFERENCES releases(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, supersedes_id) REFERENCES usage_records(organization_id, id)
) STRICT;

CREATE TABLE usage_stream_checkpoints (
  organization_id TEXT NOT NULL REFERENCES organizations(id),
  origin_office_id TEXT NOT NULL,
  producer_id TEXT NOT NULL,
  high_water_sequence INTEGER NOT NULL CHECK (high_water_sequence >= 0),
  head_sha256 TEXT,
  state TEXT NOT NULL CHECK (state IN ('open', 'sealed')),
  checkpointed_at TEXT NOT NULL,
  PRIMARY KEY (organization_id, origin_office_id, producer_id),
  CHECK ((high_water_sequence = 0 AND head_sha256 IS NULL)
    OR (high_water_sequence > 0 AND head_sha256 IS NOT NULL AND length(head_sha256) = 64 AND head_sha256 NOT GLOB '*[^0-9a-f]*')),
  FOREIGN KEY (organization_id, origin_office_id) REFERENCES offices(organization_id, id) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE VIEW feature_slugs AS
SELECT f.organization_id, f.id AS feature_id, f.project_id,
       p.slug || '/' || f.local_slug AS slug
FROM features AS f
JOIN projects AS p ON p.organization_id = f.organization_id AND p.id = f.project_id;

CREATE VIEW entity_relationships AS
SELECT organization_id, source_kind, source_id, kind, target_kind, target_id FROM links
UNION ALL
SELECT organization_id, target_kind, target_id, 'blocks', source_kind, source_id
FROM links WHERE kind = 'depends_on'
UNION ALL
SELECT organization_id, 'task', id, 'implements', 'feature', feature_id
FROM tasks WHERE feature_id IS NOT NULL
UNION ALL
SELECT organization_id, 'document', id, 'documents',
       CASE WHEN feature_id IS NOT NULL THEN 'feature' WHEN release_id IS NOT NULL THEN 'release' WHEN deployment_id IS NOT NULL THEN 'deployment' ELSE 'project' END,
       CAST(COALESCE(feature_id, release_id, deployment_id, project_id) AS TEXT)
FROM documents;

CREATE VIEW usage_stream_coverage AS
SELECT k.organization_id, k.origin_office_id, k.producer_id,
       c.high_water_sequence, c.checkpointed_at, c.state,
       CASE WHEN c.producer_id IS NULL THEN 1 ELSE 0 END AS checkpoint_missing,
       SUM(CASE WHEN u.source_sequence <= c.high_water_sequence THEN 1 ELSE 0 END) AS received_events,
       CASE WHEN c.producer_id IS NULL THEN NULL ELSE c.high_water_sequence - SUM(CASE WHEN u.source_sequence <= c.high_water_sequence THEN 1 ELSE 0 END) END AS missing_events,
       CASE WHEN c.high_water_sequence = 0 THEN 1
         ELSE MAX(CASE WHEN u.source_sequence = c.high_water_sequence AND u.payload_sha256 = c.head_sha256 THEN 1 ELSE 0 END) END AS head_matches,
       CASE WHEN c.producer_id IS NOT NULL
         AND c.high_water_sequence = SUM(CASE WHEN u.source_sequence <= c.high_water_sequence THEN 1 ELSE 0 END)
         AND SUM(CASE WHEN u.source_sequence > c.high_water_sequence THEN 1 ELSE 0 END) = 0
         AND (c.high_water_sequence = 0 OR MAX(CASE WHEN u.source_sequence = c.high_water_sequence AND u.payload_sha256 = c.head_sha256 THEN 1 ELSE 0 END) = 1)
         THEN 1 ELSE 0 END AS coverage_complete
FROM (SELECT organization_id, origin_office_id, producer_id FROM usage_records
      UNION SELECT organization_id, origin_office_id, producer_id FROM usage_stream_checkpoints) k
LEFT JOIN usage_stream_checkpoints c
  ON c.organization_id=k.organization_id AND c.origin_office_id=k.origin_office_id AND c.producer_id=k.producer_id
LEFT JOIN usage_records u
  ON u.organization_id=k.organization_id AND u.origin_office_id=k.origin_office_id AND u.producer_id=k.producer_id
GROUP BY k.organization_id, k.origin_office_id, k.producer_id;

CREATE VIEW effective_usage_records AS
SELECT u.* FROM usage_records u
WHERE NOT EXISTS (SELECT 1 FROM usage_records replacement
  WHERE replacement.organization_id = u.organization_id AND replacement.supersedes_id = u.id);

CREATE VIEW usage_task_totals AS
WITH org_incomplete_streams AS (
  SELECT organization_id, COUNT(*) AS ledger_incomplete_streams
  FROM usage_stream_coverage
  WHERE coverage_complete = 0
  GROUP BY organization_id
),
task_totals AS (
  SELECT organization_id, task_id, COUNT(*) AS usage_count,
         SUM(input_tokens) AS input_tokens, SUM(output_tokens) AS output_tokens,
         SUM(cache_read_tokens) AS cache_read_tokens, SUM(cache_write_tokens) AS cache_write_tokens,
         SUM(reasoning_tokens) AS reasoning_tokens,
         SUM(CASE WHEN input_tokens IS NULL AND output_tokens IS NULL AND cache_read_tokens IS NULL AND cache_write_tokens IS NULL THEN NULL
           ELSE COALESCE(input_tokens, 0) + COALESCE(output_tokens, 0) + COALESCE(cache_read_tokens, 0) + COALESCE(cache_write_tokens, 0) END) AS known_tokens,
         SUM(CASE WHEN token_status <> 'complete' THEN 1 ELSE 0 END) AS token_incomplete_records,
         SUM(cost_micro_usd) AS known_cost_micro_usd,
         SUM(CASE WHEN cost_status <> 'complete' THEN 1 ELSE 0 END) AS cost_incomplete_records,
         SUM(CASE WHEN cost_micro_usd IS NULL THEN 1 ELSE 0 END) AS unpriced_records
  FROM effective_usage_records
  WHERE task_id IS NOT NULL
  GROUP BY organization_id, task_id
)
SELECT t.organization_id, t.task_id, t.usage_count,
       t.input_tokens, t.output_tokens,
       t.cache_read_tokens, t.cache_write_tokens,
       t.reasoning_tokens, t.known_tokens,
       t.token_incomplete_records, t.known_cost_micro_usd,
       t.cost_incomplete_records, t.unpriced_records,
       COALESCE(s.ledger_incomplete_streams, 0) AS ledger_incomplete_streams
FROM task_totals t
LEFT JOIN org_incomplete_streams s ON s.organization_id = t.organization_id;

CREATE VIEW usage_agent_totals AS
WITH org_incomplete_streams AS (
  SELECT organization_id, COUNT(*) AS ledger_incomplete_streams
  FROM usage_stream_coverage
  WHERE coverage_complete = 0
  GROUP BY organization_id
),
agent_totals AS (
  SELECT organization_id, employee_id, COUNT(*) AS usage_count,
         SUM(input_tokens) AS input_tokens, SUM(output_tokens) AS output_tokens,
         SUM(cache_read_tokens) AS cache_read_tokens, SUM(cache_write_tokens) AS cache_write_tokens,
         SUM(reasoning_tokens) AS reasoning_tokens,
         SUM(CASE WHEN input_tokens IS NULL AND output_tokens IS NULL AND cache_read_tokens IS NULL AND cache_write_tokens IS NULL THEN NULL
           ELSE COALESCE(input_tokens, 0) + COALESCE(output_tokens, 0) + COALESCE(cache_read_tokens, 0) + COALESCE(cache_write_tokens, 0) END) AS known_tokens,
         SUM(CASE WHEN token_status <> 'complete' THEN 1 ELSE 0 END) AS token_incomplete_records,
         SUM(cost_micro_usd) AS known_cost_micro_usd,
         SUM(CASE WHEN cost_status <> 'complete' THEN 1 ELSE 0 END) AS cost_incomplete_records,
         SUM(CASE WHEN cost_micro_usd IS NULL THEN 1 ELSE 0 END) AS unpriced_records
  FROM effective_usage_records
  WHERE employee_id IS NOT NULL
  GROUP BY organization_id, employee_id
)
SELECT a.organization_id, a.employee_id, a.usage_count,
       a.input_tokens, a.output_tokens,
       a.cache_read_tokens, a.cache_write_tokens,
       a.reasoning_tokens, a.known_tokens,
       a.token_incomplete_records, a.known_cost_micro_usd,
       a.cost_incomplete_records, a.unpriced_records,
       COALESCE(s.ledger_incomplete_streams, 0) AS ledger_incomplete_streams
FROM agent_totals a
LEFT JOIN org_incomplete_streams s ON s.organization_id = a.organization_id;

CREATE VIEW usage_project_totals AS
WITH org_incomplete_streams AS (
  SELECT organization_id, COUNT(*) AS ledger_incomplete_streams
  FROM usage_stream_coverage
  WHERE coverage_complete = 0
  GROUP BY organization_id
),
project_totals AS (
  SELECT organization_id, project_id, COUNT(*) AS usage_count,
         SUM(input_tokens) AS input_tokens, SUM(output_tokens) AS output_tokens,
         SUM(cache_read_tokens) AS cache_read_tokens, SUM(cache_write_tokens) AS cache_write_tokens,
         SUM(reasoning_tokens) AS reasoning_tokens,
         SUM(CASE WHEN input_tokens IS NULL AND output_tokens IS NULL AND cache_read_tokens IS NULL AND cache_write_tokens IS NULL THEN NULL
           ELSE COALESCE(input_tokens, 0) + COALESCE(output_tokens, 0) + COALESCE(cache_read_tokens, 0) + COALESCE(cache_write_tokens, 0) END) AS known_tokens,
         SUM(CASE WHEN token_status <> 'complete' THEN 1 ELSE 0 END) AS token_incomplete_records,
         SUM(cost_micro_usd) AS known_cost_micro_usd,
         SUM(CASE WHEN cost_status <> 'complete' THEN 1 ELSE 0 END) AS cost_incomplete_records,
         SUM(CASE WHEN cost_micro_usd IS NULL THEN 1 ELSE 0 END) AS unpriced_records
  FROM effective_usage_records
  WHERE project_id IS NOT NULL
  GROUP BY organization_id, project_id
)
SELECT p.organization_id, p.project_id, p.usage_count,
       p.input_tokens, p.output_tokens,
       p.cache_read_tokens, p.cache_write_tokens,
       p.reasoning_tokens, p.known_tokens,
       p.token_incomplete_records, p.known_cost_micro_usd,
       p.cost_incomplete_records, p.unpriced_records,
       COALESCE(s.ledger_incomplete_streams, 0) AS ledger_incomplete_streams
FROM project_totals p
LEFT JOIN org_incomplete_streams s ON s.organization_id = p.organization_id;

CREATE TABLE task_events (
  organization_id TEXT NOT NULL REFERENCES organizations(id),
  task_kind TEXT NOT NULL DEFAULT 'task' CHECK (task_kind = 'task'),
  task_id TEXT NOT NULL,
  revision INTEGER NOT NULL CHECK (revision >= 1),
  schema_version INTEGER NOT NULL CHECK (schema_version = 2),
  occurred_at TEXT,
  actor_kind TEXT NOT NULL CHECK (actor_kind IN ('employee', 'system', 'unknown')),
  actor_id TEXT,
  operation_id TEXT,
  change_json TEXT NOT NULL CHECK (
    json_valid(change_json) AND json_type(change_json) = 'object'
    AND json_type(change_json, '$.type') IS 'text'
    AND length(json_extract(change_json, '$.type')) > 0),
  source_metadata_json TEXT NOT NULL DEFAULT '{}' CHECK (
    json_valid(source_metadata_json) AND json_type(source_metadata_json) = 'object'),
  payload_sha256 TEXT NOT NULL CHECK (length(payload_sha256) = 64 AND payload_sha256 NOT GLOB '*[^0-9a-f]*'),
  resource_profile TEXT NOT NULL CHECK (resource_profile = 'selected-task-resources/1'),
  event_bytes BLOB,
  PRIMARY KEY (organization_id, task_id, revision),
  CHECK ((actor_kind = 'employee' AND actor_id IS NOT NULL) OR (actor_kind <> 'employee' AND actor_id IS NULL)),
  CHECK (json_extract(change_json, '$.type') <> 'assignment_changed' OR (
    json_type(change_json, '$.from') IS 'object' AND json_type(change_json, '$.to') IS 'object'
    AND COALESCE(json_type(change_json, '$.from.assigned_team_id') IN ('text', 'null'), 0)
    AND COALESCE(json_type(change_json, '$.from.assignee_id') IN ('text', 'null'), 0)
    AND COALESCE(json_type(change_json, '$.to.assigned_team_id') IN ('text', 'null'), 0)
    AND COALESCE(json_type(change_json, '$.to.assignee_id') IN ('text', 'null'), 0))),
  FOREIGN KEY (organization_id, task_kind, task_id) REFERENCES record_refs(organization_id, kind, id)
    DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, actor_id) REFERENCES employees(organization_id, id)
    DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TRIGGER task_events_no_replace BEFORE INSERT ON task_events
WHEN EXISTS (SELECT 1 FROM task_events e WHERE e.organization_id = NEW.organization_id
  AND e.task_id = NEW.task_id AND e.revision = NEW.revision)
BEGIN SELECT RAISE(ABORT, 'task events are immutable; compare identical retries before insertion'); END;
CREATE TRIGGER task_events_no_update BEFORE UPDATE ON task_events
BEGIN SELECT RAISE(ABORT, 'task events are immutable; append a new event'); END;
CREATE TRIGGER task_events_no_delete BEFORE DELETE ON task_events
BEGIN SELECT RAISE(ABORT, 'task history must be retained'); END;

CREATE INDEX documents_by_release ON documents(organization_id, release_id, kind);
CREATE INDEX documents_by_deployment ON documents(organization_id, deployment_id, kind);
CREATE UNIQUE INDEX one_release_changelog ON documents(organization_id, release_id) WHERE kind = 'changelog' AND release_id IS NOT NULL;
CREATE UNIQUE INDEX one_deployment_changelog ON documents(organization_id, deployment_id) WHERE kind = 'changelog' AND deployment_id IS NOT NULL;
CREATE INDEX release_features_by_feature ON release_features(organization_id, feature_id);
CREATE INDEX release_tasks_by_task ON release_tasks(organization_id, task_id);
CREATE INDEX feature_flags_by_feature ON feature_flags(organization_id, feature_id);
CREATE INDEX features_by_owner ON features(organization_id, owner_employee_id, status);
CREATE INDEX documents_by_owner ON documents(organization_id, owner_employee_id, status);
CREATE INDEX links_by_target ON links(organization_id, target_kind, target_id, kind);
CREATE INDEX deployments_by_release ON deployments(organization_id, release_id, created_at);
CREATE INDEX deployments_by_target ON deployments(organization_id, project_id, environment, target, started_at);
CREATE INDEX tasks_by_team_status ON tasks(organization_id, team_id, status);
CREATE UNIQUE INDEX one_hq_per_org ON offices(organization_id) WHERE role = 'hq';
CREATE UNIQUE INDEX one_hr_lead_per_org ON employees(organization_id) WHERE builtin_key = 'hr';
CREATE UNIQUE INDEX one_chief_of_staff_per_org ON employees(organization_id) WHERE builtin_key = 'chief_of_staff';
CREATE INDEX teams_by_parent ON teams(organization_id, parent_team_id);
CREATE INDEX employees_by_team ON employees(organization_id, home_team_id);
CREATE INDEX projects_by_owner ON projects(organization_id, owner_team_id);
CREATE INDEX tasks_by_project_status ON tasks(organization_id, project_id, status);
CREATE INDEX tasks_by_assignee ON tasks(organization_id, assignee_id, status);
CREATE INDEX tasks_by_assigned_team ON tasks(organization_id, assigned_team_id, status);
CREATE INDEX tasks_by_milestone ON tasks(organization_id, milestone_id);
CREATE INDEX documents_by_scope ON documents(organization_id, project_id, feature_id, kind);
CREATE INDEX milestones_by_release ON milestones(organization_id, release_id);
CREATE INDEX project_repositories_by_repo ON project_repositories(organization_id, repository_id);
CREATE UNIQUE INDEX unique_employee_watcher ON watchers(organization_id, target_kind, target_id, watcher_id) WHERE watcher_kind = 'employee';
CREATE UNIQUE INDEX unique_owner_watcher ON watchers(organization_id, target_kind, target_id) WHERE watcher_kind = 'owner';
CREATE INDEX open_questions ON owner_questions(organization_id, target_kind, target_id) WHERE state = 'open';
CREATE INDEX open_waits ON waiting_spans(organization_id, target_kind, target_id) WHERE ended_at IS NULL;
CREATE TRIGGER organization_repository_must_be_remote_insert BEFORE INSERT ON repositories
WHEN NEW.kind <> 'remote'
BEGIN
  SELECT RAISE(ABORT, 'organization repository must be remote') WHERE EXISTS (
    SELECT 1 FROM organizations WHERE id = NEW.organization_id AND organization_repository_id = NEW.id
  );
END;
CREATE TRIGGER organization_repository_must_be_remote_update BEFORE UPDATE OF kind ON repositories
WHEN NEW.kind <> 'remote'
BEGIN
  SELECT RAISE(ABORT, 'organization repository must be remote') WHERE EXISTS (
    SELECT 1 FROM organizations WHERE id = NEW.organization_id AND organization_repository_id = NEW.id
  );
END;
CREATE TRIGGER organization_remote_reference_insert BEFORE INSERT ON organizations
BEGIN
  SELECT RAISE(ABORT, 'organization repository must be remote') WHERE EXISTS (
    SELECT 1 FROM repositories WHERE organization_id = NEW.id AND id = NEW.organization_repository_id AND kind <> 'remote'
  );
END;
CREATE TRIGGER organization_remote_reference_update BEFORE UPDATE OF organization_repository_id ON organizations
BEGIN
  SELECT RAISE(ABORT, 'organization repository must be remote') WHERE EXISTS (
    SELECT 1 FROM repositories WHERE organization_id = NEW.id AND id = NEW.organization_repository_id AND kind <> 'remote'
  );
END;
CREATE TRIGGER teams_no_cycle_insert BEFORE INSERT ON teams
WHEN NEW.parent_team_id IS NOT NULL
BEGIN
  SELECT RAISE(ABORT, 'team cycle') WHERE EXISTS (
    WITH RECURSIVE ancestors(id) AS (
      SELECT NEW.parent_team_id UNION
      SELECT t.parent_team_id FROM teams t JOIN ancestors a ON t.id = a.id
      WHERE t.organization_id = NEW.organization_id AND t.parent_team_id IS NOT NULL
    ) SELECT 1 FROM ancestors WHERE id = NEW.id
  );
END;
CREATE TRIGGER teams_no_cycle_update BEFORE UPDATE OF parent_team_id ON teams
WHEN NEW.parent_team_id IS NOT NULL
BEGIN
  SELECT RAISE(ABORT, 'team cycle') WHERE EXISTS (
    WITH RECURSIVE ancestors(id) AS (
      SELECT NEW.parent_team_id UNION
      SELECT t.parent_team_id FROM teams t JOIN ancestors a ON t.id = a.id
      WHERE t.organization_id = NEW.organization_id AND t.parent_team_id IS NOT NULL
    ) SELECT 1 FROM ancestors WHERE id = NEW.id
  );
END;
CREATE TRIGGER links_no_dependency_cycle_insert BEFORE INSERT ON links
WHEN NEW.kind = 'depends_on'
BEGIN
  SELECT RAISE(ABORT, 'task dependency cycle') WHERE EXISTS (
    WITH RECURSIVE prerequisites(id) AS (
      SELECT NEW.target_id UNION
      SELECT l.target_id FROM links l JOIN prerequisites p ON l.source_id = p.id
      WHERE l.organization_id = NEW.organization_id AND l.kind = 'depends_on'
        AND l.source_kind = 'task' AND l.target_kind = 'task'
    ) SELECT 1 FROM prerequisites WHERE id = NEW.source_id
  );
END;
CREATE TRIGGER links_no_dependency_cycle_update BEFORE UPDATE ON links
WHEN NEW.kind = 'depends_on'
BEGIN
  SELECT RAISE(ABORT, 'task dependency cycle') WHERE EXISTS (
    WITH RECURSIVE prerequisites(id) AS (
      SELECT NEW.target_id UNION
      SELECT l.target_id FROM links l JOIN prerequisites p ON l.source_id = p.id
      WHERE l.organization_id = NEW.organization_id AND l.kind = 'depends_on'
        AND l.source_kind = 'task' AND l.target_kind = 'task' AND NOT (l.source_kind = OLD.source_kind AND l.source_id = OLD.source_id AND l.id = OLD.id)
    ) SELECT 1 FROM prerequisites WHERE id = NEW.source_id
  );
END;
CREATE TRIGGER release_flag_settings_value_type_insert BEFORE INSERT ON release_flag_settings
BEGIN
  SELECT RAISE(ABORT, 'flag value type mismatch') WHERE EXISTS (
    SELECT 1 FROM feature_flags f WHERE f.organization_id = NEW.organization_id AND f.id = NEW.flag_id
      AND NOT ((f.value_type = 'boolean' AND json_type(NEW.value_json) IN ('true', 'false'))
    OR (f.value_type = 'string' AND json_type(NEW.value_json) = 'text')
    OR (f.value_type = 'number' AND json_type(NEW.value_json) IN ('integer', 'real'))
    OR f.value_type = 'json')
  );
END;
CREATE TRIGGER release_flag_settings_value_type_update BEFORE UPDATE ON release_flag_settings
BEGIN
  SELECT RAISE(ABORT, 'flag value type mismatch') WHERE EXISTS (
    SELECT 1 FROM feature_flags f WHERE f.organization_id = NEW.organization_id AND f.id = NEW.flag_id
      AND NOT ((f.value_type = 'boolean' AND json_type(NEW.value_json) IN ('true', 'false'))
    OR (f.value_type = 'string' AND json_type(NEW.value_json) = 'text')
    OR (f.value_type = 'number' AND json_type(NEW.value_json) IN ('integer', 'real'))
    OR f.value_type = 'json')
  );
END;
CREATE TRIGGER deployment_flag_settings_value_type_insert BEFORE INSERT ON deployment_flag_settings
BEGIN
  SELECT RAISE(ABORT, 'flag value type mismatch') WHERE EXISTS (
    SELECT 1 FROM feature_flags f WHERE f.organization_id = NEW.organization_id AND f.id = NEW.flag_id
      AND NOT ((f.value_type = 'boolean' AND json_type(NEW.value_json) IN ('true', 'false'))
    OR (f.value_type = 'string' AND json_type(NEW.value_json) = 'text')
    OR (f.value_type = 'number' AND json_type(NEW.value_json) IN ('integer', 'real'))
    OR f.value_type = 'json')
  );
END;
CREATE TRIGGER deployment_flag_settings_value_type_update BEFORE UPDATE ON deployment_flag_settings
BEGIN
  SELECT RAISE(ABORT, 'flag value type mismatch') WHERE EXISTS (
    SELECT 1 FROM feature_flags f WHERE f.organization_id = NEW.organization_id AND f.id = NEW.flag_id
      AND NOT ((f.value_type = 'boolean' AND json_type(NEW.value_json) IN ('true', 'false'))
    OR (f.value_type = 'string' AND json_type(NEW.value_json) = 'text')
    OR (f.value_type = 'number' AND json_type(NEW.value_json) IN ('integer', 'real'))
    OR f.value_type = 'json')
  );
END;
CREATE TRIGGER used_flag_identity_immutable BEFORE UPDATE OF organization_id, id, key, value_type, project_id ON feature_flags
WHEN NEW.organization_id <> OLD.organization_id OR NEW.id <> OLD.id OR NEW.key <> OLD.key OR NEW.value_type <> OLD.value_type OR NEW.project_id <> OLD.project_id
BEGIN
  SELECT RAISE(ABORT, 'used flag identity is immutable') WHERE
    EXISTS (SELECT 1 FROM release_flag_settings s WHERE s.organization_id = OLD.organization_id AND s.flag_id = OLD.id)
    OR EXISTS (SELECT 1 FROM deployment_flag_settings s WHERE s.organization_id = OLD.organization_id AND s.flag_id = OLD.id);
END;

CREATE INDEX usage_by_task_time ON usage_records(organization_id, task_id, occurred_at);
CREATE INDEX usage_by_agent_time ON usage_records(organization_id, employee_id, occurred_at);
CREATE INDEX usage_by_project_time ON usage_records(organization_id, project_id, occurred_at);
CREATE TRIGGER usage_records_immutable_update BEFORE UPDATE ON usage_records
BEGIN SELECT RAISE(ABORT, 'usage records are immutable; append a correction'); END;
CREATE TRIGGER usage_records_immutable_delete BEFORE DELETE ON usage_records
BEGIN SELECT RAISE(ABORT, 'usage history must be retained'); END;
CREATE TRIGGER used_model_price_immutable_update BEFORE UPDATE ON model_prices
WHEN EXISTS (SELECT 1 FROM usage_records u WHERE u.organization_id = OLD.organization_id AND u.price_id = OLD.id)
BEGIN SELECT RAISE(ABORT, 'used price versions are immutable'); END;
CREATE TRIGGER usage_actor_must_be_agent BEFORE INSERT ON usage_records
WHEN NEW.actor_kind = 'agent'
BEGIN
  SELECT RAISE(ABORT, 'usage actor must be an agent') WHERE EXISTS (
    SELECT 1 FROM employees e WHERE e.organization_id = NEW.organization_id AND e.id = NEW.employee_id AND e.kind <> 'agent'
  );
END;
CREATE TRIGGER usage_correction_parent_exists BEFORE INSERT ON usage_records
WHEN NEW.supersedes_id IS NOT NULL
BEGIN
  SELECT RAISE(ABORT, 'correction parent must already exist') WHERE NOT EXISTS (
    SELECT 1 FROM usage_records p WHERE p.organization_id = NEW.organization_id AND p.id = NEW.supersedes_id
  );
END;
CREATE TRIGGER attribution_correction_preserves_facts BEFORE INSERT ON usage_records
WHEN NEW.correction_kind = 'attribution'
BEGIN
  SELECT RAISE(ABORT, 'attribution correction cannot change consumption or valuation') WHERE EXISTS (
    SELECT 1 FROM usage_records p WHERE p.organization_id = NEW.organization_id AND p.id = NEW.supersedes_id AND (
      NEW.execution_office_id IS NOT p.execution_office_id OR
      NEW.run_id IS NOT p.run_id OR
      NEW.actor_kind IS NOT p.actor_kind OR
      NEW.employee_id IS NOT p.employee_id OR
      NEW.runtime IS NOT p.runtime OR
      NEW.provider IS NOT p.provider OR
      NEW.model IS NOT p.model OR
      NEW.occurred_at IS NOT p.occurred_at OR
      NEW.normalization_version IS NOT p.normalization_version OR
      NEW.source_metadata_json IS NOT p.source_metadata_json OR
      NEW.input_tokens IS NOT p.input_tokens OR
      NEW.output_tokens IS NOT p.output_tokens OR
      NEW.cache_read_tokens IS NOT p.cache_read_tokens OR
      NEW.cache_write_tokens IS NOT p.cache_write_tokens OR
      NEW.reasoning_tokens IS NOT p.reasoning_tokens OR
      NEW.token_status IS NOT p.token_status OR
      NEW.token_issue IS NOT p.token_issue OR
      NEW.price_id IS NOT p.price_id OR
      NEW.cost_micro_usd IS NOT p.cost_micro_usd OR
      NEW.cost_basis IS NOT p.cost_basis OR
      NEW.cost_status IS NOT p.cost_status OR
      NEW.cost_issue IS NOT p.cost_issue
    )
  );
END;

CREATE TRIGGER usage_checkpoint_monotonic BEFORE UPDATE ON usage_stream_checkpoints
WHEN NEW.organization_id <> OLD.organization_id OR NEW.origin_office_id <> OLD.origin_office_id
  OR NEW.producer_id <> OLD.producer_id OR NEW.high_water_sequence < OLD.high_water_sequence
  OR (NEW.high_water_sequence = OLD.high_water_sequence AND NEW.head_sha256 IS NOT OLD.head_sha256)
  OR (OLD.state = 'sealed' AND (NEW.state <> 'sealed' OR NEW.high_water_sequence <> OLD.high_water_sequence))
BEGIN SELECT RAISE(ABORT, 'usage checkpoint regressed, forked or reopened'); END;

CREATE TRIGGER usage_checkpoint_no_delete BEFORE DELETE ON usage_stream_checkpoints
BEGIN SELECT RAISE(ABORT, 'usage checkpoint identity and coverage must be retained'); END;

CREATE TRIGGER used_model_price_no_delete BEFORE DELETE ON model_prices
WHEN EXISTS (SELECT 1 FROM usage_records u WHERE u.organization_id=OLD.organization_id AND u.price_id=OLD.id)
BEGIN SELECT RAISE(ABORT, 'used price versions must be retained'); END;

CREATE TRIGGER used_flag_no_delete BEFORE DELETE ON feature_flags
WHEN EXISTS (SELECT 1 FROM release_flag_settings s WHERE s.organization_id=OLD.organization_id AND s.flag_id=OLD.id)
  OR EXISTS (SELECT 1 FROM deployment_flag_settings s WHERE s.organization_id=OLD.organization_id AND s.flag_id=OLD.id)
BEGIN SELECT RAISE(ABORT, 'used flag identity must be retained'); END;

-- Validate the parent as well as the setting, so deferred-FK load order is safe.
CREATE TRIGGER inserted_flag_checks_existing_settings AFTER INSERT ON feature_flags
BEGIN
  SELECT RAISE(ABORT, 'flag value type mismatch') WHERE EXISTS (
    SELECT 1 FROM (
      SELECT value_json FROM release_flag_settings WHERE organization_id=NEW.organization_id AND flag_id=NEW.id
      UNION ALL
      SELECT value_json FROM deployment_flag_settings WHERE organization_id=NEW.organization_id AND flag_id=NEW.id
    ) s WHERE NOT (
      (NEW.value_type='boolean' AND json_type(s.value_json) IN ('true','false'))
      OR (NEW.value_type='string' AND json_type(s.value_json)='text')
      OR (NEW.value_type='number' AND json_type(s.value_json) IN ('integer','real'))
      OR NEW.value_type='json')
  );
END;

CREATE TRIGGER employees_no_reporting_cycle_insert AFTER INSERT ON employees
WHEN NEW.reports_to_employee_id IS NOT NULL
BEGIN
  SELECT RAISE(ABORT, 'employee reporting cycle') WHERE EXISTS (
    WITH RECURSIVE managers(id) AS (
      SELECT NEW.reports_to_employee_id UNION
      SELECT e.reports_to_employee_id FROM employees e JOIN managers m ON e.id=m.id
      WHERE e.organization_id=NEW.organization_id AND e.reports_to_employee_id IS NOT NULL
    ) SELECT 1 FROM managers WHERE id=NEW.id
  );
END;
CREATE TRIGGER employees_no_reporting_cycle_update AFTER UPDATE ON employees
WHEN NEW.reports_to_employee_id IS NOT NULL
BEGIN
  SELECT RAISE(ABORT, 'employee reporting cycle') WHERE EXISTS (
    WITH RECURSIVE managers(id) AS (
      SELECT NEW.reports_to_employee_id UNION
      SELECT e.reports_to_employee_id FROM employees e JOIN managers m ON e.id=m.id
      WHERE e.organization_id=NEW.organization_id AND e.reports_to_employee_id IS NOT NULL
    ) SELECT 1 FROM managers WHERE id=NEW.id
  );
END;

CREATE TRIGGER employee_usage_kind_insert AFTER INSERT ON employees
WHEN NEW.kind <> 'agent' AND EXISTS (
  SELECT 1 FROM usage_records u WHERE u.organization_id=NEW.organization_id AND u.employee_id=NEW.id AND u.actor_kind='agent')
BEGIN SELECT RAISE(ABORT, 'historical usage consumer must remain an agent'); END;
CREATE TRIGGER employee_usage_kind_update BEFORE UPDATE OF kind ON employees
WHEN NEW.kind <> 'agent' AND EXISTS (
  SELECT 1 FROM usage_records u WHERE u.organization_id=NEW.organization_id AND u.employee_id=NEW.id AND u.actor_kind='agent')
BEGIN SELECT RAISE(ABORT, 'historical usage consumer must remain an agent'); END;

-- Model profiles, provider connections and agent execution (document 11).
CREATE TABLE provider_connections (
organization_id TEXT NOT NULL REFERENCES organizations(id),
  id TEXT NOT NULL,
  schema_version INTEGER NOT NULL CHECK (schema_version = 1),
  revision INTEGER NOT NULL CHECK (revision >= 1),
key TEXT NOT NULL CHECK (length(key)>0),
  name TEXT NOT NULL,
  provider_type TEXT NOT NULL CHECK (length(provider_type)>0),
  auth_mode TEXT NOT NULL CHECK (auth_mode IN ('subscription_cli','api_key','cloud_iam')),
  subscription_identity TEXT CHECK (subscription_identity IS NULL OR length(trim(subscription_identity))>0),
  runtime_driver TEXT NOT NULL,
  endpoint_url TEXT,
  enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0,1)),
  archived INTEGER NOT NULL DEFAULT 0 CHECK (archived IN (0,1)),
  max_concurrent_turns INTEGER NOT NULL DEFAULT 1 CHECK (max_concurrent_turns>=1),
  created_at TEXT,
  created_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (created_by_kind IN ('employee','system','unknown')),
  created_by_id TEXT,
  updated_at TEXT,
  updated_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (updated_by_kind IN ('employee','system','unknown')),
  updated_by_id TEXT,
  PRIMARY KEY (organization_id,id),
UNIQUE (organization_id,key),
  UNIQUE (organization_id,provider_type,subscription_identity),
  CHECK (auth_mode<>'subscription_cli' OR subscription_identity IS NOT NULL),
  CHECK ((created_by_kind = 'employee' AND created_by_id IS NOT NULL) OR (created_by_kind <> 'employee' AND created_by_id IS NULL)),
  CHECK ((updated_by_kind = 'employee' AND updated_by_id IS NOT NULL) OR (updated_by_kind <> 'employee' AND updated_by_id IS NULL)),
  FOREIGN KEY (organization_id,created_by_id) REFERENCES employees(organization_id,id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id,updated_by_id) REFERENCES employees(organization_id,id) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TRIGGER registered_subscription_cannot_be_replaced
BEFORE INSERT ON provider_connections
WHEN EXISTS (
  SELECT 1 FROM provider_connections p
  WHERE p.organization_id=NEW.organization_id AND p.subscription_identity IS NOT NULL
    AND (p.id=NEW.id OR p.key=NEW.key OR
      (p.provider_type=NEW.provider_type AND p.subscription_identity=NEW.subscription_identity)))
BEGIN SELECT RAISE(ABORT,'registered subscription cannot be replaced; resolve existing connection'); END;

CREATE TRIGGER registered_subscription_cannot_be_displaced
BEFORE UPDATE ON provider_connections
WHEN EXISTS (
  SELECT 1 FROM provider_connections p
  WHERE p.organization_id=NEW.organization_id AND p.subscription_identity IS NOT NULL
    AND NOT (p.organization_id=OLD.organization_id AND p.id=OLD.id)
    AND (p.id=NEW.id OR p.key=NEW.key OR
      (p.provider_type=NEW.provider_type AND p.subscription_identity=NEW.subscription_identity)))
BEGIN SELECT RAISE(ABORT,'registered subscription cannot be displaced by another connection'); END;

CREATE TRIGGER registered_subscription_identity_is_immutable
BEFORE UPDATE OF provider_type,subscription_identity ON provider_connections
WHEN OLD.subscription_identity IS NOT NULL AND
  (NEW.provider_type IS NOT OLD.provider_type OR NEW.subscription_identity IS NOT OLD.subscription_identity)
BEGIN SELECT RAISE(ABORT,'registered subscription identity is immutable'); END;

CREATE TABLE model_profiles (
organization_id TEXT NOT NULL REFERENCES organizations(id),
  id TEXT NOT NULL,
  schema_version INTEGER NOT NULL CHECK (schema_version = 1),
  revision INTEGER NOT NULL CHECK (revision >= 1),
key TEXT NOT NULL CHECK (length(key)>0),
  name TEXT NOT NULL,
  description TEXT NOT NULL DEFAULT '',
  is_auto_generated INTEGER NOT NULL DEFAULT 0 CHECK (is_auto_generated IN (0,1)),
  generated_for_connection_id TEXT,
  archived INTEGER NOT NULL DEFAULT 0 CHECK (archived IN (0,1)),
  created_at TEXT,
  created_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (created_by_kind IN ('employee','system','unknown')),
  created_by_id TEXT,
  updated_at TEXT,
  updated_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (updated_by_kind IN ('employee','system','unknown')),
  updated_by_id TEXT,
  PRIMARY KEY (organization_id,id),
UNIQUE (organization_id,key),
  UNIQUE (organization_id,generated_for_connection_id),
  CHECK ((is_auto_generated=1 AND generated_for_connection_id IS NOT NULL) OR (is_auto_generated=0 AND generated_for_connection_id IS NULL)),
  FOREIGN KEY (organization_id,generated_for_connection_id) REFERENCES provider_connections(organization_id,id) ON DELETE RESTRICT,
  CHECK ((created_by_kind = 'employee' AND created_by_id IS NOT NULL) OR (created_by_kind <> 'employee' AND created_by_id IS NULL)),
  CHECK ((updated_by_kind = 'employee' AND updated_by_id IS NOT NULL) OR (updated_by_kind <> 'employee' AND updated_by_id IS NULL)),
  FOREIGN KEY (organization_id,created_by_id) REFERENCES employees(organization_id,id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id,updated_by_id) REFERENCES employees(organization_id,id) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE model_profile_connections (
organization_id TEXT NOT NULL,
  model_profile_id TEXT NOT NULL,
  connection_id TEXT NOT NULL,
  priority INTEGER NOT NULL CHECK (priority BETWEEN 1 AND 64),
  PRIMARY KEY (organization_id,model_profile_id,connection_id),
  UNIQUE (organization_id,model_profile_id,priority),
  FOREIGN KEY (organization_id,model_profile_id) REFERENCES model_profiles(organization_id,id) ON DELETE RESTRICT DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id,connection_id) REFERENCES provider_connections(organization_id,id) ON DELETE RESTRICT DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE agent_execution_configs (
organization_id TEXT NOT NULL REFERENCES organizations(id),
  employee_id TEXT NOT NULL,
  schema_version INTEGER NOT NULL CHECK (schema_version = 1),
  revision INTEGER NOT NULL CHECK (revision >= 1),
model_profile_id TEXT NOT NULL,
  model_id TEXT NOT NULL CHECK (length(model_id)>0),
  system_prompt_markdown TEXT NOT NULL CHECK (length(system_prompt_markdown)>0),
  tools_config_json TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(tools_config_json) AND json_type(tools_config_json)='array'),
  permission_preset TEXT NOT NULL DEFAULT 'safe_ask' CHECK (permission_preset IN ('safe_ask','read_only','workspace_edits','autonomous_sandboxed')),
  enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0,1)),
  effort TEXT CHECK (effort IS NULL OR effort IN ('low','medium','high','xhigh','max')),
  created_at TEXT,
  created_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (created_by_kind IN ('employee','system','unknown')),
  created_by_id TEXT,
  updated_at TEXT,
  updated_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (updated_by_kind IN ('employee','system','unknown')),
  updated_by_id TEXT,
  PRIMARY KEY (organization_id,employee_id),
FOREIGN KEY (organization_id,employee_id) REFERENCES employees(organization_id,id) ON DELETE RESTRICT DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id,model_profile_id) REFERENCES model_profiles(organization_id,id) ON DELETE RESTRICT DEFERRABLE INITIALLY DEFERRED,
  CHECK ((created_by_kind = 'employee' AND created_by_id IS NOT NULL) OR (created_by_kind <> 'employee' AND created_by_id IS NULL)),
  CHECK ((updated_by_kind = 'employee' AND updated_by_id IS NOT NULL) OR (updated_by_kind <> 'employee' AND updated_by_id IS NULL)),
  FOREIGN KEY (organization_id,created_by_id) REFERENCES employees(organization_id,id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id,updated_by_id) REFERENCES employees(organization_id,id) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE watching_model_settings (
  organization_id TEXT NOT NULL PRIMARY KEY REFERENCES organizations(id),
  schema_version INTEGER NOT NULL CHECK (schema_version = 1),
  revision INTEGER NOT NULL CHECK (revision >= 1),
  model_profile_id TEXT,
  created_at TEXT,
  created_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (created_by_kind IN ('employee','system','unknown')),
  created_by_id TEXT,
  updated_at TEXT,
  updated_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (updated_by_kind IN ('employee','system','unknown')),
  updated_by_id TEXT,
  FOREIGN KEY (organization_id,model_profile_id) REFERENCES model_profiles(organization_id,id) ON DELETE RESTRICT DEFERRABLE INITIALLY DEFERRED,
  CHECK ((created_by_kind = 'employee' AND created_by_id IS NOT NULL) OR (created_by_kind <> 'employee' AND created_by_id IS NULL)),
  CHECK ((updated_by_kind = 'employee' AND updated_by_id IS NOT NULL) OR (updated_by_kind <> 'employee' AND updated_by_id IS NULL)),
  FOREIGN KEY (organization_id,created_by_id) REFERENCES employees(organization_id,id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id,updated_by_id) REFERENCES employees(organization_id,id) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE office_connection_bindings (
organization_id TEXT NOT NULL,
  office_id TEXT NOT NULL,
  connection_id TEXT NOT NULL,
  revision INTEGER NOT NULL CHECK (revision>=1),
  auth_context_ref TEXT NOT NULL CHECK (length(auth_context_ref)>0),
  runtime_binary_path TEXT,
  account_identity_ref TEXT,
  updated_at TEXT NOT NULL,
  PRIMARY KEY (organization_id,office_id,connection_id),
  FOREIGN KEY (organization_id,office_id) REFERENCES offices(organization_id,id) ON DELETE RESTRICT DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id,connection_id) REFERENCES provider_connections(organization_id,id) ON DELETE RESTRICT DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE office_connection_state (
organization_id TEXT NOT NULL,
  office_id TEXT NOT NULL,
  connection_id TEXT NOT NULL,
  status TEXT NOT NULL CHECK (status IN ('unknown','ready','auth_expired','unavailable')),
  binding_revision INTEGER NOT NULL CHECK (binding_revision>=1),
  driver_version TEXT,
  observed_at TEXT,
  valid_until TEXT,
  issue_code TEXT,
  PRIMARY KEY (organization_id,office_id,connection_id),
  CHECK (status<>'ready' OR (driver_version IS NOT NULL AND observed_at IS NOT NULL AND valid_until IS NOT NULL)),
  FOREIGN KEY (organization_id,office_id,connection_id) REFERENCES office_connection_bindings(organization_id,office_id,connection_id) ON DELETE RESTRICT DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE office_connection_models (
organization_id TEXT NOT NULL,
  office_id TEXT NOT NULL,
  connection_id TEXT NOT NULL,
  model_id TEXT NOT NULL,
  driver_model_id TEXT NOT NULL,
  entitlement TEXT NOT NULL CHECK (entitlement IN ('confirmed','denied','unknown')),
  capabilities_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(capabilities_json) AND json_type(capabilities_json)='object'),
  observed_at TEXT NOT NULL,
  valid_until TEXT NOT NULL,
  PRIMARY KEY (organization_id,office_id,connection_id,model_id),
  FOREIGN KEY (organization_id,office_id,connection_id) REFERENCES office_connection_bindings(organization_id,office_id,connection_id) ON DELETE RESTRICT DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE connection_quota_state (
organization_id TEXT NOT NULL,
  connection_id TEXT NOT NULL,
  scope_key TEXT NOT NULL,
  model_id TEXT,
  status TEXT NOT NULL CHECK (status IN ('unknown','open','cooldown')),
  cooldown_until TEXT,
  observed_at TEXT NOT NULL,
  observed_by_office_id TEXT NOT NULL,
  coordinator_generation INTEGER NOT NULL CHECK (coordinator_generation>=1),
  PRIMARY KEY (organization_id,connection_id,scope_key),
  CHECK ((model_id IS NULL AND scope_key='connection') OR (model_id IS NOT NULL AND scope_key='model:'||model_id)),
  CHECK (status<>'cooldown' OR cooldown_until IS NOT NULL),
  FOREIGN KEY (organization_id,connection_id) REFERENCES provider_connections(organization_id,id) ON DELETE RESTRICT DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id,observed_by_office_id) REFERENCES offices(organization_id,id) ON DELETE RESTRICT DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE connection_turn_permits (
organization_id TEXT NOT NULL,
  id TEXT NOT NULL,
  connection_id TEXT NOT NULL,
  office_id TEXT NOT NULL,
  employee_id TEXT NOT NULL,
  placement_generation INTEGER NOT NULL CHECK (placement_generation>=1),
  model_id TEXT NOT NULL,
  state TEXT NOT NULL CHECK (state IN ('active','release_pending','released')),
  issued_at TEXT NOT NULL,
  expires_at TEXT NOT NULL,
  coordinator_generation INTEGER NOT NULL CHECK (coordinator_generation>=1),
  PRIMARY KEY (organization_id,id),
  UNIQUE (organization_id,id,connection_id,employee_id,office_id,placement_generation,model_id),
  FOREIGN KEY (organization_id,connection_id) REFERENCES provider_connections(organization_id,id) ON DELETE RESTRICT DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id,office_id) REFERENCES offices(organization_id,id) ON DELETE RESTRICT DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id,employee_id) REFERENCES employees(organization_id,id) ON DELETE RESTRICT DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE agent_execution_turns (
organization_id TEXT NOT NULL,
  id TEXT NOT NULL,
  employee_id TEXT NOT NULL,
  office_id TEXT NOT NULL,
  placement_generation INTEGER NOT NULL CHECK (placement_generation>=1),
  revision INTEGER NOT NULL CHECK (revision>=1),
  task_id TEXT,
  task_kind TEXT NOT NULL DEFAULT 'task' CHECK (task_kind='task'),
  workspace_key TEXT NOT NULL,
  input_ref TEXT NOT NULL,
  input_sha256 TEXT NOT NULL CHECK (length(input_sha256)=64),
  agent_config_revision INTEGER NOT NULL CHECK (agent_config_revision>=1),
  model_profile_id TEXT NOT NULL,
  profile_revision INTEGER NOT NULL CHECK (profile_revision>=1),
  model_id TEXT NOT NULL,
  pool_snapshot_json TEXT NOT NULL CHECK (json_valid(pool_snapshot_json) AND json_type(pool_snapshot_json)='array'),
  status TEXT NOT NULL CHECK (status IN ('accepted','running','switching','blocked','recovery_required','succeeded','failed','cancelled')),
  created_at TEXT NOT NULL,
  ended_at TEXT,
  error_code TEXT,
  started_by_kind TEXT NOT NULL DEFAULT 'run' CHECK (started_by_kind IN ('run','message','mention','ask','handoff','assignment','answer','resume','recovery','background_wake','review_requested','review_verdict','review_reply')),
  started_by_employee_id TEXT,
  started_by_ref TEXT,
  CHECK (started_by_kind NOT IN ('recovery','background_wake') OR started_by_employee_id IS NULL),
  PRIMARY KEY (organization_id,id),
  UNIQUE (organization_id,id,employee_id,office_id,placement_generation),
  FOREIGN KEY (organization_id,started_by_employee_id) REFERENCES employees(organization_id,id) ON DELETE RESTRICT DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id,employee_id) REFERENCES agent_execution_configs(organization_id,employee_id) ON DELETE RESTRICT DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id,office_id) REFERENCES offices(organization_id,id) ON DELETE RESTRICT DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id,model_profile_id) REFERENCES model_profiles(organization_id,id) ON DELETE RESTRICT DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id,task_kind,task_id) REFERENCES record_refs(organization_id,kind,id) ON DELETE RESTRICT DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE agent_process_instances (
organization_id TEXT NOT NULL,
  id TEXT NOT NULL,
  employee_id TEXT NOT NULL,
  office_id TEXT NOT NULL,
  placement_generation INTEGER NOT NULL CHECK (placement_generation>=1),
  connection_id TEXT NOT NULL,
  runtime_driver TEXT NOT NULL,
  driver_version TEXT NOT NULL,
  model_id TEXT NOT NULL,
  resolved_model_id TEXT NOT NULL,
  connection_revision INTEGER NOT NULL CHECK (connection_revision>=1),
  workspace_key TEXT NOT NULL,
  launch_digest TEXT NOT NULL CHECK (length(launch_digest)=64),
  binding_revision INTEGER NOT NULL CHECK (binding_revision>=1),
  session_mark TEXT NOT NULL,
  pid INTEGER,
  pgid INTEGER,
  process_start_identity TEXT,
  boot_id TEXT,
  state TEXT NOT NULL CHECK (state IN ('planned','starting','idle','busy','stopping','cleanup_required','gone')),
  updated_at TEXT NOT NULL,
  PRIMARY KEY (organization_id,id),
  UNIQUE (organization_id,session_mark),
  UNIQUE (organization_id,id,employee_id,office_id,placement_generation),
  CHECK ((pid IS NULL AND pgid IS NULL AND process_start_identity IS NULL AND boot_id IS NULL)
    OR (pid IS NOT NULL AND pgid IS NOT NULL AND pid>0 AND pgid>0 AND process_start_identity IS NOT NULL AND boot_id IS NOT NULL)),
  CHECK (state NOT IN ('idle','busy') OR (pid IS NOT NULL AND process_start_identity IS NOT NULL AND boot_id IS NOT NULL)),
  FOREIGN KEY (organization_id,employee_id) REFERENCES agent_execution_configs(organization_id,employee_id) ON DELETE RESTRICT DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id,office_id) REFERENCES offices(organization_id,id) ON DELETE RESTRICT DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id,connection_id) REFERENCES provider_connections(organization_id,id) ON DELETE RESTRICT DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE agent_execution_attempts (
organization_id TEXT NOT NULL,
  id TEXT NOT NULL,
  turn_id TEXT NOT NULL,
  attempt_no INTEGER NOT NULL CHECK (attempt_no>=1),
  employee_id TEXT NOT NULL,
  office_id TEXT NOT NULL,
  placement_generation INTEGER NOT NULL CHECK (placement_generation>=1),
  connection_id TEXT NOT NULL,
  permit_authority TEXT NOT NULL DEFAULT 'hq_pool' CHECK (permit_authority IN ('hq_pool','office_local')),
  permit_id TEXT NOT NULL CHECK (length(permit_id)>0),
  process_instance_id TEXT,
  runtime_driver TEXT NOT NULL,
  driver_version TEXT NOT NULL,
  requested_model_id TEXT NOT NULL,
  resolved_model_id TEXT NOT NULL,
  connection_revision INTEGER NOT NULL CHECK (connection_revision>=1),
  binding_revision INTEGER NOT NULL CHECK (binding_revision>=1),
  state TEXT NOT NULL CHECK (state IN ('selected','starting','running','switching','succeeded','failed','cancelled','recovery_required')),
  effect_state TEXT NOT NULL CHECK (effect_state IN ('none','recorded','unknown')),
  checkpoint_ref TEXT,
  predecessor_attempt_id TEXT,
  started_at TEXT,
  ended_at TEXT,
  error_code TEXT,
  PRIMARY KEY (organization_id,id),
  UNIQUE (organization_id,turn_id,attempt_no),
  UNIQUE (organization_id,id,turn_id),
  CHECK (predecessor_attempt_id IS NULL OR predecessor_attempt_id<>id),
  FOREIGN KEY (organization_id,turn_id,employee_id,office_id,placement_generation) REFERENCES agent_execution_turns(organization_id,id,employee_id,office_id,placement_generation) ON DELETE RESTRICT DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id,process_instance_id,employee_id,office_id,placement_generation) REFERENCES agent_process_instances(organization_id,id,employee_id,office_id,placement_generation) ON DELETE RESTRICT DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id,connection_id) REFERENCES provider_connections(organization_id,id) ON DELETE RESTRICT DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id,predecessor_attempt_id,turn_id) REFERENCES agent_execution_attempts(organization_id,id,turn_id) ON DELETE RESTRICT DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TRIGGER placement_generation_must_advance BEFORE UPDATE ON agent_placements
WHEN NEW.placement_generation<OLD.placement_generation OR (NEW.office_id<>OLD.office_id AND NEW.placement_generation<=OLD.placement_generation)
BEGIN SELECT RAISE(ABORT,'office changes require a newer placement generation'); END;
CREATE INDEX agent_configs_by_profile ON agent_execution_configs(organization_id,model_profile_id);
CREATE INDEX profiles_by_connection ON model_profile_connections(organization_id,connection_id);
CREATE INDEX attempts_by_turn ON agent_execution_attempts(organization_id,turn_id,state);
CREATE INDEX permits_by_connection ON connection_turn_permits(organization_id,connection_id,state);
CREATE UNIQUE INDEX one_open_turn_per_agent ON agent_execution_turns(organization_id,employee_id)
WHERE status IN ('accepted','running','switching','blocked','recovery_required');
CREATE UNIQUE INDEX one_owned_main_process ON agent_process_instances(organization_id,employee_id)
WHERE state<>'gone';
CREATE TRIGGER agent_config_requires_agent BEFORE INSERT ON agent_execution_configs
BEGIN SELECT RAISE(ABORT,'execution config requires an agent employee') WHERE EXISTS (
 SELECT 1 FROM employees e WHERE e.organization_id=NEW.organization_id AND e.id=NEW.employee_id AND e.kind<>'agent'); END;
CREATE TRIGGER agent_config_update_requires_agent BEFORE UPDATE OF employee_id,organization_id ON agent_execution_configs
BEGIN SELECT RAISE(ABORT,'execution config requires an agent employee') WHERE EXISTS (
 SELECT 1 FROM employees e WHERE e.organization_id=NEW.organization_id AND e.id=NEW.employee_id AND e.kind<>'agent'); END;
CREATE TRIGGER employee_kind_never_changes BEFORE UPDATE OF kind ON employees
WHEN NEW.kind<>OLD.kind
BEGIN SELECT RAISE(ABORT,'an employee''s kind never changes'); END;

CREATE VIEW model_profile_model_union AS
SELECT m.organization_id,m.office_id,p.model_profile_id,m.model_id,
 COUNT(*) AS supporting_connections,MIN(p.priority) AS first_priority
FROM model_profile_connections p JOIN office_connection_models m
 ON m.organization_id=p.organization_id AND m.connection_id=p.connection_id
WHERE m.entitlement='confirmed'
GROUP BY m.organization_id,m.office_id,p.model_profile_id,m.model_id;

CREATE TABLE task_details (
  organization_id TEXT NOT NULL,
  task_id TEXT NOT NULL,
  shortcut_json TEXT CHECK (shortcut_json IS NULL OR (json_valid(shortcut_json) AND json_type(shortcut_json)='object')),
  done_anyway_json TEXT CHECK (done_anyway_json IS NULL OR (json_valid(done_anyway_json) AND json_type(done_anyway_json)='object')),
  what_happened TEXT,
  expected TEXT,
  steps TEXT,
  environment TEXT,
  severity_confirmed INTEGER NOT NULL DEFAULT 0 CHECK (severity_confirmed IN (0,1)),
  reopen_count INTEGER NOT NULL DEFAULT 0 CHECK (reopen_count>=0),
  duplicate_of_task_id TEXT,
  closed_reason TEXT,
  affects_feature_id TEXT,
  request_kind TEXT,
  request_text TEXT,
  route_reason TEXT,
  routing_source TEXT CHECK (routing_source IN ('person','rule','copilot')),
  routed_by_employee_id TEXT,
  request_outcome_json TEXT CHECK (request_outcome_json IS NULL OR (json_valid(request_outcome_json) AND json_type(request_outcome_json)='object')),
  merged_into_task_id TEXT,
  related_task_kind TEXT NOT NULL DEFAULT 'task' CHECK (related_task_kind='task'),
  suggested_triager_id TEXT,
  suggested_verifier_id TEXT,
  PRIMARY KEY (organization_id,task_id),
  CHECK (duplicate_of_task_id IS NULL OR duplicate_of_task_id<>task_id),
  CHECK (merged_into_task_id IS NULL OR merged_into_task_id<>task_id),
  FOREIGN KEY (organization_id,task_id) REFERENCES tasks(organization_id,id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id,related_task_kind,duplicate_of_task_id) REFERENCES record_refs(organization_id,kind,id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id,related_task_kind,merged_into_task_id) REFERENCES record_refs(organization_id,kind,id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id,affects_feature_id) REFERENCES features(organization_id,id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id,routed_by_employee_id) REFERENCES employees(organization_id,id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id,suggested_triager_id) REFERENCES employees(organization_id,id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id,suggested_verifier_id) REFERENCES employees(organization_id,id) DEFERRABLE INITIALLY DEFERRED
) STRICT;

-- Attachments (TASK-98.1, ADR-0037): one row per binding of a file to one target, each with
-- its own id and ACL (two bindings of the same bytes are two rows). Bytes are never stored in
-- a database: they live content-addressed in <durable>/blobs/sha256/<aa>/<bb>/<sha256>. A
-- standalone file's canonical source is state/projects/<project-id>/files/<id>.yaml or
-- state/files/<id>.yaml, so the rows rebuild losslessly. A person's private files are never
-- here (HQ's private/user-space.db). The uploader is not a foreign key: a replicated file
-- never waits on its uploader's profile.
CREATE TABLE attachments (
  organization_id TEXT NOT NULL REFERENCES organizations(id),
  id TEXT NOT NULL,
  target_kind TEXT NOT NULL CHECK (target_kind IN (
    'task', 'task_comment', 'review_finding', 'review_finding_reply', 'project', 'organization')),
  target_id TEXT,
  content_sha256 TEXT NOT NULL CHECK (length(content_sha256) = 64 AND content_sha256 NOT GLOB '*[^0-9a-f]*'),
  mime_type TEXT NOT NULL CHECK (mime_type IN (
    'image/png', 'image/jpeg', 'image/webp', 'image/gif', 'application/pdf',
    'application/vnd.openxmlformats-officedocument.wordprocessingml.document',
    'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet',
    'text/markdown', 'text/plain', 'text/csv', 'application/json')),
  byte_count INTEGER NOT NULL CHECK (byte_count >= 0),
  filename TEXT NOT NULL CHECK (length(filename) BETWEEN 1 AND 255),
  title TEXT NOT NULL CHECK (length(title) BETWEEN 1 AND 160),
  description TEXT CHECK (description IS NULL OR length(description) <= 280),
  artifact_status TEXT NOT NULL DEFAULT 'final' CHECK (artifact_status IN ('draft', 'review', 'final', 'superseded', 'archived')),
  width INTEGER CHECK (width IS NULL OR width > 0),
  height INTEGER CHECK (height IS NULL OR height > 0),
  page_count INTEGER CHECK (page_count IS NULL OR page_count > 0),
  uploaded_by_employee_id TEXT NOT NULL,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  PRIMARY KEY (organization_id, id),
  CHECK ((target_kind = 'organization') = (target_id IS NULL))
) STRICT;
CREATE INDEX attachments_by_target ON attachments(organization_id, target_kind, target_id, id);
CREATE INDEX attachments_by_uploader ON attachments(organization_id, uploaded_by_employee_id, created_at);
CREATE INDEX attachments_by_content ON attachments(organization_id, content_sha256);

-- Protected messaging tables (conversations, messages, recipient states, preferences,
-- read markers, attachments, reactions) live exclusively in messaging-schema.sql
-- (runtime/<office-id>/protected/messaging.db), never in shared office.db (TASK-10 / H-05).

CREATE TABLE mutation_receipts (
  organization_id TEXT NOT NULL REFERENCES organizations(id),
  command_id TEXT NOT NULL,
  origin_office_id TEXT NOT NULL,
  actor_kind TEXT NOT NULL CHECK (actor_kind IN ('employee','system')),
  actor_id TEXT,
  command_kind TEXT NOT NULL,
  request_sha256 TEXT NOT NULL CHECK (length(request_sha256)=64 AND request_sha256 NOT GLOB '*[^0-9a-f]*'),
  state TEXT NOT NULL CHECK (state IN ('reserved','linked','completed','rejected','abandoned','outcome_unknown')),
  result_ref TEXT,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  expires_at TEXT,
  PRIMARY KEY (organization_id,command_id),
  CHECK ((actor_kind='employee')=(actor_id IS NOT NULL)),
  FOREIGN KEY (organization_id,actor_id) REFERENCES employees(organization_id,id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id,origin_office_id) REFERENCES offices(organization_id,id) DEFERRABLE INITIALLY DEFERRED
) STRICT;
CREATE TABLE office_origin_streams (
  organization_id TEXT NOT NULL,
  office_id TEXT NOT NULL,
  stream_kind TEXT NOT NULL CHECK (stream_kind IN ('organization','work','message')),
  incarnation TEXT NOT NULL,
  high_water_sequence INTEGER NOT NULL CHECK (high_water_sequence>=0),
  journal_ref TEXT NOT NULL,
  head_sha256 TEXT CHECK (head_sha256 IS NULL OR (length(head_sha256)=64 AND head_sha256 NOT GLOB '*[^0-9a-f]*')),
  state TEXT NOT NULL CHECK (state IN ('open','sealed')),
  PRIMARY KEY (organization_id,office_id,stream_kind,incarnation),
  FOREIGN KEY (organization_id,office_id) REFERENCES offices(organization_id,id) DEFERRABLE INITIALLY DEFERRED
) STRICT;
CREATE TABLE office_recovery_checkpoints (
  organization_id TEXT NOT NULL,
  office_id TEXT NOT NULL,
  hq_office_id TEXT NOT NULL,
  authority_epoch INTEGER NOT NULL CHECK (authority_epoch>0),
  highest_seen_epoch INTEGER NOT NULL CHECK (highest_seen_epoch>=authority_epoch),
  applied_sequence INTEGER NOT NULL CHECK (applied_sequence>=0),
  digest_sha256 TEXT NOT NULL CHECK (length(digest_sha256)=64 AND digest_sha256 NOT GLOB '*[^0-9a-f]*'),
  base_sequence INTEGER NOT NULL CHECK (base_sequence>=0 AND base_sequence<=applied_sequence),
  base_digest_sha256 TEXT NOT NULL CHECK (length(base_digest_sha256)=64 AND base_digest_sha256 NOT GLOB '*[^0-9a-f]*'),
  protocol_level INTEGER NOT NULL CHECK (protocol_level>0),
  restore_pending INTEGER NOT NULL CHECK (restore_pending IN (0,1)),
  awaiting_snapshot INTEGER NOT NULL CHECK (awaiting_snapshot IN (0,1)),
  native_sequence INTEGER NOT NULL CHECK (native_sequence>=0),
  pending_base_sha256 TEXT CHECK (pending_base_sha256 IS NULL OR (length(pending_base_sha256)=64 AND pending_base_sha256 NOT GLOB '*[^0-9a-f]*')),
  journal_ref TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  PRIMARY KEY (organization_id,office_id),
  CHECK ((authority_epoch<highest_seen_epoch)=(pending_base_sha256 IS NOT NULL)),
  CHECK (authority_epoch=highest_seen_epoch OR restore_pending=1),
  FOREIGN KEY (organization_id,office_id) REFERENCES offices(organization_id,id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id,hq_office_id) REFERENCES offices(organization_id,id) DEFERRABLE INITIALLY DEFERRED
) STRICT;
CREATE TABLE recovery_snapshot_transfers (
  organization_id TEXT NOT NULL,
  id TEXT NOT NULL,
  office_id TEXT NOT NULL,
  authority_epoch INTEGER NOT NULL CHECK (authority_epoch>0),
  base_sequence INTEGER NOT NULL CHECK (base_sequence>=0),
  content_ref TEXT NOT NULL,
  content_sha256 TEXT NOT NULL CHECK (length(content_sha256)=64 AND content_sha256 NOT GLOB '*[^0-9a-f]*'),
  state TEXT NOT NULL CHECK (state IN ('staging','verified','installing','installed','rejected')),
  byte_count INTEGER NOT NULL CHECK (byte_count>=0),
  updated_at TEXT NOT NULL,
  PRIMARY KEY (organization_id,id),
  FOREIGN KEY (organization_id,office_id) REFERENCES offices(organization_id,id) DEFERRABLE INITIALLY DEFERRED
) STRICT;
CREATE TABLE process_cleanup_records (
  organization_id TEXT NOT NULL,
  id TEXT NOT NULL,
  office_id TEXT NOT NULL,
  execution_process_id TEXT,
  generation INTEGER NOT NULL CHECK (generation>0),
  ownership_mark TEXT NOT NULL CHECK (length(ownership_mark)>0),
  machine_id TEXT NOT NULL,
  boot_id TEXT,
  leader_pid INTEGER,
  leader_pgid INTEGER,
  leader_started TEXT,
  inventory_json TEXT NOT NULL CHECK (json_valid(inventory_json) AND json_type(inventory_json)='object'),
  state TEXT NOT NULL CHECK (state IN ('owned','cleanup_pending','cleaned','unverified')),
  updated_at TEXT NOT NULL,
  PRIMARY KEY (organization_id,id),
  UNIQUE (organization_id,office_id,ownership_mark),
  CHECK ((leader_pid IS NULL)=(leader_pgid IS NULL) AND (leader_pid IS NULL)=(leader_started IS NULL) AND (leader_pid IS NULL)=(boot_id IS NULL)),
  FOREIGN KEY (organization_id,office_id) REFERENCES offices(organization_id,id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id,execution_process_id) REFERENCES agent_process_instances(organization_id,id) DEFERRABLE INITIALLY DEFERRED
) STRICT;
CREATE TRIGGER receipt_identity_immutable BEFORE UPDATE ON mutation_receipts
WHEN NEW.organization_id<>OLD.organization_id OR NEW.command_id<>OLD.command_id OR NEW.origin_office_id<>OLD.origin_office_id
 OR NEW.actor_kind<>OLD.actor_kind OR NEW.actor_id IS NOT OLD.actor_id OR NEW.command_kind<>OLD.command_kind OR NEW.request_sha256<>OLD.request_sha256
 OR (OLD.state IN ('completed','rejected','abandoned') AND (NEW.state<>OLD.state OR NEW.result_ref IS NOT OLD.result_ref))
BEGIN SELECT RAISE(ABORT,'receipt identity or terminal outcome changed'); END;
CREATE TRIGGER origin_stream_no_regression BEFORE UPDATE ON office_origin_streams
WHEN NEW.organization_id<>OLD.organization_id OR NEW.office_id<>OLD.office_id OR NEW.stream_kind<>OLD.stream_kind OR NEW.incarnation<>OLD.incarnation
 OR NEW.high_water_sequence<OLD.high_water_sequence OR (NEW.high_water_sequence=OLD.high_water_sequence AND NEW.head_sha256 IS NOT OLD.head_sha256)
 OR (OLD.state='sealed' AND (NEW.state<>OLD.state OR NEW.high_water_sequence<>OLD.high_water_sequence))
BEGIN SELECT RAISE(ABORT,'origin stream regressed or forked'); END;
CREATE TRIGGER checkpoint_no_regression BEFORE UPDATE ON office_recovery_checkpoints
WHEN NEW.organization_id<>OLD.organization_id OR NEW.office_id<>OLD.office_id OR NEW.highest_seen_epoch<OLD.highest_seen_epoch
 OR NEW.authority_epoch<OLD.authority_epoch OR (NEW.authority_epoch=OLD.authority_epoch AND NEW.applied_sequence<OLD.applied_sequence)
 OR (NEW.authority_epoch=OLD.authority_epoch AND NEW.applied_sequence=OLD.applied_sequence AND NEW.digest_sha256<>OLD.digest_sha256)
BEGIN SELECT RAISE(ABORT,'recovery checkpoint regressed or forked'); END;
CREATE TRIGGER receipt_no_delete BEFORE DELETE ON mutation_receipts
BEGIN SELECT RAISE(ABORT,'receipt retention requires reviewed expiry/archive procedure'); END;
CREATE TRIGGER origin_stream_no_delete BEFORE DELETE ON office_origin_streams
BEGIN SELECT RAISE(ABORT,'origin watermark must be retained'); END;
CREATE TRIGGER checkpoint_no_delete BEFORE DELETE ON office_recovery_checkpoints
BEGIN SELECT RAISE(ABORT,'authority checkpoint must be retained'); END;

-- Protected budget tables (budgets, policy versions, periods, events, notices, holds)
-- live exclusively in budgets-schema.sql (runtime/<office-id>/protected/budgets.db),
-- never in shared office.db (TASK-10 / H-05).

CREATE VIEW milestone_progress AS
SELECT m.organization_id, m.id AS milestone_id, m.release_id,
  COUNT(t.id) AS task_count,
  COALESCE(SUM(t.status IN ('done', 'cancelled')), 0) AS done_task_count,
  (COUNT(t.id) > 0 AND COUNT(t.id) = COALESCE(SUM(t.status IN ('done', 'cancelled')), 0)) AS is_done
FROM milestones m
LEFT JOIN tasks t ON t.organization_id = m.organization_id AND t.milestone_id = m.id
GROUP BY m.organization_id, m.id;

CREATE VIEW release_progress AS
WITH release_member_tasks AS (
  SELECT tr.organization_id, tr.release_id,
    COUNT(t.id) AS task_count,
    COALESCE(SUM(t.status IN ('done', 'cancelled')), 0) AS done_task_count
  FROM task_releases tr
  JOIN tasks t ON t.organization_id = tr.organization_id AND t.id = tr.task_id
  GROUP BY tr.organization_id, tr.release_id
),
release_milestones AS (
  SELECT organization_id, release_id,
    COUNT(*) AS milestone_count,
    MIN(is_done) AS all_milestones_done
  FROM milestone_progress
  GROUP BY organization_id, release_id
)
SELECT r.organization_id, r.id AS release_id,
  COALESCE(rm.milestone_count, 0) AS milestone_count,
  COALESCE(rt.task_count, 0) AS task_count,
  COALESCE(rt.done_task_count, 0) AS done_task_count,
  (
    COALESCE(rt.task_count, 0) > 0
    AND COALESCE(rt.task_count, 0) = COALESCE(rt.done_task_count, 0)
    AND COALESCE(rm.all_milestones_done, 1) = 1
  ) AS is_done
FROM releases r
LEFT JOIN release_milestones rm ON rm.organization_id = r.organization_id AND rm.release_id = r.id
LEFT JOIN release_member_tasks rt ON rt.organization_id = r.organization_id AND rt.release_id = r.id;

-- Document 18: development processes and project documentation
CREATE TABLE development_processes (
  organization_id TEXT NOT NULL REFERENCES organizations(id),
  id TEXT NOT NULL,
  key TEXT NOT NULL CHECK (
    length(key) BETWEEN 1 AND 64 AND key NOT GLOB '*[^a-z0-9-]*'
    AND substr(key, 1, 1) GLOB '[a-z0-9]'),
  schema_version INTEGER NOT NULL CHECK (schema_version = 1),
  revision INTEGER NOT NULL CHECK (revision >= 1),
  origin TEXT NOT NULL CHECK (origin IN ('built_in', 'organization')),
  name TEXT NOT NULL,
  summary TEXT NOT NULL DEFAULT '',
  version_label TEXT,
  status TEXT NOT NULL DEFAULT 'draft' CHECK (status IN ('draft', 'current', 'deprecated')),
  owner_employee_id TEXT,
  copied_from_process_id TEXT,
  stages_json TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(stages_json) AND json_type(stages_json) = 'array'),
  created_at TEXT,
  created_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (created_by_kind IN ('employee', 'system', 'unknown')),
  created_by_id TEXT,
  updated_at TEXT,
  updated_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (updated_by_kind IN ('employee', 'system', 'unknown')),
  updated_by_id TEXT,
  PRIMARY KEY (organization_id, id),
  UNIQUE (organization_id, key),
  CHECK (origin = 'built_in' OR status <> 'current' OR owner_employee_id IS NOT NULL),
  CHECK (copied_from_process_id IS NULL OR copied_from_process_id <> id),
  FOREIGN KEY (organization_id, owner_employee_id) REFERENCES employees(organization_id, id)
    DEFERRABLE INITIALLY DEFERRED,
  CHECK ((created_by_kind = 'employee' AND created_by_id IS NOT NULL) OR (created_by_kind <> 'employee' AND created_by_id IS NULL)),
  CHECK ((updated_by_kind = 'employee' AND updated_by_id IS NOT NULL) OR (updated_by_kind <> 'employee' AND updated_by_id IS NULL)),
  FOREIGN KEY (organization_id, created_by_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, updated_by_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE development_process_roles (
  organization_id TEXT NOT NULL,
  process_id TEXT NOT NULL,
  key TEXT NOT NULL CHECK (
    length(key) BETWEEN 1 AND 64 AND key NOT GLOB '*[^a-z0-9-]*'
    AND substr(key, 1, 1) GLOB '[a-z0-9]'),
  position INTEGER NOT NULL CHECK (position >= 0),
  name TEXT NOT NULL,
  seed INTEGER NOT NULL DEFAULT 0 CHECK (seed IN (0, 1)),
  hats_json TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(hats_json) AND json_type(hats_json) = 'array'),
  body_markdown TEXT NOT NULL DEFAULT '',
  PRIMARY KEY (organization_id, process_id, key),
  UNIQUE (organization_id, process_id, position),
  FOREIGN KEY (organization_id, process_id) REFERENCES development_processes(organization_id, id)
    DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE development_process_skills (
  organization_id TEXT NOT NULL,
  process_id TEXT NOT NULL,
  key TEXT NOT NULL CHECK (
    length(key) BETWEEN 1 AND 64 AND key NOT GLOB '*[^a-z0-9-]*'
    AND substr(key, 1, 1) GLOB '[a-z0-9]'),
  position INTEGER NOT NULL CHECK (position >= 0),
  title TEXT NOT NULL,
  description TEXT NOT NULL CHECK (length(description) > 0),
  body_markdown TEXT NOT NULL DEFAULT '',
  PRIMARY KEY (organization_id, process_id, key),
  UNIQUE (organization_id, process_id, position),
  FOREIGN KEY (organization_id, process_id) REFERENCES development_processes(organization_id, id)
    DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE development_process_skill_roles (
  organization_id TEXT NOT NULL,
  process_id TEXT NOT NULL,
  skill_key TEXT NOT NULL,
  role_key TEXT NOT NULL,
  PRIMARY KEY (organization_id, process_id, skill_key, role_key),
  FOREIGN KEY (organization_id, process_id, skill_key) REFERENCES development_process_skills(organization_id, process_id, key)
    DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, process_id, role_key) REFERENCES development_process_roles(organization_id, process_id, key)
    DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE development_process_kinds (
  organization_id TEXT NOT NULL,
  process_id TEXT NOT NULL,
  key TEXT NOT NULL CHECK (
    length(key) BETWEEN 1 AND 64 AND key NOT GLOB '*[^a-z0-9-]*'
    AND substr(key, 1, 1) GLOB '[a-z0-9]'
    AND key NOT IN ('brief', 'decision', 'design', 'report', 'changelog')),
  title TEXT NOT NULL,
  versioned INTEGER NOT NULL DEFAULT 0 CHECK (versioned IN (0, 1)),
  template_markdown TEXT NOT NULL DEFAULT '',
  PRIMARY KEY (organization_id, process_id, key),
  FOREIGN KEY (organization_id, process_id) REFERENCES development_processes(organization_id, id)
    DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE development_process_folders (
  organization_id TEXT NOT NULL,
  process_id TEXT NOT NULL,
  path TEXT NOT NULL CHECK (
    length(path) BETWEEN 1 AND 256 AND path NOT GLOB '*[^a-z0-9/_-]*'
    AND substr(path, 1, 1) GLOB '[a-z0-9]' AND substr(path, -1, 1) <> '/'
    AND instr(path, '//') = 0),
  position INTEGER NOT NULL CHECK (position >= 0),
  title TEXT NOT NULL,
  summary TEXT NOT NULL DEFAULT '',
  kinds_json TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(kinds_json) AND json_type(kinds_json) = 'array'),
  PRIMARY KEY (organization_id, process_id, path),
  UNIQUE (organization_id, process_id, position),
  FOREIGN KEY (organization_id, process_id) REFERENCES development_processes(organization_id, id)
    DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE development_process_tabs (
  organization_id TEXT NOT NULL,
  process_id TEXT NOT NULL,
  key TEXT NOT NULL CHECK (
    length(key) BETWEEN 1 AND 64 AND key NOT GLOB '*[^a-z0-9-]*'
    AND substr(key, 1, 1) GLOB '[a-z0-9]'
    AND key NOT IN ('overview', 'work', 'docs', 'team', 'activity', 'conversations')),
  position INTEGER NOT NULL CHECK (position BETWEEN 0 AND 7),
  title TEXT NOT NULL CHECK (length(title) > 0),
  view TEXT NOT NULL CHECK (view IN ('documents', 'work', 'features', 'releases')),
  config_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(config_json) AND json_type(config_json) = 'object'),
  PRIMARY KEY (organization_id, process_id, key),
  UNIQUE (organization_id, process_id, position),
  FOREIGN KEY (organization_id, process_id) REFERENCES development_processes(organization_id, id)
    DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE documentation_sections (
  organization_id TEXT NOT NULL,
  project_id TEXT NOT NULL,
  path TEXT NOT NULL CHECK (
    length(path) BETWEEN 1 AND 256 AND path NOT GLOB '*[^a-z0-9/_-]*'
    AND substr(path, 1, 1) GLOB '[a-z0-9]' AND substr(path, -1, 1) <> '/'
    AND instr(path, '//') = 0),
  position INTEGER NOT NULL CHECK (position >= 0),
  title TEXT NOT NULL,
  summary TEXT NOT NULL DEFAULT '',
  kinds_json TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(kinds_json) AND json_type(kinds_json) = 'array'),
  PRIMARY KEY (organization_id, project_id, path),
  FOREIGN KEY (organization_id, project_id) REFERENCES projects(organization_id, id)
    DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE documentation_media (
  organization_id TEXT NOT NULL REFERENCES organizations(id),
  id TEXT NOT NULL,
  schema_version INTEGER NOT NULL CHECK (schema_version = 1),
  revision INTEGER NOT NULL CHECK (revision >= 1),
  project_id TEXT NOT NULL,
  path TEXT NOT NULL CHECK (
    length(path) BETWEEN 3 AND 512 AND path NOT GLOB '*[^a-z0-9/._-]*'
    AND substr(path, 1, 1) GLOB '[a-z0-9]' AND path NOT GLOB '*.md'
    AND instr(path, '//') = 0 AND instr(path, '..') = 0 AND instr(path, '/.') = 0),
  type TEXT NOT NULL CHECK (type IN ('image', 'diagram')),
  media_type TEXT NOT NULL CHECK (length(media_type) > 0),
  bytes INTEGER NOT NULL CHECK (bytes BETWEEN 1 AND 5242880),
  sha256 TEXT NOT NULL CHECK (length(sha256) = 64 AND sha256 NOT GLOB '*[^0-9a-f]*'),
  title TEXT NOT NULL,
  summary TEXT NOT NULL DEFAULT '',
  created_at TEXT,
  created_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (created_by_kind IN ('employee', 'system', 'unknown')),
  created_by_id TEXT,
  updated_at TEXT,
  updated_by_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (updated_by_kind IN ('employee', 'system', 'unknown')),
  updated_by_id TEXT,
  PRIMARY KEY (organization_id, id),
  UNIQUE (organization_id, project_id, path),
  FOREIGN KEY (organization_id, project_id) REFERENCES projects(organization_id, id)
    DEFERRABLE INITIALLY DEFERRED,
  CHECK ((created_by_kind = 'employee' AND created_by_id IS NOT NULL) OR (created_by_kind <> 'employee' AND created_by_id IS NULL)),
  CHECK ((updated_by_kind = 'employee' AND updated_by_id IS NOT NULL) OR (updated_by_kind <> 'employee' AND updated_by_id IS NULL)),
  FOREIGN KEY (organization_id, created_by_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, updated_by_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE document_versions (
  organization_id TEXT NOT NULL REFERENCES organizations(id),
  document_id TEXT NOT NULL,
  document_kind TEXT NOT NULL DEFAULT 'document' CHECK (document_kind = 'document'),
  project_id TEXT NOT NULL,
  version INTEGER NOT NULL CHECK (version >= 1),
  revision INTEGER NOT NULL CHECK (revision >= 1),
  title TEXT NOT NULL,
  body_sha256 TEXT NOT NULL CHECK (length(body_sha256) = 64 AND body_sha256 NOT GLOB '*[^0-9a-f]*'),
  body_markdown TEXT NOT NULL,
  note TEXT NOT NULL DEFAULT '',
  issued_at TEXT NOT NULL,
  issued_by_kind TEXT NOT NULL CHECK (issued_by_kind IN ('employee', 'system')),
  issued_by_id TEXT,
  PRIMARY KEY (organization_id, document_id, version),
  UNIQUE (organization_id, document_id, version, project_id),
  CHECK ((issued_by_kind = 'employee' AND issued_by_id IS NOT NULL) OR (issued_by_kind <> 'employee' AND issued_by_id IS NULL)),
  FOREIGN KEY (organization_id, document_kind, document_id) REFERENCES record_refs(organization_id, kind, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, project_id) REFERENCES projects(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, issued_by_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TRIGGER document_versions_no_replace
BEFORE INSERT ON document_versions
WHEN EXISTS (
  SELECT 1 FROM document_versions v
  WHERE v.organization_id = NEW.organization_id AND v.document_id = NEW.document_id AND v.version = NEW.version
)
BEGIN
  SELECT RAISE(ABORT, 'an issued document version is never replaced');
END;

CREATE TRIGGER document_versions_are_written_once
BEFORE UPDATE ON document_versions
BEGIN
  SELECT RAISE(ABORT, 'an issued document version is never changed');
END;

CREATE TRIGGER document_versions_are_kept
BEFORE DELETE ON document_versions
BEGIN
  SELECT RAISE(ABORT, 'an issued document version is never removed');
END;

CREATE TABLE document_version_sources (
  organization_id TEXT NOT NULL,
  document_id TEXT NOT NULL,
  version INTEGER NOT NULL,
  source_document_id TEXT NOT NULL,
  source_version INTEGER NOT NULL,
  PRIMARY KEY (organization_id, document_id, version, source_document_id, source_version),
  CHECK (source_document_id <> document_id),
  FOREIGN KEY (organization_id, document_id, version) REFERENCES document_versions(organization_id, document_id, version)
    DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, source_document_id, source_version) REFERENCES document_versions(organization_id, document_id, version)
    DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TRIGGER document_version_sources_are_written_once
BEFORE UPDATE ON document_version_sources
BEGIN
  SELECT RAISE(ABORT, 'document version sources are never changed');
END;

CREATE TRIGGER document_version_sources_are_kept
BEFORE DELETE ON document_version_sources
BEGIN
  SELECT RAISE(ABORT, 'document version sources are never removed');
END;

CREATE TABLE document_code_links (
  organization_id TEXT NOT NULL,
  id TEXT NOT NULL,
  document_id TEXT NOT NULL,
  repository_id TEXT NOT NULL,
  path TEXT NOT NULL CHECK (
    length(path) > 0 AND substr(path, 1, 1) <> '/' AND path <> '..'
    AND path NOT GLOB '../*' AND path NOT GLOB '*/../*' AND path NOT GLOB '*/..'),
  symbol TEXT,
  note TEXT NOT NULL DEFAULT '',
  PRIMARY KEY (organization_id, id),
  FOREIGN KEY (organization_id, document_id) REFERENCES documents(organization_id, id)
    DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, repository_id) REFERENCES repositories(organization_id, id)
    DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE INDEX document_code_links_by_path ON document_code_links (organization_id, repository_id, path);

CREATE TABLE task_document_versions (
  organization_id TEXT NOT NULL,
  task_id TEXT NOT NULL,
  document_id TEXT NOT NULL,
  version INTEGER NOT NULL,
  PRIMARY KEY (organization_id, task_id, document_id, version),
  FOREIGN KEY (organization_id, task_id) REFERENCES tasks(organization_id, id)
    DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, document_id, version) REFERENCES document_versions(organization_id, document_id, version)
    DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE VIEW task_releases AS
SELECT t.organization_id, t.id AS task_id, m.release_id
FROM tasks t
JOIN milestones m ON m.organization_id = t.organization_id AND m.id = t.milestone_id
UNION
SELECT rt.organization_id, rt.task_id, rt.release_id
FROM release_tasks rt
JOIN tasks t ON t.organization_id = rt.organization_id AND t.id = rt.task_id;

CREATE VIEW document_version_progress AS
SELECT v.organization_id, v.document_id, v.version,
  COUNT(t.id) AS task_count,
  COALESCE(SUM(t.status IN ('done', 'cancelled')), 0) AS done_task_count,
  (COUNT(t.id) > 0 AND COUNT(t.id) = COALESCE(SUM(t.status IN ('done', 'cancelled')), 0)) AS is_converged
FROM document_versions v
LEFT JOIN task_document_versions r
  ON r.organization_id = v.organization_id AND r.document_id = v.document_id AND r.version = v.version
LEFT JOIN tasks t ON t.organization_id = r.organization_id AND t.id = r.task_id
GROUP BY v.organization_id, v.document_id, v.version;

-- Review of 2026-11-18 and TASK-7 integrity triggers (H-08, H-11, H-12, H-14).
CREATE TRIGGER task_affects_feature_same_project_insert BEFORE INSERT ON task_details
WHEN NEW.affects_feature_id IS NOT NULL
BEGIN SELECT RAISE(ABORT,'affected feature belongs to another project') WHERE EXISTS (
 SELECT 1 FROM tasks t JOIN features f ON f.organization_id=t.organization_id AND f.id=NEW.affects_feature_id
 WHERE t.organization_id=NEW.organization_id AND t.id=NEW.task_id AND t.project_id IS NOT f.project_id); END;
CREATE TRIGGER task_affects_feature_same_project_update BEFORE UPDATE OF organization_id,task_id,affects_feature_id ON task_details
WHEN NEW.affects_feature_id IS NOT NULL
BEGIN SELECT RAISE(ABORT,'affected feature belongs to another project') WHERE EXISTS (
 SELECT 1 FROM tasks t JOIN features f ON f.organization_id=t.organization_id AND f.id=NEW.affects_feature_id
 WHERE t.organization_id=NEW.organization_id AND t.id=NEW.task_id AND t.project_id IS NOT f.project_id); END;
CREATE TRIGGER task_insert_keeps_affected_feature AFTER INSERT ON tasks
BEGIN SELECT RAISE(ABORT,'affected feature belongs to another project') WHERE EXISTS (
 SELECT 1 FROM task_details d JOIN features f ON f.organization_id=d.organization_id AND f.id=d.affects_feature_id
 WHERE d.organization_id=NEW.organization_id AND d.task_id=NEW.id AND NEW.project_id IS NOT f.project_id); END;
CREATE TRIGGER feature_insert_keeps_affected_task AFTER INSERT ON features
BEGIN SELECT RAISE(ABORT,'affected feature belongs to another project') WHERE EXISTS (
 SELECT 1 FROM task_details d JOIN tasks t ON t.organization_id=d.organization_id AND t.id=d.task_id
 WHERE d.organization_id=NEW.organization_id AND d.affects_feature_id=NEW.id AND t.project_id IS NOT NEW.project_id); END;
CREATE TRIGGER feature_project_keeps_affected_task BEFORE UPDATE OF project_id ON features
BEGIN SELECT RAISE(ABORT,'affected feature belongs to another project') WHERE EXISTS (
 SELECT 1 FROM task_details d JOIN tasks t ON t.organization_id=d.organization_id AND t.id=d.task_id
 WHERE d.organization_id=NEW.organization_id AND d.affects_feature_id=NEW.id AND t.project_id IS NOT NEW.project_id); END;
CREATE TRIGGER cleanup_record_same_office_insert BEFORE INSERT ON process_cleanup_records
WHEN NEW.execution_process_id IS NOT NULL
BEGIN SELECT RAISE(ABORT,'cleanup record and its process are in different offices') WHERE EXISTS (
 SELECT 1 FROM agent_process_instances p WHERE p.organization_id=NEW.organization_id AND p.id=NEW.execution_process_id AND p.office_id<>NEW.office_id); END;
CREATE TRIGGER cleanup_record_same_office_update BEFORE UPDATE OF office_id,execution_process_id ON process_cleanup_records
WHEN NEW.execution_process_id IS NOT NULL
BEGIN SELECT RAISE(ABORT,'cleanup record and its process are in different offices') WHERE EXISTS (
 SELECT 1 FROM agent_process_instances p WHERE p.organization_id=NEW.organization_id AND p.id=NEW.execution_process_id AND p.office_id<>NEW.office_id); END;
CREATE TRIGGER placement_requires_agent_insert BEFORE INSERT ON agent_placements
BEGIN SELECT RAISE(ABORT,'only an agent is placed in an office') WHERE EXISTS (
 SELECT 1 FROM employees e WHERE e.organization_id=NEW.organization_id AND e.id=NEW.employee_id AND e.kind<>'agent'); END;
CREATE TRIGGER placement_requires_agent_update BEFORE UPDATE OF employee_id,organization_id ON agent_placements
BEGIN SELECT RAISE(ABORT,'only an agent is placed in an office') WHERE EXISTS (
 SELECT 1 FROM employees e WHERE e.organization_id=NEW.organization_id AND e.id=NEW.employee_id AND e.kind<>'agent'); END;
CREATE TRIGGER task_project_keeps_affected_feature BEFORE UPDATE OF project_id ON tasks
BEGIN SELECT RAISE(ABORT,'affected feature belongs to another project') WHERE EXISTS (
 SELECT 1 FROM task_details d JOIN features f ON f.organization_id=d.organization_id AND f.id=d.affects_feature_id
 WHERE d.organization_id=NEW.organization_id AND d.task_id=NEW.id AND NEW.project_id IS NOT f.project_id); END;

-- H-12: same-project enforcement on document_versions, document_version_sources, and task_document_versions.
CREATE TRIGGER document_versions_match_document_project BEFORE INSERT ON document_versions
BEGIN SELECT RAISE(ABORT,'document version project must match document project') WHERE EXISTS (
 SELECT 1 FROM documents d WHERE d.organization_id=NEW.organization_id AND d.id=NEW.document_id AND d.project_id<>NEW.project_id); END;
CREATE TRIGGER document_project_keeps_versions BEFORE UPDATE OF project_id ON documents
BEGIN SELECT RAISE(ABORT,'document with issued versions cannot move projects') WHERE EXISTS (
 SELECT 1 FROM document_versions v WHERE v.organization_id=NEW.organization_id AND v.document_id=NEW.id AND v.project_id<>NEW.project_id); END;
CREATE TRIGGER document_version_sources_same_project BEFORE INSERT ON document_version_sources
BEGIN SELECT RAISE(ABORT,'document version sources must belong to the same project') WHERE EXISTS (
 SELECT 1 FROM document_versions v
 JOIN document_versions s ON s.organization_id=NEW.organization_id AND s.document_id=NEW.source_document_id AND s.version=NEW.source_version
 WHERE v.organization_id=NEW.organization_id AND v.document_id=NEW.document_id AND v.version=NEW.version
   AND v.project_id<>s.project_id); END;
CREATE TRIGGER task_document_versions_same_project_insert BEFORE INSERT ON task_document_versions
BEGIN SELECT RAISE(ABORT,'realizing task and document version must belong to the same project') WHERE EXISTS (
 SELECT 1 FROM tasks t
 JOIN document_versions v ON v.organization_id=NEW.organization_id AND v.document_id=NEW.document_id AND v.version=NEW.version
 WHERE t.organization_id=NEW.organization_id AND t.id=NEW.task_id AND t.project_id IS NOT v.project_id); END;
CREATE TRIGGER task_document_versions_same_project_update BEFORE UPDATE OF organization_id,task_id,document_id,version ON task_document_versions
BEGIN SELECT RAISE(ABORT,'realizing task and document version must belong to the same project') WHERE EXISTS (
 SELECT 1 FROM tasks t
 JOIN document_versions v ON v.organization_id=NEW.organization_id AND v.document_id=NEW.document_id AND v.version=NEW.version
 WHERE t.organization_id=NEW.organization_id AND t.id=NEW.task_id AND t.project_id IS NOT v.project_id); END;
CREATE TRIGGER task_insert_keeps_document_versions AFTER INSERT ON tasks
BEGIN SELECT RAISE(ABORT,'realizing task and document version must belong to the same project') WHERE EXISTS (
 SELECT 1 FROM task_document_versions r
 JOIN document_versions v ON v.organization_id=r.organization_id AND v.document_id=r.document_id AND v.version=r.version
 WHERE r.organization_id=NEW.organization_id AND r.task_id=NEW.id AND NEW.project_id IS NOT v.project_id); END;
CREATE TRIGGER task_project_keeps_document_versions BEFORE UPDATE OF project_id ON tasks
BEGIN SELECT RAISE(ABORT,'realizing task and document version must belong to the same project') WHERE EXISTS (
 SELECT 1 FROM task_document_versions r
 JOIN document_versions v ON v.organization_id=r.organization_id AND v.document_id=r.document_id AND v.version=r.version
 WHERE r.organization_id=NEW.organization_id AND r.task_id=NEW.id AND NEW.project_id IS NOT v.project_id); END;

-- H-14: release_tasks same-project enforcement and rejecting operational children on deleted tasks.
CREATE TRIGGER release_tasks_same_project_insert BEFORE INSERT ON release_tasks
BEGIN SELECT RAISE(ABORT,'release task belongs to another project') WHERE
 EXISTS (SELECT 1 FROM tasks t WHERE t.organization_id=NEW.organization_id AND t.id=NEW.task_id AND t.project_id IS NOT NEW.project_id)
 OR EXISTS (SELECT 1 FROM tombstones tb WHERE tb.organization_id=NEW.organization_id AND tb.kind='task' AND tb.id=NEW.task_id AND tb.project_id IS NOT NEW.project_id); END;
CREATE TRIGGER release_tasks_same_project_update BEFORE UPDATE OF organization_id,project_id,task_id ON release_tasks
BEGIN SELECT RAISE(ABORT,'release task belongs to another project') WHERE
 EXISTS (SELECT 1 FROM tasks t WHERE t.organization_id=NEW.organization_id AND t.id=NEW.task_id AND t.project_id IS NOT NEW.project_id)
 OR EXISTS (SELECT 1 FROM tombstones tb WHERE tb.organization_id=NEW.organization_id AND tb.kind='task' AND tb.id=NEW.task_id AND tb.project_id IS NOT NEW.project_id); END;
CREATE TRIGGER task_insert_keeps_release_tasks AFTER INSERT ON tasks
BEGIN SELECT RAISE(ABORT,'release task belongs to another project') WHERE EXISTS (
 SELECT 1 FROM release_tasks rt WHERE rt.organization_id=NEW.organization_id AND rt.task_id=NEW.id AND NEW.project_id IS NOT rt.project_id); END;
CREATE TRIGGER task_project_keeps_release_tasks BEFORE UPDATE OF project_id ON tasks
BEGIN SELECT RAISE(ABORT,'release task belongs to another project') WHERE EXISTS (
 SELECT 1 FROM release_tasks rt WHERE rt.organization_id=NEW.organization_id AND rt.task_id=NEW.id AND NEW.project_id IS NOT rt.project_id); END;

CREATE TRIGGER comments_reject_deleted_task BEFORE INSERT ON comments
BEGIN SELECT RAISE(ABORT,'cannot attach operational record to a deleted task') WHERE EXISTS (
 SELECT 1 FROM record_refs r WHERE r.organization_id=NEW.organization_id AND r.kind=NEW.target_kind AND r.id=NEW.target_id AND r.is_deleted=1); END;
CREATE TRIGGER checklist_steps_reject_deleted_task BEFORE INSERT ON checklist_steps
BEGIN SELECT RAISE(ABORT,'cannot attach operational record to a deleted task') WHERE EXISTS (
 SELECT 1 FROM record_refs r WHERE r.organization_id=NEW.organization_id AND r.kind=NEW.target_kind AND r.id=NEW.target_id AND r.is_deleted=1); END;
CREATE TRIGGER watchers_reject_deleted_task BEFORE INSERT ON watchers
BEGIN SELECT RAISE(ABORT,'cannot attach operational record to a deleted task') WHERE EXISTS (
 SELECT 1 FROM record_refs r WHERE r.organization_id=NEW.organization_id AND r.kind=NEW.target_kind AND r.id=NEW.target_id AND r.is_deleted=1); END;
CREATE TRIGGER owner_questions_reject_deleted_task BEFORE INSERT ON owner_questions
BEGIN SELECT RAISE(ABORT,'cannot attach operational record to a deleted task') WHERE EXISTS (
 SELECT 1 FROM record_refs r WHERE r.organization_id=NEW.organization_id AND r.kind=NEW.target_kind AND r.id=NEW.target_id AND r.is_deleted=1); END;
CREATE TRIGGER waiting_spans_reject_deleted_task BEFORE INSERT ON waiting_spans
BEGIN SELECT RAISE(ABORT,'cannot attach operational record to a deleted task') WHERE EXISTS (
 SELECT 1 FROM record_refs r WHERE r.organization_id=NEW.organization_id AND r.kind=NEW.target_kind AND r.id=NEW.target_id AND r.is_deleted=1); END;

-- Targeted hot-path composite indexes and high-fanout FK indexes (TASK-6: H-10, H-13; TASK-77).
CREATE INDEX tasks_by_feature ON tasks(organization_id, feature_id);
CREATE INDEX tasks_by_order ON tasks(organization_id, rank_order, number);
CREATE INDEX task_labels_by_label ON task_labels(organization_id, label, task_id);
CREATE INDEX task_files_by_role_path ON task_files(organization_id, role, path, task_id);
-- Open-task partial indexes (TASK-105): an open-scope `tasks.list` names
-- `status NOT IN ('done', 'cancelled')` verbatim, and the columns after the owner are its
-- default order (`rank_order` ascending with nulls last, then office code, number and ID),
-- so a page of a project's or a team's open work is read in order from the index, unsorted.
CREATE INDEX tasks_open_by_project ON tasks(organization_id, project_id, rank_order IS NULL, rank_order, office_code, number, id) WHERE status NOT IN ('done', 'cancelled');
CREATE INDEX tasks_open_by_team ON tasks(organization_id, team_id, rank_order IS NULL, rank_order, office_code, number, id) WHERE status NOT IN ('done', 'cancelled');
CREATE INDEX task_document_versions_by_document ON task_document_versions(organization_id, document_id, version, task_id);
CREATE INDEX document_code_links_by_document ON document_code_links(organization_id, document_id);
CREATE INDEX document_version_sources_by_source ON document_version_sources(organization_id, source_document_id, source_version, document_id, version);
CREATE INDEX hire_requests_by_team_state ON hire_requests(organization_id, home_team_id, state);
CREATE INDEX usage_by_release_time ON usage_records(organization_id, release_id, occurred_at);

-- High-fanout foreign-key indexes targeting employees, tasks, and documents.
CREATE INDEX employees_by_reports_to ON employees(organization_id, reports_to_employee_id);
CREATE INDEX teams_by_lead ON teams(organization_id, lead_employee_id);
CREATE INDEX agent_placements_by_office ON agent_placements(organization_id, office_id);
CREATE INDEX comments_by_author ON comments(organization_id, author_id);
CREATE INDEX task_events_by_actor ON task_events(organization_id, actor_id);
CREATE INDEX hire_requests_by_requester ON hire_requests(organization_id, requested_by_employee_id);
CREATE INDEX agent_execution_turns_by_employee_time ON agent_execution_turns(organization_id, employee_id, created_at);
CREATE INDEX task_workspaces_by_task ON task_workspaces(organization_id, task_id);
CREATE INDEX task_repositories_by_repo ON task_repositories(organization_id, repository_id);
CREATE INDEX checklist_steps_by_linked_task ON checklist_steps(organization_id, linked_task_id);
CREATE INDEX agent_execution_turns_by_task ON agent_execution_turns(organization_id, task_id);
CREATE INDEX task_details_by_affects_feature ON task_details(organization_id, affects_feature_id);
CREATE INDEX documents_by_project_path ON documents(organization_id, project_id, path);

-- TASK-8 (M-07): uniqueness, cycle guards, terminal immutability, and counter monotonicity.
CREATE UNIQUE INDEX one_project_brief ON documents(organization_id, project_id) WHERE kind = 'brief';
CREATE UNIQUE INDEX documents_key_unique ON documents(organization_id, project_id, key) WHERE key IS NOT NULL;
CREATE UNIQUE INDEX structure_documents_key_unique ON structure_documents(organization_id, COALESCE(team_id, ''), COALESCE(project_id, ''), key) WHERE key IS NOT NULL;

CREATE TRIGGER feature_replacement_no_cycle_insert AFTER INSERT ON features
WHEN NEW.replaced_by_feature_id IS NOT NULL
BEGIN
  SELECT RAISE(ABORT, 'feature replacement cycle is not allowed') WHERE EXISTS (
    WITH RECURSIVE chain(id) AS (
      SELECT NEW.replaced_by_feature_id
      UNION ALL
      SELECT f.replaced_by_feature_id FROM features f
      JOIN chain c ON f.organization_id = NEW.organization_id AND f.id = c.id
      WHERE f.replaced_by_feature_id IS NOT NULL AND f.id <> NEW.id
    )
    SELECT 1 FROM chain WHERE id = NEW.id
  );
END;

CREATE TRIGGER feature_replacement_no_cycle_update AFTER UPDATE OF replaced_by_feature_id ON features
WHEN NEW.replaced_by_feature_id IS NOT NULL
BEGIN
  SELECT RAISE(ABORT, 'feature replacement cycle is not allowed') WHERE EXISTS (
    WITH RECURSIVE chain(id) AS (
      SELECT NEW.replaced_by_feature_id
      UNION ALL
      SELECT f.replaced_by_feature_id FROM features f
      JOIN chain c ON f.organization_id = NEW.organization_id AND f.id = c.id
      WHERE f.replaced_by_feature_id IS NOT NULL AND f.id <> NEW.id
    )
    SELECT 1 FROM chain WHERE id = NEW.id
  );
END;

CREATE TRIGGER deployment_rollback_no_cycle_insert AFTER INSERT ON deployments
WHEN NEW.rollback_of_id IS NOT NULL
BEGIN
  SELECT RAISE(ABORT, 'deployment rollback cycle is not allowed') WHERE EXISTS (
    WITH RECURSIVE chain(id) AS (
      SELECT NEW.rollback_of_id
      UNION ALL
      SELECT d.rollback_of_id FROM deployments d
      JOIN chain c ON d.organization_id = NEW.organization_id AND d.id = c.id
      WHERE d.rollback_of_id IS NOT NULL AND d.id <> NEW.id
    )
    SELECT 1 FROM chain WHERE id = NEW.id
  );
END;

CREATE TRIGGER deployment_rollback_no_cycle_update AFTER UPDATE OF rollback_of_id ON deployments
WHEN NEW.rollback_of_id IS NOT NULL
BEGIN
  SELECT RAISE(ABORT, 'deployment rollback cycle is not allowed') WHERE EXISTS (
    WITH RECURSIVE chain(id) AS (
      SELECT NEW.rollback_of_id
      UNION ALL
      SELECT d.rollback_of_id FROM deployments d
      JOIN chain c ON d.organization_id = NEW.organization_id AND d.id = c.id
      WHERE d.rollback_of_id IS NOT NULL AND d.id <> NEW.id
    )
    SELECT 1 FROM chain WHERE id = NEW.id
  );
END;

CREATE TRIGGER hire_request_employee_is_agent_insert BEFORE INSERT ON hire_requests
WHEN NEW.employee_id IS NOT NULL
BEGIN
  SELECT RAISE(ABORT, 'hire request employee must be an agent') WHERE EXISTS (
    SELECT 1 FROM employees e WHERE e.organization_id = NEW.organization_id AND e.id = NEW.employee_id AND e.kind <> 'agent'
  );
END;

CREATE TRIGGER hire_request_employee_is_agent_update BEFORE UPDATE OF employee_id ON hire_requests
WHEN NEW.employee_id IS NOT NULL
BEGIN
  SELECT RAISE(ABORT, 'hire request employee must be an agent') WHERE EXISTS (
    SELECT 1 FROM employees e WHERE e.organization_id = NEW.organization_id AND e.id = NEW.employee_id AND e.kind <> 'agent'
  );
END;

CREATE TRIGGER hire_request_terminal_immutable BEFORE UPDATE ON hire_requests
WHEN OLD.state IN ('hired', 'withdrawn', 'failed')
BEGIN
  SELECT RAISE(ABORT, 'terminal hire request is immutable');
END;

CREATE INDEX team_limit_requests_by_team_state ON team_limit_requests(organization_id, team_id, state);
CREATE INDEX team_limit_requests_by_approver ON team_limit_requests(organization_id, approver_employee_id, state);

CREATE TRIGGER team_limit_request_terminal_immutable BEFORE UPDATE ON team_limit_requests
WHEN OLD.state IN ('approved', 'denied')
BEGIN
  SELECT RAISE(ABORT, 'terminal team limit request is immutable');
END;

CREATE TRIGGER office_codes_immutable BEFORE UPDATE ON office_codes
WHEN NEW.organization_id <> OLD.organization_id OR NEW.code <> OLD.code
  OR NEW.office_id <> OLD.office_id OR NEW.issued_at <> OLD.issued_at
  OR (OLD.retired_at IS NOT NULL AND NEW.retired_at IS NOT OLD.retired_at)
BEGIN
  SELECT RAISE(ABORT, 'office code identity and retirement are immutable');
END;

CREATE TRIGGER office_codes_no_delete BEFORE DELETE ON office_codes
BEGIN
  SELECT RAISE(ABORT, 'office codes must be retained');
END;

CREATE TRIGGER reference_counters_monotonic BEFORE UPDATE ON reference_counters
WHEN NEW.organization_id <> OLD.organization_id OR NEW.scope_kind <> OLD.scope_kind
  OR NEW.scope_id <> OLD.scope_id OR NEW.entity_kind <> OLD.entity_kind
  OR NEW.last_number < OLD.last_number
BEGIN
  SELECT RAISE(ABORT, 'reference counter cannot decrease');
END;

CREATE TRIGGER office_task_counters_monotonic BEFORE UPDATE ON office_task_counters
WHEN NEW.organization_id <> OLD.organization_id OR NEW.office_code <> OLD.office_code
  OR NEW.last_number < OLD.last_number OR NEW.reserved_through < OLD.reserved_through
BEGIN
  SELECT RAISE(ABORT, 'office task counter cannot decrease');
END;

-- Universal reviews (TASK-92.1, ADR-0026, ADR-0028): office-numbered RV-<OFFICE_CODE><N>
-- reviews across code, doc, task, and artifact targets with immutable rounds, replies, and events.
CREATE TABLE office_review_counters (
  organization_id TEXT NOT NULL REFERENCES organizations(id) DEFERRABLE INITIALLY DEFERRED,
  office_id TEXT NOT NULL,
  office_code TEXT NOT NULL,
  next_number INTEGER NOT NULL CHECK (next_number >= 1),
  PRIMARY KEY (organization_id, office_code),
  FOREIGN KEY (organization_id, office_id) REFERENCES offices(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, office_code) REFERENCES office_codes(organization_id, code) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TRIGGER office_review_counters_monotonic BEFORE UPDATE ON office_review_counters
WHEN NEW.organization_id <> OLD.organization_id OR NEW.office_id <> OLD.office_id
  OR NEW.office_code <> OLD.office_code OR NEW.next_number < OLD.next_number
BEGIN
  SELECT RAISE(ABORT, 'office review counter cannot decrease');
END;

CREATE TABLE reviews (
  organization_id TEXT NOT NULL REFERENCES organizations(id),
  id TEXT NOT NULL,
  office_id TEXT NOT NULL,
  office_code TEXT NOT NULL,
  number INTEGER NOT NULL CHECK (number > 0),
  key TEXT GENERATED ALWAYS AS ('RV-' || office_code || number) VIRTUAL,
  schema_version INTEGER NOT NULL CHECK (schema_version = 1),
  revision INTEGER NOT NULL CHECK (revision >= 1),
  project_id TEXT,
  task_id TEXT,
  target_kind TEXT NOT NULL CHECK (target_kind IN ('code', 'doc', 'task', 'artifact')),
  repository_id TEXT,
  branch TEXT,
  target_ref TEXT,
  kind_slug TEXT NOT NULL CHECK (
    length(kind_slug) BETWEEN 1 AND 64
    AND kind_slug NOT GLOB '*[^a-z0-9-]*'
    AND substr(kind_slug, 1, 1) GLOB '[a-z0-9]'
    AND substr(kind_slug, -1, 1) GLOB '[a-z0-9]'
    AND instr(kind_slug, '--') = 0
  ),
  category_slug TEXT CHECK (category_slug IS NULL OR (
    length(category_slug) BETWEEN 1 AND 64
    AND category_slug NOT GLOB '*[^a-z0-9-]*'
    AND substr(category_slug, 1, 1) GLOB '[a-z0-9]'
    AND substr(category_slug, -1, 1) GLOB '[a-z0-9]'
    AND instr(category_slug, '--') = 0
  )),
  title TEXT NOT NULL CHECK (length(title) > 0),
  body_markdown TEXT NOT NULL DEFAULT '',
  independent INTEGER NOT NULL DEFAULT 0 CHECK (independent IN (0, 1)),
  status TEXT NOT NULL CHECK (status IN ('open', 'changes_requested', 'approved', 'closed')),
  current_round INTEGER NOT NULL CHECK (current_round >= 1),
  session_mode TEXT NOT NULL DEFAULT 'warm' CHECK (session_mode IN ('warm', 'fresh')),
  guidance_refs_json TEXT NOT NULL DEFAULT '[]' CHECK (
    json_valid(guidance_refs_json) AND json_type(guidance_refs_json) = 'array'
  ),
  criteria_json TEXT NOT NULL DEFAULT '[]' CHECK (
    json_valid(criteria_json) AND json_type(criteria_json) = 'array'
  ),
  closed_reason TEXT,
  created_by TEXT NOT NULL,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  closed_at TEXT,
  PRIMARY KEY (organization_id, id),
  UNIQUE (organization_id, office_code, number),
  CHECK ((status = 'closed') = (closed_at IS NOT NULL)),
  CHECK (status = 'closed' OR closed_reason IS NULL),
  CHECK (independent = 0 OR session_mode = 'fresh'),
  CHECK (
    (target_kind = 'code' AND repository_id IS NOT NULL AND branch IS NOT NULL AND length(branch) > 0 AND target_ref IS NULL)
    OR (target_kind = 'task' AND task_id IS NOT NULL AND repository_id IS NULL AND branch IS NULL AND target_ref IS NULL)
    OR (target_kind IN ('doc', 'artifact') AND target_ref IS NOT NULL AND length(target_ref) > 0 AND repository_id IS NULL AND branch IS NULL)
  ),
  FOREIGN KEY (organization_id, office_id) REFERENCES offices(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, office_code) REFERENCES office_codes(organization_id, code) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, project_id) REFERENCES projects(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, task_id) REFERENCES tasks(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, repository_id) REFERENCES repositories(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, created_by) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE review_rounds (
  organization_id TEXT NOT NULL REFERENCES organizations(id),
  review_id TEXT NOT NULL,
  round_number INTEGER NOT NULL CHECK (round_number >= 1),
  base_oid TEXT CHECK (base_oid IS NULL OR (length(base_oid) IN (40, 64) AND base_oid NOT GLOB '*[^0-9a-f]*')),
  head_oid TEXT CHECK (head_oid IS NULL OR (length(head_oid) IN (40, 64) AND head_oid NOT GLOB '*[^0-9a-f]*')),
  session_mode TEXT NOT NULL CHECK (session_mode IN ('warm', 'fresh')),
  submitted_by TEXT NOT NULL,
  submitted_at TEXT NOT NULL,
  note_markdown TEXT NOT NULL DEFAULT '',
  PRIMARY KEY (organization_id, review_id, round_number),
  CHECK ((base_oid IS NULL) = (head_oid IS NULL)),
  FOREIGN KEY (organization_id, review_id) REFERENCES reviews(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, submitted_by) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TRIGGER review_rounds_no_replace BEFORE INSERT ON review_rounds
WHEN EXISTS (
  SELECT 1 FROM review_rounds r
  WHERE r.organization_id = NEW.organization_id AND r.review_id = NEW.review_id AND r.round_number = NEW.round_number
)
BEGIN SELECT RAISE(ABORT, 'review rounds are immutable; submit a new round'); END;
CREATE TRIGGER review_rounds_no_update BEFORE UPDATE ON review_rounds
BEGIN SELECT RAISE(ABORT, 'review rounds are immutable; submit a new round'); END;
CREATE TRIGGER review_rounds_no_delete BEFORE DELETE ON review_rounds
BEGIN SELECT RAISE(ABORT, 'review round history must be retained'); END;

CREATE TABLE review_reviewers (
  organization_id TEXT NOT NULL REFERENCES organizations(id),
  review_id TEXT NOT NULL,
  round_number INTEGER NOT NULL CHECK (round_number >= 1),
  reviewer_id TEXT NOT NULL,
  routing TEXT NOT NULL CHECK (routing IN ('explicit', 'pool', 'single_agent')),
  team_id TEXT,
  session_mode TEXT NOT NULL CHECK (session_mode IN ('warm', 'fresh')),
  assigned_by TEXT NOT NULL,
  assigned_at TEXT NOT NULL,
  removed INTEGER NOT NULL DEFAULT 0 CHECK (removed IN (0, 1)),
  verdict TEXT CHECK (verdict IS NULL OR verdict IN ('approve', 'changes_requested', 'comment', 'incomplete')),
  summary_markdown TEXT NOT NULL DEFAULT '',
  finding_ids_json TEXT NOT NULL DEFAULT '[]' CHECK (
    json_valid(finding_ids_json) AND json_type(finding_ids_json) = 'array'
  ),
  attachment_ids_json TEXT NOT NULL DEFAULT '[]' CHECK (
    json_valid(attachment_ids_json) AND json_type(attachment_ids_json) = 'array'
  ),
  verdict_at TEXT,
  runtime_session_id TEXT,
  PRIMARY KEY (organization_id, review_id, round_number, reviewer_id),
  CHECK ((routing = 'pool') = (team_id IS NOT NULL)),
  CHECK ((verdict IS NULL) = (verdict_at IS NULL)),
  CHECK (verdict IS NOT NULL OR (summary_markdown = '' AND finding_ids_json = '[]' AND attachment_ids_json = '[]')),
  FOREIGN KEY (organization_id, review_id, round_number) REFERENCES review_rounds(organization_id, review_id, round_number) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, reviewer_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, assigned_by) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, team_id) REFERENCES teams(organization_id, id) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TRIGGER review_reviewers_independent_insert BEFORE INSERT ON review_reviewers
WHEN NEW.removed = 0
BEGIN
  SELECT RAISE(ABORT, 'independent review forbids assigning the author or round submitter as reviewer') WHERE EXISTS (
    SELECT 1 FROM reviews r
    WHERE r.organization_id = NEW.organization_id AND r.id = NEW.review_id
      AND r.independent = 1
      AND (
        r.created_by = NEW.reviewer_id
        OR EXISTS (
          SELECT 1 FROM review_rounds rd
          WHERE rd.organization_id = NEW.organization_id AND rd.review_id = NEW.review_id
            AND rd.round_number = NEW.round_number AND rd.submitted_by = NEW.reviewer_id
        )
      )
  );
END;
CREATE TRIGGER review_reviewers_independent_update BEFORE UPDATE OF organization_id, review_id, round_number, reviewer_id, removed ON review_reviewers
WHEN NEW.removed = 0
BEGIN
  SELECT RAISE(ABORT, 'independent review forbids assigning the author or round submitter as reviewer') WHERE EXISTS (
    SELECT 1 FROM reviews r
    WHERE r.organization_id = NEW.organization_id AND r.id = NEW.review_id
      AND r.independent = 1
      AND (
        r.created_by = NEW.reviewer_id
        OR EXISTS (
          SELECT 1 FROM review_rounds rd
          WHERE rd.organization_id = NEW.organization_id AND rd.review_id = NEW.review_id
            AND rd.round_number = NEW.round_number AND rd.submitted_by = NEW.reviewer_id
        )
      )
  );
END;
CREATE TRIGGER reviews_independent_after_insert AFTER INSERT ON reviews
WHEN NEW.independent = 1
BEGIN
  SELECT RAISE(ABORT, 'independent review forbids assigning the author or round submitter as reviewer') WHERE EXISTS (
    SELECT 1 FROM review_reviewers rr
    WHERE rr.organization_id = NEW.organization_id AND rr.review_id = NEW.id
      AND rr.removed = 0
      AND (
        rr.reviewer_id = NEW.created_by
        OR EXISTS (
          SELECT 1 FROM review_rounds rd
          WHERE rd.organization_id = NEW.organization_id AND rd.review_id = NEW.id
            AND rd.round_number = rr.round_number AND rd.submitted_by = rr.reviewer_id
        )
      )
  );
END;
CREATE TRIGGER reviews_independent_after_update AFTER UPDATE OF independent, created_by ON reviews
WHEN NEW.independent = 1
BEGIN
  SELECT RAISE(ABORT, 'independent review forbids assigning the author or round submitter as reviewer') WHERE EXISTS (
    SELECT 1 FROM review_reviewers rr
    WHERE rr.organization_id = NEW.organization_id AND rr.review_id = NEW.id
      AND rr.removed = 0
      AND (
        rr.reviewer_id = NEW.created_by
        OR EXISTS (
          SELECT 1 FROM review_rounds rd
          WHERE rd.organization_id = NEW.organization_id AND rd.review_id = NEW.id
            AND rd.round_number = rr.round_number AND rd.submitted_by = rr.reviewer_id
        )
      )
  );
END;
CREATE TRIGGER review_rounds_independent_after_insert AFTER INSERT ON review_rounds
BEGIN
  SELECT RAISE(ABORT, 'independent review forbids assigning the author or round submitter as reviewer') WHERE EXISTS (
    SELECT 1 FROM reviews r
    JOIN review_reviewers rr
      ON rr.organization_id = r.organization_id AND rr.review_id = r.id
    WHERE r.organization_id = NEW.organization_id AND r.id = NEW.review_id
      AND r.independent = 1 AND rr.round_number = NEW.round_number
      AND rr.removed = 0 AND rr.reviewer_id = NEW.submitted_by
  );
END;
CREATE TRIGGER review_rounds_independent_after_update AFTER UPDATE OF submitted_by ON review_rounds
BEGIN
  SELECT RAISE(ABORT, 'independent review forbids assigning the author or round submitter as reviewer') WHERE EXISTS (
    SELECT 1 FROM reviews r
    JOIN review_reviewers rr
      ON rr.organization_id = r.organization_id AND rr.review_id = r.id
    WHERE r.organization_id = NEW.organization_id AND r.id = NEW.review_id
      AND r.independent = 1 AND rr.round_number = NEW.round_number
      AND rr.removed = 0 AND rr.reviewer_id = NEW.submitted_by
  );
END;

CREATE TABLE review_findings (
  organization_id TEXT NOT NULL REFERENCES organizations(id),
  id TEXT NOT NULL,
  review_id TEXT NOT NULL,
  number INTEGER NOT NULL CHECK (number >= 1),
  round_number INTEGER NOT NULL CHECK (round_number >= 1),
  author_id TEXT NOT NULL,
  severity TEXT NOT NULL CHECK (severity IN ('blocker', 'major', 'minor', 'nit', 'question')),
  status TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'resolved', 'wont_fix')),
  anchor_kind TEXT NOT NULL DEFAULT 'general' CHECK (anchor_kind IN ('general', 'file_line', 'doc_section', 'checklist_item')),
  anchor_json TEXT NOT NULL CHECK (
    json_valid(anchor_json) AND json_type(anchor_json) = 'object'
    AND json_extract(anchor_json, '$.kind') = anchor_kind
  ),
  body_markdown TEXT NOT NULL CHECK (length(body_markdown) > 0),
  attachment_ids_json TEXT NOT NULL DEFAULT '[]' CHECK (
    json_valid(attachment_ids_json) AND json_type(attachment_ids_json) = 'array'
  ),
  resolved_by TEXT,
  resolved_at TEXT,
  resolved_in_round INTEGER CHECK (resolved_in_round IS NULL OR resolved_in_round >= 1),
  revision INTEGER NOT NULL DEFAULT 1 CHECK (revision >= 1),
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  PRIMARY KEY (organization_id, id),
  UNIQUE (organization_id, review_id, number),
  UNIQUE (organization_id, review_id, id),
  CHECK (
    (status = 'open' AND resolved_by IS NULL AND resolved_at IS NULL AND resolved_in_round IS NULL)
    OR (status IN ('resolved', 'wont_fix') AND resolved_by IS NOT NULL AND resolved_at IS NOT NULL AND resolved_in_round IS NOT NULL)
  ),
  FOREIGN KEY (organization_id, review_id, round_number) REFERENCES review_rounds(organization_id, review_id, round_number) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, author_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, resolved_by) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE review_finding_replies (
  organization_id TEXT NOT NULL REFERENCES organizations(id),
  id TEXT NOT NULL,
  finding_id TEXT NOT NULL,
  review_id TEXT NOT NULL,
  round_number INTEGER NOT NULL CHECK (round_number >= 1),
  author_id TEXT NOT NULL,
  body_markdown TEXT NOT NULL DEFAULT '',
  set_status TEXT CHECK (set_status IS NULL OR set_status IN ('open', 'resolved', 'wont_fix')),
  attachment_ids_json TEXT NOT NULL DEFAULT '[]' CHECK (
    json_valid(attachment_ids_json) AND json_type(attachment_ids_json) = 'array'
  ),
  created_at TEXT NOT NULL,
  PRIMARY KEY (organization_id, id),
  CHECK (length(body_markdown) > 0 OR set_status IS NOT NULL),
  FOREIGN KEY (organization_id, review_id, finding_id) REFERENCES review_findings(organization_id, review_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, review_id, round_number) REFERENCES review_rounds(organization_id, review_id, round_number) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, author_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TRIGGER review_finding_replies_no_replace BEFORE INSERT ON review_finding_replies
WHEN EXISTS (
  SELECT 1 FROM review_finding_replies r
  WHERE r.organization_id = NEW.organization_id AND r.id = NEW.id
)
BEGIN SELECT RAISE(ABORT, 'review finding replies are immutable'); END;
CREATE TRIGGER review_finding_replies_no_update BEFORE UPDATE ON review_finding_replies
BEGIN SELECT RAISE(ABORT, 'review finding replies are immutable'); END;
CREATE TRIGGER review_finding_replies_no_delete BEFORE DELETE ON review_finding_replies
BEGIN SELECT RAISE(ABORT, 'review finding replies must be retained'); END;

CREATE TABLE review_events (
  organization_id TEXT NOT NULL REFERENCES organizations(id),
  review_id TEXT NOT NULL,
  revision INTEGER NOT NULL CHECK (revision >= 1),
  event_type TEXT NOT NULL CHECK (length(event_type) > 0),
  actor_id TEXT NOT NULL,
  operation_id TEXT,
  payload_json TEXT NOT NULL CHECK (json_valid(payload_json) AND json_type(payload_json) = 'object'),
  payload_sha256 TEXT NOT NULL CHECK (length(payload_sha256) = 64 AND payload_sha256 NOT GLOB '*[^0-9a-f]*'),
  created_at TEXT NOT NULL,
  PRIMARY KEY (organization_id, review_id, revision),
  FOREIGN KEY (organization_id, review_id) REFERENCES reviews(organization_id, id) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (organization_id, actor_id) REFERENCES employees(organization_id, id) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TRIGGER review_events_no_replace BEFORE INSERT ON review_events
WHEN EXISTS (
  SELECT 1 FROM review_events e
  WHERE e.organization_id = NEW.organization_id AND e.review_id = NEW.review_id AND e.revision = NEW.revision
)
BEGIN SELECT RAISE(ABORT, 'review events are immutable; append a new revision'); END;
CREATE TRIGGER review_events_no_update BEFORE UPDATE ON review_events
BEGIN SELECT RAISE(ABORT, 'review events are immutable; append a new revision'); END;
CREATE TRIGGER review_events_no_delete BEFORE DELETE ON review_events
BEGIN SELECT RAISE(ABORT, 'review history must be retained'); END;

CREATE INDEX reviews_by_updated ON reviews(organization_id, updated_at DESC, id DESC);
CREATE INDEX reviews_by_project_status ON reviews(organization_id, project_id, status, updated_at DESC);
CREATE INDEX reviews_by_task ON reviews(organization_id, task_id, updated_at DESC);
CREATE INDEX reviews_by_creator ON reviews(organization_id, created_by, updated_at DESC);
CREATE INDEX review_reviewers_by_reviewer ON review_reviewers(organization_id, reviewer_id, removed, review_id, round_number);
CREATE INDEX review_findings_by_review_status ON review_findings(organization_id, review_id, status, number);
CREATE INDEX review_finding_replies_by_finding ON review_finding_replies(organization_id, finding_id, created_at, id);
CREATE INDEX review_events_by_actor ON review_events(organization_id, actor_id);
