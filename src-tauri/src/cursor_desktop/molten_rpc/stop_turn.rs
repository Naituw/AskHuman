//! The final assistant step in Cursor 3.34's host-native session store.
//! Only follow references from the committed root. The blob table also contains tool
//! results quoting the end marker, abandoned checkpoints and replies from other turns.

use prost::Message;
use rusqlite::Connection;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum StopReply {
    Text(String),
    /// A readable turn store with no final assistant text for this Stop. Falling back to
    /// an unscoped transcript here could silently approve a different turn.
    NoMatchingReply,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Root {
    last_turn: String,
    turns: [u64; 2],
}

// Projections of agent.v1.ConversationTurnStructure and ConversationStep.
#[derive(Message)]
struct Turn {
    #[prost(message, optional, tag = "1")]
    agent: Option<AgentTurn>,
}

#[derive(Message)]
struct AgentTurn {
    #[prost(bytes = "vec", repeated, tag = "2")]
    steps: Vec<Vec<u8>>,
    #[prost(string, optional, tag = "3")]
    request_id: Option<String>,
}

#[derive(Message)]
struct Step {
    #[prost(message, optional, tag = "1")]
    assistant: Option<AssistantMessage>,
}

#[derive(Message)]
struct AssistantMessage {
    #[prost(string, tag = "1")]
    text: String,
}

fn blob(conn: &Connection, id: &str) -> Option<Vec<u8>> {
    conn.query_row(
        "SELECT CAST(value AS BLOB) FROM cursorDiskKV
         WHERE key = 'agentKv:blob:' || ?1 AND length(value) <= 2097152",
        [id],
        |row| row.get(0),
    )
    .ok()
}

fn root(conn: &Connection) -> Option<Root> {
    let id: String = conn
        .query_row(
            "SELECT json_extract(CAST(value AS TEXT), '$.latestRootBlobIdHex')
             FROM ItemTable WHERE key = 'agentHost:sessionManifest'",
            [],
            |row| row.get(0),
        )
        .ok()?;
    // The root starts with a little-endian JSON header size, then the header and scalars.
    let bytes = blob(conn, &id)?;
    let (size, rest) = bytes.split_first_chunk::<4>()?;
    serde_json::from_slice(rest.get(..u32::from_le_bytes(*size) as usize)?).ok()
}

fn agent_turn(conn: &Connection, id: &str) -> Option<AgentTurn> {
    Turn::decode(blob(conn, id)?.as_slice()).ok()?.agent
}

pub(super) fn read(conn: &Connection, generation: Option<&str>) -> Option<StopReply> {
    let root = root(conn)?;
    let mut turn = agent_turn(conn, &root.last_turn)?;
    if let Some(id) = generation {
        if turn.request_id.as_deref()? != id {
            // The host starts a queued wakeup without awaiting Stop. In that case the
            // completed turn moved from lastTurn into the last slot of the sealed list.
            let [start, end] = root.turns;
            if end <= start {
                return Some(StopReply::NoMatchingReply);
            }
            let sealed: String = conn
                .query_row(
                    "SELECT lower(hex(value)) FROM cursorDiskKV WHERE key = ?1",
                    [format!("agentHost:turns:{:012}", end - 1)],
                    |row| row.get(0),
                )
                .ok()?;
            turn = agent_turn(conn, &sealed)?;
            if turn.request_id.as_deref() != Some(id) {
                return Some(StopReply::NoMatchingReply);
            }
        }
    }
    let Some(step) = turn.steps.last() else {
        return Some(StopReply::NoMatchingReply);
    };
    let hex: String = step.iter().map(|b| format!("{b:02x}")).collect();
    let step = Step::decode(blob(conn, &hex)?.as_slice()).ok()?;
    Some(match step.assistant {
        Some(message) if !message.text.trim().is_empty() => StopReply::Text(message.text),
        _ => StopReply::NoMatchingReply,
    })
}
