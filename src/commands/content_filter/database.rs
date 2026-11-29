use sqlx::{Row, SqlitePool};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    Sticker,
    Emote,
    Text,
}

impl Category {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sticker => "sticker",
            Self::Emote => "emote",
            Self::Text => "text",
        }
    }

    pub fn from_str(value: &str) -> Option<Self> {
        match value {
            "sticker" => Some(Self::Sticker),
            "emote" => Some(Self::Emote),
            "text" => Some(Self::Text),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Sticker => "Stickers",
            Self::Emote => "Custom emotes",
            Self::Text => "Blocked text",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Sticker => "Messages containing a blocked Discord sticker are deleted.",
            Self::Emote => "Messages containing a blocked custom Discord emoji are deleted.",
            Self::Text => "Messages containing a blocked word or phrase are deleted (case-insensitive substring matching).",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Settings {
    pub stickers_enabled: bool,
    pub emotes_enabled: bool,
    pub text_enabled: bool,
}

impl Settings {
    pub fn enabled(&self, category: Category) -> bool {
        match category {
            Category::Sticker => self.stickers_enabled,
            Category::Emote => self.emotes_enabled,
            Category::Text => self.text_enabled,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub id: i64,
    pub value: String,
}

pub async fn init_db(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS content_filter_settings (
            guild_id INTEGER PRIMARY KEY,
            stickers_enabled INTEGER NOT NULL DEFAULT 0,
            emotes_enabled INTEGER NOT NULL DEFAULT 0,
            text_enabled INTEGER NOT NULL DEFAULT 0
        )",
    )
    .execute(pool)
    .await?;

    sqlx::query(
        "CREATE TABLE IF NOT EXISTS content_filter_entries (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            guild_id INTEGER NOT NULL,
            category TEXT NOT NULL,
            value TEXT NOT NULL,
            normalized TEXT NOT NULL,
            UNIQUE(guild_id, category, normalized)
        )",
    )
    .execute(pool)
    .await?;

    Ok(())
}

pub async fn get_settings(pool: &SqlitePool, guild_id: u64) -> Result<Settings, sqlx::Error> {
    let row = sqlx::query(
        "SELECT stickers_enabled, emotes_enabled, text_enabled
         FROM content_filter_settings WHERE guild_id = ?",
    )
    .bind(guild_id as i64)
    .fetch_optional(pool)
    .await?;

    let Some(row) = row else {
        return Ok(Settings {
            stickers_enabled: false,
            emotes_enabled: false,
            text_enabled: false,
        });
    };

    Ok(Settings {
        stickers_enabled: row.try_get::<i64, _>("stickers_enabled")? != 0,
        emotes_enabled: row.try_get::<i64, _>("emotes_enabled")? != 0,
        text_enabled: row.try_get::<i64, _>("text_enabled")? != 0,
    })
}

pub async fn set_enabled(
    pool: &SqlitePool,
    guild_id: u64,
    category: Category,
    enabled: bool,
) -> Result<(), sqlx::Error> {
    sqlx::query("INSERT OR IGNORE INTO content_filter_settings (guild_id) VALUES (?)")
        .bind(guild_id as i64)
        .execute(pool)
        .await?;

    let column = match category {
        Category::Sticker => "stickers_enabled",
        Category::Emote => "emotes_enabled",
        Category::Text => "text_enabled",
    };
    let query = format!("UPDATE content_filter_settings SET {column} = ? WHERE guild_id = ?");

    sqlx::query(&query)
        .bind(if enabled { 1_i64 } else { 0_i64 })
        .bind(guild_id as i64)
        .execute(pool)
        .await?;

    Ok(())
}

pub async fn list_entries(
    pool: &SqlitePool,
    guild_id: u64,
    category: Category,
) -> Result<Vec<Entry>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT id, value FROM content_filter_entries
         WHERE guild_id = ? AND category = ?
         ORDER BY id DESC",
    )
    .bind(guild_id as i64)
    .bind(category.as_str())
    .fetch_all(pool)
    .await?;

    rows.into_iter()
        .map(|row| {
            Ok(Entry {
                id: row.try_get("id")?,
                value: row.try_get("value")?,
            })
        })
        .collect()
}

pub async fn add_entry(
    pool: &SqlitePool,
    guild_id: u64,
    category: Category,
    value: &str,
) -> Result<bool, sqlx::Error> {
    let normalized = match category {
        Category::Text => value.to_lowercase(),
        Category::Sticker | Category::Emote => value.to_string(),
    };

    let result = sqlx::query(
        "INSERT OR IGNORE INTO content_filter_entries
         (guild_id, category, value, normalized) VALUES (?, ?, ?, ?)",
    )
    .bind(guild_id as i64)
    .bind(category.as_str())
    .bind(value)
    .bind(normalized)
    .execute(pool)
    .await?;

    Ok(result.rows_affected() > 0)
}

pub async fn remove_entry(
    pool: &SqlitePool,
    guild_id: u64,
    category: Category,
    entry_id: i64,
) -> Result<bool, sqlx::Error> {
    let result = sqlx::query(
        "DELETE FROM content_filter_entries
         WHERE guild_id = ? AND category = ? AND id = ?",
    )
    .bind(guild_id as i64)
    .bind(category.as_str())
    .bind(entry_id)
    .execute(pool)
    .await?;

    Ok(result.rows_affected() > 0)
}

pub async fn contains_text_match(
    pool: &SqlitePool,
    guild_id: u64,
    content_lower: &str,
) -> Result<bool, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT normalized FROM content_filter_entries
         WHERE guild_id = ? AND category = 'text'",
    )
    .bind(guild_id as i64)
    .fetch_all(pool)
    .await?;

    for row in rows {
        let phrase: String = row.try_get("normalized")?;
        if !phrase.is_empty() && content_lower.contains(&phrase) {
            return Ok(true);
        }
    }

    Ok(false)
}

pub async fn contains_id_match(
    pool: &SqlitePool,
    guild_id: u64,
    category: Category,
    ids: &[u64],
) -> Result<bool, sqlx::Error> {
    if ids.is_empty() {
        return Ok(false);
    }

    let rows = sqlx::query(
        "SELECT normalized FROM content_filter_entries
         WHERE guild_id = ? AND category = ?",
    )
    .bind(guild_id as i64)
    .bind(category.as_str())
    .fetch_all(pool)
    .await?;

    for row in rows {
        let value: String = row.try_get("normalized")?;
        if value
            .parse::<u64>()
            .ok()
            .is_some_and(|id| ids.contains(&id))
        {
            return Ok(true);
        }
    }

    Ok(false)
}
