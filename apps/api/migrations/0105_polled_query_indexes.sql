-- Partial indexes for queries polled by the scheduler, pump loops, and bot list,
-- plus a single-row version counter so the shared bots WebSocket feed skips
-- commits that cannot change the bot list.

CREATE INDEX turns_cancelling ON turns (id)
    WHERE status = 'cancelling';

CREATE INDEX turns_active_or_waiting ON turns (bot_id)
    WHERE status IN ('preparing', 'sending', 'running', 'cancelling', 'waiting');

CREATE INDEX bot_events_bot_updated ON bot_events (bot_id, seq)
    WHERE kind = 'bot.updated';

CREATE INDEX social_deliveries_pending ON social_deliveries (bot_id, connection_id)
    WHERE status = 'pending';

CREATE INDEX social_deliveries_turn ON social_deliveries (turn_id)
    WHERE turn_id IS NOT NULL;

CREATE INDEX guest_job_outputs_unpruned ON guest_job_outputs (job_id)
    WHERE NOT pruned;

CREATE INDEX outgoing_drafts_bot_pending ON outgoing_drafts (bot_id, created_at, id)
    WHERE status = 'pending';

CREATE INDEX computer_handoffs_bot_pending ON computer_handoffs (bot_id)
    WHERE status = 'pending';

CREATE INDEX computer_handoffs_bot_taken ON computer_handoffs (bot_id)
    WHERE status = 'taken';

CREATE TABLE bot_list_state (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    version INTEGER NOT NULL DEFAULT 0
) STRICT;

INSERT INTO bot_list_state (id, version) VALUES (1, 0);

CREATE TRIGGER bot_list_bots_insert AFTER INSERT ON bots BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER bot_list_bots_delete AFTER DELETE ON bots BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER bot_list_bots_update AFTER UPDATE OF
    name, status, deleted_at, selected_provider_id, cancel_pending,
    category_id, muted, avatar_shape, avatar_color
    ON bots BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;

CREATE TRIGGER bot_list_conversations_insert AFTER INSERT ON conversations BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER bot_list_conversations_delete AFTER DELETE ON conversations BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER bot_list_conversations_update AFTER UPDATE OF
    read_item_seq, read_text_bytes, marked_unread, last_turn_no
    ON conversations BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;

CREATE TRIGGER bot_list_items_insert AFTER INSERT ON items BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER bot_list_items_delete AFTER DELETE ON items BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER bot_list_items_update AFTER UPDATE OF text, hidden, silent ON items BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;

CREATE TRIGGER bot_list_turns_insert AFTER INSERT ON turns BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER bot_list_turns_delete AFTER DELETE ON turns BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER bot_list_turns_update AFTER UPDATE OF bot_id, status, started_at ON turns BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;

CREATE TRIGGER bot_list_turn_steers_insert AFTER INSERT ON turn_steers BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER bot_list_turn_steers_delete AFTER DELETE ON turn_steers BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER bot_list_turn_steers_update AFTER UPDATE OF status ON turn_steers BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;

CREATE TRIGGER bot_list_watchers_insert AFTER INSERT ON watchers BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER bot_list_watchers_delete AFTER DELETE ON watchers BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER bot_list_watchers_update AFTER UPDATE OF status ON watchers BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;

CREATE TRIGGER bot_list_owner_questions_insert AFTER INSERT ON owner_questions BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER bot_list_owner_questions_delete AFTER DELETE ON owner_questions BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER bot_list_owner_questions_update AFTER UPDATE OF status, kind, title ON owner_questions BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;

CREATE TRIGGER bot_list_computer_handoffs_insert AFTER INSERT ON computer_handoffs BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER bot_list_computer_handoffs_delete AFTER DELETE ON computer_handoffs BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER bot_list_computer_handoffs_update AFTER UPDATE OF status, reason, taken_at ON computer_handoffs BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;

CREATE TRIGGER bot_list_skill_installs_insert AFTER INSERT ON skill_installs BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER bot_list_skill_installs_delete AFTER DELETE ON skill_installs BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER bot_list_skill_installs_update AFTER UPDATE OF status, name ON skill_installs BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;

CREATE TRIGGER bot_list_secret_requests_insert AFTER INSERT ON secret_requests BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER bot_list_secret_requests_delete AFTER DELETE ON secret_requests BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER bot_list_secret_requests_update AFTER UPDATE OF status, reason ON secret_requests BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;

CREATE TRIGGER bot_list_social_setups_insert AFTER INSERT ON social_setups BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER bot_list_social_setups_delete AFTER DELETE ON social_setups BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER bot_list_social_setups_update AFTER UPDATE OF status, provider ON social_setups BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;

CREATE TRIGGER bot_list_outgoing_drafts_insert AFTER INSERT ON outgoing_drafts BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER bot_list_outgoing_drafts_delete AFTER DELETE ON outgoing_drafts BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER bot_list_outgoing_drafts_update AFTER UPDATE OF status, content, context_turn_id ON outgoing_drafts BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;

CREATE TRIGGER bot_list_owner_notices_insert AFTER INSERT ON owner_notices BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER bot_list_owner_notices_delete AFTER DELETE ON owner_notices BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER bot_list_owner_notices_update AFTER UPDATE OF status, summary ON owner_notices BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;

CREATE TRIGGER bot_list_mcp_waits_insert AFTER INSERT ON mcp_waits BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER bot_list_mcp_waits_delete AFTER DELETE ON mcp_waits BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER bot_list_mcp_waits_update AFTER UPDATE OF status ON mcp_waits BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;

CREATE TRIGGER bot_list_computer_job_waits_insert AFTER INSERT ON computer_job_waits BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER bot_list_computer_job_waits_delete AFTER DELETE ON computer_job_waits BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER bot_list_computer_job_waits_update AFTER UPDATE OF status ON computer_job_waits BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;

CREATE TRIGGER bot_list_delegations_insert AFTER INSERT ON delegations BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER bot_list_delegations_delete AFTER DELETE ON delegations BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER bot_list_delegations_update AFTER UPDATE OF status ON delegations BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;

CREATE TRIGGER bot_list_routine_runs_insert AFTER INSERT ON routine_runs BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER bot_list_routine_runs_delete AFTER DELETE ON routine_runs BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER bot_list_routine_runs_update AFTER UPDATE OF turn_id ON routine_runs BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;

CREATE TRIGGER bot_list_routines_update AFTER UPDATE OF quiet ON routines BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;

CREATE TRIGGER bot_list_bot_events_insert AFTER INSERT ON bot_events
WHEN NEW.kind = 'bot.updated' BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;

CREATE TRIGGER bot_list_installation_insert AFTER INSERT ON installation BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER bot_list_installation_delete AFTER DELETE ON installation BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER bot_list_installation_update AFTER UPDATE OF default_bot_id ON installation BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;

CREATE TRIGGER bot_list_bot_categories_insert AFTER INSERT ON bot_categories BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER bot_list_bot_categories_delete AFTER DELETE ON bot_categories BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER bot_list_bot_categories_update AFTER UPDATE OF name, position, deleting ON bot_categories BEGIN
    UPDATE bot_list_state SET version = version + 1 WHERE id = 1;
END;
