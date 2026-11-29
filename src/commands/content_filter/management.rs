use crate::{Context, Data, Error};
use poise::serenity_prelude as serenity;
use serenity::all::{
    ButtonStyle, CreateActionRow, CreateButton, CreateEmbed, CreateInputText,
    CreateInteractionResponse, CreateInteractionResponseMessage, CreateSelectMenu,
    CreateSelectMenuKind, CreateSelectMenuOption, InputTextStyle,
};
use serenity::utils::CreateQuickModal;

use super::database::{self, Category, Entry};

fn category_from_id(value: &str) -> Option<Category> {
    Category::from_str(value)
}

fn category_enabled(settings: &database::Settings, category: Category) -> bool {
    settings.enabled(category)
}

fn dashboard_embed(settings: &database::Settings) -> CreateEmbed {
    CreateEmbed::new()
        .title("🛡️ Content Filter")
        .description(
            "Choose a filter category to manage its blocked entries and enable or disable it.\n\n\
             Members with **Ban Members** permission bypass these filters.",
        )
        .field(
            "Stickers",
            format!(
                "{} — blocked Discord sticker IDs",
                if settings.stickers_enabled {
                    "🟢 Enabled"
                } else {
                    "⚪ Disabled"
                }
            ),
            true,
        )
        .field(
            "Custom emotes",
            format!(
                "{} — blocked custom emoji IDs",
                if settings.emotes_enabled {
                    "🟢 Enabled"
                } else {
                    "⚪ Disabled"
                }
            ),
            true,
        )
        .field(
            "Text",
            format!(
                "{} — blocked words and phrases",
                if settings.text_enabled {
                    "🟢 Enabled"
                } else {
                    "⚪ Disabled"
                }
            ),
            true,
        )
        .color(0xE67E22)
}

fn dashboard_components() -> Vec<CreateActionRow> {
    vec![CreateActionRow::Buttons(vec![
        CreateButton::new("filter:open:sticker")
            .label("Stickers")
            .style(ButtonStyle::Primary),
        CreateButton::new("filter:open:emote")
            .label("Custom Emotes")
            .style(ButtonStyle::Primary),
        CreateButton::new("filter:open:text")
            .label("Blocked Text")
            .style(ButtonStyle::Primary),
    ])]
}

fn category_embed(category: Category, enabled: bool, entries: &[Entry]) -> CreateEmbed {
    let listing = if entries.is_empty() {
        "No entries have been added yet.".to_string()
    } else {
        entries
            .iter()
            .take(20)
            .map(|entry| {
                let value = if category == Category::Text {
                    format!("`{}`", entry.value.replace('`', "'"))
                } else {
                    format!("`{}`", entry.value)
                };
                format!("• {}  ·  ID `{}`", value, entry.id)
            })
            .collect::<Vec<_>>()
            .join("\n")
    };

    CreateEmbed::new()
        .title(format!("🛡️ {}", category.label()))
        .description(format!(
            "{}\n\n**Status:** {}\n\n**Blocked entries ({})**\n{}",
            category.description(),
            if enabled {
                "🟢 Enabled"
            } else {
                "⚪ Disabled"
            },
            entries.len(),
            listing
        ))
        .color(0xE67E22)
        .footer(serenity::CreateEmbedFooter::new(
            "Select an entry below to remove it. Showing up to 20 entries.",
        ))
}

fn category_components(category: Category, entries: &[Entry]) -> Vec<CreateActionRow> {
    let mut rows = Vec::new();

    if !entries.is_empty() {
        let options = entries
            .iter()
            .take(25)
            .map(|entry| {
                let label = if category == Category::Text {
                    entry.value.chars().take(90).collect::<String>()
                } else {
                    entry.value.clone()
                };

                CreateSelectMenuOption::new(label, entry.id.to_string())
            })
            .collect();

        rows.push(CreateActionRow::SelectMenu(
            CreateSelectMenu::new(
                format!("filter:select:{}", category.as_str()),
                CreateSelectMenuKind::String { options },
            )
            .placeholder("Choose an entry to remove"),
        ));
    }

    rows.push(CreateActionRow::Buttons(vec![
        CreateButton::new(format!("filter:add:{}", category.as_str()))
            .label("Add Entry")
            .style(ButtonStyle::Success),
        CreateButton::new(format!("filter:toggle:{}", category.as_str()))
            .label("Toggle Filter")
            .style(ButtonStyle::Secondary),
        CreateButton::new("filter:back")
            .label("Back")
            .style(ButtonStyle::Secondary),
    ]));

    rows
}

fn selected_components(category: Category, entry_id: i64) -> Vec<CreateActionRow> {
    vec![CreateActionRow::Buttons(vec![
        CreateButton::new(format!("filter:remove:{}:{}", category.as_str(), entry_id))
            .label("Remove Entry")
            .style(ButtonStyle::Danger),
        CreateButton::new(format!("filter:open:{}", category.as_str()))
            .label("Cancel")
            .style(ButtonStyle::Secondary),
    ])]
}

