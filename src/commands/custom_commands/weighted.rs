use crate::{Data, Error};
use poise::serenity_prelude as serenity;
use rand::Rng;
use sqlx::FromRow;
use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

const CACHE_TTL: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, FromRow)]
pub struct WeightedCommand {
    pub id: i64,
    pub name: String,
    pub source_url: String,
    pub cooldown: i64,
    pub user_cooldown: i64,
    pub is_active: bool,
}

#[derive(Debug, Clone)]
struct Outcome {
    text: String,
    weight: f64,
}

#[derive(Clone)]
struct CachedOutcomes {
    outcomes: Vec<Outcome>,
    fetched_at: Instant,
}

type Cache = HashMap<(u64, String), CachedOutcomes>;
type CooldownMap = HashMap<(u64, i64, Option<u64>), Instant>;

static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
static REFRESH_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static COOLDOWNS: OnceLock<Mutex<CooldownMap>> = OnceLock::new();

fn cache() -> &'static Mutex<Cache> {
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn refresh_lock() -> &'static Mutex<()> {
    REFRESH_LOCK.get_or_init(|| Mutex::new(()))
}

fn cooldowns() -> &'static Mutex<CooldownMap> {
    COOLDOWNS.get_or_init(|| Mutex::new(HashMap::new()))
}

async fn ensure_schema(pool: &sqlx::SqlitePool) -> Result<(), Error> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS weighted_commands (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            guild_id INTEGER NOT NULL,
            name TEXT NOT NULL,
            source_url TEXT NOT NULL,
            cooldown INTEGER NOT NULL DEFAULT 5,
            user_cooldown INTEGER NOT NULL DEFAULT 0,
            is_active INTEGER NOT NULL DEFAULT 1,
            UNIQUE(guild_id, name)
        )",
    )
    .execute(pool)
    .await?;

    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_weighted_commands_guild_active
         ON weighted_commands(guild_id, is_active)",
    )
    .execute(pool)
    .await?;

    Ok(())
}

pub async fn list_commands(
    pool: &sqlx::SqlitePool,
    guild_id: u64,
) -> Result<Vec<WeightedCommand>, Error> {
    ensure_schema(pool).await?;

    let commands = sqlx::query_as::<_, WeightedCommand>(
        "SELECT id, guild_id, name, source_url, cooldown, user_cooldown, is_active
         FROM weighted_commands
         WHERE guild_id = ?
         ORDER BY name COLLATE NOCASE",
    )
    .bind(guild_id as i64)
    .fetch_all(pool)
    .await?;

    Ok(commands)
}

pub async fn get_by_id(
    pool: &sqlx::SqlitePool,
    guild_id: u64,
    command_id: i64,
) -> Result<Option<WeightedCommand>, Error> {
    ensure_schema(pool).await?;

    let command = sqlx::query_as::<_, WeightedCommand>(
        "SELECT id, guild_id, name, source_url, cooldown, user_cooldown, is_active
         FROM weighted_commands
         WHERE guild_id = ? AND id = ?",
    )
    .bind(guild_id as i64)
    .bind(command_id)
    .fetch_optional(pool)
    .await?;

    Ok(command)
}

pub async fn get_command(
    pool: &sqlx::SqlitePool,
    guild_id: u64,
    name: &str,
) -> Result<Option<WeightedCommand>, Error> {
    ensure_schema(pool).await?;

    let name = name.trim().trim_start_matches('!').to_lowercase();

    let command = sqlx::query_as::<_, WeightedCommand>(
        "SELECT id, guild_id, name, source_url, cooldown, user_cooldown, is_active
         FROM weighted_commands
         WHERE guild_id = ? AND name = ? COLLATE NOCASE AND is_active = 1",
    )
    .bind(guild_id as i64)
    .bind(name)
    .fetch_optional(pool)
    .await?;

    Ok(command)
}

