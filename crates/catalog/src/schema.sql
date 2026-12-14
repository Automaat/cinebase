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
CREATE TABLE IF NOT EXISTS preferences(owner INTEGER PRIMARY KEY, target INTEGER NOT NULL);
CREATE VIEW IF NOT EXISTS captures AS
    SELECT o.id, o.collection, a.path, a.kind, a.bytes, o.tags
    FROM links l JOIN assets a ON a.id=l.target JOIN assets o ON o.id=l.owner
    WHERE l.id=l.owner AND a.kind!='sidecar';
CREATE TABLE IF NOT EXISTS jobs(
    id INTEGER PRIMARY KEY, collection TEXT NOT NULL, root TEXT NOT NULL,
    manifest TEXT NOT NULL, state TEXT NOT NULL, error TEXT
);
CREATE TABLE IF NOT EXISTS moments(
    id INTEGER PRIMARY KEY AUTOINCREMENT, asset INTEGER NOT NULL, start_ms INTEGER NOT NULL,
    end_ms INTEGER NOT NULL, transcript TEXT NOT NULL, labels TEXT NOT NULL,
    preview BLOB NOT NULL, embedding BLOB NOT NULL, model TEXT NOT NULL,
    UNIQUE(asset,start_ms)
);
CREATE TRIGGER IF NOT EXISTS invalidate_replaced AFTER UPDATE OF bytes ON assets
WHEN old.bytes != new.bytes BEGIN
    UPDATE links SET metadata=NULL WHERE id=new.id;
    DELETE FROM moments WHERE asset=(SELECT owner FROM links WHERE id=new.id);
END;
