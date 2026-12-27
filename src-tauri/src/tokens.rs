use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use uuid::Uuid;

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct TokenStore {
    pub client_id: String,
    pub tokens: HashMap<String, String>,
}

impl TokenStore {
    fn path() -> PathBuf {
        let mut p = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
        p.push("DexForEvery1");
        p.push("tokens.json");
        p
    }

    pub fn load() -> Self {
        let path = Self::path();
        if let Ok(text) = fs::read_to_string(&path) {
            if let Ok(mut s) = serde_json::from_str::<TokenStore>(&text) {
                if s.client_id.is_empty() {
                    s.client_id = format!("win-{}", &Uuid::new_v4().simple().to_string()[..12]);
                }
                return s;
            }
        }
        let mut s = TokenStore::default();
        s.client_id = format!("win-{}", &Uuid::new_v4().simple().to_string()[..12]);
        s.save();
        s
    }

    pub fn save(&self) {
        let path = Self::path();
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = fs::write(path, json);
        }
    }

    pub fn get(&self, host: &str) -> String {
        self.tokens.get(host).cloned().unwrap_or_default()
    }

    pub fn set(&mut self, host: &str, token: String) {
        self.tokens.insert(host.to_string(), token);
        self.save();
    }

    pub fn clear_all(&mut self) {
        self.tokens.clear();
        self.save();
    }
}