pub async fn save_command(
    pool: &sqlx::SqlitePool,
    guild_id: u64,
    existing_id: Option<i64>,
    name: &str,
    source_url: &str,
    cooldown: i64,
    user_cooldown: i64,
) -> Result<(), Error> {
    ensure_schema(pool).await?;

    let name = name.trim().trim_start_matches('!').to_lowercase();
    let source_url = source_url.trim();

    if name.is_empty()
        || name.len() > 32
        || name.contains(char::is_whitespace)
        || source_url.is_empty()
        || !(0..=86400).contains(&cooldown)
        || !(0..=86400).contains(&user_cooldown)
    {
        return Err("Invalid weighted command configuration.".into());
    }

    // Keep ordinary and weighted commands in one namespace.
    let collision = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM custom_commands
         WHERE guild_id = ? AND name = ? COLLATE NOCASE",
    )
    .bind(guild_id as i64)
    .bind(&name)
    .fetch_one(pool)
    .await?;

    if collision > 0 {
        return Err("A regular custom command already uses that name.".into());
    }

    if let Some(id) = existing_id {
        sqlx::query(
            "UPDATE weighted_commands
             SET name = ?, source_url = ?, cooldown = ?, user_cooldown = ?
             WHERE guild_id = ? AND id = ?",
        )
        .bind(&name)
        .bind(source_url)
        .bind(cooldown)
        .bind(user_cooldown)
        .bind(guild_id as i64)
        .bind(id)
        .execute(pool)
        .await?;
    } else {
        sqlx::query(
            "INSERT INTO weighted_commands
             (guild_id, name, source_url, cooldown, user_cooldown)
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(guild_id as i64)
        .bind(&name)
        .bind(source_url)
        .bind(cooldown)
        .bind(user_cooldown)
        .execute(pool)
        .await?;
    }

    cache().lock().await.remove(&(guild_id, name));
    Ok(())
}

pub async fn delete_command(
    pool: &sqlx::SqlitePool,
    guild_id: u64,
    command_id: i64,
) -> Result<(), Error> {
    ensure_schema(pool).await?;

    if let Some(command) = get_by_id(pool, guild_id, command_id).await? {
        sqlx::query("DELETE FROM weighted_commands WHERE guild_id = ? AND id = ?")
            .bind(guild_id as i64)
            .bind(command_id)
            .execute(pool)
            .await?;

        cache()
            .lock()
            .await
            .remove(&(guild_id, command.name.to_lowercase()));
    }

    Ok(())
}

fn parse_outcomes(source: &str) -> Result<Vec<Outcome>, Error> {
    let mut outcomes = Vec::new();

    // HackMD content supports both newline and semicolon separators.
    for raw in source.split(['\n', ';']) {
        let line = raw.trim();

        if line.is_empty() || line.starts_with('#') {
            continue;
        }

        let (text, weight) = match line.rsplit_once('|') {
            Some((text, raw_weight)) => {
                let parsed = raw_weight.trim().parse::<f64>().ok();
                let weight = parsed
                    .filter(|weight| weight.is_finite() && *weight > 0.0)
                    .unwrap_or(1.0);

                (text.trim(), weight)
            }
            None => (line, 1.0),
        };

        if !text.is_empty() {
            outcomes.push(Outcome {
                text: text.to_string(),
                weight,
            });
        }
    }

    let total: f64 = outcomes.iter().map(|outcome| outcome.weight).sum();

    if outcomes.is_empty() || !total.is_finite() || total <= 0.0 {
        return Err("The weighted source contains no usable outcomes.".into());
    }

    Ok(outcomes)
}

async fn get_outcomes(
    data: &Data,
    guild_id: u64,
    command: &WeightedCommand,
) -> Result<Vec<Outcome>, Error> {
    let key = (guild_id, command.name.to_lowercase());

    let cached = cache().lock().await.get(&key).cloned();

    if let Some(entry) = &cached {
        if entry.fetched_at.elapsed() < CACHE_TTL {
            return Ok(entry.outcomes.clone());
        }
    }

    // Avoid multiple simultaneous refreshes for the same cache.
    let _refresh = refresh_lock().lock().await;

    let cached = cache().lock().await.get(&key).cloned();

    if let Some(entry) = &cached {
        if entry.fetched_at.elapsed() < CACHE_TTL {
            return Ok(entry.outcomes.clone());
        }
    }

    let result = async {
        let response = data.http.get(&command.source_url).send().await?;
        let response = response.error_for_status()?;
        let body = response.text().await?;
        parse_outcomes(&body)
    }
    .await;

    match result {
        Ok(outcomes) => {
            cache().lock().await.insert(
                key,
                CachedOutcomes {
                    outcomes: outcomes.clone(),
                    fetched_at: Instant::now(),
                },
            );

            Ok(outcomes)
        }
        Err(error) => {
            if let Some(entry) = cached {
                tracing::warn!(
                    "Could not refresh weighted command !{} in guild {}: {}. Using cached outcomes.",
                    command.name,
                    guild_id,
                    error
                );

                Ok(entry.outcomes)
            } else {
                Err(error)
            }
        }
    }
}

