use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum BridgeErrorCode {
    PausedByUser,
    BlockedDomain,
    NotAllowed,
    ExtensionDisconnected,
    Timeout,
    InvalidParams,
    ExecutionError,
}

impl BridgeErrorCode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::PausedByUser => "PAUSED_BY_USER",
            Self::BlockedDomain => "BLOCKED_DOMAIN",
            Self::NotAllowed => "NOT_ALLOWED",
            Self::ExtensionDisconnected => "EXTENSION_DISCONNECTED",
            Self::Timeout => "TIMEOUT",
            Self::InvalidParams => "INVALID_PARAMS",
            Self::ExecutionError => "EXECUTION_ERROR",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BridgeError {
    pub code: BridgeErrorCode,
    pub message: String,
}

impl BridgeError {
    pub fn new(code: BridgeErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionState {
    pub connected: bool,
    pub paused: bool,
    pub access_mode: String,
    pub cdp_mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extension_version: Option<String>,
}

impl Default for ExtensionState {
    fn default() -> Self {
        Self {
            connected: false,
            paused: false,
            access_mode: "all".to_string(),
            cdp_mode: "hybrid".to_string(),
            extension_version: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientToHub {
    Invoke {
        request_id: String,
        tool: String,
        params: Value,
        timeout_ms: u64,
    },
    Status {
        request_id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HubToClient {
    Result {
        request_id: String,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        data: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<BridgeError>,
    },
    StatusResult {
        request_id: String,
        version: String,
        extension: ExtensionState,
        clients: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HubToExt {
    Command {
        request_id: String,
        tool: String,
        params: Value,
        timeout_ms: u64,
    },
    Cancel {
        request_id: String,
    },
    Pong,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ExtToHub {
    Auth {
        token: String,
    },
    Hello {
        #[serde(default)]
        extension_version: String,
        #[serde(default)]
        paused: bool,
        #[serde(default = "default_access_mode")]
        access_mode: String,
        #[serde(default = "default_cdp_mode")]
        cdp_mode: String,
    },
    StateUpdate {
        paused: bool,
        #[serde(default = "default_access_mode")]
        access_mode: String,
        #[serde(default = "default_cdp_mode")]
        cdp_mode: String,
    },
    Result {
        request_id: String,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        data: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<BridgeError>,
    },
    Ping,
}

fn default_access_mode() -> String {
    "all".to_string()
}

fn default_cdp_mode() -> String {
    "hybrid".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridge_error_code_serializes_screaming_snake_case() {
        assert_eq!(
            serde_json::to_string(&BridgeErrorCode::PausedByUser).unwrap(),
            "\"PAUSED_BY_USER\""
        );
        assert_eq!(
            serde_json::to_string(&BridgeErrorCode::BlockedDomain).unwrap(),
            "\"BLOCKED_DOMAIN\""
        );
        assert_eq!(
            serde_json::to_string(&BridgeErrorCode::ExtensionDisconnected).unwrap(),
            "\"EXTENSION_DISCONNECTED\""
        );
        assert_eq!(
            serde_json::to_string(&BridgeErrorCode::NotAllowed).unwrap(),
            "\"NOT_ALLOWED\""
        );
        assert_eq!(
            serde_json::to_string(&BridgeErrorCode::Timeout).unwrap(),
            "\"TIMEOUT\""
        );
    }

    #[test]
    fn hub_and_ext_envelopes_round_trip_tagged_by_type() {
        let cmd = HubToExt::Command {
            request_id: "req-1".into(),
            tool: "chrome_click".into(),
            params: serde_json::json!({ "ref": "e1" }),
            timeout_ms: 30_000,
        };
        let json = serde_json::to_value(&cmd).unwrap();
        assert_eq!(json["type"], "command");
        assert_eq!(json["request_id"], "req-1");
        let decoded: HubToExt = serde_json::from_value(json).unwrap();
        assert_eq!(decoded, cmd);

        let update = ExtToHub::StateUpdate {
            paused: true,
            access_mode: "all".into(),
            cdp_mode: "hybrid".into(),
        };
        let ujson = serde_json::to_value(&update).unwrap();
        assert_eq!(ujson["type"], "state_update");
        let udec: ExtToHub = serde_json::from_value(ujson).unwrap();
        assert_eq!(udec, update);
    }
}
