-- The memory of the crew. It holds the words of the owner and the folders of the projects, so it is a file of its own,
-- closed to other users and to agents. Nothing in it is a login, a token, an e-mail address or an environment.
-- Times are seconds since 1970. Lists and objects are JSON, in the form of the types of `powercrew_core::crew`.

CREATE TABLE project (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    folder TEXT NOT NULL UNIQUE,            -- the clone of the owner, which is never changed
    home TEXT NOT NULL UNIQUE,              -- where the crew works: its own clone, requests and places
    origin TEXT NOT NULL,
    main TEXT NOT NULL,
    recipe TEXT,                            -- the last one on main without a mistake
    added INTEGER NOT NULL
) STRICT;

CREATE TABLE account (
    id INTEGER PRIMARY KEY,
    brand TEXT NOT NULL,                    -- Brand
    name TEXT NOT NULL,
    folder TEXT,                            -- null: the login that the program uses by itself
    share INTEGER NOT NULL DEFAULT 0,
    windows TEXT NOT NULL DEFAULT '[]',     -- [Window]
    read_at INTEGER,
    rests_until INTEGER,
    out TEXT,                               -- Out
    began INTEGER,
    UNIQUE (brand, name)
) STRICT;

CREATE TABLE request (
    id INTEGER PRIMARY KEY,
    project INTEGER NOT NULL REFERENCES project,
    work TEXT NOT NULL,                     -- Work
    title TEXT,
    understood TEXT,
    stage TEXT NOT NULL DEFAULT 'line',     -- Stage
    paused INTEGER NOT NULL DEFAULT 0,
    after INTEGER REFERENCES request,
    has_folder INTEGER NOT NULL DEFAULT 0,
    cleaned INTEGER NOT NULL DEFAULT 0,     -- over, and nothing left to do
    base_commit TEXT, base_tree TEXT,
    head_commit TEXT, head_tree TEXT,
    changed TEXT NOT NULL DEFAULT '[]',     -- [Change]
    unsaved TEXT NOT NULL DEFAULT '[]',
    talk_account INTEGER REFERENCES account,
    talk_session TEXT,
    any_account INTEGER NOT NULL DEFAULT 0,
    later TEXT,                             -- Later
    setbacks INTEGER NOT NULL DEFAULT 0,
    asked TEXT,                             -- StepKey
    allowed TEXT,
    unreviewed INTEGER NOT NULL DEFAULT 0,
    tries TEXT NOT NULL DEFAULT '{}',       -- Tries
    land_at INTEGER,
    sum TEXT,                               -- Sum. Written before the push, so that a push nobody saw can be found
    landed_commit TEXT, landed_tree TEXT, landed_at INTEGER,
    pull TEXT,                              -- the address of the pull request
    made_at INTEGER NOT NULL,
    since INTEGER NOT NULL                  -- since when its sentence on the phone is the same
) STRICT;
CREATE INDEX request_open ON request (cleaned, id);

CREATE TABLE round (
    id INTEGER PRIMARY KEY,                 -- its job is `job-round-<id>`. No number is used twice, so none is deleted
    request INTEGER NOT NULL REFERENCES request,
    account INTEGER NOT NULL REFERENCES account,
    role TEXT NOT NULL,                     -- Role
    session TEXT,                           -- the conversation, as soon as it has a name
    message TEXT,                           -- the uuid of what it was given. Null: it went on without a message
    began INTEGER NOT NULL,
    ended INTEGER,
    how TEXT,                               -- How
    worked INTEGER,                         -- seconds awake
    done INTEGER NOT NULL DEFAULT 0         -- the agent called `done`
) STRICT;
CREATE INDEX round_request ON round (request, id);

CREATE TABLE word (
    id INTEGER PRIMARY KEY,
    request INTEGER NOT NULL REFERENCES request,
    who TEXT NOT NULL,                      -- Who
    text TEXT NOT NULL,
    files TEXT NOT NULL DEFAULT '[]',       -- ids of `file`
    uuid TEXT NOT NULL UNIQUE,              -- made by the phone for the owner. That of the first word names the message
    round INTEGER REFERENCES round,         -- the one that was given it. Null: unheard. Those of agents have the one that said it
    at INTEGER NOT NULL
) STRICT;
CREATE INDEX word_request ON word (request, id);

CREATE TABLE step (
    id INTEGER PRIMARY KEY,                 -- its jobs are `job-step-<id>-<tries>`
    project INTEGER NOT NULL REFERENCES project,
    request INTEGER REFERENCES request,     -- null: the owner wants to play
    name TEXT NOT NULL,
    args TEXT NOT NULL,
    tree TEXT NOT NULL,
    tests TEXT NOT NULL,
    run TEXT,                               -- steps::Run, to find it again after a restart
    state TEXT NOT NULL,                    -- StepState
    failed TEXT NOT NULL DEFAULT '[]',
    note TEXT NOT NULL DEFAULT '',
    tries INTEGER NOT NULL DEFAULT 0,
    ran INTEGER,
    of INTEGER,
    files TEXT NOT NULL DEFAULT '[]',       -- ids of `file`
    began INTEGER,
    ended INTEGER,
    UNIQUE (request, name, args, tree, tests)
) STRICT;

CREATE TABLE verdict (
    request INTEGER NOT NULL REFERENCES request,
    tree TEXT NOT NULL,
    ok INTEGER NOT NULL,
    problems TEXT NOT NULL,
    PRIMARY KEY (request, tree)
) STRICT;

CREATE TABLE card (
    id INTEGER PRIMARY KEY,
    request INTEGER NOT NULL REFERENCES request,
    kind TEXT NOT NULL,                     -- CardKind
    made INTEGER NOT NULL,
    answer TEXT,
    answered INTEGER
) STRICT;
CREATE UNIQUE INDEX card_open ON card (request) WHERE answered IS NULL;

CREATE TABLE device (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    hash TEXT NOT NULL UNIQUE,              -- of the cookie
    push TEXT,                              -- Subscription
    paired INTEGER NOT NULL,
    seen INTEGER NOT NULL
) STRICT;

CREATE TABLE file (
    id TEXT PRIMARY KEY,                    -- also its name in the folder of files
    request INTEGER REFERENCES request,     -- null until the message that it belongs to has come
    kind TEXT NOT NULL,                     -- FileKind
    size INTEGER NOT NULL,
    at INTEGER NOT NULL
) STRICT;

-- Every touch on the phone, so that the same one sent again gets the same answer.
CREATE TABLE touch (
    once TEXT PRIMARY KEY,
    status INTEGER NOT NULL,
    answer TEXT NOT NULL,                   -- Done or No
    at INTEGER NOT NULL
) STRICT;

CREATE TABLE notice (
    id INTEGER PRIMARY KEY,
    kind TEXT NOT NULL,                     -- NoticeKind
    request INTEGER REFERENCES request,     -- null: about the computer or an account
    card INTEGER REFERENCES card,
    made INTEGER NOT NULL,
    hold_until INTEGER,
    sent INTEGER,
    dropped INTEGER NOT NULL DEFAULT 0
) STRICT;
