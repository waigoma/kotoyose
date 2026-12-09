SELECT pg_advisory_xact_lock(hashtextextended('kotoyose-schema', 0));
            DO $$
            BEGIN
                IF EXISTS (SELECT 1 FROM pg_namespace WHERE nspname = 'harness')
                   AND NOT EXISTS (SELECT 1 FROM pg_namespace WHERE nspname = 'kotoyose') THEN
                    ALTER SCHEMA harness RENAME TO kotoyose;
                END IF;
            END
            $$;
            CREATE SCHEMA IF NOT EXISTS kotoyose;
            CREATE TABLE IF NOT EXISTS kotoyose.session_titles (
                conversation_key TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
            );
            CREATE TABLE IF NOT EXISTS kotoyose.session_settings (
                conversation_key TEXT PRIMARY KEY,
                cwd TEXT,
                reasoning_effort TEXT,
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
            );
            ALTER TABLE kotoyose.session_settings
                ADD COLUMN IF NOT EXISTS project TEXT,
                ADD COLUMN IF NOT EXISTS alias TEXT,
                ADD COLUMN IF NOT EXISTS model TEXT,
                ADD COLUMN IF NOT EXISTS toolset TEXT,
                ADD COLUMN IF NOT EXISTS place TEXT,
                ADD COLUMN IF NOT EXISTS approval TEXT,
                ADD COLUMN IF NOT EXISTS approval_grants TEXT[] NOT NULL DEFAULT '{}',
                ADD COLUMN IF NOT EXISTS cwd_used_at TIMESTAMPTZ,
                ADD COLUMN IF NOT EXISTS connection TEXT;
            CREATE TABLE IF NOT EXISTS kotoyose.sessions (
                conversation_key  TEXT PRIMARY KEY,
                claude_session_id TEXT NOT NULL,
                provider          TEXT NOT NULL DEFAULT 'claude',
                runtime_session_id TEXT,
                model             TEXT NOT NULL,
                created_at        TIMESTAMPTZ DEFAULT NOW(),
                last_used_at      TIMESTAMPTZ DEFAULT NOW(),
                metadata          JSONB DEFAULT '{}'::jsonb
            );
            CREATE INDEX IF NOT EXISTS sessions_last_used
                ON kotoyose.sessions (last_used_at DESC);

            CREATE TABLE IF NOT EXISTS kotoyose.interactions (
                id                BIGSERIAL PRIMARY KEY,
                request_id        TEXT NOT NULL UNIQUE,
                conversation_key  TEXT,
                claude_session_id TEXT,
                provider          TEXT NOT NULL DEFAULT 'claude',
                runtime_session_id TEXT,
                model             TEXT NOT NULL,
                source            TEXT,
                received_at       TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                completed_at      TIMESTAMPTZ,
                duration_ms       INTEGER,
                prompt            TEXT NOT NULL,
                response          TEXT,
                prompt_chars      INTEGER NOT NULL,
                response_chars    INTEGER,
                tokens_in         INTEGER,
                tokens_out        INTEGER,
                tokens_source     TEXT,
                streamed          BOOLEAN NOT NULL DEFAULT FALSE,
                session_event     TEXT,
                status            TEXT NOT NULL CHECK (status IN ('completed', 'failed', 'in_progress')),
                error_message     TEXT,
                metadata          JSONB NOT NULL DEFAULT '{}'::jsonb
            );
            CREATE INDEX IF NOT EXISTS idx_interactions_received_at
                ON kotoyose.interactions (received_at DESC);
            CREATE INDEX IF NOT EXISTS idx_interactions_conv_key
                ON kotoyose.interactions (conversation_key, received_at DESC);
            CREATE INDEX IF NOT EXISTS idx_interactions_model
                ON kotoyose.interactions (model, received_at DESC);
            CREATE INDEX IF NOT EXISTS idx_interactions_source
                ON kotoyose.interactions (source, received_at DESC);

            CREATE INDEX IF NOT EXISTS idx_interactions_completed_id
                ON kotoyose.interactions (completed_at ASC, id ASC)
                WHERE completed_at IS NOT NULL;

            CREATE TABLE IF NOT EXISTS kotoyose.session_import_files (
                source_kind TEXT NOT NULL,
                source_machine TEXT NOT NULL,
                path_hash TEXT NOT NULL,
                file_mtime_ns BIGINT NOT NULL,
                file_size BIGINT NOT NULL,
                last_turn_index INTEGER NOT NULL DEFAULT -1,
                imported_count INTEGER NOT NULL DEFAULT 0,
                skipped_count INTEGER NOT NULL DEFAULT 0,
                last_imported_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                PRIMARY KEY (source_kind, source_machine, path_hash)
            );
            CREATE TABLE IF NOT EXISTS kotoyose.session_import_runs (
                run_id TEXT PRIMARY KEY,
                source_kind TEXT NOT NULL,
                source_machine TEXT NOT NULL,
                dry_run BOOLEAN NOT NULL DEFAULT FALSE,
                origin_hint TEXT,
                since TEXT,
                files_scanned INTEGER NOT NULL DEFAULT 0,
                files_skipped_unchanged INTEGER NOT NULL DEFAULT 0,
                sessions_detected INTEGER NOT NULL DEFAULT 0,
                turns_extracted INTEGER NOT NULL DEFAULT 0,
                turns_imported INTEGER NOT NULL DEFAULT 0,
                turns_skipped_duplicate INTEGER NOT NULL DEFAULT 0,
                turns_skipped_since INTEGER NOT NULL DEFAULT 0,
                redactions_count INTEGER NOT NULL DEFAULT 0,
                truncations_count INTEGER NOT NULL DEFAULT 0,
                errors JSONB NOT NULL DEFAULT '[]'::jsonb,
                started_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                completed_at TIMESTAMPTZ
            );
            CREATE INDEX IF NOT EXISTS idx_session_import_runs_started_at
                ON kotoyose.session_import_runs (started_at DESC);

            CREATE TABLE IF NOT EXISTS kotoyose.interaction_events (
                id             BIGSERIAL PRIMARY KEY,
                interaction_id BIGINT NOT NULL
                               REFERENCES kotoyose.interactions(id) ON DELETE CASCADE,
                seq            INT NOT NULL,
                ts             TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                kind           TEXT NOT NULL,
                tool_name      TEXT,
                summary        TEXT,
                payload        JSONB
            );
            CREATE UNIQUE INDEX IF NOT EXISTS idx_interaction_events_interaction_seq
                ON kotoyose.interaction_events (interaction_id, seq);

            -- NOTE: must stay in sync with the legacy session store PostgresSessionStore.create_schema
            CREATE TABLE IF NOT EXISTS kotoyose.claude_session_store (
                project_key  TEXT NOT NULL,
                session_id   TEXT NOT NULL,
                subpath      TEXT NOT NULL DEFAULT '',
                seq          BIGSERIAL,
                entry        JSONB NOT NULL,
                mtime        BIGINT NOT NULL,
                PRIMARY KEY (project_key, session_id, subpath, seq)
            );
            CREATE INDEX IF NOT EXISTS claude_session_store_list_idx
                ON kotoyose.claude_session_store (project_key, session_id)
                WHERE subpath = '';

