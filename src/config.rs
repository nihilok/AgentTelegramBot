use std::collections::{HashMap, HashSet};
use std::env;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Config {
    pub bot_token: String,
    pub authorised_users: Option<HashSet<i64>>,
    pub default_chat_id: Option<i64>,
    pub bind_addr: String,
    pub db_path: PathBuf,
    pub local_host: String,
    pub host_ssh_map: HashMap<String, String>,
}

pub fn parse_user_ids(input: &str) -> Option<HashSet<i64>> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Ok(vec) = serde_json::from_str::<Vec<i64>>(trimmed) {
        let set: HashSet<i64> = vec.into_iter().collect();
        if !set.is_empty() {
            return Some(set);
        }
    }

    if let Ok(vec) = serde_json::from_str::<Vec<String>>(trimmed) {
        let set: HashSet<i64> = vec
            .into_iter()
            .filter_map(|s| s.trim().parse::<i64>().ok())
            .collect();
        if !set.is_empty() {
            return Some(set);
        }
    }

    let cleaned = trimmed.trim_start_matches('[').trim_end_matches(']');
    let set: HashSet<i64> = cleaned
        .split(',')
        .filter_map(|item| {
            let item = item.trim().trim_matches('"').trim_matches('\'');
            item.parse::<i64>().ok()
        })
        .collect();

    if set.is_empty() {
        None
    } else {
        Some(set)
    }
}

fn expand_home<P: AsRef<Path>>(path: P) -> PathBuf {
    let path = path.as_ref();
    if let Ok(stripped) = path.strip_prefix("~") {
        if let Ok(home) = env::var("HOME") {
            return PathBuf::from(home).join(stripped);
        }
    }
    path.to_path_buf()
}

fn detect_local_host() -> String {
    if let Ok(h) = env::var("AGENT_BOT_HOST") {
        let trimmed = h.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    if let Ok(output) = std::process::Command::new("hostname").output() {
        if output.status.success() {
            let name = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if !name.is_empty() {
                return name;
            }
        }
    }
    env::var("HOSTNAME").unwrap_or_else(|_| "localhost".to_string())
}

fn parse_host_ssh_map(input: &str) -> HashMap<String, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return HashMap::new();
    }
    if let Ok(map) = serde_json::from_str::<HashMap<String, String>>(trimmed) {
        return map;
    }
    let mut map = HashMap::new();
    for pair in trimmed.split(',') {
        if let Some((k, v)) = pair.split_once('=') {
            let k = k.trim();
            let v = v.trim();
            if !k.is_empty() && !v.is_empty() {
                map.insert(k.to_string(), v.to_string());
            }
        }
    }
    map
}

impl Config {
    pub fn from_env() -> anyhow::Result<Self> {
        let bot_token = env::var("TELOXIDE_TOKEN")
            .map_err(|_| anyhow::anyhow!("Missing environment variable TELOXIDE_TOKEN"))?;

        let authorised_users = env::var("AUTHORISED_USERS")
            .ok()
            .and_then(|val| parse_user_ids(&val));

        let default_chat_id = env::var("DEFAULT_CHAT_ID")
            .ok()
            .and_then(|val| val.parse::<i64>().ok())
            .or_else(|| {
                // If not set, pick the first user from authorised_users if present
                authorised_users
                    .as_ref()
                    .and_then(|users| users.iter().copied().next())
            });

        let bind_addr = env::var("BIND_ADDR").unwrap_or_else(|_| "127.0.0.1:8765".to_string());

        let raw_db_path = env::var("DB_PATH")
            .unwrap_or_else(|_| "~/.gemini/antigravity-cli/agent_bot.db".to_string());
        let db_path = expand_home(raw_db_path);

        let local_host = detect_local_host();
        let host_ssh_map = env::var("HOST_SSH_MAP")
            .ok()
            .map(|val| parse_host_ssh_map(&val))
            .unwrap_or_default();

        Ok(Self {
            bot_token,
            authorised_users,
            default_chat_id,
            bind_addr,
            db_path,
            local_host,
            host_ssh_map,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_host_ssh_map() {
        let json_map = parse_host_ssh_map(r#"{"m1.local": "m1", "box": "box-ssh"}"#);
        assert_eq!(json_map.get("m1.local").map(String::as_str), Some("m1"));
        assert_eq!(json_map.get("box").map(String::as_str), Some("box-ssh"));

        let csv_map = parse_host_ssh_map("m1.local=m1, box=box-ssh");
        assert_eq!(csv_map.get("m1.local").map(String::as_str), Some("m1"));
        assert_eq!(csv_map.get("box").map(String::as_str), Some("box-ssh"));
    }
}
