use super::{compact::Boundary, runner::Options};
use crate::{
    Engine, Result,
    commands::push_user,
    events::Events,
    llm::types::{self, Step},
    pool::AccountPolicy,
};
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio_util::sync::CancellationToken;

pub(super) struct Followups<'a> {
    pub state: &'a Engine,
    pub events: &'a Events,
    pub options: &'a Options,
    pub stop: &'a CancellationToken,
    pub inbox: Option<UnboundedReceiver<String>>,
}

impl Followups<'_> {
    pub async fn next(&mut self) -> String {
        if let Some(rx) = &mut self.inbox
            && let Some(id) = rx.recv().await
        {
            return id;
        }
        // A child agent has no inbox and must never consume the parent's input.
        std::future::pending().await
    }

    // Move only messages addressed to this run, not an older, manually paused
    // queue. Read the stored snapshot under the same lock as edit/delete/stop.
    pub async fn accept(
        &mut self,
        first: String,
        input: &mut Vec<Value>,
        bounds: &mut Vec<Boundary>,
    ) -> Result<bool> {
        let e = self.events;
        let runs = self.state.runs.lock().await;
        let waiting = runs.get(&e.run).and_then(|run| run.waiting.as_ref());
        if self.stop.is_cancelled() {
            return Ok(false);
        }
        let mut ids = vec![first];
        if let Some(rx) = &mut self.inbox {
            while let Ok(id) = rx.try_recv() {
                ids.push(id);
            }
        }
        let start = input.len();
        for item in self.state.db.queued(&e.session)? {
            if !ids.contains(&item.id)
                || !self.state.deliver_queued(&e.session, &item.id, waiting)?
            {
                continue;
            }
            let seq = self.state.db.message_seq(&item.id)?;
            push_user(self.state, input, bounds, &item.parts, seq);
            e.emit(
                "message_injected",
                json!({"messageId":item.id,"model":self.options.model.id}),
            );
        }
        Ok(input.len() != start)
    }

    // Never drop a running command, a permission check or a file journal to
    // redirect the model. Only the optional, tool-free response is disposable.
    pub async fn during_tool<T>(
        &mut self,
        work: impl Future<Output = T>,
        input: &mut Vec<Value>,
        bounds: &mut Vec<Boundary>,
    ) -> (T, Result<()>) {
        tokio::pin!(work);
        let mut analyze = false;
        loop {
            let state = self.state;
            let events = self.events;
            let options = self.options;
            let id = tokio::select! {
                biased;
                result = &mut work => return (result, Ok(())),
                _ = self.stop.cancelled() => return (work.await, Ok(())),
                id = self.next() => id,
                result = reply(state, events, options, input, bounds), if analyze => {
                    if let Err(error) = result { return (work.await, Err(error)); }
                    analyze = false;
                    continue;
                }
            };
            // The tool itself can be waiting ahead of accept() on the FIFO
            // runs mutex. Keep polling it until both can make progress. If it
            // finishes first, still consume the id already read from the inbox.
            let accept = self.accept(id, input, bounds);
            tokio::pin!(accept);
            match tokio::select! {
                result = &mut work => return (result, accept.await.map(drop)),
                accepted = &mut accept => accepted,
            } {
                Ok(accepted) => analyze |= accepted,
                Err(error) => return (work.await, Err(error)),
            }
        }
    }
}

#[tokio::test]
async fn concurrent_tool_and_followup_can_both_acquire_runs() {
    let dir = tempfile::tempdir().unwrap();
    let (state, _) = crate::tests::engine(dir.path());
    let events = Events {
        sink: state.events.clone(),
        session: crate::assistant::ID.into(),
        run: "turn".into(),
        task: None,
    };
    let options = Options {
        model: crate::Model::fallback("offline"),
        effort: "low",
        access: crate::Access::Ask,
        turn_lock: state.lock_session(&events.session).unwrap(),
        wake: None,
    };
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    tx.send("already-deleted".into()).unwrap();
    let mut live = Followups {
        state: &state,
        events: &events,
        options: &options,
        stop: &CancellationToken::new(),
        inbox: Some(rx),
    };
    let guard = state.runs.lock().await;
    let work = async { drop(state.runs.lock().await) };
    let mut input = vec![];
    let mut bounds = vec![];
    let (((), result), ()) = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        // Queue work and accept on the mutex (in that order) before unlocking.
        tokio::join!(biased; live.during_tool(work, &mut input, &mut bounds), async { drop(guard) })
    })
    .await
    .unwrap();
    result.unwrap();
    assert!(input.is_empty());
}

// If the tool finishes first, the main loop immediately answers with the real
// result instead. Never persist partial auxiliary output or execute its calls.
async fn reply(
    state: &Engine,
    e: &Events,
    options: &Options,
    input: &mut Vec<Value>,
    bounds: &mut Vec<Boundary>,
) -> Result<()> {
    let model = &options.model.id;
    let mut body = types::summary_request(&e.session, model, options.model.effort("low"), input);
    body["input"].as_array_mut().unwrap().push(types::message("developer",
        "Инструмент ещё работает. Кратко ответь пользователю на уточнение или скажи, как оно изменит текущую работу. Не утверждай, что действие уже выполнено. Не вызывай инструменты. После получения результата работа продолжится."));
    let mut step = Step::default();
    if state
        .respond(
            &e.silent(),
            &body,
            &mut step,
            &mut Default::default(),
            AccountPolicy::Normal,
        )
        .await
        .is_err()
        || step.text.trim().is_empty()
    {
        return Ok(());
    }
    let text = format!("{}\n\n", step.text.trim());
    let item =
        json!({"type":"message","role":"assistant","content":[{"type":"output_text","text":text}]});
    let key = state.db.append(
        &e.session,
        "assistant",
        &[
            json!({"type":"text","text":text}),
            json!({"type":"raw_output","items":[item]}),
        ],
        model,
    )?;
    bounds.push(Boundary {
        start: input.len(),
        seq: state.db.message_seq(&key)?,
        user: false,
    });
    input.push(item);
    e.delta("text_delta", &text);
    Ok(())
}
