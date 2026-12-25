use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
};

use gpui::{Pixels, Point, Size};
use serde::{Deserialize, Serialize};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use uuid::Uuid;

use crate::context::workspace::domain::Object;

#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
pub enum Tab {
    Table {
        id: String,
        connection_id: String,
        object: Object,
    },
    Query {
        id: String,
        connection_id: String,
        title: String,
        sql: String,
        location: Option<String>,
    },
}

impl Tab {
    pub fn id(&self) -> &str {
        match self {
            Self::Table { id, .. } | Self::Query { id, .. } => id,
        }
    }

    pub fn connection_id(&self) -> &str {
        match self {
            Self::Table { connection_id, .. } | Self::Query { connection_id, .. } => connection_id,
        }
    }

    pub fn title(&self) -> &str {
        match self {
            Self::Table { object, .. } => &object.name,
            Self::Query { title, .. } => title,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryRecord {
    pub id: String,
    pub connection_id: String,
    pub sql: String,
    pub title: String,
    pub date: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowPosition {
    pub display: Uuid,
    pub origin: Point<Pixels>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Preferences {
    pub tabs: Vec<Tab>,
    pub active: String,
    pub explorer: bool,
    pub theme: Theme,
    pub history_enabled: bool,
    pub history: Vec<QueryRecord>,
    pub saved: Vec<QueryRecord>,
    pub sidebar_widths: HashMap<String, f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_size: Option<Size<Pixels>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_position: Option<WindowPosition>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            tabs: Vec::new(),
            active: String::new(),
            explorer: true,
            theme: Theme::System,
            history_enabled: true,
            history: Vec::new(),
            saved: Vec::new(),
            sidebar_widths: HashMap::new(),
            window_size: None,
            window_position: None,
        }
    }
}

impl Preferences {
    pub fn retarget(&mut self, from: &str, to: &str) {
        for tab in &mut self.tabs {
            let (Tab::Query { connection_id, .. } | Tab::Table { connection_id, .. }) = tab;
            if connection_id == from {
                *connection_id = to.to_owned();
            }
        }
        for record in self.saved.iter_mut().chain(&mut self.history) {
            if record.connection_id == from {
                record.connection_id = to.to_owned();
            }
        }
    }

    pub async fn load(folder: &Path, webkit: &Path) -> Result<Self, Box<dyn std::error::Error>> {
        match std::fs::read(folder.join("workspace-v1.json")) {
            Ok(bytes) => return Ok(serde_json::from_slice(&bytes)?),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let Some(database) = legacy_database(webkit)? else {
            return Ok(Self::default());
        };
        let mut connection = SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(database)
                .read_only(true),
        )
        .await?;
        let rows: Vec<(String, Vec<u8>)> = sqlx::query_as(
            "SELECT key, CAST(value AS BLOB) FROM ItemTable WHERE key GLOB 'rowlark.*.v1'",
        )
        .fetch_all(&mut connection)
        .await?;
        let values = rows
            .into_iter()
            .map(|(key, value)| Ok((key, decode_legacy(&value)?)))
            .collect::<Result<HashMap<_, _>, io::Error>>()?;
        let prefs = Self::from_legacy(&values)?;
        write_json(folder, "workspace-webkit-backup-v1.json", &values)?;
        prefs.save(folder)?;
        Ok(prefs)
    }

    fn from_legacy(values: &HashMap<String, String>) -> Result<Self, serde_json::Error> {
        fn import<T: for<'de> Deserialize<'de>>(
            values: &HashMap<String, String>,
            field: &str,
            default: T,
        ) -> Result<T, serde_json::Error> {
            match values.get(&format!("rowlark.{field}.v1")) {
                Some(json) => serde_json::from_str(json),
                None => Ok(default),
            }
        }
        let default = Self::default();
        Ok(Self {
            tabs: import(values, "tabs", default.tabs)?,
            active: import(values, "active", default.active)?,
            explorer: import(values, "explorer", default.explorer)?,
            theme: import(values, "theme", default.theme)?,
            history_enabled: import(values, "history.enabled", default.history_enabled)?,
            history: import(values, "history", default.history)?,
            saved: import(values, "saved", default.saved)?,
            sidebar_widths: import(values, "sidebar-widths", default.sidebar_widths)?,
            window_size: default.window_size,
            window_position: default.window_position,
        })
    }

    pub fn save(&self, folder: &Path) -> io::Result<()> {
        write_json(folder, "workspace-v1.json", self)
    }
}

fn write_json(folder: &Path, filename: &str, value: &impl Serialize) -> io::Result<()> {
    std::fs::create_dir_all(folder)?;
    let file = tempfile::NamedTempFile::new_in(folder)?;
    serde_json::to_writer(file.as_file(), value)?;
    file.as_file().sync_all()?;
    file.persist(folder.join(filename))
        .map_err(|error| error.error)?;
    Ok(())
}

fn directories(folder: &Path) -> io::Result<Vec<PathBuf>> {
    match std::fs::read_dir(folder) {
        Ok(entries) => entries
            .filter_map(|entry| match entry {
                Ok(entry) => match entry.file_type() {
                    Ok(kind) if kind.is_dir() => Some(Ok(entry.path())),
                    Ok(_) => None,
                    Err(error) => Some(Err(error)),
                },
                Err(error) => Some(Err(error)),
            })
            .collect(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

fn legacy_database(webkit: &Path) -> io::Result<Option<PathBuf>> {
    let mut matched = Vec::new();
    for top in directories(&webkit.join("WebsiteData/Default"))? {
        for origin in directories(&top)? {
            let path = origin.join("LocalStorage/localstorage.sqlite3");
            if !path.is_file() {
                continue;
            }
            // WKWebView prefixes each origin component with its length and its 8-bit flag.
            let descriptor = std::fs::read(origin.join("origin"))?;
            if descriptor.starts_with(b"\x05\0\0\0\x01tauri\x09\0\0\0\x01localhost\0") {
                matched.push(path);
            }
        }
    }
    let old = webkit.join("WebsiteData/LocalStorage/tauri_localhost_0.localstorage");
    if matched.is_empty() && old.is_file() {
        matched.push(old);
    }
    match matched.len() {
        0 | 1 => Ok(matched.pop()),
        _ => Err(io::Error::other(
            "Several Rowlark workspace databases were found.",
        )),
    }
}

fn decode_legacy(raw: &[u8]) -> io::Result<String> {
    if raw.get(1) != Some(&0) {
        return String::from_utf8(raw.to_vec())
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error));
    }
    if raw.len() % 2 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Incomplete UTF-16 workspace value.",
        ));
    }
    let units: Vec<_> = raw
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    String::from_utf16(&units).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px};
    use sqlx::Executor;

