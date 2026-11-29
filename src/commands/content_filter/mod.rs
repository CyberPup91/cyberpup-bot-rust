pub mod database;
pub mod management;

use crate::{Data, Error};
use poise::serenity_prelude as serenity;
use serenity::all::Permissions;
use std::sync::OnceLock;

fn custom_emoji_ids(content: &str) -> Vec<u64> {
    static EMOJI_RE: OnceLock<regex::Regex> = OnceLock::new();
    let regex = EMOJI_RE.get_or_init(|| {
        regex::Regex::new(r"<a?:[A-Za-z0-9_]+:(\d+)>").expect("custom emoji regex is valid")
    });

    regex
        .captures_iter(content)
        .filter_map(|capture| capture.get(1)?.as_str().parse::<u64>().ok())
        .collect()
}

async fn has_staff_bypass(
    ctx: &serenity::Context,
    message: &serenity::Message,
    guild_id: serenity::GuildId,
) -> Result<bool, Error> {
    // Message.member is normally present for guild messages, but fetch it if Discord
    // omitted it. If permission data cannot be resolved, fail open rather than
    // risk deleting a staff member's message.
    let member = if let Some(member) = message.member.as_ref() {
        member.clone()
    } else {
        match guild_id.member(&ctx.http, message.author.id).await {
            Ok(member) => member,
            Err(error) => {
                tracing::warn!(
                    guild_id = guild_id.get(),
                    user_id = message.author.id.get(),
                    "Could not resolve member permissions for content filter: {error}"
                );
                return Ok(true);
            }
        }
    };

    let Some(guild) = ctx.cache.guild(guild_id) else {
        tracing::warn!(
            guild_id = guild_id.get(),
            "Guild was not cached; skipping content filtering for this message"
        );
        return Ok(true);
    };

    // Guild-level permissions are the union of @everyone and all member roles.
    let mut permissions = Permissions::empty();

    if let Some(everyone_role) = guild.roles.get(&serenity::RoleId::new(guild_id.get())) {
        permissions |= everyone_role.permissions;
    }

    for role_id in &member.roles {
        if let Some(role) = guild.roles.get(role_id) {
            permissions |= role.permissions;
        }
    }

    Ok(permissions.contains(Permissions::BAN_MEMBERS)
        || permissions.contains(Permissions::ADMINISTRATOR))
}

/// Returns true when the message was deleted by the filter.
pub async fn handle_message(
    ctx: &serenity::Context,
    data: &Data,
    message: &serenity::Message,
) -> Result<bool, Error> {
    let Some(guild_id) = message.guild_id else {
        return Ok(false);
    };

    // Ignore only this bot. Messages from other bots are subject to filtering.
    if message.author.id == ctx.cache.current_user().id {
        return Ok(false);
    }

    if has_staff_bypass(ctx, message, guild_id).await? {
        return Ok(false);
    }

    let settings = database::get_settings(&data.content_filter_db, guild_id.get()).await?;

    let mut matched = false;

    if settings.stickers_enabled && !message.sticker_items.is_empty() {
        let sticker_ids: Vec<u64> = message
            .sticker_items
            .iter()
            .map(|sticker| sticker.id.get())
            .collect();

        matched = database::contains_id_match(
            &data.content_filter_db,
            guild_id.get(),
            database::Category::Sticker,
            &sticker_ids,
        )
        .await?;
    }

    if !matched && settings.emotes_enabled {
        let emoji_ids = custom_emoji_ids(&message.content);
        matched = database::contains_id_match(
            &data.content_filter_db,
            guild_id.get(),
            database::Category::Emote,
            &emoji_ids,
        )
        .await?;
    }

    if !matched && settings.text_enabled && !message.content.is_empty() {
        matched = database::contains_text_match(
            &data.content_filter_db,
            guild_id.get(),
            &message.content.to_lowercase(),
        )
        .await?;
    }

    if matched {
        message.delete(ctx).await?;
        tracing::info!(
            guild_id = guild_id.get(),
            user_id = message.author.id.get(),
            message_id = message.id.get(),
            "Content filter deleted a message"
        );
        return Ok(true);
    }

    Ok(false)
}

pub async fn handle_component(
    ctx: &serenity::Context,
    data: &Data,
    interaction: &serenity::all::ComponentInteraction,
) -> Result<bool, Error> {
    if !interaction.data.custom_id.starts_with("filter:") {
        return Ok(false);
    }

    management::handle_component(ctx, data, interaction).await
}
