CREATE TABLE IF NOT EXISTS links(
    id INTEGER PRIMARY KEY,
    collection TEXT NOT NULL,
    stem TEXT NOT NULL,
    role TEXT NOT NULL,
    metadata TEXT,
    owner INTEGER NOT NULL,
    target INTEGER NOT NULL,
    status TEXT NOT NULL DEFAULT 'single'
);
CREATE INDEX IF NOT EXISTS by_stem ON links(collection,stem);
CREATE INDEX IF NOT EXISTS by_owner ON links(owner);
CREATE TABLE IF NOT EXISTS audio_quality(
    file INTEGER PRIMARY KEY REFERENCES assets(id),
    version INTEGER NOT NULL, identity TEXT, report TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS by_audio_input ON audio_quality(identity,version);
CREATE TRIGGER IF NOT EXISTS invalidate_audio AFTER UPDATE OF bytes ON assets
WHEN old.bytes != new.bytes BEGIN
    DELETE FROM audio_quality WHERE file=new.id;
END;
CREATE TABLE IF NOT EXISTS preferences(owner INTEGER PRIMARY KEY, target INTEGER NOT NULL);
CREATE VIEW IF NOT EXISTS captures AS
    SELECT o.id, o.collection, a.path, a.kind, a.bytes, o.tags
    FROM links l JOIN assets a ON a.id=l.target JOIN assets o ON o.id=l.owner
    WHERE l.id=l.owner AND a.kind!='sidecar';
CREATE TABLE IF NOT EXISTS jobs(
    id INTEGER PRIMARY KEY, collection TEXT NOT NULL, root TEXT NOT NULL,
    manifest TEXT NOT NULL, state TEXT NOT NULL, error TEXT
);
CREATE TABLE IF NOT EXISTS ingest_sources(
    collection TEXT PRIMARY KEY, root TEXT NOT NULL UNIQUE,
    online INTEGER NOT NULL DEFAULT 0, checked INTEGER
);
CREATE TABLE IF NOT EXISTS ingest_jobs(
    id INTEGER PRIMARY KEY, collection TEXT NOT NULL REFERENCES ingest_sources(collection),
    path TEXT NOT NULL, digest TEXT NOT NULL, priority INTEGER NOT NULL,
    state TEXT NOT NULL DEFAULT 'queued', stage TEXT NOT NULL DEFAULT 'verify',
    asset INTEGER, updated INTEGER NOT NULL DEFAULT (unixepoch()),
    UNIQUE(collection,path)
);
CREATE INDEX IF NOT EXISTS ingest_pending ON ingest_jobs(collection,state,priority,id);
CREATE TABLE IF NOT EXISTS notification_receipts(
    destination TEXT PRIMARY KEY, fingerprint TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS ingest_staging(
    cache TEXT PRIMARY KEY, name TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS moments(
    id INTEGER PRIMARY KEY AUTOINCREMENT, asset INTEGER NOT NULL, start_ms INTEGER NOT NULL,
    end_ms INTEGER NOT NULL, transcript TEXT NOT NULL, labels TEXT NOT NULL,
    preview BLOB NOT NULL, embedding BLOB NOT NULL, model TEXT NOT NULL,
    UNIQUE(asset,start_ms)
);
CREATE TABLE IF NOT EXISTS exports(
    asset INTEGER PRIMARY KEY, digest TEXT NOT NULL, image BLOB NOT NULL
);
CREATE TABLE IF NOT EXISTS picks(
    id INTEGER PRIMARY KEY AUTOINCREMENT, board TEXT NOT NULL,
    asset INTEGER NOT NULL, start_ms INTEGER NOT NULL, end_ms INTEGER NOT NULL,
    UNIQUE(board,asset,start_ms,end_ms)
);
CREATE VIEW IF NOT EXISTS indexed_media AS
    SELECT c.*, m.id AS moment_id,m.start_ms,m.end_ms,l.metadata,
        e.digest FROM captures c JOIN moments m ON m.asset=c.id
        JOIN links target ON target.id=c.id JOIN links l ON l.id=target.target
        LEFT JOIN exports e ON e.asset=c.id WHERE l.role!='raw';
CREATE TRIGGER IF NOT EXISTS invalidate_replaced AFTER UPDATE OF bytes ON assets
WHEN old.bytes != new.bytes BEGIN
    UPDATE links SET metadata=NULL WHERE id=new.id;
    DELETE FROM moments WHERE asset=(SELECT owner FROM links WHERE id=new.id)
        AND NOT EXISTS(SELECT 1 FROM exports WHERE asset=new.id);
END;
CREATE TABLE IF NOT EXISTS ideas(
    id INTEGER PRIMARY KEY AUTOINCREMENT, created INTEGER NOT NULL DEFAULT (unixepoch()),
    brief TEXT NOT NULL, feedback TEXT NOT NULL DEFAULT ''
);
CREATE TABLE IF NOT EXISTS speech(
    asset INTEGER PRIMARY KEY, cues TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS scenes(
    moment INTEGER PRIMARY KEY, label TEXT NOT NULL, quality REAL NOT NULL
);
CREATE TRIGGER IF NOT EXISTS clean_analysis AFTER DELETE ON moments BEGIN
    DELETE FROM speech WHERE asset=old.asset;
    DELETE FROM scenes WHERE moment=old.id;
END;
CREATE TRIGGER IF NOT EXISTS invalidate_analysis AFTER UPDATE OF embedding ON moments BEGIN
    DELETE FROM speech WHERE asset=old.asset;
    DELETE FROM scenes WHERE moment=old.id;
END;

CREATE TABLE IF NOT EXISTS trips (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    offset_minutes INTEGER NOT NULL,
    cover INTEGER,
    version INTEGER NOT NULL DEFAULT 1
);
CREATE TABLE IF NOT EXISTS trip_sources (
    collection TEXT PRIMARY KEY,
    trip INTEGER NOT NULL REFERENCES trips(id)
);
CREATE INDEX IF NOT EXISTS by_trip ON trip_sources(trip);

CREATE TABLE IF NOT EXISTS publication_journals (
    trip INTEGER PRIMARY KEY REFERENCES trips(id),
    revision INTEGER NOT NULL,
    document TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS event_clocks(
    trip INTEGER NOT NULL REFERENCES trips(id),
    collection TEXT NOT NULL, camera TEXT NOT NULL,
    seconds INTEGER NOT NULL,
    PRIMARY KEY(trip,collection,camera)
);
CREATE TABLE IF NOT EXISTS event_edits(
    trip INTEGER NOT NULL REFERENCES trips(id),
    asset INTEGER NOT NULL, name TEXT, boundary INTEGER,
    PRIMARY KEY(trip,asset)
);
CREATE TABLE IF NOT EXISTS event_labels(
    trip INTEGER NOT NULL REFERENCES trips(id),
    asset INTEGER NOT NULL, kind TEXT NOT NULL,
    value TEXT, confidence REAL,
    PRIMARY KEY(trip,asset,kind)
);
CREATE INDEX IF NOT EXISTS by_label_asset ON event_labels(asset);
CREATE TABLE IF NOT EXISTS event_companions(
    sighting INTEGER NOT NULL, companion INTEGER NOT NULL,
    PRIMARY KEY(sighting, companion)
);
CREATE TRIGGER IF NOT EXISTS forget_labels AFTER DELETE ON moments BEGIN
    DELETE FROM event_labels WHERE asset=old.asset;
END;
DROP TRIGGER IF EXISTS replace_labels;
CREATE TRIGGER IF NOT EXISTS replace_visual_labels AFTER UPDATE OF embedding,preview ON moments
WHEN old.embedding != new.embedding OR old.preview != new.preview BEGIN
    DELETE FROM event_labels WHERE asset=old.asset;
END;

CREATE TABLE IF NOT EXISTS cull_rows(
    trip INTEGER NOT NULL, asset INTEGER NOT NULL, info TEXT NOT NULL,
    decision TEXT, valid INTEGER NOT NULL DEFAULT 1,
    version INTEGER NOT NULL DEFAULT (abs(random() % 1000000000000) + 1),
    PRIMARY KEY(trip,asset)
);
CREATE TRIGGER IF NOT EXISTS forget_cull AFTER DELETE ON moments BEGIN
    DELETE FROM cull_rows WHERE asset=old.asset;
END;
CREATE TRIGGER IF NOT EXISTS replace_cull AFTER UPDATE OF embedding ON moments BEGIN
    UPDATE cull_rows SET valid=0, version=version+1 WHERE asset=old.asset AND valid=1;
END;
CREATE VIEW IF NOT EXISTS trip_culls AS
    SELECT r.* FROM cull_rows r JOIN assets a ON r.asset=a.id
    JOIN trip_sources s ON s.collection=a.collection AND s.trip=r.trip WHERE r.valid=1;

CREATE TABLE IF NOT EXISTS studio_identity(
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    namespace TEXT NOT NULL
);
INSERT OR IGNORE INTO studio_identity VALUES(1,lower(hex(randomblob(16))));

CREATE TABLE IF NOT EXISTS projects(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    trip INTEGER NOT NULL REFERENCES trips(id),
    kind TEXT NOT NULL, title TEXT NOT NULL, goal TEXT NOT NULL,
    source TEXT NOT NULL, assets TEXT NOT NULL, version INTEGER NOT NULL DEFAULT 1,
    modified INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE INDEX IF NOT EXISTS by_project_trip ON projects(trip,modified);
CREATE TABLE IF NOT EXISTS project_timelines(
    project INTEGER NOT NULL REFERENCES projects(id),
    version INTEGER NOT NULL,
    created INTEGER NOT NULL DEFAULT (unixepoch()),
    document TEXT NOT NULL,
    PRIMARY KEY(project,version)
);
CREATE TABLE IF NOT EXISTS timeline_notes(
    id INTEGER PRIMARY KEY,
    project INTEGER NOT NULL,
    version INTEGER NOT NULL,
    frame INTEGER NOT NULL CHECK(frame >= 0),
    body TEXT NOT NULL,
    FOREIGN KEY(project,version) REFERENCES project_timelines(project,version)
);
CREATE INDEX IF NOT EXISTS by_timeline ON timeline_notes(project,version,frame);
CREATE TABLE IF NOT EXISTS project_outputs(
    project INTEGER NOT NULL REFERENCES projects(id),
    family TEXT NOT NULL,
    PRIMARY KEY(project,family)
);

CREATE TABLE IF NOT EXISTS lightroom_links (
    trip INTEGER PRIMARY KEY REFERENCES trips(id),
    version INTEGER NOT NULL,
    catalog TEXT NOT NULL,
    album TEXT NOT NULL,
    minutes INTEGER NOT NULL,
    stars INTEGER NOT NULL,
    quality INTEGER NOT NULL,
    attempt INTEGER,
    success INTEGER,
    report TEXT
);
CREATE TABLE IF NOT EXISTS lightroom_revisions (
    trip INTEGER NOT NULL REFERENCES trips(id),
    photo TEXT NOT NULL,
    revision TEXT NOT NULL,
    PRIMARY KEY (trip, photo)
);
