-- Where an upgrade read the old computer's data: 'guest' booted it and
-- archived from inside, 'disk' read its disk from a reader computer without
-- booting it. A repeated rebuild from disk is recognized by it.
ALTER TABLE computer_upgrades ADD COLUMN source TEXT NOT NULL DEFAULT 'guest' CHECK (source IN ('guest', 'disk'));
