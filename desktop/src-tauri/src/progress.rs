use datarepro_app::CommandEnvelope;
use datarepro_core::contract::{
    EnvelopeRequest, NegotiatedVersion, ProtocolVersion, RunEvent, RunEventKind,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    run_id: String,
    after: u64,
    limit: u32,
}

pub struct Journal(Connection);
impl Journal {
    pub fn open(path: &std::path::Path) -> Result<Self, String> {
        let db = Connection::open(path).map_err(|e| e.to_string())?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS progress(run TEXT,seq INTEGER,terminal INTEGER,body TEXT,PRIMARY KEY(run,seq));
             CREATE TABLE IF NOT EXISTS inspect_result(run TEXT PRIMARY KEY, body TEXT NOT NULL);",
        )
        .map_err(|e| e.to_string())?;
        Ok(Self(db))
    }
    pub fn save_result(&self, run: &str, body: &Value) -> Result<(), String> {
        self.0
            .execute(
                "INSERT INTO inspect_result(run,body) VALUES(?,?)",
                params![run, body.to_string()],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    pub fn last_kind(&self, run: &str) -> Result<Option<RunEventKind>, String> {
        let body: Option<String> = self
            .0
            .query_row(
                "SELECT body FROM progress WHERE run=? ORDER BY seq DESC LIMIT 1",
                [run],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        match body {
            Some(text) => {
                let event: RunEvent =
                    serde_json::from_str(&text).map_err(|_| "记录损坏".to_string())?;
                Ok(Some(event.event))
            }
            None => Ok(None),
        }
    }
    pub fn load_result(&self, run: &str) -> Result<Value, String> {
        let (_, terminal) = self.head(run)?;
        if !terminal {
            return Err("检查尚未结束".into());
        }
        let body: String = self
            .0
            .query_row("SELECT body FROM inspect_result WHERE run=?", [run], |r| {
                r.get(0)
            })
            .optional()
            .map_err(|e| e.to_string())?
            .ok_or("没有可读取的检查结果")?;
        serde_json::from_str(&body).map_err(|_| "检查结果损坏".into())
    }
    fn head(&self, run: &str) -> Result<(u64, bool), String> {
        self.0
            .query_row(
                "SELECT seq,terminal FROM progress WHERE run=? ORDER BY seq DESC LIMIT 1",
                [run],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map(|r| r.unwrap_or_default())
            .map_err(|e| e.to_string())
    }
    #[cfg(test)]
    pub fn append(
        &self,
        run: &str,
        kind: RunEventKind,
        stage: &str,
        exit: Option<i32>,
    ) -> Result<RunEvent, String> {
        let payload = exit.map_or(json!({}), |code| json!({"exit_code":code}));
        self.append_with_payload(run, kind, stage, exit, payload)
    }
    pub fn append_with_payload(
        &self,
        run: &str,
        kind: RunEventKind,
        stage: &str,
        exit: Option<i32>,
        mut payload: Value,
    ) -> Result<RunEvent, String> {
        let (seq, done) = self.head(run)?;
        let terminal = kind == RunEventKind::Terminal;
        if run.is_empty()
            || stage.len() > 80
            || done
            || terminal != exit.is_some()
            || exit.is_some_and(|c| !(0..=4).contains(&c))
            || (seq == 0) != (kind == RunEventKind::Started)
        {
            return Err("无效进度状态转换".into());
        }
        if let Some(code) = exit {
            if let Some(obj) = payload.as_object_mut() {
                obj.insert("exit_code".into(), json!(code));
            } else {
                payload = json!({"exit_code": code});
            }
        }
        let event = RunEvent {
            protocol: NegotiatedVersion(ProtocolVersion::v1()),
            run_id: run.into(),
            seq: seq + 1,
            stage: stage.into(),
            timestamp_utc: chrono::Utc::now().to_rfc3339(),
            event: kind,
            payload,
        };
        self.0
            .execute(
                "INSERT INTO progress(run,seq,terminal,body) VALUES(?,?,?,?)",
                params![run, event.seq, terminal, json!(event).to_string()],
            )
            .map_err(|e| e.to_string())?;
        Ok(event)
    }
    pub fn page(&self, req: &EnvelopeRequest) -> Result<CommandEnvelope, String> {
        if req.protocol.0.major != 1
            || req.request_id.is_empty()
            || req.request_id.len() > 128
            || !matches!(req.operation.as_str(), "status" | "subscribe")
        {
            return Err("无效请求".into());
        }
        let c: Cursor = serde_json::from_value(req.params.clone()).map_err(|_| "无效进度游标")?;
        let (last_seq, terminal) = self.head(&c.run_id)?;
        if !(1..=100).contains(&c.limit) || last_seq == 0 || c.after > last_seq {
            return Err("未知运行或分页越界".into());
        }
        let mut stmt = self
            .0
            .prepare("SELECT body FROM progress WHERE run=? AND seq>? ORDER BY seq LIMIT ?")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![c.run_id, c.after, c.limit], |r| {
                r.get::<_, String>(0)
            })
            .map_err(|e| e.to_string())?;
        let mut events = Vec::new();
        for row in rows {
            let e: RunEvent =
                serde_json::from_str(&row.map_err(|e| e.to_string())?).map_err(|_| "记录损坏")?;
            if e.protocol.0.major != 1
                || e.run_id != c.run_id
                || e.seq != c.after + events.len() as u64 + 1
                || (e.event == RunEventKind::Terminal) != (terminal && e.seq == last_seq)
            {
                return Err("进度记录不连续".into());
            }
            events.push(e);
        }
        if events.len() as u64 != (last_seq - c.after).min(c.limit.into()) {
            return Err("进度记录缺失".into());
        }
        let mut response = CommandEnvelope::ok(
            &req.operation,
            "已读取进度",
            &json!({"run_id":c.run_id,"events":events,"last_seq":last_seq,"terminal":terminal}),
        );
        response.request_id.clone_from(&req.request_id);
        Ok(response)
    }
}

#[test]
fn reopen_interleaved_pages_and_reject_bad_cursor() {
    let path = std::env::temp_dir().join(format!("{}.sqlite", uuid::Uuid::new_v4()));
    let db = Journal::open(&path).unwrap();
    for run in ["a", "b"] {
        db.append(run, RunEventKind::Started, "start", None)
            .unwrap();
    }
    db.append("a", RunEventKind::Terminal, "failed", Some(3))
        .unwrap();
    assert!(db
        .append("a", RunEventKind::Terminal, "done", Some(0))
        .is_err());
    drop(db);
    let db = Journal::open(&path).unwrap();
    let mut req:EnvelopeRequest=serde_json::from_value(json!({"protocol":1,"request_id":"r1","operation":"status","params":{"run_id":"a","after":0,"limit":1}})).unwrap();
    let first = db.page(&req).unwrap();
    assert_eq!(first.request_id, "r1");
    assert_eq!(first.data.unwrap()["events"].as_array().unwrap().len(), 1);
    req.params["after"] = json!(1);
    assert_eq!(
        db.page(&req).unwrap().data.unwrap()["events"][0]["payload"]["exit_code"],
        3
    );
    req.params["run_id"] = json!("b");
    assert_eq!(db.page(&req).unwrap().data.unwrap()["terminal"], false);
    req.params["limit"] = json!(101);
    assert!(db.page(&req).is_err());
    req.params["limit"] = json!(1);
    req.protocol.0.major = 2;
    assert!(db.page(&req).is_err());
    drop(db);
    std::fs::remove_file(path).unwrap();
}