fn choose_outcome(outcomes: &[Outcome]) -> Result<String, Error> {
    let total: f64 = outcomes.iter().map(|outcome| outcome.weight).sum();

    if !total.is_finite() || total <= 0.0 {
        return Err("Invalid weighted outcome total.".into());
    }

    let mut rng = rand::thread_rng();
    let mut pick = rng.gen_range(0.0..total);

    for outcome in outcomes {
        if pick < outcome.weight {
            return Ok(outcome.text.clone());
        }

        pick -= outcome.weight;
    }

    // Floating-point rounding fallback.
    outcomes
        .last()
        .map(|outcome| outcome.text.clone())
        .ok_or_else(|| "No weighted outcomes were available.".into())
}

fn random_pick_ranges(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut remaining = input;

    while let Some(start) = remaining.find("${random.pick ") {
        let before = &remaining[..start];
        output.push_str(before);

        let expression_start = start + "${random.pick ".len();
        let Some(relative_end) = remaining[expression_start..].find('}') else {
            output.push_str(&remaining[start..]);
            return output;
        };

        let expression_end = expression_start + relative_end;
        let expression = remaining[expression_start..expression_end].trim();

        let replacement = expression
            .split_once('-')
            .and_then(|(min, max)| {
                let min = min.trim().parse::<i64>().ok()?;
                let max = max.trim().parse::<i64>().ok()?;

                if min <= max {
                    Some(rand::thread_rng().gen_range(min..=max).to_string())
                } else {
                    None
                }
            })
            .unwrap_or_else(|| format!("${{random.pick {expression}}}"));

        output.push_str(&replacement);
        remaining = &remaining[expression_end + 1..];
    }

    output.push_str(remaining);
    output
}

/// Render a weighted outcome with independently supplied sender and target.
/// This is deliberately separate from the ordinary custom-command parser.
pub fn render(template: &str, from_user: &str, to_user: &str) -> String {
    let rendered = template
        .replace("${fromuser}", from_user)
        .replace("${touser}", to_user);

    random_pick_ranges(&rendered)
}

fn display_name(message: &serenity::Message) -> String {
    message
        .member
        .as_ref()
        .and_then(|member| member.nick.clone())
        .or_else(|| message.author.global_name.clone())
        .unwrap_or_else(|| message.author.name.clone())
}

async fn check_cooldowns(
    guild_id: u64,
    command_id: i64,
    user_id: u64,
    global_seconds: i64,
    user_seconds: i64,
) -> bool {
    let mut map = cooldowns().lock().await;
    let now = Instant::now();

    let global_key = (guild_id, command_id, None);
    let user_key = (guild_id, command_id, Some(user_id));

    if global_seconds > 0
        && map
            .get(&global_key)
            .is_some_and(|last| last.elapsed() < Duration::from_secs(global_seconds as u64))
    {
        return false;
    }

    if user_seconds > 0
        && map
            .get(&user_key)
            .is_some_and(|last| last.elapsed() < Duration::from_secs(user_seconds as u64))
    {
        return false;
    }

    if global_seconds > 0 {
        map.insert(global_key, now);
    }

    if user_seconds > 0 {
        map.insert(user_key, now);
    }

    map.retain(|_, last| last.elapsed() < Duration::from_secs(86_400));

    true
}

/// Returns true if the message matched a weighted command.
pub async fn handle_message(
    ctx: &serenity::Context,
    data: &Data,
    message: &serenity::Message,
) -> Result<bool, Error> {
    if message.author.bot {
        return Ok(false);
    }

    let Some(guild_id) = message.guild_id else {
        return Ok(false);
    };

    let Some(trigger) = message.content.split_whitespace().next() else {
        return Ok(false);
    };

    let Some(command_name) = trigger.strip_prefix('!') else {
        return Ok(false);
    };

    if command_name.is_empty() {
        return Ok(false);
    }

    let Some(command) = get_command(&data.custom_commands_db, guild_id.get(), command_name).await?
    else {
        return Ok(false);
    };

    if !check_cooldowns(
        guild_id.get(),
        command.id,
        message.author.id.get(),
        command.cooldown,
        command.user_cooldown,
    )
    .await
    {
        return Ok(true);
    }

    match get_outcomes(data, guild_id.get(), &command).await {
        Ok(outcomes) => {
            let template = choose_outcome(&outcomes)?;
            let user = display_name(message);
            let response = render(&template, &user, &user);

            message
                .channel_id
                .send_message(ctx, serenity::CreateMessage::new().content(response))
                .await?;
        }
        Err(error) => {
            tracing::warn!(
                "Could not execute weighted command !{} in guild {}: {}",
                command.name,
                guild_id.get(),
                error
            );
        }
    }

    Ok(true)
}
