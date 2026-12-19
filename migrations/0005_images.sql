CREATE TABLE images (
    key TEXT PRIMARY KEY,
    mime TEXT NOT NULL,
    body BLOB NOT NULL
);
CREATE TABLE entry_images (
    entry_id INTEGER NOT NULL REFERENCES entries(id) ON DELETE CASCADE,
    image_key TEXT NOT NULL REFERENCES images(key),
    PRIMARY KEY (entry_id, image_key)
);
CREATE INDEX entry_images_key ON entry_images(image_key);

CREATE TRIGGER remove_unused_image AFTER DELETE ON entry_images
WHEN NOT EXISTS (SELECT 1 FROM entry_images WHERE image_key = OLD.image_key)
BEGIN
    DELETE FROM images WHERE key = OLD.image_key;
END;
