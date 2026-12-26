use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

pub type Variables = BTreeMap<String, String>;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Request {
    pub name: String,
    pub collection: String,
    pub method: String,
    pub url: String,
    pub query: Variables,
    pub headers: Variables,
    pub body: Option<String>,
    pub body_type: String,
    pub timeout_ms: u64,
    pub expect: Expectations,
}

impl Default for Request {
    fn default() -> Self {
        Self {
            name: String::new(),
            collection: "默认分组".into(),
            method: "GET".into(),
            url: String::new(),
            query: Variables::new(),
            headers: Variables::new(),
            body: None,
            body_type: "text".into(),
            timeout_ms: 15000,
            expect: Expectations::default(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Expectations {
    pub status: Option<u16>,
    pub json_equals: BTreeMap<String, Value>,
    pub contains: Option<String>,
    pub max_ms: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Outcome {
    pub status: Option<u16>,
    pub elapsed_ms: u64,
    pub headers: Variables,
    pub body: String,
    pub bytes: usize,
    pub truncated: bool,
    pub passed: bool,
    pub checks: Vec<Check>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Check {
    pub label: String,
    pub passed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedRequest {
    pub id: i64,
    pub request: Request,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RequestSummary {
    pub id: i64,
    pub name: String,
    pub collection: String,
    pub method: String,
    pub url: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Environment {
    pub name: String,
    pub variables: Variables,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Run {
    pub id: i64,
    pub request_id: Option<i64>,
    pub timestamp: i64,
    pub environment: Option<String>,
    pub request: Request,
    pub sent: Request,
    pub response: Outcome,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunSummary {
    pub id: i64,
    pub request_id: Option<i64>,
    pub timestamp: i64,
    pub name: String,
    pub method: String,
    pub url: String,
    pub status: Option<u16>,
    pub passed: bool,
    pub elapsed_ms: u64,
}

impl From<Run> for RunSummary {
    fn from(run: Run) -> Self {
        Self {
            id: run.id,
            request_id: run.request_id,
            timestamp: run.timestamp,
            name: run.request.name,
            method: run.request.method,
            url: run.request.url,
            status: run.response.status,
            passed: run.response.passed,
            elapsed_ms: run.response.elapsed_ms,
        }
    }
}
