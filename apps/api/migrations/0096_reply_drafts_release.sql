-- A draft the owner answered in chat no longer holds its turn while the
-- turn has taken that message and it is still part of the reply. A Stop
-- ends the message, so the card holds the turn again for the owner.
-- Before, the attempt that answered the owner without revising or
-- confirming the draft parked on it again, while the trigger that closes
-- it waited for the owner message, which ends only with the turn: a
-- delegated task stayed waiting for good. Now the turn ends with its own
-- outcome or continues, and `turns_end_reply_drafts` closes the draft once
-- both have ended.
DROP VIEW turn_holds;

CREATE VIEW turn_holds AS
    SELECT root_turn_id AS turn_id, parent_attempt AS attempt, 'task' AS kind,
           status IN ('queued', 'running') AS pending,
           delivered_attempt IS NULL AND status IN ('completed', 'failed', 'cancelled') AS unseen
    FROM delegations
    UNION ALL
    SELECT turn_id, attempt, 'owner', status = 'pending', delivered_attempt IS NULL AND status <> 'pending'
    FROM secret_requests
    UNION ALL
    SELECT turn_id, attempt, 'owner', status = 'pending', delivered_attempt IS NULL AND status <> 'pending'
    FROM owner_questions WHERE json_type(action, '$.permission') IS NULL
    UNION ALL
    SELECT d.turn_id, d.attempt, 'owner',
           d.status = 'pending'
               AND NOT EXISTS (SELECT 1 FROM turn_steers s JOIN turns m ON m.id = s.turn_id
                               WHERE s.turn_id = d.context_turn_id AND s.into_turn_id = d.turn_id
                                 AND s.status = 'delivered' AND m.status = 'queued'),
           d.delivered_attempt IS NULL AND d.status IN ('approved', 'discarded')
    FROM outgoing_drafts d
    WHERE d.approval_source IS NOT 'message' AND d.approval_source IS NOT 'standing'
    UNION ALL
    SELECT turn_id, attempt, 'owner', status = 'pending', delivered_attempt IS NULL AND status <> 'pending'
    FROM social_setups
    UNION ALL
    SELECT turn_id, attempt, 'wait', status = 'pending',
           delivered_attempt IS NULL AND status IN ('finished', 'failed', 'expired', 'stopped')
    FROM mcp_waits
    UNION ALL
    SELECT turn_id, attempt, 'owner', status = 'pending',
           delivered_attempt IS NULL AND status IN ('installed', 'declined')
    FROM skill_installs
    UNION ALL
    SELECT turn_id, attempt, 'owner', status IN ('pending', 'taken'),
           delivered_attempt IS NULL AND status IN ('handed_back', 'dismissed', 'skipped')
    FROM computer_handoffs WHERE attempt > 0
    UNION ALL
    SELECT turn_id, attempt, 'wait', status = 'pending',
           delivered_attempt IS NULL AND status IN ('settled', 'stopped')
    FROM computer_job_waits;
