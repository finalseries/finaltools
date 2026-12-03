//! The two stored files: settings and user data, each a JSON object with a format version.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::settings::Settings;
use crate::user::UserData;

pub const SETTINGS_FILE: &str = "settings.json";
pub const USER_DATA_FILE: &str = "userdata.json";
pub const FORMAT_VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct Stored<T> {
    v: u32,
    data: T,
}

#[derive(Debug, PartialEq, Eq)]
pub enum LoadError {
    /// Not JSON, or not the expected shape.
    Unreadable,
    /// Written by a newer format this build does not know.
    Version(u32),
}

fn encode<T: Serialize>(data: &T) -> String {
    let stored = Stored { v: FORMAT_VERSION, data };
    serde_json::to_string_pretty(&stored).expect("plain data serializes")
}

fn decode<T: DeserializeOwned>(text: &str) -> Result<T, LoadError> {
    #[derive(Deserialize)]
    struct Head {
        v: u32,
    }
    let head: Head = serde_json::from_str(text).map_err(|_| LoadError::Unreadable)?;
    if head.v != FORMAT_VERSION {
        return Err(LoadError::Version(head.v));
    }
    let stored: Stored<T> = serde_json::from_str(text).map_err(|_| LoadError::Unreadable)?;
    Ok(stored.data)
}

pub fn encode_settings(s: &Settings) -> String {
    encode(s)
}

pub fn decode_settings(text: &str) -> Result<Settings, LoadError> {
    decode(text)
}

pub fn encode_user_data(u: &UserData) -> String {
    encode(u)
}

pub fn decode_user_data(text: &str) -> Result<UserData, LoadError> {
    let mut u: UserData = decode(text)?;
    u.validate();
    Ok(u)
}