ALTER TABLE kotoyose.interactions
            ADD COLUMN IF NOT EXISTS claude_session_id TEXT;

ALTER TABLE kotoyose.sessions
            ADD COLUMN IF NOT EXISTS provider TEXT NOT NULL DEFAULT 'claude';

ALTER TABLE kotoyose.sessions
            ADD COLUMN IF NOT EXISTS runtime_session_id TEXT;

ALTER TABLE kotoyose.interactions
            ADD COLUMN IF NOT EXISTS provider TEXT NOT NULL DEFAULT 'claude';

ALTER TABLE kotoyose.interactions
            ADD COLUMN IF NOT EXISTS runtime_session_id TEXT;

UPDATE kotoyose.sessions
            SET runtime_session_id = claude_session_id
            WHERE runtime_session_id IS NULL;

UPDATE kotoyose.interactions
            SET runtime_session_id = claude_session_id
            WHERE runtime_session_id IS NULL
              AND claude_session_id IS NOT NULL;

ALTER TABLE kotoyose.interactions
            ADD COLUMN IF NOT EXISTS deleted_at TIMESTAMPTZ;

CREATE INDEX IF NOT EXISTS idx_interactions_visible_session
                ON kotoyose.interactions (conversation_key, claude_session_id, received_at DESC)
                WHERE deleted_at IS NULL;

CREATE TABLE IF NOT EXISTS kotoyose.api_keys (
    id bigserial PRIMARY KEY,
    name text NOT NULL UNIQUE,
    caller text,
    key_hash text NOT NULL UNIQUE,
    prefix text NOT NULL,
    last4 text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    last_used_at timestamptz,
    revoked_at timestamptz
);

ALTER TABLE kotoyose.interactions ADD COLUMN IF NOT EXISTS api_key_name TEXT;
CREATE INDEX IF NOT EXISTS idx_interactions_key_session ON kotoyose.interactions (conversation_key, api_key_name, received_at);
CREATE INDEX IF NOT EXISTS idx_interactions_delegation_task
    ON kotoyose.interactions ((metadata->>'delegation_task_id'));
CREATE INDEX IF NOT EXISTS idx_interactions_parent_conversation
    ON kotoyose.interactions (api_key_name, (metadata->>'parent_conversation_key'));
CREATE TABLE IF NOT EXISTS kotoyose.library_documents (
    kind text NOT NULL CHECK (kind IN ('prompts', 'skills')),
    name text NOT NULL,
    path text NOT NULL DEFAULT '',
    content text NOT NULL,
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (kind, name, path)
);
-- バイナリのファイルは content_bytes に生のバイトで保存する (content は空文字)。
ALTER TABLE kotoyose.library_documents ADD COLUMN IF NOT EXISTS content_bytes bytea;

-- pool の実行経路は候補の確定まで未解決。
ALTER TABLE kotoyose.interactions ALTER COLUMN provider DROP NOT NULL;

CREATE TABLE IF NOT EXISTS kotoyose.projects (
    name TEXT PRIMARY KEY,
    label TEXT NOT NULL,
    place TEXT NOT NULL,
    folder TEXT NOT NULL,
    engine TEXT,
    toolset TEXT,
    approval TEXT,
    pinned BOOLEAN NOT NULL DEFAULT FALSE,
    position INT NOT NULL DEFAULT 0,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
-- engine 列は 2.2 で廃止 (読まない)。モデル参照は model 列に持つ。
ALTER TABLE kotoyose.projects
    ADD COLUMN IF NOT EXISTS model TEXT,
    ADD COLUMN IF NOT EXISTS effort TEXT;

CREATE TABLE IF NOT EXISTS kotoyose.tags (
    kind TEXT NOT NULL,
    name TEXT NOT NULL,
    tag TEXT NOT NULL,
    PRIMARY KEY (kind, name, tag)
);

CREATE INDEX IF NOT EXISTS session_settings_place ON kotoyose.session_settings (place);

CREATE TABLE IF NOT EXISTS kotoyose.library_sources (
    id text PRIMARY KEY,
    record jsonb NOT NULL,
    updated_at timestamptz NOT NULL DEFAULT now()
);
