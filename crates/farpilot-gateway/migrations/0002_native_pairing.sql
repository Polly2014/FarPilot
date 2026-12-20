ALTER TABLE pairing_tokens ADD COLUMN native INTEGER NOT NULL DEFAULT 0 CHECK (native IN (0, 1));
ALTER TABLE devices ADD COLUMN native_host_id TEXT REFERENCES hosts(id);
