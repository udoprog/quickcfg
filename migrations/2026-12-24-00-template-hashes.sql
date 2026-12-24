-- Handlebars templates are compared by what they render, so nothing uses these
-- any more.
DELETE FROM hashes WHERE id GLOB 'copy-template/*';