    #[tokio::test]
    async fn imports_webkit_once_and_preserves_later_changes() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("support");
        let webkit = temp.path().join("webkit");
        let origin = webkit.join("WebsiteData/Default/top/site");
        let storage = origin.join("LocalStorage");
        std::fs::create_dir_all(&storage).unwrap();
        std::fs::write(
            origin.join("origin"),
            b"\x05\0\0\0\x01tauri\x09\0\0\0\x01localhost\0",
        )
        .unwrap();
        let mut db = SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(storage.join("localstorage.sqlite3"))
                .create_if_missing(true),
        )
        .await
        .unwrap();
        db.execute("CREATE TABLE ItemTable (key TEXT, value BLOB)")
            .await
            .unwrap();
        for (key, json) in [
            ("theme", "\"dark\""),
            (
                "tabs",
                r#"[{"kind":"query","id":"a","connectionId":"b","title":"Draft","sql":"SELECT '🐦'","location":"EU"}]"#,
            ),
            ("active", "\"a\""),
            ("sidebar-widths", r#"{"explorer":244}"#),
        ] {
            let blob: Vec<_> = json.encode_utf16().flat_map(u16::to_le_bytes).collect();
            sqlx::query("INSERT INTO ItemTable VALUES (?, ?)")
                .bind(format!("rowlark.{key}.v1"))
                .bind(blob)
                .execute(&mut db)
                .await
                .unwrap();
        }
        db.close().await.unwrap();
        let mut prefs = Preferences::load(&data, &webkit).await.unwrap();
        assert_eq!(prefs.active, "a");
        assert!(prefs.theme == Theme::Dark);
        assert!(matches!(&prefs.tabs[0], Tab::Query { sql, .. } if sql == "SELECT '🐦'"));
        assert_eq!(prefs.sidebar_widths["explorer"], 244.);
        assert_eq!(prefs.window_size, None);
        assert_eq!(prefs.window_position, None);
        assert!(data.join("workspace-webkit-backup-v1.json").is_file());
        prefs.theme = Theme::Light;
        prefs.window_size = Some(Size::new(px(1030.), px(670.)));
        prefs.window_position = Some(WindowPosition {
            display: Uuid::new_v4(),
            origin: point(px(120.), px(80.)),
        });
        prefs.save(&data).unwrap();
        let restored = Preferences::load(&data, &webkit).await.unwrap();
        assert!(restored.theme == Theme::Light);
        assert_eq!(restored.window_size, prefs.window_size);
        assert_eq!(restored.window_position, prefs.window_position);
    }
}