async fn update_dashboard(
    ctx: &serenity::Context,
    data: &Data,
    interaction: &serenity::all::ComponentInteraction,
    guild_id: u64,
) -> Result<(), Error> {
    let settings = database::get_settings(&data.content_filter_db, guild_id).await?;

    interaction
        .create_response(
            ctx,
            CreateInteractionResponse::UpdateMessage(
                CreateInteractionResponseMessage::new()
                    .embed(dashboard_embed(&settings))
                    .components(dashboard_components()),
            ),
        )
        .await?;

    Ok(())
}

async fn show_category(
    ctx: &serenity::Context,
    data: &Data,
    interaction: &serenity::all::ComponentInteraction,
    guild_id: u64,
    category: Category,
) -> Result<(), Error> {
    let settings = database::get_settings(&data.content_filter_db, guild_id).await?;
    let entries = database::list_entries(&data.content_filter_db, guild_id, category).await?;

    interaction
        .create_response(
            ctx,
            CreateInteractionResponse::UpdateMessage(
                CreateInteractionResponseMessage::new()
                    .embed(category_embed(
                        category,
                        category_enabled(&settings, category),
                        &entries,
                    ))
                    .components(category_components(category, &entries)),
            ),
        )
        .await?;

    Ok(())
}

async fn respond(
    ctx: &serenity::Context,
    interaction: &serenity::all::ComponentInteraction,
    content: &str,
) -> Result<(), Error> {
    interaction
        .create_response(
            ctx,
            CreateInteractionResponse::Message(
                CreateInteractionResponseMessage::new()
                    .content(content)
                    .ephemeral(true),
            ),
        )
        .await?;
    Ok(())
}

async fn respond_modal(
    ctx: &serenity::Context,
    interaction: &serenity::all::ModalInteraction,
    content: &str,
) -> Result<(), Error> {
    interaction
        .create_response(
            ctx,
            CreateInteractionResponse::Message(
                CreateInteractionResponseMessage::new()
                    .content(content)
                    .ephemeral(true),
            ),
        )
        .await?;
    Ok(())
}

async fn open_add_modal(
    ctx: &serenity::Context,
    data: &Data,
    interaction: &serenity::all::ComponentInteraction,
    guild_id: u64,
    category: Category,
) -> Result<(), Error> {
    let (title, label, placeholder, max_length) = match category {
        Category::Sticker => (
            "Block a Sticker",
            "Discord Sticker ID",
            "Paste the numeric sticker ID",
            20,
        ),
        Category::Emote => (
            "Block a Custom Emote",
            "Custom Emoji ID",
            "Paste the numeric emoji ID",
            20,
        ),
        Category::Text => (
            "Block Text",
            "Word or phrase",
            "Enter the word or phrase to block",
            100,
        ),
    };

    let modal = CreateQuickModal::new(title).field(
        CreateInputText::new(InputTextStyle::Short, label, placeholder)
            .max_length(max_length)
            .required(true),
    );

    if let Some(response) = interaction.quick_modal(ctx, modal).await? {
        let Some(value) = response.inputs.first().map(|value| value.trim()) else {
            respond_modal(ctx, &response.interaction, "The form was empty.").await?;
            return Ok(());
        };

        if value.is_empty() {
            respond_modal(ctx, &response.interaction, "Please enter a value.").await?;
            return Ok(());
        }

        let stored_value = match category {
            Category::Sticker | Category::Emote => {
                let Ok(id) = value.parse::<u64>() else {
                    respond_modal(
                        ctx,
                        &response.interaction,
                        "Please enter a numeric Discord ID.",
                    )
                    .await?;
                    return Ok(());
                };
                id.to_string()
            }
            Category::Text => value.to_string(),
        };

        let added =
            database::add_entry(&data.content_filter_db, guild_id, category, &stored_value).await?;

        if !added {
            respond_modal(
                ctx,
                &response.interaction,
                "That entry is already in this server's filter.",
            )
            .await?;
            return Ok(());
        }

        let settings = database::get_settings(&data.content_filter_db, guild_id).await?;
        let entries = database::list_entries(&data.content_filter_db, guild_id, category).await?;

        response
            .interaction
            .create_response(
                ctx,
                CreateInteractionResponse::UpdateMessage(
                    CreateInteractionResponseMessage::new()
                        .embed(category_embed(
                            category,
                            category_enabled(&settings, category),
                            &entries,
                        ))
                        .components(category_components(category, &entries)),
                ),
            )
            .await?;
    }

    Ok(())
}

