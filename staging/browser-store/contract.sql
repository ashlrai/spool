-- Review contract for a fresh private schema. No runtime migration or privileges.
-- A new invitation needs a new ID and empty storage. The browser cannot write this row.
CREATE TABLE spool_browser.invitation (
  singleton integer NOT NULL DEFAULT 1 UNIQUE CHECK (singleton = 1),
  invitation_id text PRIMARY KEY CHECK (length(invitation_id) = 32),
  project_id text NOT NULL CHECK (length(project_id) BETWEEN 1 AND 128),
  origin text NOT NULL CHECK (length(origin) BETWEEN 1 AND 261),
  github_id text NOT NULL CHECK (length(github_id) BETWEEN 1 AND 16),
  until_at bigint NOT NULL CHECK (until_at BETWEEN 1 AND 9999999999),
  revoked_at bigint,
  UNIQUE (invitation_id, github_id)
);

CREATE TABLE spool_browser.owner_profile (
  invitation_id text PRIMARY KEY,
  github_id text NOT NULL,
  user_id text NOT NULL CHECK (length(user_id) = 26),
  login text NOT NULL CHECK (length(login) BETWEEN 1 AND 128),
  name text NOT NULL CHECK (length(name) <= 512),
  FOREIGN KEY (invitation_id, github_id) REFERENCES spool_browser.invitation (invitation_id, github_id),
  UNIQUE (invitation_id, user_id)
);

CREATE TABLE spool_browser.oauth_states (
  invitation_id text NOT NULL REFERENCES spool_browser.invitation (invitation_id),
  state_hash text NOT NULL CHECK (length(state_hash) = 64),
  verifier text NOT NULL CHECK (length(verifier) = 43),
  expires_at bigint NOT NULL CHECK (expires_at BETWEEN 1 AND 9999999999),
  PRIMARY KEY (invitation_id, state_hash)
);

CREATE TABLE spool_browser.sessions (
  invitation_id text NOT NULL,
  user_id text NOT NULL,
  session_hash text NOT NULL CHECK (length(session_hash) = 64),
  expires_at bigint NOT NULL CHECK (expires_at BETWEEN 1 AND 9999999999),
  PRIMARY KEY (invitation_id, session_hash),
  FOREIGN KEY (invitation_id, user_id) REFERENCES spool_browser.owner_profile (invitation_id, user_id)
);

-- Slots cap the whole invitation, including a stream of distinct addresses.
CREATE TABLE spool_browser.rate_limits (
  invitation_id text NOT NULL REFERENCES spool_browser.invitation (invitation_id),
  slot integer NOT NULL CHECK (slot BETWEEN 0 AND 4095),
  bucket_hash text NOT NULL CHECK (length(bucket_hash) = 64),
  window_start bigint NOT NULL CHECK (window_start >= 0 AND window_start % 60000 = 0),
  hits integer NOT NULL CHECK (hits BETWEEN 1 AND 31),
  PRIMARY KEY (invitation_id, slot),
  UNIQUE (invitation_id, bucket_hash)
);
