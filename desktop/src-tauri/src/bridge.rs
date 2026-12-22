use crate::progress::Journal;
use datarepro_app::CommandEnvelope;
use datarepro_core::{
    contract::{EnvelopeRequest, ErrorCategory, RunEventKind},
    ExitCode,
};
use serde_json::{json, Value};
use std::{collections::HashMap, sync::Mutex};
use tauri::ipc::Channel;

pub struct Bridge {
    pub db: Journal,
    listeners: HashMap<String, (String, Channel<Value>)>,
}

impl Bridge {
    pub fn new(db: Journal) -> Self {
        Self {
            db,
            listeners: HashMap::new(),
        }
    }
    pub fn emit(
        &mut self,
        run: &str,
        kind: RunEventKind,
        stage: &str,
        exit: Option<i32>,
    ) -> Result<(), String> {
        let terminal = kind == RunEventKind::Terminal;
        let event = self.db.append(run, kind, stage, exit)?;
        if let Some((id, channel)) = self.listeners.get(run) {
            let message = json!({"request_id":id,"event":event});
            if channel.send(message).is_err() || terminal {
                self.listeners.remove(run);
            }
        }
        Ok(())
    }

    pub fn execute(
        &mut self,
        req: &EnvelopeRequest,
        channel: Option<Channel<Value>>,
    ) -> Result<CommandEnvelope, String> {
        if req.protocol.0.major != 1
            || req.request_id.trim().is_empty()
            || req.request_id.len() > 128
        {
            return Err("无效版本或请求标识".into());
        }
        match req.operation.as_str() {
            "engine_info" => {
                let channel = channel.ok_or("缺少通知通道")?;
                let run = format!("run_{}", uuid::Uuid::new_v4().simple());
                self.listeners
                    .insert(run.clone(), (req.request_id.clone(), channel));
                self.emit(&run, RunEventKind::Started, "start", None)?;
                let info = datarepro_app::engine_info();
                self.emit(
                    &run,
                    RunEventKind::Terminal,
                    "terminal",
                    Some(info.exit_code),
                )?;
                let mut response = CommandEnvelope::ok(
                    "engine_info",
                    "读取引擎信息",
                    &json!({"run_id":run,"engine":info.data}),
                );
                response.request_id.clone_from(&req.request_id);
                Ok(response)
            }
            "subscribe" | "status" => {
                let page = self.db.page(req)?;
                if req.operation == "subscribe" {
                    let channel = channel.ok_or("缺少通知通道")?;
                    let run = req.params["run_id"].as_str().ok_or("缺少运行标识")?;
                    if page.data.as_ref().is_some_and(|p| p["terminal"] == false) {
                        self.listeners
                            .insert(run.into(), (req.request_id.clone(), channel));
                    }
                }
                Ok(page)
            }
            _ => Err("未登记的桌面操作".into()),
        }
    }
}

#[tauri::command]
pub fn dispatch(
    req: EnvelopeRequest,
    channel: Channel<Value>,
    state: tauri::State<'_, Mutex<Bridge>>,
) -> CommandEnvelope {
    let result = state
        .lock()
        .map_err(|_| "进度存储不可用".into())
        .and_then(|mut b| b.execute(&req, Some(channel)));
    result.unwrap_or_else(|message| {
        let mut response = CommandEnvelope::err(
            req.operation,
            ExitCode::InvalidInput,
            ErrorCategory::InvalidInput,
            message,
            None,
            false,
        );
        response.request_id = req.request_id;
        response
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tauri::ipc::InvokeResponseBody;
    #[test]
    fn reconnect_replays_then_receives_terminal() {
        let mut b = Bridge::new(Journal::open(std::path::Path::new(":memory:")).unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        let channel = Channel::new(move |body| {
            if let InvokeResponseBody::Json(text) = body {
                tx.send(serde_json::from_str::<Value>(&text).unwrap())
                    .unwrap();
            }
            Ok(())
        });
        let req = |op: &str, id: &str| {
            serde_json::from_value::<EnvelopeRequest>(json!({"operation":op,"protocol":1,"request_id":id,"params":{"run_id":"a","after":0,"limit":10}})).unwrap()
        };
        let info = b
            .execute(&req("engine_info", "first"), Some(channel.clone()))
            .unwrap();
        let start = rx.try_recv().unwrap();
        let end = rx.try_recv().unwrap();
        assert_eq!(start["request_id"], info.request_id);
        assert_eq!(end["event"]["run_id"], info.data.unwrap()["run_id"]);
        b.emit("a", RunEventKind::Started, "start", None).unwrap();
        let page = b
            .execute(&req("subscribe", "second"), Some(channel))
            .unwrap();
        assert_eq!(page.data.unwrap()["events"][0]["seq"], 1);
        b.emit("a", RunEventKind::Terminal, "failed", Some(3))
            .unwrap();
        let msg = rx.try_recv().unwrap();
        assert_eq!(msg["request_id"], "second");
        assert_eq!(msg["event"]["payload"]["exit_code"], 3);
        assert!(b.listeners.is_empty());
        assert!(b.execute(&req("exec", "bad"), None).is_err());
    }

    #[test]
    fn dropped_channel_preserves_incomplete_and_failed_status() {
        let mut b = Bridge::new(Journal::open(std::path::Path::new(":memory:")).unwrap());
        let request = |op: &str| {
            serde_json::from_value::<EnvelopeRequest>(json!({
                "operation":op, "protocol":1, "request_id":"watch",
                "params":{"run_id":"interrupted","after":1,"limit":10}
            }))
            .unwrap()
        };
        b.emit("interrupted", RunEventKind::Started, "start", None)
            .unwrap();
        let broken =
            Channel::new(|_| Err(std::io::Error::from(std::io::ErrorKind::BrokenPipe).into()));
        b.execute(&request("subscribe"), Some(broken)).unwrap();
        b.emit("interrupted", RunEventKind::PreflightDone, "checked", None)
            .unwrap();
        assert!(b.listeners.is_empty());
        let page = b.execute(&request("status"), None).unwrap().data.unwrap();
        assert_eq!(page["terminal"], false);
        assert_eq!(page["events"][0]["seq"], 2);
        b.emit("interrupted", RunEventKind::Terminal, "failed", Some(3))
            .unwrap();
        let page = b.execute(&request("status"), None).unwrap().data.unwrap();
        assert_eq!(page["events"][1]["payload"]["exit_code"], 3);
    }
}