/// Open the private content-filter management panel.
#[poise::command(slash_command, guild_only, required_permissions = "ADMINISTRATOR")]
pub async fn filter(ctx: Context<'_>) -> Result<(), Error> {
    let guild_id = ctx
        .guild_id()
        .ok_or("This command requires a server.")?
        .get();

    let settings = database::get_settings(&ctx.data().content_filter_db, guild_id).await?;

    ctx.send(
        poise::CreateReply::default()
            .embed(dashboard_embed(&settings))
            .components(dashboard_components())
            .ephemeral(true),
    )
    .await?;

    Ok(())
}

pub async fn handle_component(
    ctx: &serenity::Context,
    data: &Data,
    interaction: &serenity::all::ComponentInteraction,
) -> Result<bool, Error> {
    if !interaction.data.custom_id.starts_with("filter:") {
        return Ok(false);
    }

    let Some(guild_id) = interaction.guild_id.map(|id| id.get()) else {
        respond(ctx, interaction, "This panel only works in a server.").await?;
        return Ok(true);
    };

    let is_admin = interaction
        .member
        .as_ref()
        .and_then(|member| member.permissions)
        .is_some_and(|permissions| permissions.administrator());

    if !is_admin {
        respond(
            ctx,
            interaction,
            "Only server administrators can manage this filter.",
        )
        .await?;
        return Ok(true);
    }

    let custom_id = interaction.data.custom_id.as_str();

    if custom_id == "filter:back" {
        update_dashboard(ctx, data, interaction, guild_id).await?;
    } else if let Some(category_name) = custom_id.strip_prefix("filter:open:") {
        if let Some(category) = category_from_id(category_name) {
            show_category(ctx, data, interaction, guild_id, category).await?;
        } else {
            respond(ctx, interaction, "Unknown filter category.").await?;
        }
    } else if let Some(category_name) = custom_id.strip_prefix("filter:add:") {
        if let Some(category) = category_from_id(category_name) {
            open_add_modal(ctx, data, interaction, guild_id, category).await?;
        } else {
            respond(ctx, interaction, "Unknown filter category.").await?;
        }
    } else if let Some(category_name) = custom_id.strip_prefix("filter:toggle:") {
        if let Some(category) = category_from_id(category_name) {
            let settings = database::get_settings(&data.content_filter_db, guild_id).await?;
            let enabled = !settings.enabled(category);
            database::set_enabled(&data.content_filter_db, guild_id, category, enabled).await?;
            show_category(ctx, data, interaction, guild_id, category).await?;
        } else {
            respond(ctx, interaction, "Unknown filter category.").await?;
        }
    } else if let Some(category_name) = custom_id.strip_prefix("filter:select:") {
        let Some(category) = category_from_id(category_name) else {
            respond(ctx, interaction, "Unknown filter category.").await?;
            return Ok(true);
        };

        let serenity::ComponentInteractionDataKind::StringSelect { values } =
            &interaction.data.kind
        else {
            respond(ctx, interaction, "Invalid entry selection.").await?;
            return Ok(true);
        };

        let Some(value) = values.first() else {
            respond(ctx, interaction, "No entry was selected.").await?;
            return Ok(true);
        };

        let Ok(entry_id) = value.parse::<i64>() else {
            respond(ctx, interaction, "Invalid entry ID.").await?;
            return Ok(true);
        };

        let entries = database::list_entries(&data.content_filter_db, guild_id, category).await?;
        let Some(entry) = entries.iter().find(|entry| entry.id == entry_id) else {
            respond(ctx, interaction, "That entry no longer exists.").await?;
            return Ok(true);
        };

        interaction
            .create_response(
                ctx,
                CreateInteractionResponse::UpdateMessage(
                    CreateInteractionResponseMessage::new()
                        .embed(
                            CreateEmbed::new()
                                .title("Remove blocked entry?")
                                .description(format!(
                                    "Are you sure you want to remove `{}` from {}?",
                                    entry.value.replace('`', "'"),
                                    category.label()
                                ))
                                .color(0xE74C3C),
                        )
                        .components(selected_components(category, entry_id)),
                ),
            )
            .await?;
    } else if let Some(rest) = custom_id.strip_prefix("filter:remove:") {
        let Some((category_name, entry_id)) = rest.split_once(':') else {
            respond(ctx, interaction, "Invalid remove action.").await?;
            return Ok(true);
        };

        let (Some(category), Ok(entry_id)) =
            (category_from_id(category_name), entry_id.parse::<i64>())
        else {
            respond(ctx, interaction, "Invalid remove action.").await?;
            return Ok(true);
        };

        database::remove_entry(&data.content_filter_db, guild_id, category, entry_id).await?;
        show_category(ctx, data, interaction, guild_id, category).await?;
    } else {
        respond(ctx, interaction, "Unknown content-filter action.").await?;
    }

    Ok(true)
}
