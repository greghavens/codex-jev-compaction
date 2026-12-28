//! Fast Jev only selects actions. Codex owns the actual history and checkpoint.
use crate::compact::CompactedHistoryMetadata;
use crate::context::UserGoalUpdate;
use crate::session::session::Session;
use crate::session::step_context::StepContext;
use codex_history::ResponseItemEnvelope;
use codex_protocol::error::Result as CodexResult;
use codex_protocol::items::{ContextCompactionItem, TurnItem};
use codex_protocol::models::{ContentItem, FunctionCallOutputBody, ResponseItem};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::collections::HashSet;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncWriteExt;

#[derive(serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    DropCall,
    DropResult,
}

struct Projection {
    rows: Vec<Value>,
    pairs: HashMap<usize, usize>,
}

fn plain_output(body: &FunctionCallOutputBody) -> Option<String> {
    use codex_protocol::models::FunctionCallOutputContentItem;
    if let FunctionCallOutputBody::ContentItems(parts) = body
        && parts
            .iter()
            .any(|part| !matches!(part, FunctionCallOutputContentItem::InputText { .. }))
    {
        return None;
    }
    body.to_text()
}

fn project(items: &[ResponseItemEnvelope]) -> Option<Projection> {
    let mut rows = Vec::new();
    let mut calls = HashMap::new();
    let mut pairs = HashMap::new();
    let mut seen = HashSet::new();
    for (index, e) in items.iter().enumerate() {
        match &e.item {
            ResponseItem::Message { role, content, .. }
                if role == "assistant"
                    || crate::compact::is_real_user_or_agent_message(&e.item) =>
            {
                let text = content
                    .iter()
                    .filter_map(|c| match c {
                        ContentItem::InputText { text } | ContentItem::OutputText { text, .. } => {
                            Some(text.as_str())
                        }
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                rows.push(json!({"role":role,"text":text}));
            }
            ResponseItem::FunctionCall {
                call_id,
                name,
                arguments: input,
                encrypted_function_args: None,
                encrypted_content: None,
                ..
            }
            | ResponseItem::CustomToolCall {
                call_id,
                name,
                input,
                encrypted_content: None,
                ..
            } => {
                if !seen.insert(call_id) {
                    return None;
                }
                calls.insert(
                    call_id,
                    (index, matches!(e.item, ResponseItem::CustomToolCall { .. })),
                );
                rows.push(json!({"index":index,"role":"assistant","tool":name,"input":input,"id":call_id}));
            }
            ResponseItem::FunctionCallOutput {
                call_id: Some(call_id),
                output,
                ..
            }
            | ResponseItem::CustomToolCallOutput {
                call_id, output, ..
            } => {
                let Some((start, custom)) = calls.remove(call_id) else {
                    if seen.contains(call_id) {
                        return None;
                    }
                    continue;
                };
                if custom != matches!(e.item, ResponseItem::CustomToolCallOutput { .. }) {
                    return None;
                }
                let Some(text) = plain_output(&output.body) else {
                    continue;
                };
                pairs.insert(start, index);
                rows.push(json!({"role":"user","id":call_id,"result":text,"error":output.success==Some(false)}));
            }
            _ => {}
        }
    }
    (!pairs.is_empty()).then_some(Projection { rows, pairs })
}

async fn score(rows: Vec<Value>) -> Option<Vec<(usize, Action)>> {
    let bridge = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fast-jev/bridge.mjs");
    let mut child = tokio::process::Command::new("/home/linuxbrew/.linuxbrew/bin/node")
        .arg(bridge)
        .env_remove("NODE_OPTIONS")
        .env_remove("NODE_PATH")
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let data = serde_json::to_vec(&rows).ok()?;
    child.stdin.take()?.write_all(&data).await.ok()?;
    let out = child.wait_with_output().await.ok()?;
    if !out.status.success() {
        return None;
    }
    serde_json::from_slice(&out.stdout).ok()
}

fn apply(
    items: &[ResponseItemEnvelope],
    mut pairs: HashMap<usize, usize>,
    plan: Vec<(usize, Action)>,
) -> Option<Vec<ResponseItemEnvelope>> {
    if plan.is_empty() {
        return None;
    }
    let mut updated = items.to_vec();
    let mut deleted = HashSet::new();
    for (i, action) in plan {
        let j = pairs.remove(&i)?;
        match action {
            Action::DropCall => {
                deleted.insert(i);
                deleted.insert(j);
            }
            Action::DropResult => {
                let (ResponseItem::FunctionCallOutput { output, .. }
                | ResponseItem::CustomToolCallOutput { output, .. }) = &mut updated[j].item
                else {
                    return None;
                };
                let text = plain_output(&output.body)?;
                let count = text.chars().count();
                if count <= 420 {
                    continue;
                }
                let head: String = text.chars().take(300).collect();
                let error = if output.success == Some(false) {
                    " (error)"
                } else {
                    ""
                };
                let shortened = format!(
                    "{head}\n[fast-jev-compaction truncated {} chars of this tool result{error}; re-run the tool if needed]",
                    count - 300
                );
                output.body = match &output.body {
                    FunctionCallOutputBody::Text(_) => FunctionCallOutputBody::Text(shortened),
                    FunctionCallOutputBody::ContentItems(_) => {
                        FunctionCallOutputBody::ContentItems(vec![
                            codex_protocol::models::FunctionCallOutputContentItem::InputText {
                                text: shortened,
                            },
                        ])
                    }
                };
            }
        }
    }
    Some(
        updated
            .into_iter()
            .enumerate()
            .filter_map(|(i, e)| (!deleted.contains(&i)).then_some(e))
            .collect(),
    )
}

pub(crate) async fn try_compact(
    sess: &std::sync::Arc<Session>,
    step: &std::sync::Arc<StepContext>,
    pending: i64,
    started: Option<&TurnItem>,
) -> CodexResult<bool> {
    let turn = &step.turn;
    let mut history = sess.clone_history().await;
    let Some(baseline) = history.world_state_baseline().cloned() else {
        return Ok(false);
    };
    let Some(projection) = project(history.annotated_items()) else {
        return Ok(false);
    };
    let Ok(Some(plan)) =
        tokio::time::timeout(Duration::from_secs(30), score(projection.rows)).await
    else {
        tracing::warn!("Fast Jev scoring failed");
        return Ok(false);
    };
    let Some(items) = apply(history.annotated_items(), projection.pairs, plan) else {
        return Ok(false);
    };
    let version = history.history_version();
    let input_goal_ids = UserGoalUpdate::message_ids(history.raw_items());
    let before = history.estimate_token_count(turn).unwrap_or(0);
    history.replace_annotated(items.clone());
    let after = history.estimate_token_count(turn).unwrap_or(i64::MAX);
    let status = crate::session::context_window::context_window_token_status(sess, turn).await;
    let limit = [
        status.full_context_window_limit,
        status.auto_compact_scope_limit,
    ]
    .into_iter()
    .flatten()
    .min()
    .unwrap_or(i64::MAX);
    if after >= before
        || after.saturating_add(pending) >= limit
        || sess.clone_history().await.history_version() != version
        || !sess.inline_compaction_allowed(turn)?
    {
        return Ok(false);
    }
    let item = match started {
        Some(item) => item.clone(),
        None => {
            let item = TurnItem::ContextCompaction(ContextCompactionItem::new());
            sess.emit_turn_item_started(turn, &item).await;
            item
        }
    };
    let (window_number, window_ids) = sess.advance_auto_compact_window().await;
    sess.replace_compacted_history(
        items,
        step.to_turn_context_item(),
        baseline,
        Default::default(),
        CompactedHistoryMetadata {
            input_goal_ids,
            message: format!("Fast Jev: {before} → {after} estimated tokens"),
            window_number,
            window_ids,
            compaction_response_id: None,
            compaction_model_hash: turn.model_info().comp_hash.clone(),
            reviewer_compaction_hash: None,
        },
    )
    .await;
    sess.recompute_token_usage(turn).await;
    sess.emit_turn_item_completed(turn, item).await;
    Ok(true)
}
