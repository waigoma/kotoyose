use serde::{Deserialize, Serialize};

pub const FEATURE: &str = "handoff-file/1";
pub const WRITE: &str = "handoff_file_write";
pub const RESULT: &str = "handoff_file_write_result";
pub const FILE_LIMIT: usize = 4 * 1024 * 1024;

#[derive(Debug, Serialize, Deserialize)]
pub struct WriteRequest {
    pub cwd: String,
    pub session_key: String,
    #[serde(with = "transcript")]
    pub transcript: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct WriteResult {
    pub file: Option<String>,
    pub reason: Option<String>,
}

pub const MAX_WRITE_RECORD: usize = FILE_LIMIT.div_ceil(3) * 4 + 64 * 1024;

mod transcript {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(text: &str, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&STANDARD.encode(text))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
        let encoded = String::deserialize(deserializer)?;
        if encoded.len() > super::FILE_LIMIT.div_ceil(3) * 4 {
            return Err(D::Error::custom("handoff transcript exceeds size limit"));
        }
        let bytes = STANDARD.decode(encoded).map_err(D::Error::custom)?;
        if bytes.len() > super::FILE_LIMIT {
            return Err(D::Error::custom("handoff transcript exceeds size limit"));
        }
        String::from_utf8(bytes).map_err(D::Error::custom)
    }
}

pub const REMOVE: &str = "handoff_file_remove";

#[derive(Debug, Serialize, Deserialize)]
pub struct RemoveRequest {
    pub cwd: String,
    pub session_key: String,
}
