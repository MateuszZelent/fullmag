//! Transport-neutral `Observer` implementation inside `fullmag-api` (P08).
//!
//! Dispatches the closed 8-tool `observer.v1` catalog (P04–P07) against ONE
//! shared `AppState`, `GrantStore`, and `ModelCursorStore`, re-checking grant
//! liveness before and after each inert in-memory read.

use std::sync::Arc;
use std::time::Instant;

use fullmag_application::agent_control::{Observer, ReadContext, ReadError, ReadFuture, ReadQuery};

use crate::agent_control::auth::GrantStore;
use crate::agent_control::model::ModelCursorStore;
use crate::agent_control::{
    diagnostics, execution, model, performance, results, script, session, solver,
};
use crate::types::AppState;

#[cfg(test)]
pub(crate) type AsyncTestHook =
    Box<dyn FnOnce() -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> + Send>;

/// Concrete `Observer` backed by live `AppState`, `GrantStore`, and
/// `ModelCursorStore` without any internal HTTP round-trips or side effects.
pub(crate) struct ApiObserver {
    state: Arc<AppState>,
    grants: Arc<GrantStore>,
    model_cursors: Arc<ModelCursorStore>,
    #[cfg(test)]
    before_read_hook: Arc<tokio::sync::Mutex<Option<AsyncTestHook>>>,
    #[cfg(test)]
    after_read_hook: Arc<tokio::sync::Mutex<Option<AsyncTestHook>>>,
}

impl ApiObserver {
    pub(crate) fn new(
        state: Arc<AppState>,
        grants: Arc<GrantStore>,
        model_cursors: Arc<ModelCursorStore>,
    ) -> Self {
        Self {
            state,
            grants,
            model_cursors,
            #[cfg(test)]
            before_read_hook: Arc::new(tokio::sync::Mutex::new(None)),
            #[cfg(test)]
            after_read_hook: Arc::new(tokio::sync::Mutex::new(None)),
        }
    }

    #[cfg(test)]
    pub(crate) async fn set_before_read_hook(&self, hook: AsyncTestHook) {
        *self.before_read_hook.lock().await = Some(hook);
    }

    #[cfg(test)]
    pub(crate) async fn set_after_read_hook(&self, hook: AsyncTestHook) {
        *self.after_read_hook.lock().await = Some(hook);
    }
}

impl Observer for ApiObserver {
    fn read<'a>(&'a self, ctx: ReadContext, query: ReadQuery) -> ReadFuture<'a> {
        Box::pin(async move {
            self.grants
                .check_active(&ctx.grant_id, Instant::now())
                .map_err(|_| ReadError::GrantRevoked)?;

            query.validate()?;

            #[cfg(test)]
            {
                let hook = self.before_read_hook.lock().await.take();
                if let Some(run_hook) = hook {
                    run_hook().await;
                }
            }

            self.grants
                .check_active(&ctx.grant_id, Instant::now())
                .map_err(|_| ReadError::GrantRevoked)?;

            let observation = match query {
                ReadQuery::GetSession => {
                    session::get_session(&self.state, &self.grants, &ctx).await?
                }
                ReadQuery::GetModel(ref q) => {
                    model::get_model(&self.state, &self.grants, &self.model_cursors, &ctx, q)
                        .await?
                }
                ReadQuery::GetScript(ref q) => {
                    script::get_script(&self.state, &self.grants, &ctx, q).await?
                }
                ReadQuery::GetExecution(ref q) => {
                    execution::get_execution(&self.state, &self.grants, &ctx, &q.expected).await?
                }
                ReadQuery::GetSolverStatus(ref q) => {
                    solver::get_solver_status(
                        &self.state,
                        &self.grants,
                        &ctx,
                        &q.expected,
                        q.stage_id.as_deref(),
                    )
                    .await?
                }
                ReadQuery::GetPerformance(ref q) => {
                    performance::get_performance(&self.state, &self.grants, &ctx, q).await?
                }
                ReadQuery::GetDiagnostics(ref q) => {
                    diagnostics::get_diagnostics(&self.state, &self.grants, &ctx, q).await?
                }
                ReadQuery::GetResults(ref q) => {
                    results::get_results(&self.state, &self.grants, &ctx, q).await?
                }
            };

            #[cfg(test)]
            {
                let hook = self.after_read_hook.lock().await.take();
                if let Some(run_hook) = hook {
                    run_hook().await;
                }
            }

            self.grants
                .check_active(&ctx.grant_id, Instant::now())
                .map_err(|_| ReadError::GrantRevoked)?;

            Ok(observation)
        })
    }
}
