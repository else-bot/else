//! `computer_job` with `wait`: park the attempt on a computer job.

use uuid::Uuid;

use super::{fit, job_json};
use crate::grants::Grant;
use crate::http::AppState;
use crate::http::job_wait::{Seen, park_on_job};
use crate::http::tool_result::ToolResult;

pub(super) async fn wait_job(
    state: &AppState,
    grant: &Grant,
    computers: &crate::computers::ComputerManager,
    id: Uuid,
) -> ToolResult {
    park_on_job(state, grant, id, "computer_job", || async {
        match computers.job(grant.bot_id, id).await {
            Ok(Some(job)) if job.status.is_ended() => {
                let mut result = fit(job_json(&job));
                if job.out_of_memory {
                    result["out_of_memory"] =
                        super::resize::out_of_memory(computers, grant.bot_id).await;
                }
                Ok(Seen::Ended {
                    status: job.status,
                    result,
                })
            }
            Ok(Some(_)) => Ok(Seen::Running),
            Ok(None) => Ok(Seen::Missing),
            Err(err) => Err(err.into()),
        }
    })
    .await
}
